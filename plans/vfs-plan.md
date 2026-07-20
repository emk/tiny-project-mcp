# Directory-Backed VFS Implementation Plan

> **Status:** Implemented

This document is a complete hand-off specification for implementing a
`DirectoryVfs` — a `tinysandbox::vfs::Vfs` implementation backed by real
directory entries on the host filesystem. It covers the architectural
decisions, module breakdown, per-method semantics, error handling, testing
strategy, and integration with the existing project.

---

## 1. Module structure

```
src/vfs/
├── mod.rs              # DirectoryVfs struct, HandleTable, trait impls
├── normalized_paths.rs # NormalizedPath newtype (vendored from tinysandbox)
└── tests.rs            # Vendored-and-trimmed conformance tests
```

### Public API (from mod.rs)

```rust
// Exported for use by SandboxBuilder / project manager
pub struct DirectoryVfs { /* opaque */ }

impl DirectoryVfs {
    /// Creates a VFS rooted at `root` (an absolute directory path).
    /// `quota` is accepted but NOT enforced in v1.
    pub fn new(root: impl Into<PathBuf>, quota: VfsQuota) -> Self;
}
```

The struct implements `tinysandbox::vfs::Vfs` (all 11 mandatory methods).

### Re-exports needed

The `DirectoryVfs` is used via:

```rust
use tinysandbox::vfs::{Vfs, VfsQuota};
// Our module:
use crate::vfs::DirectoryVfs;
```

It is **not** a submodule of `tinysandbox::vfs`. We re-export `Errno`,
`VfsError`, `VfsResult`, `FileHandle`, `OpenMode`, `Metadata`, `DirEntry`,
and `FileType` from tinysandbox in `mod.rs` to avoid coupling callers to
the crate's module path.

---

## 2. Vendoring policy

### License compatibility

tinysandbox is dual-licensed **MIT OR Apache-2.0** (same as our project).
The MIT license requires retaining the copyright notice. Both tinysandbox
files we vendor include this header:

```rust
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2026 Dan Goodman
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
// ...
```

### How to vendor

**DO NOT try to recite the original source from memory.** Instead:

1. Use `cp` from the tinysandbox source at
   `/home/emk/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tinysandbox-0.4.3/src/vfs/path.rs`
   →
   `src/vfs/normalized_paths.rs`
2. Then `edit` the copied file to wrap in the `NormalizedPath` newtype
   and make any other required changes (see §3 below).
3. For the tests, copy
   `/home/emk/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tinysandbox-0.4.3/src/vfs/conformance.rs`
   → `src/vfs/tests.rs`, then remove the quota-specific test functions and
   fix imports (see §7).

---

## 3. `normalized_paths.rs` — `NormalizedPath` newtype

### Vendored core

The `normalize_path` function from tinysandbox normalizes absolute,
forward-slash-delimited paths. It:

- Rejects empty, non-absolute, and null-byte paths → `EINVAL`.
- Splits into components, dropping `""` and `"."`.
- Pops parent components for `".."` (contained at root).
- Returns `Vec<String>` of normalized components.

### Wrapping in `NormalizedPath` — the poka-yoke trick

We export only `NormalizedPath`, not the raw `normalize_path` function.

```rust
// Public API — the only way to obtain a NormalizedPath.
impl NormalizedPath {
    /// Normalizes `raw` and validates it.
    /// Errors: EINVAL for empty, non-absolute, or null-byte paths.
    pub fn new(raw: &str) -> VfsResult<Self>;

    /// Joins components into a relative path like "foo/bar/baz"
    /// (suitable for appending to root via Path::join).
    pub fn as_relative_path(&self) -> PathBuf;

    /// Returns the components for direct iteration.
    pub fn components(&self) -> &[String];
}
```

**Core pattern** in every trait method — shadow the raw path parameter:

```rust
fn stat(&self, path: &str) -> VfsResult<Metadata> {
    let path = NormalizedPath::new(path)?;  // shadows the &str
    // From here on, 'path' is NormalizedPath — raw string is inaccessible.
    // No risk of accidentally using an unnormalized path.
    let real_path = self.root.join(path.as_relative_path());
    // ...
}
```

### Full source (for reference, but cp from tinysandbox and edit)

The vendored file will contain:

1. The MIT/Apache-2.0 copyright header.
2. The original `normalize_path` function (renamed to `normalize_path_inner`
   or kept private).
