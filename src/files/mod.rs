//! File read/write/edit operations.
//!
//! Provides [`FileManager`], a struct that offers `read`, `write`, and `edit`
//! operations on files inside a project's sandbox directory. It follows the
//! same pattern as [`MemoryManager`](crate::memories::MemoryManager).
//!
//! The design specified in `plans/file-manager.md` was originally inspired by
//! [pi-agent](https://github.com/earendil-works/pi)'s
//! `packages/coding-agent/src/core/tools/` module. This implementation was
//! written using only the design document, not by consulting the pi-agent
//! source code.
//!
//! Pi-agent (the original inspiration) is copyright (c) 2025 Mario Zechner
//! and licensed under the MIT License.

use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

use thiserror::Error;

use self::truncate::truncate_read;
use crate::{prelude::*, vfs::NormalizedPath};

mod truncate;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Describes why [`FileManager::read`] stopped reading.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum ReadStatus {
    /// Everything fits — content contains all requested/available
    /// lines and none were truncated.
    Complete,
    /// A built-in truncation cap (2000 lines / 50 KB) was hit.
    Truncated {
        /// Which cap was hit.
        truncated_by: truncate::TruncatedBy,
    },
    /// A user-specified `limit` stopped before the end of the file.
    UserLimitReached {
        /// Number of remaining lines after the returned content.
        remaining_lines: usize,
    },
}

/// Result of [`FileManager::read`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct ReadResult {
    /// Truncated text content (raw lines joined with `\n`, or empty
    /// in the first-line-exceeds-limit case).
    pub content: String,
    /// Total lines in the full file (before offset/truncation).
    pub total_lines: usize,
    /// Total bytes in the full file.
    pub total_bytes: usize,
    /// The 1-indexed offset from the request (default 1).
    pub offset: usize,
    /// Number of lines in `content` (= output line count).
    pub output_lines: usize,
    /// Describes why `read` stopped reading.
    pub status: ReadStatus,
}

impl fmt::Display for ReadResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.status {
            ReadStatus::Complete => {
                write!(f, "{}", self.content)
            }
            ReadStatus::Truncated { truncated_by } => {
                let start = self.offset;
                // We use saturating math in agent-facing output, because this
                // should never actually produce an error, and if it did, we'd
                // probably be fine anyway.
                let end = self
                    .offset
                    .saturating_add(self.output_lines)
                    .saturating_sub(1);
                let next = start.saturating_add(self.output_lines);
                let suffix = match truncated_by {
                    truncate::TruncatedBy::Lines => {
                        format!(
                            "[Showing lines {start}-{end} of {total}. Use offset={next} to continue.]",
                            total = self.total_lines
                        )
                    }
                    truncate::TruncatedBy::Bytes => {
                        format!(
                            "[Showing lines {start}-{end} of {total} (50KB limit). Use offset={next} to continue.]",
                            total = self.total_lines
                        )
                    }
                };
                if self.content.is_empty() {
                    write!(f, "{suffix}")
                } else {
                    write!(f, "{}\n\n{suffix}", self.content)
                }
            }
            ReadStatus::UserLimitReached { remaining_lines } => {
                let next = self.offset.saturating_add(self.output_lines);
                let suffix = format!(
                    "[{remaining_lines} more lines in file. Use offset={next} to continue.]"
                );
                if self.content.is_empty() {
                    write!(f, "{suffix}")
                } else {
                    write!(f, "{}\n\n{suffix}", self.content)
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

/// Errors that can occur during [`FileManager::read`].
#[derive(Debug, Error)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ReadError {
    /// File not found, permission denied, or non-UTF-8 content.
    /// `source.kind()` distinguishes the specific I/O failure.
    #[error("could not read '{path}': {source}")]
    Io {
        path: NormalizedPath,
        #[source]
        source: std::io::Error,
    },

    /// `offset == 0` (must be ≥ 1).
    #[error("offset must be >= 1, got 0")]
    OffsetZero,

    /// `offset > total_lines`.
    #[error("offset {offset} exceeds file length {total_lines}")]
    OffsetOutOfRange { offset: usize, total_lines: usize },

    /// First content line (after offset) alone exceeds the 50 KB byte cap.
    /// `line` is the 1-indexed line number for rendering the bash hint.
    ///
    // TODO: tinysandbox supports adding custom builtins; if `sed -n` and
    // `head -c` are ever added, we can switch back to the shorter
    // `sed -n '{line}p' '{path}' | head -c 50000` form.
    #[error(
        r#"Line {line} is {line_bytes} bytes, exceeds 50KB limit. Use bash: js -e 'var f=require("fs");var lines=f.readFileSync("{path}","utf8").split("\n");console.log(lines[{line}-1].substring(0,50000));'"#
    )]
    FirstLineExceedsLimit {
        path: NormalizedPath,
        line: usize,
        line_bytes: u64,
    },
}

