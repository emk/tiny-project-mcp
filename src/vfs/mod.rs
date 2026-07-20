//! Directory-backed VFS implementation.
//!
//! Implements [`tinysandbox::vfs::Vfs`] backed by real directory entries
//! on the host filesystem. Quota is accepted but not enforced in v1.

mod normalized_paths;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use crate::prelude::*;
pub use normalized_paths::NormalizedPath;
use tinysandbox::vfs::{
    DirEntry, Errno, FileHandle, FileType, Metadata, OpenMode, Vfs, VfsError,
    VfsQuota, VfsResult, VfsStats,
};

/// A VFS implementation backed by a real directory on the host filesystem.
///
/// Quota is stored but not enforced in v1.
pub struct DirectoryVfs {
    /// Canonicalized root directory.
    root: PathBuf,
    /// Open file handles.
    ///
    /// A single `Mutex` suffices: this VFS is designed for low-throughput,
    /// single-tool-call-at-a-time usage (no concurrent handle operations).
    /// Wrapping each `File` in its own `Mutex` within the same critical
    /// section is a simplifying assumption that avoids complex lock
    /// hierarchies.
    handles: Mutex<HandleTable>,
}

/// Table of open file handles.
struct HandleTable {
    next_id: u64,
    entries: HashMap<FileHandle, OpenFile>,
}

/// An open file tracked in the handle table.
struct OpenFile {
    /// The open file, wrapped in Mutex for interior mutability.
    file: Mutex<fs::File>,
    mode: OpenMode,
}

impl OpenFile {
    #[allow(clippy::expect_used)]
    fn lock_file(&self) -> MutexGuard<'_, fs::File> {
        self.file.lock().expect("file lock must not be poisoned")
    }
}

impl DirectoryVfs {
    /// Creates a VFS rooted at `root` (an absolute directory path).
    ///
    /// `quota` is accepted but NOT enforced in v1.
    ///
    /// # Trust boundary
    ///
    /// The root directory and all its contents must be free of symlinks
    /// pointing outside the root. This is a trust boundary: callers (e.g.,
    /// `SandboxBuilder`) must ensure this before constructing a
    /// `DirectoryVfs`. The VFS API provides no way to create symlinks, so
    /// this assumption remains true as long as no one with OS-level access
    /// places a symlink in the root.
    #[cfg_attr(not(test), expect(dead_code))]
    #[instrument(level = "trace", skip_all)]
    pub fn new(root: impl Into<PathBuf>, _quota: VfsQuota) -> VfsResult<Self> {
        let root: PathBuf = root.into();
        fs::create_dir_all(&root).map_err(map_io_error)?;
        let root = root.canonicalize().map_err(map_io_error)?;

        Ok(Self {
            root,
            handles: Mutex::new(HandleTable {
                next_id: 0,
                entries: HashMap::new(),
            }),
        })
    }

    /// Mint a new file handle and store the open file.
    /// Consumes `table` (the handle-table lock is held for insertion only).
    #[instrument(level = "trace", skip_all)]
    fn store_handle(
        &self,
        mut table: MutexGuard<'_, HandleTable>,
        file: fs::File,
        mode: OpenMode,
    ) -> VfsResult<FileHandle> {
        let id = table.next_id;
        table.next_id = id.checked_add(1).ok_or_else(|| {
            trace!(id, "handle ID overflow");
            VfsError::new(Errno::EINVAL)
        })?;
        let handle = FileHandle::new(id);
        table.entries.insert(
            handle,
            OpenFile {
                file: Mutex::new(file),
                mode,
            },
        );
        Ok(handle)
    }

    /// Lock the handle table. Panics only if the mutex is poisoned (a
    /// programming error — no other thread could have caused poison).
    #[allow(clippy::expect_used)]
    fn lock_handles(&self) -> MutexGuard<'_, HandleTable> {
        self.handles
            .lock()
            .expect("handle table lock must not be poisoned")
    }
}

// ---------------------------------------------------------------------------
// Vfs trait implementation
// ---------------------------------------------------------------------------

impl Vfs for DirectoryVfs {
    #[instrument(level = "trace", skip_all, fields(path = %path))]
    fn stat(&self, path: &str) -> VfsResult<Metadata> {
        let path = NormalizedPath::new(path)?;
        let meta =
            fs::metadata(path.real_path(&self.root)).map_err(map_io_error)?;

        Ok(Metadata {
            file_type: if meta.is_dir() {
                FileType::Directory
            } else {
                FileType::File
            },
            len: if meta.is_dir() { 0 } else { meta.len() },
        })
    }

    #[instrument(level = "trace", skip_all, fields(path = %path))]
    fn readdir(&self, path: &str) -> VfsResult<Vec<DirEntry>> {
        let path = NormalizedPath::new(path)?;
        let entries =
            fs::read_dir(path.real_path(&self.root)).map_err(map_io_error)?;

        let mut result = Vec::new();
        for entry in entries {
            let entry = entry.map_err(map_io_error)?;
            let name = entry.file_name().into_string().map_err(|os| {
                trace!(filename = %os.to_string_lossy(), "non-UTF8 filename");
                VfsError::new(Errno::EINVAL)
            })?;
            let meta = entry.metadata().map_err(map_io_error)?;
            result.push(DirEntry {
                name,
                metadata: Metadata {
                    file_type: if meta.is_dir() {
                        FileType::Directory
                    } else {
                        FileType::File
                    },
                    len: if meta.is_dir() { 0 } else { meta.len() },
                },
            });
        }

        Ok(result)
    }