3. The `NormalizedPath` newtype wrapping the `Vec<String>`.
4. The original unit tests adapted to test through `NormalizedPath::new`.

---

## 4. `mod.rs` — `DirectoryVfs` implementation

### Struct layout

```rust
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tinysandbox::vfs::{
    self, DirEntry, Errno, FileHandle, FileType, Metadata, OpenMode,
    Vfs, VfsError, VfsQuota, VfsResult, VfsStats,
};

pub struct DirectoryVfs {
    root: PathBuf,
    // VfsQuota is stored but NOT enforced in v1.
    _quota: VfsQuota,
    handles: Mutex<HandleTable>,
}

struct HandleTable {
    next_id: u64,
    entries: HashMap<FileHandle, OpenFile>,
}

struct OpenFile {
    file: std::fs::File,
    // We store the real path for use in stat and other ops.
    path: PathBuf,
    mode: OpenMode,
}
```

### Constructor

```rust
impl DirectoryVfs {
    pub fn new(root: impl Into<PathBuf>, _quota: VfsQuota) -> Self {
        let root: PathBuf = root.into();
        // Ensure root directory exists.
        std::fs::create_dir_all(&root)
            .expect("DirectoryVfs root must be creatable"); // programmer error
        Self {
            root: root.canonicalize().expect("root must be canonicalizable"),
            _quota,
            handles: Mutex::new(HandleTable {
                next_id: 0,
                entries: HashMap::new(),
            }),
        }
    }
}
```

### Path building

```rust
fn real_path(&self, path: &NormalizedPath) -> PathBuf {
    self.root.join(path.as_relative_path())
}
```

The root is canonicalized at construction. All paths are contained within
the root because `NormalizedPath` normalizes away `..` components.

### Method implementations — 11 mandatory + 1 optional

Each method follows this pattern:

```rust
fn some_method(&self, path: &str, ...) -> VfsResult<...> {
    let path = NormalizedPath::new(path)?;
    // ... use path ...
    // ... call self.real_path(&path) for OS operations ...
    // ... convert std::io::Error to VfsError ...
}
```

#### `fn stat(&self, path: &str) -> VfsResult<Metadata>`

1. Normalize path.
2. If path is root (`path.components().is_empty()`), return root directory
   metadata. (The OS `stat` on the root directory works too, but we need
   to handle this for correctness.)
3. Call `std::fs::symlink_metadata(self.real_path(&path))`.
4. If the path points to a symlink to a non-existent target, `symlink_metadata`
   will still report the symlink itself — but actually, tinysandbox's VFS
   doesn't support symlinks, so a regular `metadata()` call is fine.
   Use `std::fs::metadata()`.
5. Convert to `Metadata { file_type, len }`.

**Important**: `Metadata` has no `modified_at` or other fields — just
`file_type` and `len`. For directories, `len` is always 0.

#### `fn readdir(&self, path: &str) -> VfsResult<Vec<DirEntry>>`