/// Errors that can occur during [`FileManager::write`].
#[derive(Debug, Error)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum WriteError {
    /// `create_dir_all` or `fs::write` failed.
    #[error("could not write '{path}': {source}")]
    Io {
        path: NormalizedPath,
        #[source]
        source: std::io::Error,
    },
}

/// Errors that can occur during [`FileManager::edit`].
///
/// Display is implemented manually below rather than via `#[error]`
/// because several variants need to format differently based on
/// `is_multiple` or `count`.
#[derive(Debug, Error)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum EditError {
    /// `fs::read_to_string` or `fs::write` failed.
    Io {
        path: NormalizedPath,
        #[source]
        source: std::io::Error,
    },

    /// An edit has an empty `old_text`.
    EmptyOldText {
        path: NormalizedPath,
        index: usize,
        /// When `true`, formats as `edits[{index}].oldText`.
        is_multiple: bool,
    },

    /// `old_text` not found in the file.
    TextNotFound {
        path: NormalizedPath,
        index: usize,
        /// When `true`, formats as `edits[{index}]`.
        is_multiple: bool,
    },

    /// `old_text` appears more than once.
    TextNotUnique {
        path: NormalizedPath,
        index: usize,
        /// Number of occurrences found.
        count: usize,
        /// When `true`, formats as `edits[{index}]`.
        is_multiple: bool,
    },

    /// Edits overlap in the file content.
    OverlappingEdits {
        path: NormalizedPath,
        i: usize,
        j: usize,
    },

    /// After applying all edits, the content is unchanged.
    NoChanges { path: NormalizedPath, count: usize },
}

// ---------------------------------------------------------------------------
// Custom Display for EditError
//
// Manual impl because the messages depend on `is_multiple` / `count`.
// `thiserror`'s `#[error]` doesn't support conditional formatting, so
// we write the formatting logic here and leave `#[derive(Error)]` to
// handle the Error trait (source() etc.).
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Custom Display for EditError
//
// We use a manual `Display` impl instead of `#[error("...")]` macros
// because several variants need to format differently based on
// `is_multiple`. The `#[error("{0}")]` on each variant delegates to
// this impl.
// ---------------------------------------------------------------------------

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::Io { path, source } => {
                write!(f, "could not read/write '{path}': {source}")
            }
            EditError::EmptyOldText {
                path,
                index,
                is_multiple,
            } => {
                if *is_multiple {
                    write!(
                        f,
                        "edits[{index}].oldText must not be empty in '{path}'."
                    )
                } else {
                    write!(f, "oldText must not be empty in '{path}'.")
                }
            }
            EditError::TextNotFound {
                path,
                index,
                is_multiple,
            } => {
                if *is_multiple {
                    write!(
                        f,
                        "Could not find edits[{index}] in '{path}'. The oldText must match exactly including all whitespace and newlines."
                    )
                } else {
                    write!(
                        f,
                        "Could not find the exact text in '{path}'. The old text must match exactly including all whitespace and newlines."
                    )
                }
            }
            EditError::TextNotUnique {
                path,
                index,
                count,
                is_multiple,
            } => {
                if *is_multiple {
                    write!(
                        f,
                        "Found {count} occurrences of edits[{index}] in '{path}'. Each oldText must be unique. Please provide more context to make it unique."
                    )
                } else {
                    write!(
                        f,
                        "Found {count} occurrences of the text in '{path}'. The text must be unique. Please provide more context to make it unique."
                    )
                }
            }
            EditError::OverlappingEdits { path, i, j } => {
                write!(
                    f,
                    "edits[{i}] and edits[{j}] overlap in '{path}'. Merge them into one edit or target disjoint regions."
                )
            }
            EditError::NoChanges { path, count } => {
                if *count > 1 {
                    write!(
                        f,
                        "No changes made to '{path}'. The replacements produced identical content."
                    )
                } else {
                    write!(
                        f,
                        "No changes made to '{path}'. The replacement produced identical content. This might indicate an issue with special characters or the text not existing as expected."
                    )
                }
            }
        }
    }
}

/// Result of [`FileManager::write`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct WriteResult {
    /// Number of bytes written.
    pub bytes_written: usize,
    /// The normalized path that was written to.
    pub path: NormalizedPath,
}

impl fmt::Display for WriteResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Successfully wrote {} bytes to {}",
            self.bytes_written, self.path
        )
    }
}

