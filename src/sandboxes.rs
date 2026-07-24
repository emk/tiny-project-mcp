//! Project sandboxes backed by a filesystem VFS.
//!
//! Each sandbox wraps a [`tinysandbox::sandbox::Sandbox`] (aliased as
//! `TinySandbox`) with a [`DirectoryVfs`](crate::vfs::DirectoryVfs)
//! rooted at the project directory. Sandboxes are lightweight (~6 KB)
//! and stateless — create them lazily per tool call.
//!
//! Session persistence is disabled: `cd`, `export`, and `$?` changes
//! do not survive across [`bash`](Sandbox::bash) calls. Each call
//! starts with `PWD=/` and a clean environment.

use std::{
    fmt,
    path::{Path, PathBuf},
};

// Re-export for MCP tool handlers.
pub use tinysandbox::sandbox::ExecResult;
use tinysandbox::{sandbox::Sandbox as TinySandbox, vfs::VfsQuota};

use crate::{prelude::*, vfs::DirectoryVfs};

/// A sandbox for a single project, backed by a filesystem VFS.
///
/// Create one with [`Sandbox::new`], which takes a host directory
/// path as the VFS root. The directory is created if it doesn't
/// exist.
///
/// # Stateless
///
/// Session persistence is **disabled**. Every [`bash`](Self::bash)
/// call begins with `PWD=/`, a clean environment, and `$? = 0`.
pub struct Sandbox {
    /// The canonicalized host-filesystem root directory.
    root: PathBuf,
    inner: TinySandbox,
}

impl Sandbox {
    /// Create a new sandbox rooted at `root` on the host filesystem.
    ///
    /// The directory is created if it doesn't exist. All sandbox
    /// file operations are backed by real files under `root`.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root: PathBuf = root.into();

        // Ensure directory exists so we can canonicalize.
        std::fs::create_dir_all(&root).map_err(|e| {
            miette::miette!("failed to create sandbox root directory: {e}")
        })?;

        let root = root.canonicalize().map_err(|e| {
            miette::miette!("failed to canonicalize sandbox root: {e}")
        })?;

        let vfs =
            DirectoryVfs::new(&root, VfsQuota::unlimited()).map_err(|e| {
                miette::miette!("failed to create sandbox VFS: {e}")
            })?;

        let inner = TinySandbox::builder()
            .vfs(vfs)
            .persist_session(false)
            .build();

        Ok(Self { root, inner })
    }

    /// The canonical host-filesystem root directory of this sandbox.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    /// Execute a bash command inside the sandbox.
    ///
    /// Returns captured stdout, stderr, and exit code. Limits are
    /// tinysandbox's defaults: 30s wall-clock timeout, 1 MB stdout
    /// and stderr caps, 1024 max commands, etc.
    pub async fn bash(&self, command: &str) -> ExecResult {
        self.inner.exec(command).await
    }
}

// ---------------------------------------------------------------------------
// SandboxOutput — formatted display wrapper for ExecResult
// ---------------------------------------------------------------------------

/// Formatted output from a sandbox `bash` call.
///
/// Wraps [`ExecResult`] with a [`Display`] implementation that mirrors
/// pi-agent's bash output convention: stdout followed by stderr (if
/// non-empty), with `Command exited with code N` appended only when
/// the exit code is non-zero.
///
/// See also `is_error()` for checking whether the command failed.
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxOutput {
    /// Captured stdout (possibly truncated).
    pub stdout: String,
    /// Captured stderr (possibly truncated).
    pub stderr: String,
    /// Process-like exit code.
    pub exit_code: i32,
}

impl SandboxOutput {
    /// Whether the command exited with a non-zero status.
    pub fn is_error(&self) -> bool {
        self.exit_code != 0
    }
}