1. Normalize path.
2. Call `std::fs::read_dir(self.real_path(&path))`.
3. For each entry, call `.metadata()` on the `DirEntry` to get file type
   and length. (Using the entry's metadata method rather than a separate
   `stat` avoids TOCTOU issues, though they aren't critical here.)
4. Collect into `Vec<DirEntry>`.

#### `fn mkdir(&self, path: &str) -> VfsResult<()>`

1. Normalize path.
2. Call `std::fs::create_dir(self.real_path(&path))`.
3. Map errors: `EEXIST`, `ENOENT`, `ENOTDIR`.

#### `fn rename(&self, from: &str, to: &str) -> VfsResult<()>`

1. Normalize both paths.
2. Call `std::fs::rename(self.real_path(&from), self.real_path(&to))`.
3. Map errors: `ENOENT`, `EISDIR`, `ENOTDIR`, `ENOTEMPTY`, `EINVAL`.
   The OS handles most POSIX rename semantics correctly already.

#### `fn unlink(&self, path: &str) -> VfsResult<()>`

1. Normalize path, reject root (unlinking root makes no sense).
2. Check if path is a directory: call `self.stat(...)`. If it's a directory,
   return `EISDIR`. (The OS `remove_file` returns `EISDIR` on some systems
   but `EPERM` on others — be safe.)
3. Call `std::fs::remove_file(self.real_path(&path))`.
4. Map errors.

#### `fn rmdir(&self, path: &str) -> VfsResult<()>`

1. Normalize path.
2. If path is root (empty components), return `EBUSY`.
3. Call `std::fs::remove_dir(self.real_path(&path))`.
4. Map errors: `ENOENT`, `ENOTDIR`, `ENOTEMPTY`.

#### `fn open(&self, path: &str, mode: OpenMode) -> VfsResult<FileHandle>`

1. Normalize path.
2. Validate mode: if neither read nor write, return `EINVAL`.
   (tinysandbox's `OpenMode::validate()` does this — call it.)
3. Check if path is a directory via `self.stat(...)`.
   If it's a directory, return `EISDIR`.
4. Build `std::fs::OpenOptions` from the `OpenMode` flags:

   | `OpenMode` flag | `OpenOptions` call |
   |---|---|
   | `read` | `.read(true)` |
   | `write` | `.write(true)` |
   | `create` | `.create(true)` |
   | `create_new` | `.create_new(true)` |
   | `truncate` | `.truncate(true)` |
   | `append` | `.append(true)` |

   If neither `read` nor `write` is set, this is an invalid mode —
   `OpenMode::validate()` already catches this. But if `validate()` isn't
   called before building OpenOptions, OpenOptions will set both to false
   and open will fail anyway — that's fine, the error will be EINVAL.

5. Open the file at `self.real_path(&path)`.
6. Mint a `FileHandle(u64)`. Store `(file, path, mode)` in the handle table.
7. Return the handle.

#### `fn read_at(&self, handle: FileHandle, offset: u64, buf: &mut [u8]) -> VfsResult<usize>`

1. Lock the handle table and look up `handle`. If missing, return `EBADF`.
2. Check that the handle was opened with `read = true`. If not, return `EBADF`.
3. **Portably**: `file.seek(SeekFrom::Start(offset))` then `file.read(buf)`.
   Return the number of bytes read (which may be less than `buf.len()` if
   reading past EOF).
4. Do NOT use `pread` — it's Unix-only. `seek` + `read` works everywhere
   and is safe because each handle has its own `File` object.

#### `fn write_at(&self, handle: FileHandle, offset: u64, data: &[u8]) -> VfsResult<usize>`

1. Lock the handle table and look up `handle`. If missing, return `EBADF`.
2. Check that the handle was opened with `write = true`. If not, return `EBADF`.
3. **If append mode**: seek to end: `file.seek(SeekFrom::End(0))`,
   then `file.write(data)`. (Ignore the `offset` parameter — append mode
   always writes at end.)
4. **If not append mode**: seek to offset: `file.seek(SeekFrom::Start(offset))`,
   then `file.write(data)`.
5. **Overflow guard**: If `offset > i64::MAX as u64` or
   `offset + data.len()` overflows, return `EINVAL`.
   (The conformance suite checks `write_at(handle, u64::MAX, b"x")` → `EINVAL`
   for non-empty writes at extreme offsets.)

#### `fn truncate(&self, handle: FileHandle, len: u64) -> VfsResult<()>`

1. Lock the handle table and look up `handle`. If missing, return `EBADF`.
2. Check that the handle was opened with `write = true`. If not, return `EINVAL`.
   (Truncation requires a writable handle. The conformance suite checks this.)
3. **Overflow guard**: If `len > i64::MAX as u64`, return `ENOSPC`.
   (The conformance suite checks `truncate(handle, u64::MAX)` → `ENOSPC`.)
4. Call `file.set_len(len)`.
5. Map errors.

#### `fn close(&self, handle: FileHandle) -> VfsResult<()>`

1. Lock the handle table and look up `handle`. If missing, return `EBADF`.
2. Remove from map. The `File` drops and the OS fd closes.
3. Return `Ok(())`.

#### `fn is_fast(&self) -> bool { true }`

Return `true` — all operations are synchronous, no worker threads needed.

#### `fn stats(&self) -> Option<VfsResult<VfsStats>> { None }`

Return `None` — quota is not enforced in v1.

### Error mapping helper

```rust
fn map_io_error(e: std::io::Error) -> VfsError {
    use std::io::ErrorKind::*;
    let errno = match e.kind() {
        NotFound => Errno::ENOENT,
        PermissionDenied => Errno::EACCES,
        AlreadyExists => Errno::EEXIST,
        FileTooLarge | StorageFull => Errno::ENOSPC,
        InvalidInput => Errno::EINVAL,
        // For cross-platform compatibility, check these raw OS errors
        // on platforms that support them (Unix, Windows).
        // But the Errno variants are the POSIX names — map via kind.
        _ => {
            // Try to extract the raw OS errno for better mapping.
            #[cfg(unix)]
            {
                use std::os::unix::io::RawOsError;
                match e.raw_os_error() {
                    Some(libc::EISDIR) => Errno::EISDIR,
                    Some(libc::ENOTDIR) => Errno::ENOTDIR,
                    Some(libc::ENOTEMPTY) => Errno::ENOTEMPTY,
                    Some(libc::EBUSY) => Errno::EBUSY,
                    _ => Errno::EINVAL,
                }
            }
            #[cfg(not(unix))]
            Errno::EINVAL
        }
    };
    VfsError::new(errno)
}
```

**Note**: `EISDIR`, `ENOTDIR`, `ENOTEMPTY`, and `EBUSY` are best mapped
from raw OS errno values on Unix because `std::io::ErrorKind` doesn't have
direct variants for them. On Windows, these cases typically manifest as
`ErrorKind::Other` with no direct mapping — but we handle some of these
before calling the OS (e.g., `rmdir("/")` → `EBUSY` is checked before
the call).

### Thread safety

All mutable state lives behind `Mutex<HandleTable>`. The `DirectoryVfs`
struct is `Send + Sync` automatically (all fields are `Send + Sync`).

The `std::fs::File` objects in the handle table are `Send + Sync` on all
standard Rust platforms.

---

## 5. Append mode — special handling

On Linux, `pwrite()` (positioned write) **ignores** `O_APPEND`. Since we're
using `seek` + `write` instead of `pwrite`, append mode is handled by
seeking to end before writing:

```rust
fn write_at(&self, handle: FileHandle, offset: u64, data: &[u8]) -> VfsResult<usize> {
    // ... lock table, check handle exists and is writable ...

    let file = &open_file.file;
    if open_file.mode.append {
        // Ignore offset; always append at end.
        file.seek(SeekFrom::End(0)).map_err(map_io_error)?;
    } else {
        file.seek(SeekFrom::Start(offset)).map_err(map_io_error)?;
    }

    let written = file.write(data).map_err(map_io_error)?;
    Ok(written)
}
```

This is correct because each handle has its own `File` object, so seeking
one handle does not affect any other.

The conformance test `append_mode_appends` expects:
1. Write "first" to `/log` → file is `first`.
2. Open `/log` in append mode.
3. `write_at(append_handle, 0, b"-second")` — ignores offset, appends.
4. Close append handle.
5. File should be `first-second`.

Our implementation handles this correctly because step 3 seeks to end
before writing.

---

## 6. Handle identity semantics — unlink-while-open and rename-over-open

The real filesystem already provides correct behavior for these:

### Unlink-while-open

When `unlink("/path")` is called for a file with open handles:

- The directory entry is removed. Future `stat("/path")` returns `ENOENT`.
- But the open handle still reads the original data. The OS kernel keeps
  the inode alive until the last fd is closed.

**Our implementation**: `unlink` calls `std::fs::remove_file()`. Open
handles still have their `std::fs::File` objects, which reference the
inode. Reads through those handles work fine. When the handle is closed,
the file is dropped and the OS reclaims the inode.

**Quota note** (irrelevant for v1): In a quota-enforcing implementation,
unlinked-but-open bytes remain charged until the last handle closes.

### Rename-over-open-file

When `rename("/replacement", "/path")` replaces a file that has open handles:

- The visible path `/path` now refers to the replacement file's content.
- But old handles still read from the original inode.

**Our implementation**: The old handle's `File` object still references the
original inode. The visible path changes because `std::fs::rename()` updates
the directory entry atomically. Both behaviors are correct.

---

## 7. Testing — `tests.rs`

### Vendoring approach

Copy the conformance test suite from tinysandbox and trim the quota-specific
functions, using the same cp-then-edit pattern:

```bash
cp /home/emk/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tinysandbox-0.4.3/src/vfs/conformance.rs \
   src/vfs/tests.rs
```

Then edit the copy:

#### Copyright header (add at top)

```rust
// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2026 Dan Goodman
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
```

#### Remove quota-specific test functions

These three functions depend on quota enforcement and will fail against
our non-enforcing VFS:

1. `quota_accounting_and_reuse` — tests ENOSPC at byte/file-size limits,
   unlink-reclaims-bytes, truncate-reclaims-bytes, rename-over-frees-bytes.
2. `offset_and_length_boundaries` — tests ENOSPC when exceeding quota
   via write-at-offset and max-length truncate. (The EINVAL checks for
   write_at(u64::MAX, b"x") can be kept as their own focused test.)
3. `directories_count_against_file_quota` — tests ENOSPC for mkdir beyond
   max_files.
4. Any snapshot-related functions (if present in the trimmed suite).

**Keep all other test functions**: They test POSIX semantics that the real
filesystem provides for free:
- `open_modes_and_errors`
- `append_mode_appends`
- `offsets_and_overwrite_semantics`
- `cross_handle_visibility`
- `rename_semantics`
- `removal_semantics`
- `path_normalization_and_containment`
- `closed_handle_errors`
- `truncate_grows_and_shrinks`
- `readdir_semantics`
- `mkdir_errors`
- `open_handle_identity_semantics`

#### Fix imports

Change `use super::...` to `use tinysandbox::vfs::...` for the types
(`Errno`, `VfsQuota`, etc.), and `use crate::vfs::DirectoryVfs` for
our implementation.

#### The factory function

The conformance suite accepts a factory `Fn(VfsQuota) -> V`. We wrap it:

```rust
fn new_vfs(_quota: VfsQuota) -> DirectoryVfs {
    let dir = tempfile::tempdir().expect("tempdir must succeed");
    DirectoryVfs::new(dir.path(), _quota)
}
```

The `pub fn run(factory)` entry point needs to be called from a `#[test]`
in our crate:

```rust
#[test]
fn conformance() {
    tinysandbox::vfs::conformance::run(|quota| DirectoryVfs::new(tempdir, quota));
}
```

But since we vendored the suite, we call the vendored `run` function.
Structure:

```rust
// tests.rs — vendored conformance tests, trimmed
#![cfg(test)]

use tinysandbox::vfs::{DirEntry, Errno, FileType, OpenMode, Vfs, VfsQuota, VfsResult, VfsStats};
use crate::vfs::DirectoryVfs;

// Run all conformant tests
#[test]
fn conformance_suite() {
    run(new_vfs);
}

// Helper to create a tempdir-backed VFS
fn new_vfs(quota: VfsQuota) -> DirectoryVfs {
    let dir = tempfile::tempdir().expect("tempdir must succeed");
    DirectoryVfs::new(dir.path().into(), quota)
}

// ... vendored test functions (trimmed) ...
```

### Testing `NormalizedPath`

The original path.rs tests should be adapted to test through `NormalizedPath::new`:

```rust
#[cfg(test)]
mod normalized_path_tests {
    use crate::vfs::NormalizedPath;
    use tinysandbox::vfs::{Errno, VfsResult};

    #[test]
    fn normalization_resolves_dots_and_collapses_slashes() {
        let path = NormalizedPath::new("/workspace//./src/../out").expect("path normalizes");
        assert_eq!(path.components(), &["workspace", "out"]);
    }

    #[test]
    fn parent_components_are_contained_at_root() {
        let path = NormalizedPath::new("/../../workspace").expect("path stays contained");
        assert_eq!(path.components(), &["workspace"]);
        let path = NormalizedPath::new("/..").expect("root parent is root");
        assert!(path.components().is_empty());
    }

    #[test]
    fn relative_paths_are_rejected() {
        let err = NormalizedPath::new("workspace/file").expect_err("relative paths are invalid");
        assert_eq!(err.errno(), Errno::EINVAL);
    }

    #[test]
    fn absolute_path_works() {
        let path = NormalizedPath::new("/").expect("root is valid");
        assert_eq!(path.components(), &[]);
        assert_eq!(path.as_relative_path().as_os_str(), "");
    }
}
```

---

## 8. Integration with existing code

### How `ProjectManager` uses `DirectoryVfs`

The existing `ProjectManager` routes to `users/{user}/projects/{project}/`.
When a tool handler needs a sandbox, it creates one:

```rust
fn sandbox_for(&self, project: &SafeName) -> Sandbox {
    let project_dir = self.project_dir(project);
    Sandbox::builder()
        .vfs(DirectoryVfs::new(
            project_dir.clone(),
            VfsQuota::unlimited(),     // not enforced in v1
        ))
        .limits(self.config.limits())
        .persist_session(false)
        .build()
}
```

### How `ListProjectsResponse` populates `/files/`

```rust
fn list_files(vfs: &dyn Vfs) -> Vec<String> {
    let Ok(entries) = vfs.readdir("/files") else { return vec![] };
    entries.iter()
        .filter(|e| e.metadata.file_type == FileType::File)
        .map(|e| format!("/files/{}", e.name))
        .collect()
}
```

### How memories read/write memories

```rust
fn read_memory(vfs: &dyn Vfs, name: &str) -> Option<String> {
    // Build path: /memories/{name}.md
    // Open, read, close, return content.
}
```

These already exist in `src/memories.rs` and just need to be wired to
the VFS.

---

## 9. Implementation order

Suggested order of implementation, with each step testable independently:

1. **`normalized_paths.rs`** — Vendor `normalize_path`, wrap in `NormalizedPath`,
   adapt tests. ✓ Testable in isolation.

2. **`mod.rs` — helper infrastructure** — `map_io_error`, `HandleTable`,
   `DirectoryVfs::new()`, `real_path()`. Testable by checking that the
   constructor creates the root directory.

3. **`mod.rs` — read-only methods** — `stat`, `readdir`, `is_fast`, `stats`.
   Testable: create a VFS, `mkdir` some things, `stat` and `readdir` them.

4. **`mod.rs` — directory mutators** — `mkdir`, `rmdir`, `unlink`, `rename`.
   Testable: create/remove directories, unlink files, rename.

5. **`mod.rs` — file I/O methods** — `open`, `read_at`, `write_at`, `truncate`,
   `close`. Testable: write a file, read it back, truncate it, cross-handle
   visibility, append mode.

6. **`tests.rs`** — Vendor and trim conformance suite, adapt imports and
   factory. Runs all non-quota tests against `DirectoryVfs`.

---

## 10. Key decisions summary

| Decision | Choice | Rationale |
|---|---|---|
| I/O primitives | `seek` + `read`/`write` | Portable (not Unix-only like `pread`/`pwrite`) |
| Append handling | Manual seek-to-end before write | Required because `pwrite` ignores `O_APPEND` on Linux |
| Path normalization | `NormalizedPath` newtype (poka-yoke) | Prevents accidental use of unnormalized paths |
| Quota enforcement | Silently ignored in v1 | Not needed yet; user accounts are server-controlled |
| `stats()` return | `None` | No quota to report |
| `is_fast()` return | `true` | All VFS ops are synchronous |
| Thread safety | `Mutex<HandleTable>` | Simple, correct, matches single-sandbox-per-call usage |
| Error mapping | `map_io_error` helper with `#[cfg(unix)]` raw errno | Best-effort POSIX errno mapping |
| Testing | Vendored-and-trimmed conformance suite | Covers all important POSIX semantics without quota |

---

## 11. Implementation notes

Decisions made during implementation that differed from or refined the plan:

- **`OpenMode::validate()` not accessible** — It is `pub(crate)` in tinysandbox, so validation logic (`!read && !write`, `truncate && !write`, etc.) was inlined into `DirectoryVfs::open()`.

- **No `libc` dependency** — The plan's `map_io_error` referenced `libc::EISDIR` etc. Instead, we use `std::io::ErrorKind::NotADirectory` / `IsADirectory` / `DirectoryNotEmpty` (available on Rust 1.95+) plus a raw-errno fallback via `std::os::unix::io::ErrorExt` for edge cases.

- **`Mutex<fs::File>` for interior mutability** — To support unlink-while-open and rename-over-open semantics, the stored `File` must be used (not re-opened from path). Since `HashMap::get` returns `&OpenFile` but we need `&mut File` for I/O, each `File` is wrapped in its own `Mutex`.

- **`path` field removed from `OpenFile`** — The plan stored the real path in `OpenFile` for stat and other ops, but it was never read. The path is only needed at `open()` time; after that the `File` object itself preserves the inode.

- **`open()` parent check order** — When the target path doesn't exist, we check the parent *before* requiring the `create` flag. This ensures `open("/file/child", read_only())` returns `ENOTDIR` (because `/file` is a file, not a directory) rather than `ENOENT`.

- **`rename()` same-path guard** — The `starts_with` self-descendant check skips when `from == to`, so `rename("/x", "/x")` is allowed to pass through to the OS (which returns `ENOENT` for a missing source).

- **`write_at` uses `write_all`** — For safety, all bytes are written even if the OS returns a partial write.

- **Test factory uses `tempfile::tempdir().keep()`** — Each test function gets a fresh tempdir that persists for the lifetime of the `DirectoryVfs` instance.