/// A single edit operation: replace `old_text` with `new_text`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct Edit {
    /// The exact text to find (must appear exactly once).
    pub old_text: String,
    /// The replacement text.
    pub new_text: String,
}

/// Result of [`FileManager::edit`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct EditResult {
    /// Number of patches applied (always equal to the number of
    /// [`Edit`] entries on success).
    pub patches_applied: usize,
    /// The normalized path that was edited.
    pub path: NormalizedPath,
}

impl fmt::Display for EditResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Successfully replaced {} block(s) in {}.",
            self.patches_applied, self.path
        )
    }
}

/// Manages file read/write/edit for a single project.
///
/// Operates directly on the host filesystem at `root`, **not** through
/// the VFS layer. This is safe because [`DirectoryVfs`](crate::vfs::DirectoryVfs)
/// maps to the same files — host-side tools and sandbox commands (via `bash`)
/// see the same data.
///
/// All public methods accept a [`NormalizedPath`] (from
/// `crate::vfs::normalized_paths`), joined to `root` via
/// `normalized.real_path(&self.root)`. This is a deliberate **poka-yoke**
/// device: callers must normalize before calling. `FileManager` never
/// touches a raw string path.
#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct FileManager {
    /// Canonicalized project root directory.
    root: PathBuf,
}

impl FileManager {
    /// Create a `FileManager` rooted at `project_dir`.
    ///
    /// The directory must already exist (it is created by
    /// [`ProjectManager::create_or_load_project`](crate::projects::ProjectManager::create_or_load_project)).
    ///
    /// The project root is canonicalized to an absolute path with symlinks
    /// resolved. This is a one-time cost paid at construction.
    pub fn new(project_dir: &Path) -> Result<Self> {
        let root = fs::canonicalize(project_dir).map_err(|e| {
            // We can use real paths in this error because this is called
            // internally by the server, and talks about real paths, not sandbox
            // paths.
            miette::miette!(
                "failed to canonicalize project directory '{}': {e}",
                project_dir.display()
            )
        })?;
        Ok(Self { root })
    }