impl fmt::Display for SandboxOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Build the content part: stdout, then stderr separated by newline.
        let mut content = String::new();
        if !self.stdout.is_empty() {
            content.push_str(&self.stdout);
        }
        if !self.stderr.is_empty() {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(&self.stderr);
        }

        if self.exit_code != 0 {
            // When exit code is non-zero, append the error annotation.
            if !content.is_empty() {
                content.push('\n');
            }
            write!(f, "{content}Command exited with code {}", self.exit_code)?;
        } else {
            write!(f, "{content}")?;
        }

        Ok(())
    }
}

impl From<ExecResult> for SandboxOutput {
    fn from(result: ExecResult) -> Self {
        Self {
            stdout: result.stdout,
            stderr: result.stderr,
            exit_code: result.exit_code,
        }
    }
}

#[cfg(test)]
mod tests {
    use assert_fs::{TempDir, prelude::*};

    use super::*;

    // -------------------------------------------------------------------
    // SandboxOutput tests
    // -------------------------------------------------------------------

    #[test]
    fn sandbox_output_stdout_only_ok() {
        let output = SandboxOutput {
            stdout: "hello world".to_string(),
            stderr: String::new(),
            exit_code: 0,
        };
        assert!(!output.is_error());
        assert_eq!(output.to_string(), "hello world");
    }

    #[test]
    fn sandbox_output_stderr_only_ok() {
        let output = SandboxOutput {
            stdout: String::new(),
            stderr: "warning: something".to_string(),
            exit_code: 0,
        };
        assert!(!output.is_error());
        assert_eq!(output.to_string(), "warning: something");
    }

    #[test]
    fn sandbox_output_stdout_and_stderr_ok() {
        let output = SandboxOutput {
            stdout: "results".to_string(),
            stderr: "warning: debug info".to_string(),
            exit_code: 0,
        };
        assert!(!output.is_error());
        assert_eq!(output.to_string(), "results\nwarning: debug info");
    }

    #[test]
    fn sandbox_output_empty_ok() {
        let output = SandboxOutput {
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 0,
        };
        assert!(!output.is_error());
        assert_eq!(output.to_string(), "");
    }

    #[test]
    fn sandbox_output_exit_code_nonzero_adds_error_message() {
        let output = SandboxOutput {
            stdout: "partial work".to_string(),
            stderr: String::new(),
            exit_code: 1,
        };
        assert!(output.is_error());
        assert_eq!(
            output.to_string(),
            "partial work\nCommand exited with code 1"
        );
    }

    #[test]
    fn sandbox_output_exit_code_nonzero_with_stdout_stderr() {
        let output = SandboxOutput {
            stdout: "stdout msg".to_string(),
            stderr: "stderr msg".to_string(),
            exit_code: 127,
        };
        assert!(output.is_error());
        assert_eq!(
            output.to_string(),
            "stdout msg\nstderr msg\nCommand exited with code 127"
        );
    }

    #[test]
    fn sandbox_output_exit_code_nonzero_no_content() {
        let output = SandboxOutput {
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 2,
        };
        assert!(output.is_error());
        assert_eq!(output.to_string(), "Command exited with code 2");
    }

    #[test]
    fn sandbox_output_from_exec_result() {
        use tinysandbox::sandbox::ExecMetrics;
        let exec = ExecResult {
            stdout: "hello".to_string(),
            stderr: "err".to_string(),
            exit_code: 42,
            metrics: ExecMetrics {
                wall_time: std::time::Duration::from_secs(1),
                commands: vec![],
                pipe_bytes: vec![],
                stdout_truncated: false,
                stderr_truncated: false,
                peak_wasm_memory_bytes: None,
            },
        };

        let output: SandboxOutput = exec.into();
        assert_eq!(output.stdout, "hello");
        assert_eq!(output.stderr, "err");
        assert_eq!(output.exit_code, 42);
        assert!(output.is_error());
    }

    // -------------------------------------------------------------------
    // Sandbox integration tests
    // -------------------------------------------------------------------

