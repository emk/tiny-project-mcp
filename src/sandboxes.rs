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

use std::path::{Path, PathBuf};

use tinysandbox::sandbox::Sandbox as TinySandbox;
use tinysandbox::vfs::VfsQuota;

use crate::prelude::*;
use crate::vfs::DirectoryVfs;

// Re-export for MCP tool handlers.
pub use tinysandbox::sandbox::ExecResult;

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
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub async fn bash(&self, command: &str) -> ExecResult {
        self.inner.exec(command).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::TempDir;
    use assert_fs::prelude::*;

    #[tokio::test]
    async fn test_sandbox_bash_persists_to_disk() {
        let dir = TempDir::new().unwrap();
        let sandbox = Sandbox::new(dir.path()).unwrap();

        // Run a command inside the sandbox that creates a file.
        let result = sandbox.bash("echo 'Hello, world!' > /hello.txt").await;

        // The command should succeed.
        assert!(
            result.exit_code == 0,
            "echo failed: exit_code={}, stderr={}",
            result.exit_code,
            result.stderr.trim()
        );

        // Verify the sandbox created hello.txt on the host filesystem.
        let hello_path = dir.child("hello.txt");
        assert!(hello_path.exists(), "hello.txt was not created on disk");
        assert_eq!(
            std::fs::read_to_string(hello_path.path()).unwrap(),
            "Hello, world!\n"
        );
    }
}