    /// The canonicalized host-filesystem root directory of this manager.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    /// Read a file, returning text content.
    ///
    /// Supports `offset` (1-indexed line number to start from) and `limit`
    /// (maximum number of lines to return). If omitted, offset defaults to 1
    /// and limit defaults to the remainder of the file.
    ///
    /// Delegates offset, user-limit, and built-in-cap logic to
    /// [`truncate_read`](crate::truncate::truncate_read).
    ///
    /// # Errors
    ///
    /// Returns an error if the file does not exist, cannot be read, or
    /// contains non-UTF-8 content.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn read(
        &self,
        path: &NormalizedPath,
        offset: Option<usize>,
        limit: Option<usize>,
    ) -> Result<ReadResult, ReadError> {
        let real_path = path.real_path(&self.root);

        let content =
            fs::read_to_string(&real_path).map_err(|e| ReadError::Io {
                path: path.clone(),
                source: e,
            })?;

        truncate_read(&content, offset, limit, path)
    }

    /// Write content to a file.
    ///
    /// Creates parent directories if they don't exist. Overwrites the file
    /// if it already exists.
    ///
    /// Returns the number of bytes written and the normalized path.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn write(
        &self,
        path: &NormalizedPath,
        content: &str,
    ) -> Result<WriteResult, WriteError> {
        let real_path = path.real_path(&self.root);

        // Create parent directories if needed.
        if let Some(parent) = real_path.parent() {
            fs::create_dir_all(parent).map_err(|e| WriteError::Io {
                path: path.clone(),
                source: e,
            })?;
        }

        let bytes_written = content.len();

        fs::write(&real_path, content).map_err(|e| WriteError::Io {
            path: path.clone(),
            source: e,
        })?;

        Ok(WriteResult {
            bytes_written,
            path: path.clone(),
        })
    }

    /// Edit a file with exact-text replacements.
    ///
    /// Each [`Edit`] contains `old_text` (the text to replace) and `new_text`
    /// (the replacement). Matching is exact — no line-ending normalisation,
    /// no BOM stripping, no fuzzy matching. See §Skipped for v1 in the plan.
    ///
    /// # Validation (applied in order)
    ///
    /// 1. **Empty oldText**: Any edit with an empty `old_text` is rejected.
    /// 2. **Existence**: Each `old_text` must appear at least once in the file.
    /// 3. **Uniqueness**: Each `old_text` must appear exactly once.
    /// 4. **Overlap**: Edits must not overlap in the file.
    /// 5. **No-change**: After applying all edits, the result must differ
    ///    from the original.
    ///
    /// Edits are applied in reverse order (right-to-left by match position)
    /// so that earlier offsets remain valid after later replacements.
    ///
    /// # Errors
    ///
    /// Returns an [`EditError`] if any validation check fails or the file
    /// cannot be read/written.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    #[allow(
        clippy::expect_used,
        reason = "checked_add values are bounded by file content length (≤~100KB), can't overflow"
    )]
    pub fn edit(
        &self,
        path: &NormalizedPath,
        edits: &[Edit],
    ) -> Result<EditResult, EditError> {
        let real_path = path.real_path(&self.root);
        let total_edits = edits.len();

        // Read the current file content.
        let content =
            fs::read_to_string(&real_path).map_err(|e| EditError::Io {
                path: path.clone(),
                source: e,
            })?;

        // Step 1 – 4: Validate edits and collect match positions.
        // Each entry: (byte_offset_in_content, edit_index)
        let mut matches: Vec<(usize, usize)> = Vec::with_capacity(total_edits);

        for (i, edit) in edits.iter().enumerate() {
            // (1) Empty oldText check.
            if edit.old_text.is_empty() {
                return Err(EditError::EmptyOldText {
                    path: path.clone(),
                    index: i,
                    is_multiple: total_edits > 1,
                });
            }

            // (2) + (3) Existence and uniqueness via iterating matches.
            let needle = &edit.old_text;
            let mut offsets: Vec<usize> = Vec::new();
            let mut search_from = 0;
            while let Some(pos) =
                content[search_from..].find(needle).map(|found_at| {
                    search_from.checked_add(found_at).expect(
                        "search_from + found_at bounded by content length",
                    )
                })
            {
                offsets.push(pos);
                search_from = pos
                    .checked_add(needle.len())
                    .expect("pos + needle_len bounded by content length");
            }

            if offsets.is_empty() {
                return Err(EditError::TextNotFound {
                    path: path.clone(),
                    index: i,
                    is_multiple: total_edits > 1,
                });
            }

            if offsets.len() > 1 {
                return Err(EditError::TextNotUnique {
                    path: path.clone(),
                    index: i,
                    count: offsets.len(),
                    is_multiple: total_edits > 1,
                });
            }

            matches.push((offsets[0], i));
        }

        // (4) Overlap check — sort by offset first.
        matches.sort_by_key(|&(offset, _)| offset);
        for pair in matches.windows(2) {
            let prev = &pair[0];
            let cur = &pair[1];
            let prev_end = prev
                .0
                .checked_add(edits[prev.1].old_text.len())
                .expect("prev.0 + old_text.len() bounded by content length");
            if prev_end > cur.0 {
                return Err(EditError::OverlappingEdits {
                    path: path.clone(),
                    i: prev.1,
                    j: cur.1,
                });
            }
        }

        // (5) Apply edits (right-to-left by offset) to produce new content.
        matches.sort_by_key(|&(offset, _)| std::cmp::Reverse(offset));
        let mut result = String::from(&content);
        for &(offset, edit_idx) in &matches {
            let old_text = &edits[edit_idx].old_text;
            let new_text = &edits[edit_idx].new_text;
            let old_len = old_text.len();

            let mut new_result = String::with_capacity(result.len());
            new_result.push_str(&result[..offset]);
            new_result.push_str(new_text);
            let tail_start = offset
                .checked_add(old_len)
                .expect("offset + old_len bounded by result length");
            new_result.push_str(&result[tail_start..]);
            result = new_result;
        }

        // (5b) No-change check.
        if result == content {
            return Err(EditError::NoChanges {
                path: path.clone(),
                count: total_edits,
            });
        }

        // Write the new content to disk.
        fs::write(&real_path, &result).map_err(|e| EditError::Io {
            path: path.clone(),
            source: e,
        })?;

        Ok(EditResult {
            patches_applied: total_edits,
            path: path.clone(),
        })
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use assert_fs::{TempDir, prelude::*};

    use super::*;

    // -------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------

    fn normalized(path_str: &str) -> NormalizedPath {
        NormalizedPath::new(path_str).unwrap()
    }

    fn setup_manager() -> (FileManager, TempDir) {
        let dir = TempDir::new().unwrap();
        let project_dir = dir.child("my-project");
        project_dir.create_dir_all().unwrap();
        let mgr = FileManager::new(project_dir.path()).unwrap();
        (mgr, dir)
    }

    fn write_raw(path: &std::path::Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// Create a string with `length` ASCII bytes (all 'x').
    #[allow(dead_code)]
    fn line_of(length: usize) -> String {
        "x".repeat(length)
    }

    /// Create `n` lines, each `line_len` bytes, joined by `\n`.
    #[allow(dead_code)]
    fn make_content(n: usize, line_len: usize) -> String {
        let line = line_of(line_len);
        let mut lines = Vec::with_capacity(n);
        for _ in 0..n {
            lines.push(line.clone());
        }
        lines.join("\n")
    }

    // -------------------------------------------------------------------
    // read tests
    // -------------------------------------------------------------------

    #[test]
    fn read_normal_file() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("hello.txt");
        file_path.write_str("hello world").unwrap();

        let result = mgr.read(&normalized("/hello.txt"), None, None).unwrap();

        assert_eq!(result.content, "hello world");
        assert_eq!(result.total_lines, 1);
        assert_eq!(result.total_bytes, 11);
        assert_eq!(result.offset, 1);
        assert_eq!(result.output_lines, 1);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    #[test]
    fn read_file_with_multiple_lines() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("notes.txt");
        file_path.write_str("line1\nline2\nline3").unwrap();

        let result = mgr.read(&normalized("/notes.txt"), None, None).unwrap();

        assert_eq!(result.content, "line1\nline2\nline3");
        assert_eq!(result.total_lines, 3);
        assert_eq!(result.total_bytes, 17);
        assert_eq!(result.offset, 1);
        assert_eq!(result.output_lines, 3);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    #[test]
    fn read_with_offset() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("lines.txt");
        file_path
            .write_str("line1\nline2\nline3\nline4\nline5")
            .unwrap();

        let result =
            mgr.read(&normalized("/lines.txt"), Some(3), None).unwrap();

        assert_eq!(result.content, "line3\nline4\nline5");
        assert_eq!(result.total_lines, 5);
        assert_eq!(result.offset, 3);
        assert_eq!(result.output_lines, 3);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    #[test]
    fn read_with_limit() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("lines.txt");
        file_path
            .write_str("line1\nline2\nline3\nline4\nline5")
            .unwrap();

        let result =
            mgr.read(&normalized("/lines.txt"), None, Some(2)).unwrap();

        assert_eq!(result.content, "line1\nline2");
        assert_eq!(result.total_lines, 5);
        assert_eq!(result.offset, 1);
        assert_eq!(result.output_lines, 2);
        assert_eq!(
            result.status,
            ReadStatus::UserLimitReached { remaining_lines: 3 }
        );
    }

    #[test]
    fn read_with_offset_and_limit() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("lines.txt");
        file_path
            .write_str("line1\nline2\nline3\nline4\nline5")
            .unwrap();

        let result = mgr
            .read(&normalized("/lines.txt"), Some(2), Some(2))
            .unwrap();

        assert_eq!(result.content, "line2\nline3");
        assert_eq!(result.total_lines, 5);
        assert_eq!(result.offset, 2);
        assert_eq!(result.output_lines, 2);
        // offset=2, limit=2 → lines 2-3 shown, lines 4-5 remain
        assert_eq!(
            result.status,
            ReadStatus::UserLimitReached { remaining_lines: 2 }
        );
    }

    #[test]
    fn read_offset_beyond_file_errors() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("few.txt");
        file_path.write_str("line1\nline2").unwrap();

        let err = mgr
            .read(&normalized("/few.txt"), Some(10), None)
            .unwrap_err();
        // Check the typed error variant.
        match &err {
            ReadError::OffsetOutOfRange {
                offset,
                total_lines,
            } => {
                assert_eq!(*offset, 10);
                assert_eq!(*total_lines, 2);
            }
            other => panic!("expected OffsetOutOfRange, got {other}"),
        }
    }

    #[test]
    fn read_empty_file() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("empty.txt");
        file_path.write_str("").unwrap();

        let result = mgr.read(&normalized("/empty.txt"), None, None).unwrap();

        // split('\n') on "" gives [""], so total_lines = 1 (one empty line)
        assert!(result.content.is_empty());
        assert_eq!(result.total_lines, 1);
        assert_eq!(result.total_bytes, 0);
        assert_eq!(result.offset, 1);
        assert_eq!(result.output_lines, 1);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    #[test]
    fn read_nonexistent_file_errors() {
        let (mgr, _dir) = setup_manager();
        let err = mgr.read(&normalized("/ghost.txt"), None, None).unwrap_err();
        match &err {
            ReadError::Io { path, .. } => {
                assert_eq!(path.to_string(), "/ghost.txt");
            }
            other => panic!("expected Io, got {other}"),
        }
    }

    #[test]
    fn read_truncated_by_line_limit() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("long.txt");

        // Create enough lines to exceed the line limit.
        let n = truncate::DEFAULT_MAX_LINES + 50;
        let content = make_content(n, 10);
        write_raw(file_path.path(), &content);

        let result = mgr.read(&normalized("/long.txt"), None, None).unwrap();

        assert_eq!(result.output_lines, truncate::DEFAULT_MAX_LINES);
        assert_eq!(
            result.status,
            ReadStatus::Truncated {
                truncated_by: truncate::TruncatedBy::Lines
            }
        );
        // make_content joins n lines with \n, so split gives exactly n.
        assert_eq!(result.total_lines, n);
    }

    #[test]
    fn read_truncated_by_byte_limit() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("big.txt");

        // Each line is ~500 bytes. ~104 lines = ~52 KB, byte limit hits first.
        let line_len = 500;
        let n = truncate::DEFAULT_MAX_BYTES / line_len + 2;
        let content = make_content(n, line_len);
        write_raw(file_path.path(), &content);

        let result = mgr.read(&normalized("/big.txt"), None, None).unwrap();

        assert_eq!(
            result.status,
            ReadStatus::Truncated {
                truncated_by: truncate::TruncatedBy::Bytes
            }
        );
        assert!(result.content.len() <= truncate::DEFAULT_MAX_BYTES);
    }

    #[test]
    fn read_first_line_exceeds_limit() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("huge.txt");

        let big_line = line_of(truncate::DEFAULT_MAX_BYTES + 10); // > 50 KB
        write_raw(file_path.path(), &big_line);

        let err = mgr.read(&normalized("/huge.txt"), None, None).unwrap_err();

        match &err {
            ReadError::FirstLineExceedsLimit {
                line, line_bytes, ..
            } => {
                assert_eq!(*line, 1);
                assert_eq!(
                    *line_bytes,
                    (truncate::DEFAULT_MAX_BYTES + 10) as u64
                );
            }
            other => panic!("expected FirstLineExceedsLimit, got {other}"),
        }
    }

    #[test]
    fn read_first_line_exceeds_limit_with_offset() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("huge2.txt");

        // First line is small, second line is huge.
        let big_line = line_of(truncate::DEFAULT_MAX_BYTES + 10);
        let content = format!("small\n{big_line}");
        write_raw(file_path.path(), &content);

        // Offset=2 to read starting at the huge line.
        let err = mgr
            .read(&normalized("/huge2.txt"), Some(2), None)
            .unwrap_err();

        match &err {
            ReadError::FirstLineExceedsLimit {
                line, line_bytes, ..
            } => {
                assert_eq!(*line, 2);
                assert_eq!(
                    *line_bytes,
                    (truncate::DEFAULT_MAX_BYTES + 10) as u64
                );
            }
            other => panic!("expected FirstLineExceedsLimit, got {other}"),
        }
    }

    #[test]
    fn read_binary_file_errors() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("binary.bin");

        // Write some non-UTF-8 bytes.
        use std::io::Write;
        let mut f = std::fs::File::create(file_path.path()).unwrap();
        f.write_all(&[0xFF, 0xFE, 0x00]).unwrap();
        drop(f);

        let err = mgr
            .read(&normalized("/binary.bin"), None, None)
            .unwrap_err();
        match &err {
            ReadError::Io { path, .. } => {
                assert_eq!(path.to_string(), "/binary.bin");
            }
            other => panic!("expected Io, got {other}"),
        }
    }

    // -------------------------------------------------------------------
    // write tests
    // -------------------------------------------------------------------

    #[test]
    fn write_creates_file_with_correct_content() {
        let (mgr, dir) = setup_manager();

        let result =
            mgr.write(&normalized("/hello.txt"), "hello world").unwrap();

        assert_eq!(result.bytes_written, 11);
        assert_eq!(result.path.to_string(), "/hello.txt");

        // Verify the file was created with the correct content.
        let file_path = dir.child("my-project").child("hello.txt");
        assert!(file_path.path().is_file());
        assert_eq!(
            std::fs::read_to_string(file_path.path()).unwrap(),
            "hello world"
        );
    }

    #[test]
    fn write_creates_parent_directories() {
        let (mgr, dir) = setup_manager();

        let result = mgr
            .write(&normalized("/files/subdir/doc.md"), "nested content")
            .unwrap();

        assert_eq!(result.bytes_written, 14);
        assert_eq!(result.path.to_string(), "/files/subdir/doc.md");

        // Verify the file was created under nested directories.
        let file_path = dir
            .child("my-project")
            .child("files")
            .child("subdir")
            .child("doc.md");
        assert!(file_path.path().is_file());
        assert_eq!(
            std::fs::read_to_string(file_path.path()).unwrap(),
            "nested content"
        );
    }

    #[test]
    fn write_overwrites_existing_file() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("data.txt");
        file_path.write_str("original").unwrap();

        // Overwrite with new content.
        let result =
            mgr.write(&normalized("/data.txt"), "overwritten").unwrap();

        // "overwritten" is 11 bytes
        assert_eq!(result.bytes_written, 11);
        assert_eq!(
            std::fs::read_to_string(file_path.path()).unwrap(),
            "overwritten"
        );
    }

    #[test]
    fn write_returns_correct_bytes_written() {
        let (mgr, _dir) = setup_manager();

        let result = mgr
            .write(&normalized("/unicode.txt"), "héllo wörld")
            .unwrap();

        // "héllo wörld" is 13 bytes (é=2, ö=2 in UTF-8)
        assert_eq!(result.bytes_written, 13);
    }

    #[test]
    fn write_with_empty_content() {
        let (mgr, dir) = setup_manager();

        let result = mgr.write(&normalized("/empty.txt"), "").unwrap();

        assert_eq!(result.bytes_written, 0);

        let file_path = dir.child("my-project").child("empty.txt");
        assert!(file_path.path().is_file());
        assert_eq!(std::fs::read_to_string(file_path.path()).unwrap(), "");
    }

    #[test]
    fn write_path_normalized_correctly() {
        let (mgr, dir) = setup_manager();

        // Write using a path with redundant components.
        let result = mgr
            .write(&normalized("/./foo/../bar/doc.md"), "content")
            .unwrap();

        assert_eq!(result.path.to_string(), "/bar/doc.md");

        // File should appear at the resolved path.
        let file_path = dir.child("my-project").child("bar").child("doc.md");
        assert!(file_path.path().is_file());
    }

    // -------------------------------------------------------------------
    // Path traversal protection
    // -------------------------------------------------------------------

    #[test]
    fn path_traversal_via_slash_is_rejected() {
        let (mgr, _dir) = setup_manager();

        // NormalizedPath rejects paths with ".." that escape root.
        // The NormalizedPath itself is validated during construction.
        // A path like "/../../../etc/passwd" normalizes to "/etc/passwd"
        // because ".." above root is a no-op (stays at root). The
        // real_path maps it to {root}/etc/passwd, which is contained.
        let p = normalized("/../etc/passwd");
        let real = p.real_path(&mgr.root);
        // Should NOT resolve to /etc/passwd — should be under root.
        assert!(!real.starts_with("/etc/"));
        assert!(real.starts_with(mgr.root.to_str().unwrap()));
    }

    #[test]
    fn write_inside_files_dir() {
        let (mgr, dir) = setup_manager();

        mgr.write(&normalized("/files/todo.md"), "- [x] done")
            .unwrap();

        let file_path = dir.child("my-project").child("files").child("todo.md");
        assert!(file_path.path().is_file());
        assert_eq!(
            std::fs::read_to_string(file_path.path()).unwrap(),
            "- [x] done"
        );
    }

    // -------------------------------------------------------------------
    // edit tests — success cases
    // -------------------------------------------------------------------

    #[test]
    fn edit_single_replacement() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("hello.txt");
        file_path.write_str("hello world").unwrap();

        let result = mgr
            .edit(
                &normalized("/hello.txt"),
                &[Edit {
                    old_text: "hello".to_string(),
                    new_text: "goodbye".to_string(),
                }],
            )
            .unwrap();

        assert_eq!(result.patches_applied, 1);
        assert_eq!(result.path.to_string(), "/hello.txt");
        assert_eq!(
            std::fs::read_to_string(file_path.path()).unwrap(),
            "goodbye world"
        );
    }

    #[test]
    fn edit_multiple_disjoint_replacements() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("list.txt");
        file_path.write_str("alpha\nbeta\ngamma").unwrap();

        let result = mgr
            .edit(
                &normalized("/list.txt"),
                &[
                    Edit {
                        old_text: "alpha".to_string(),
                        new_text: "one".to_string(),
                    },
                    Edit {
                        old_text: "gamma".to_string(),
                        new_text: "three".to_string(),
                    },
                ],
            )
            .unwrap();

        assert_eq!(result.patches_applied, 2);
        assert_eq!(result.path.to_string(), "/list.txt");
        assert_eq!(
            std::fs::read_to_string(file_path.path()).unwrap(),
            "one\nbeta\nthree"
        );
    }

    #[test]
    fn edit_replaces_text_at_start_middle_end() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("sections.txt");
        file_path.write_str("A\nB\nC").unwrap();

        let result = mgr
            .edit(
                &normalized("/sections.txt"),
                &[
                    Edit {
                        old_text: "A".to_string(),
                        new_text: "X".to_string(),
                    },
                    Edit {
                        old_text: "B".to_string(),
                        new_text: "Y".to_string(),
                    },
                    Edit {
                        old_text: "C".to_string(),
                        new_text: "Z".to_string(),
                    },
                ],
            )
            .unwrap();

        assert_eq!(result.patches_applied, 3);
        assert_eq!(result.path.to_string(), "/sections.txt");
        assert_eq!(
            std::fs::read_to_string(file_path.path()).unwrap(),
            "X\nY\nZ"
        );
    }

    // -------------------------------------------------------------------
    // edit tests — failure cases
    // -------------------------------------------------------------------

    #[test]
    fn edit_empty_old_text_single() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("content").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[Edit {
                    old_text: "".to_string(),
                    new_text: "x".to_string(),
                }],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("oldText must not be empty"), "got: {msg}");
    }

    #[test]
    fn edit_empty_old_text_multiple() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("content").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[
                    Edit {
                        old_text: "".to_string(),
                        new_text: "x".to_string(),
                    },
                    Edit {
                        old_text: "content".to_string(),
                        new_text: "y".to_string(),
                    },
                ],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(
            msg.contains("edits[0].oldText must not be empty"),
            "got: {msg}"
        );
    }

    #[test]
    fn edit_text_not_found_single() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("hello world").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[Edit {
                    old_text: "goodbye".to_string(),
                    new_text: "hi".to_string(),
                }],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("Could not find the exact text"), "got: {msg}");
    }

    #[test]
    fn edit_text_not_found_multiple() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("hello world").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[
                    Edit {
                        old_text: "hello".to_string(),
                        new_text: "hi".to_string(),
                    },
                    Edit {
                        old_text: "missing".to_string(),
                        new_text: "there".to_string(),
                    },
                ],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("Could not find edits[1]"), "got: {msg}");
    }

    #[test]
    fn edit_text_not_unique_single() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("foo foo foo").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[Edit {
                    old_text: "foo".to_string(),
                    new_text: "bar".to_string(),
                }],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(
            msg.contains("Found 3 occurrences of the text"),
            "got: {msg}"
        );
    }

    #[test]
    fn edit_text_not_unique_multiple() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("foo bar foo").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[
                    Edit {
                        old_text: "bar".to_string(),
                        new_text: "baz".to_string(),
                    },
                    Edit {
                        old_text: "foo".to_string(),
                        new_text: "qux".to_string(),
                    },
                ],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(
            msg.contains("Found 2 occurrences of edits[1]"),
            "got: {msg}"
        );
    }

    #[test]
    fn edit_overlapping_edits() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("abcdef").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[
                    Edit {
                        old_text: "abc".to_string(),
                        new_text: "xyz".to_string(),
                    },
                    Edit {
                        old_text: "bcd".to_string(),
                        new_text: "---".to_string(),
                    },
                ],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("overlap in '/f.txt'"), "got: {msg}");
    }

    #[test]
    fn edit_no_changes_single() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("hello").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[Edit {
                    old_text: "hello".to_string(),
                    new_text: "hello".to_string(),
                }],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("produced identical content"), "got: {msg}");
        // Single edit gets the longer message about special characters.
        assert!(msg.contains("This might indicate an issue"), "got: {msg}");
    }

    #[test]
    fn edit_no_changes_multiple() {
        let (mgr, dir) = setup_manager();
        let file_path = dir.child("my-project").child("f.txt");
        file_path.write_str("hello.world").unwrap();

        let err = mgr
            .edit(
                &normalized("/f.txt"),
                &[
                    Edit {
                        old_text: "hello".to_string(),
                        new_text: "hello".to_string(),
                    },
                    Edit {
                        old_text: "world".to_string(),
                        new_text: "world".to_string(),
                    },
                ],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("produced identical content"), "got: {msg}");
        // Multiple edits get the shorter message without special-char hint.
        assert!(
            msg.contains("The replacements produced identical content."),
            "got: {msg}"
        );
    }

    #[test]
    fn edit_nonexistent_file_errors() {
        let (mgr, _dir) = setup_manager();

        let err = mgr
            .edit(
                &normalized("/ghost.txt"),
                &[Edit {
                    old_text: "anything".to_string(),
                    new_text: "nothing".to_string(),
                }],
            )
            .unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("could not read/write"), "got: {msg}");
        assert!(msg.contains("/ghost.txt"), "got: {msg}");
    }
}