    /// Run the comprehensive sandbox test script and verify all core
    /// builtins produce expected output.
    ///
    /// The script creates `/output.txt` with accumulated results
    /// broken into sections, each opening with `=== SECTION NAME ===`.
    /// We include the script at compile time via `include_str!`, run
    /// it as one batch command, then read back the output file
    /// through the host filesystem.
    ///
    /// We use `contains` for most checks because the exact number of
    /// blank lines or whitespace in the accumulated output is hard
    /// to predict and irrelevant — what matters is that each
    /// command actually ran and produced correct content.
    #[tokio::test]
    async fn test_sandbox_bash_comprehensive() {
        let dir = TempDir::new().unwrap();
        let sandbox = Sandbox::new(dir.path()).unwrap();

        let script = include_str!("../tests/fixtures/sandbox-test.sh");
        let result = sandbox.bash(script).await;

        assert!(
            result.exit_code == 0,
            "sandbox test script failed: exit_code={}, stderr={}",
            result.exit_code,
            result.stderr.trim()
        );

        // Read back the accumulated output file from the host filesystem.
        let output_path = dir.child("output.txt");
        assert!(output_path.exists(), "output.txt was not created on disk");
        let contents = std::fs::read_to_string(output_path.path()).unwrap();

        // ----- echo -----
        assert!(contents.contains("=== echo ==="), "section header: echo");
        assert!(contents.contains("hello from echo"), "echo: plain message");
        assert!(
            contents.contains("no newline here"),
            "echo: -n flag suppresses newline"
        );

        // ----- true / false / && / || -----
        assert!(
            contents.contains("=== true/false ==="),
            "section header: true/false"
        );
        assert!(
            contents.contains("true works"),
            "true && propagates success"
        );
        assert!(
            contents.contains("false exit: 1"),
            "false followed by $? yields 1"
        );

        // ----- mkdir / ls (empty dir) -----
        assert!(
            contents.contains("=== mkdir/ls ==="),
            "section header: mkdir/ls"
        );

        // ----- touch -----
        assert!(contents.contains("=== touch ==="), "section header: touch");
        let after_touch =
            section_content(&contents, "=== touch ===", "=== cp/mv ===");
        assert!(
            after_touch.lines().any(|l| l.contains("a.txt")),
            "touch creates a.txt"
        );
        assert!(
            after_touch.lines().any(|l| l.contains("b.txt")),
            "touch creates b.txt"
        );

        // ----- cp / mv -----
        assert!(contents.contains("=== cp/mv ==="), "section header: cp/mv");
        let after_cp =
            section_content(&contents, "=== cp/mv ===", "=== rm ===");
        // The first `ls` after `cp` shows a_copy.txt; the second `ls`
        // after `mv` shows a_moved.txt instead.
        assert!(
            after_cp.lines().any(|l| l.contains("a_copy.txt")),
            "cp creates a_copy.txt"
        );
        assert!(
            after_cp.lines().any(|l| l.contains("a_moved.txt")),
            "mv renames to a_moved.txt"
        );

        // ----- rm -----
        assert!(contents.contains("=== rm ==="), "section header: rm");
        let after_rm = section_content(&contents, "=== rm ===", "=== cat ===");
        assert!(
            after_rm.lines().any(|l| l.contains("a.txt"))
                && after_rm.lines().any(|l| l.contains("a_moved.txt"))
                && after_rm.lines().all(|l| !l.contains("b.txt")),
            "rm removed b.txt but kept a.txt and a_moved.txt"
        );

        // ----- cat -----
        assert!(contents.contains("=== cat ==="), "section header: cat");
        assert!(contents.contains("first line"), "cat outputs file content");
        assert!(contents.contains("second line"), "cat outputs all lines");

        // ----- grep -----
        assert!(contents.contains("=== grep ==="), "section header: grep");
        let grep_text =
            section_content(&contents, "=== grep ===", "=== head/tail ===");
        assert!(
            grep_text.lines().any(|l| l.contains("apple")),
            "grep matches 'apple'"
        );
        assert!(
            grep_text.lines().any(|l| l.contains("apricot")),
            "grep matches 'apricot'"
        );
        assert!(
            grep_text.lines().all(|l| !l.contains("banana")),
            "grep filters out 'banana'"
        );

        // ----- head / tail -----
        assert!(
            contents.contains("=== head/tail ==="),
            "section header: head/tail"
        );
        let head_tail_text = section_content(
            &contents,
            "=== head/tail ===",
            "=== sort/uniq ===",
        );
        assert!(head_tail_text.contains("line 1"));
        assert!(head_tail_text.contains("line 2"));
        assert!(head_tail_text.contains("line 3"));
        assert!(head_tail_text.contains("line 4"));
        assert!(head_tail_text.contains("line 5"));

        // ----- sort / uniq -----
        assert!(
            contents.contains("=== sort/uniq ==="),
            "section header: sort/uniq"
        );
        let sort_text =
            section_content(&contents, "=== sort/uniq ===", "=== wc ===");
        assert!(
            sort_text.lines().any(|l| l.contains("apple"))
                && sort_text.lines().any(|l| l.contains("banana"))
                && sort_text.lines().any(|l| l.contains("cherry")),
            "sort lists all entries alphabetically"
        );

        // ----- wc -----
        assert!(contents.contains("=== wc ==="), "section header: wc");
        assert!(
            contents.contains("4"),
            "wc -l counts 4 lines in /fruits.txt"
        );

        // ----- sed -----
        assert!(contents.contains("=== sed ==="), "section header: sed");
        assert!(
            contents.contains("hello universe"),
            "sed s/world/universe/ transforms the greeting"
        );

        // ----- extract single line -----
        // Verify that the sandbox can extract a specific line from a file
        // by line number, with and without a byte cap. This is needed
        // for ReadError::FirstLineExceedsLimit.
        assert!(
            contents.contains("=== extract-single-line ==="),
            "section header: extract-single-line"
        );
        let extract_text = section_content(
            &contents,
            "=== extract-single-line ===",
            "=== which ===",
        );
        // Both the untruncated and truncated (substring) variants should
        // produce "line two" — the test file is small enough that 500 bytes
        // is not binding, so both lines should appear.
        let line_two_count = extract_text
            .lines()
            .filter(|l| l.contains("line two"))
            .count();
        assert!(
            line_two_count == 2,
            "can extract a specific line (plain and truncated); got {line_two_count} occurrences"
        );

        // ----- which -----
        assert!(contents.contains("=== which ==="), "section header: which");
        assert!(contents.contains("/bin/ls"), "which locates ls in /bin");
        assert!(contents.contains("/bin/cat"), "which locates cat in /bin");

        // ----- jq -----
        assert!(contents.contains("=== jq ==="), "section header: jq");
        assert!(
            contents.contains("\"test\""),
            "jq .name extracts string value"
        );
        assert!(contents.contains("42"), "jq .count extracts numeric value");

        // ----- js (JavaScript) -----
        assert!(contents.contains("=== js ==="), "section header: js");
        assert!(
            contents.contains("hello from js"),
            "js executes script file"
        );
        assert!(
            contents.contains("inline js works"),
            "js -e flag executes inline code"
        );

        // ----- DONE -----
        assert!(
            contents.contains("=== DONE ==="),
            "script reached end marker"
        );
    }

    // -----------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------

    /// Return the part of `contents` between `start_marker` and
    /// `end_marker` (or to the end of the string). Both markers are
    /// searched with `str::split` — the returned slice does NOT
    /// include the marker lines.
    fn section_content<'a>(
        contents: &'a str,
        start_marker: &str,
        end_marker: &str,
    ) -> &'a str {
        contents
            .split(start_marker)
            .nth(1)
            .map(|s| {
                if end_marker.is_empty() {
                    s
                } else {
                    s.split(end_marker).next().unwrap_or(s)
                }
            })
            .unwrap_or("")
    }
}
