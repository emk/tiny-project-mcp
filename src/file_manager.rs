//! File read/write operations.
//!
//! Provides [`FileManager`], a struct that offers `read` and `write` operations
//! on files inside a project's sandbox directory. It follows the same pattern
//! as [`MemoryManager`](crate::memories::MemoryManager).
//!
//! The design specified in `plans/file-manager.md` was originally inspired by
//! [pi-agent](https://github.com/earendil-works/pi)'s
//! `packages/coding-agent/src/core/tools/` module. This implementation was
//! written using only the design document, not by consulting the pi-agent
//! source code.
//!
//! Pi-agent (the original inspiration) is copyright (c) 2025 Mario Zechner
//! and licensed under the MIT License.

use std::fs;
use std::path::{Path, PathBuf};

use crate::prelude::*;
use crate::truncate;
use crate::vfs::NormalizedPath;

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
    /// The first line (after offset) by itself exceeds the byte limit.
    /// `content` is empty.
    FirstLineExceedsLimit {
        /// Byte count of the first line.
        line_bytes: u64,
    },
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

/// Result of [`FileManager::write`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct WriteResult {
    /// Number of bytes written.
    pub bytes_written: usize,
    /// The normalized path that was written to.
    pub path: String,
}

/// Manages file read/write for a single project.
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
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn new(project_dir: &Path) -> Result<Self> {
        let root = fs::canonicalize(project_dir).map_err(|e| {
            miette::miette!(
                "failed to canonicalize project directory '{}': {e}",
                project_dir.display()
            )
        })?;
        Ok(Self { root })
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
    ) -> Result<ReadResult> {
        let real_path = path.real_path(&self.root);
        let content = fs::read_to_string(&real_path)
            .map_err(|e| miette::miette!("failed to read '{path}': {e}"))?;

        use crate::truncate::StoppedBy;
        let trunc = crate::truncate::truncate_read(&content, offset, limit)?;

        let status = match trunc.stopped_by {
            StoppedBy::Complete => ReadStatus::Complete,
            StoppedBy::FirstLineExceedsLimit { line_bytes } => {
                ReadStatus::FirstLineExceedsLimit { line_bytes }
            }
            StoppedBy::BuiltinCaps { which } => ReadStatus::Truncated {
                truncated_by: which,
            },
            StoppedBy::UserLimit { remaining_lines } => {
                ReadStatus::UserLimitReached { remaining_lines }
            }
        };

        Ok(ReadResult {
            content: trunc.content,
            total_lines: trunc.total_lines,
            total_bytes: trunc.total_bytes,
            offset: trunc.offset,
            output_lines: trunc.output_lines,
            status,
        })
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
    ) -> Result<WriteResult> {
        let real_path = path.real_path(&self.root);

        // Create parent directories if needed.
        if let Some(parent) = real_path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                miette::miette!(
                    "failed to create parent directories for '{}': {e}",
                    real_path.display()
                )
            })?;
        }

        let bytes_written = content.len();

        fs::write(&real_path, content).map_err(|e| {
            miette::miette!("failed to write '{}': {e}", real_path.display())
        })?;

        Ok(WriteResult {
            bytes_written,
            path: path.to_string(),
        })
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::TempDir;
    use assert_fs::prelude::*;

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
        let msg = format!("{err:#}");
        assert!(
            msg.contains("offset 10 exceeds file length 2"),
            "unexpected error: {msg}"
        );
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
        let msg = format!("{err}");
        assert!(msg.contains("failed to read"), "{msg}");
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

        let result = mgr.read(&normalized("/huge.txt"), None, None).unwrap();

        assert!(result.content.is_empty());
        assert_eq!(result.output_lines, 0);
        assert_eq!(
            result.status,
            ReadStatus::FirstLineExceedsLimit {
                line_bytes: (truncate::DEFAULT_MAX_BYTES + 10) as u64
            }
        );
        // total_lines = 1 (split gives [big_line])
        assert_eq!(result.total_lines, 1);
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
        let result =
            mgr.read(&normalized("/huge2.txt"), Some(2), None).unwrap();

        assert!(result.content.is_empty());
        assert_eq!(result.output_lines, 0);
        assert_eq!(
            result.status,
            ReadStatus::FirstLineExceedsLimit {
                line_bytes: (truncate::DEFAULT_MAX_BYTES + 10) as u64
            }
        );
        assert_eq!(result.offset, 2);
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
        let msg = format!("{err}");
        assert!(msg.contains("failed to read"), "{msg}");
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
        assert_eq!(result.path, "/hello.txt");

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
        assert_eq!(result.path, "/files/subdir/doc.md");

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

        assert_eq!(result.path, "/bar/doc.md");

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
}