    #[instrument(level = "trace", skip_all, fields(path = %path))]
    fn mkdir(&self, path: &str) -> VfsResult<()> {
        let path = NormalizedPath::new(path)?;
        fs::create_dir(path.real_path(&self.root)).map_err(map_io_error)?;
        Ok(())
    }

    #[instrument(level = "trace", skip_all, fields(from = %from, to = %to))]
    fn rename(&self, from: &str, to: &str) -> VfsResult<()> {
        let from = NormalizedPath::new(from)?;
        let to = NormalizedPath::new(to)?;

        // The kernel already detects descendant renames and returns
        // EINVAL — no need for a string-based pre-check here.
        fs::rename(from.real_path(&self.root), to.real_path(&self.root))
            .map_err(map_io_error)?;
        Ok(())
    }

    #[instrument(level = "trace", skip_all, fields(path = %path))]
    fn unlink(&self, path: &str) -> VfsResult<()> {
        let path = NormalizedPath::new(path)?;
        // Reject root.
        if path.components().is_empty() {
            trace!(%path, "cannot unlink the root directory");
            return Err(VfsError::new(Errno::EINVAL));
        }

        // `fs::remove_file` on a directory returns `EISDIR` — correctly
        // mapped by `map_io_error` via `ErrorKind::IsADirectory`. No
        // TOCTOU-prone pre-check needed.
        fs::remove_file(path.real_path(&self.root)).map_err(map_io_error)?;
        Ok(())
    }

    #[instrument(level = "trace", skip_all, fields(path = %path))]
    fn rmdir(&self, path: &str) -> VfsResult<()> {
        let path = NormalizedPath::new(path)?;
        // Can't remove root.
        if path.components().is_empty() {
            trace!(%path, "cannot remove the root directory");
            return Err(VfsError::new(Errno::EBUSY));
        }

        fs::remove_dir(path.real_path(&self.root)).map_err(map_io_error)?;
        Ok(())
    }

    #[instrument(level = "trace", skip_all, fields(path = %path, mode.read, mode.write, mode.create, mode.create_new, mode.truncate, mode.append))]
    fn open(&self, path: &str, mode: OpenMode) -> VfsResult<FileHandle> {
        let path = NormalizedPath::new(path)?;

        // Validate mode: must have at least read or write.
        if !mode.read && !mode.write {
            trace!(%path, "open must specify at least one of read or write");
            return Err(VfsError::new(Errno::EINVAL));
        }
        if mode.truncate && !mode.write {
            trace!(%path, "truncate requires write mode");
            return Err(VfsError::new(Errno::EINVAL));
        }
        if mode.append && !mode.write {
            trace!(%path, "append requires write mode");
            return Err(VfsError::new(Errno::EINVAL));
        }

        // Check if path exists and is a directory.
        //
        // VFS contract differs from Unix: the kernel accepts O_RDONLY on
        // directories and returns a valid fd (only read/write operations
        // fail with EISDIR). But the VFS trait requires open itself to
        // reject directories, so we check eagerly here.
        if let Ok(meta) = fs::metadata(path.real_path(&self.root))
            && meta.is_dir()
        {
            trace!(%path, "cannot open a directory");
            return Err(VfsError::new(Errno::EISDIR));
        }
        // For non-existent paths, defer to the kernel: it will correctly
        // produce ENOENT (parent doesn't exist), ENOTDIR (parent not a
        // directory), or ENOENT (file missing with no create flag) via
        // path traversal in the open() call below.

        // Build OpenOptions.
        let mut opts = fs::OpenOptions::new();
        opts.read(mode.read).write(mode.write);
        if mode.create {
            opts.create(true);
        }
        if mode.create_new {
            opts.create_new(true);
        }
        if mode.truncate {
            opts.truncate(true);
        }
        if mode.append {
            opts.append(true);
        }

        let file = opts
            .open(path.real_path(&self.root))
            .map_err(map_io_error)?;
        let table = self.lock_handles();
        let handle = self.store_handle(table, file, mode)?;
        Ok(handle)
    }

    #[instrument(level = "trace", skip_all, fields(?handle, offset, buf_len = buf.len()))]
    fn read_at(
        &self,
        handle: FileHandle,
        offset: u64,
        buf: &mut [u8],
    ) -> VfsResult<usize> {
        // Use the stored File to preserve unlink-while-open semantics.
        let table = self.lock_handles();
        let open_file = table.entries.get(&handle).ok_or_else(|| {
            trace!(?handle, "invalid handle in read_at");
            VfsError::new(Errno::EBADF)
        })?;
        if !open_file.mode.read {
            trace!(?handle, "handle not opened for reading");
            return Err(VfsError::new(Errno::EBADF));
        }

        let mut file = open_file.lock_file();
        // No need to preserve the cursor: each handle has its own `File`
        // with a private kernel fd, and the Vfs trait exposes no
        // cursor-based operations.
        file.seek(SeekFrom::Start(offset)).map_err(map_io_error)?;
        let n = file.read(buf).map_err(map_io_error)?;
        Ok(n)
    }

    #[instrument(level = "trace", skip_all, fields(?handle, offset, data_len = data.len()))]
    fn write_at(
        &self,
        handle: FileHandle,
        offset: u64,
        data: &[u8],
    ) -> VfsResult<usize> {
        // Empty writes always succeed.
        if data.is_empty() {
            let table = self.lock_handles();
            let open_file = table.entries.get(&handle).ok_or_else(|| {
                trace!(?handle, "invalid handle in write_at (empty write)");
                VfsError::new(Errno::EBADF)
            })?;
            if !open_file.mode.write {
                trace!(?handle, "handle not opened for writing");
                return Err(VfsError::new(Errno::EBADF));
            }
            return Ok(0);
        }

        // Overflow guard: offset + data.len() must not overflow.
        let data_len: u64 = data.len().try_into().map_err(|_| {
            trace!(data_len = data.len(), "data length exceeds u64 range");
            VfsError::new(Errno::EINVAL)
        })?;
        if offset.checked_add(data_len).is_none() {
            trace!(
                offset,
                data_len = data.len(),
                "write_at offset+len overflow"
            );
            return Err(VfsError::new(Errno::EINVAL));
        }

        // Use the stored File to preserve unlink-while-open semantics.
        let table = self.lock_handles();
        let open_file = table.entries.get(&handle).ok_or_else(|| {
            trace!(?handle, "invalid handle in write_at");
            VfsError::new(Errno::EBADF)
        })?;
        if !open_file.mode.write {
            trace!(?handle, "handle not opened for writing");
            return Err(VfsError::new(Errno::EBADF));
        }

        let mut file = open_file.lock_file();
        // No need to preserve the cursor: each handle has its own `File`
        // with a private kernel fd, and the Vfs trait exposes no
        // cursor-based operations.
        if open_file.mode.append {
            // Append mode: ignore offset, seek to end.
            file.seek(SeekFrom::End(0)).map_err(map_io_error)?;
        } else {
            file.seek(SeekFrom::Start(offset)).map_err(map_io_error)?;
        }
        file.write_all(data).map_err(map_io_error)?;
        Ok(data.len())
    }

    #[instrument(level = "trace", skip_all, fields(?handle, len))]
    fn truncate(&self, handle: FileHandle, len: u64) -> VfsResult<()> {
        // Overflow guard: len must fit in i64 for the OS syscall.
        if len > (i64::MAX as u64) {
            trace!(len, "truncate length exceeds i64::MAX");
            return Err(VfsError::new(Errno::ENOSPC));
        }

        // Use the stored File to preserve unlink-while-open semantics.
        let table = self.lock_handles();
        let open_file = table.entries.get(&handle).ok_or_else(|| {
            trace!(?handle, "invalid handle in truncate");
            VfsError::new(Errno::EBADF)
        })?;
        if !open_file.mode.write {
            trace!(?handle, "handle not opened for writing");
            return Err(VfsError::new(Errno::EINVAL));
        }
        let file = open_file.lock_file();
        file.set_len(len).map_err(map_io_error)?;
        Ok(())
    }

    #[instrument(level = "trace", skip_all, fields(?handle))]
    fn close(&self, handle: FileHandle) -> VfsResult<()> {
        let mut table = self.lock_handles();
        table.entries.remove(&handle).ok_or_else(|| {
            trace!(?handle, "invalid handle in close");
            VfsError::new(Errno::EBADF)
        })?;
        Ok(())
    }

    fn is_fast(&self) -> bool {
        // Arguable. Local filesystem operations at this scale tend to be fast
        // enough that moving them off the executor doesn't gain much,
        // especially on Linux.
        true
    }

    fn stats(&self) -> Option<VfsResult<VfsStats>> {
        None // Quota not enforced in v1.
    }
}

/// Map a `std::io::Error` to a `VfsError`.
///
/// All OS errors our operations can produce are covered by `ErrorKind`. The
/// fallback maps anything else to `EINVAL` (no conformance test exercises
/// a raw errno that lacks an `ErrorKind` variant).
fn map_io_error(e: std::io::Error) -> VfsError {
    use std::io::ErrorKind::*;

    let mapped = match e.kind() {
        NotFound => Errno::ENOENT,
        PermissionDenied => Errno::EACCES,
        AlreadyExists => Errno::EEXIST,
        FileTooLarge | StorageFull => Errno::ENOSPC,
        InvalidInput => Errno::EINVAL,
        NotADirectory => Errno::ENOTDIR,
        IsADirectory => Errno::EISDIR,
        DirectoryNotEmpty => Errno::ENOTEMPTY,
        // We might be able to do slightly better here.
        _ => Errno::EINVAL,
    };

    VfsError::new(mapped)
}
