# VFS Implementation Review

> **Status:** This is an agent reviewing another agent's work, as an experiment. Reviewed by a human and addressed.

Review of `src/vfs/mod.rs`, the `DirectoryVfs` implementation of `tinysandbox::vfs::Vfs`.

- **Review date:** 2026-07-20
- **Reviewed files:** `src/vfs/mod.rs`, `src/vfs/normalized_paths.rs`, `src/vfs/tests.rs`
- **Reference docs:** `plans/vfs-plan.md`, `docs/vfs-notes.txt`, `docs/OVERVIEW.md`
- **Upstream source:** tinysandbox 0.4.3 `src/vfs/mod.rs`, `src/vfs/conformance.rs`, `src/vfs/path.rs`

---

## Summary

The implementation is well-structured and passes the full non-quota conformance suite. Several issues were identified, ranging from sandbox-escape concerns (host symlinks traversing outside the VFS root) to POSIX behavioral bugs (TOCTOU in `unlink`, swallowed errors in `open`). None are showstoppers for v1, but **issues #1–4** should be addressed before deployment to a security-sensitive environment.

---

## Issue severity key

| Severity | Meaning |
|----------|---------|
| 🔴 Critical | Correctness or security bug that must be fixed |
| 🟡 Minor | Edge case or robustness issue, should be addressed |
| 🟢 Note | Design observation, no action required |

---

## 🔴 Critical: Host-filesystem symlinks allow sandbox escape

**File:** `src/vfs/mod.rs` — `stat`, `readdir`, `real_path`  
**Type:** Security (path traversal outside VFS root)

The `DirectoryVfs` normalizes VFS paths to prevent `../` escapes via `NormalizedPath`, but it never validates that the *resolved host path* remains inside the root directory. If the host has placed a symlink inside the root (e.g., `<root>/etc` → `/etc`), then operations like `stat("/etc/passwd")` follow the symlink and expose files outside the sandbox:

```rust
// stat("/etc/passwd") →
//   real_path → root.join("etc/passwd") → resolves to /etc/passwd via symlink
//   fs::metadata → follows symlink, leaks metadata of host /etc/passwd
//   fs::read_dir → follows symlink, leaks directory listing of host /etc
```

Similarly, `readdir` calls `entry.metadata()` which follows symlinks by default.

### Recommendation

**Option A — Document the trust boundary:** Add a doc comment on `DirectoryVfs::new` stating that the root directory and all its contents must be free of symlinks pointing outside the root. Callers (e.g., `SandboxBuilder`) must ensure this before constructing a `DirectoryVfs`.

**Option B — Filter symlinks in `stat` and `readdir`:**

- In `stat`: use `fs::symlink_metadata` instead of `fs::metadata` to detect symlinks, and reject them with `EINVAL`.
- In `readdir`: use `entry.file_type()` (which reports `Symlink` without following) and skip entries whose type is `Symlink`.

Option B is more secure; Option A is simpler and matches the plan's stated intent ("no symlink support in v1").

---

## 🔴 Critical: TOCTOU in `unlink` pre-check

**File:** `src/vfs/mod.rs`, lines 167–179  
**Type:** Correctness (race condition)

```rust
fn unlink(&self, path: &str) -> VfsResult<()> {
    let path = NormalizedPath::new(path)?;
    if path.components().is_empty() {
        return Err(VfsError::new(Errno::EINVAL));
    }
    let real = self.real_path(&path);
    let meta = fs::metadata(&real).map_err(map_io_error)?;   // CHECK
    if meta.is_dir() {
        return Err(VfsError::new(Errno::EISDIR));
    }
    fs::remove_file(&real).map_err(map_io_error)?;            // USE
    Ok(())
}
```

Between the `fs::metadata` call and the `fs::remove_file` call, the filesystem state can change: the file could be replaced with a directory, or deleted entirely. The OS kernel already returns `EISDIR` when `unlink` is called on a directory — the pre-check adds a race window with zero benefit.

Additionally, if `fs::metadata` fails (e.g., `ENOENT`), the error propagates up and `remove_file` is never called. This is correct for `ENOENT` but wrong for other errors — the check should distinguish "path doesn't exist" from "permission denied."

### Recommendation

Remove the pre-check. Let `fs::remove_file` report the error directly — the kernel already enforces `EISDIR` for directory paths:

```rust
fn unlink(&self, path: &str) -> VfsResult<()> {
    let path = NormalizedPath::new(path)?;
    if path.components().is_empty() {
        return Err(VfsError::new(Errno::EINVAL)); // root
    }
    let real = self.real_path(&path);
    fs::remove_file(&real).map_err(map_io_error)?;
    Ok(())
}
```

`map_io_error` already maps `IsADirectory` → `EISDIR` via `ErrorKind`, and `NotFound` → `ENOENT` via `ErrorKind`.

---

## 🔴 Potential deadlock: `open` parent-check swallows errors

**File:** `src/vfs/mod.rs`, lines 221–226  
**Type:** Correctness (misleading error codes)

When the target path doesn't exist, `open` checks the parent directory:

```rust
if let Some(parent) = real.parent() {
    match fs::metadata(parent) {
        Ok(parent_meta) if !parent_meta.is_dir() => {
            return Err(VfsError::new(Errno::ENOTDIR));
        }
        Err(_) => return Err(VfsError::new(Errno::ENOENT)),  // ← catches ALL errors
        _ => {}
    }
}
```

The `Err(_)` arm catches **all** metadata errors — including `EACCES` (permission denied) — and maps them all to `ENOENT`. This means a permissions issue with the parent directory is silently misreported as "directory not found."

### Recommendation

Check the specific error kind:

```rust
Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
    return Err(VfsError::new(Errno::ENOENT));
}
Err(e) => return Err(map_io_error(e)),  // Let EACCES, etc., propagate
```

---

## 🔴 Bug: `read_at`/`write_at` seek-back adds unnecessary failure point

**File:** `src/vfs/mod.rs`, `read_at` lines 263–270, `write_at` lines 299–310  
**Type:** Correctness (fragile code)

Both methods save the current stream position before seeking, and restore it after the I/O:

```rust
let cur = file.stream_position().map_err(map_io_error)?;
file.seek(SeekFrom::Start(offset)).map_err(map_io_error)?;
let n = file.read(buf).map_err(map_io_error)?;
file.seek(SeekFrom::Start(cur)).map_err(map_io_error)?;  // ← fragile seek-back
```

This is unnecessary because each `File` object has its own kernel fd with its own private cursor — there's no shared position to preserve. The seek-back adds:

- A failure point: if the seek-back fails (e.g., `cur` was invalidated by a concurrent truncate), the entire operation fails.
- Unnecessary complexity: in append mode, after seeking to end and writing, seeking back to `cur` (the pre-append position) is semantically meaningless.

The `write_at` version has the same issue:

```rust
if open_file.mode.append {
    file.seek(SeekFrom::End(0)).map_err(map_io_error)?;
} else {
    file.seek(SeekFrom::Start(offset)).map_err(map_io_error)?;
}
file.write_all(data).map_err(map_io_error)?;
file.seek(SeekFrom::Start(cur)).map_err(map_io_error)?;  // ← fragile
```

### Recommendation

Remove the seek-back in both methods. The `File`'s cursor is not observable to any other code (each handle has its own `File`), so there is no need to restore it.

---

## 🟡 Minor: `rename` uses `Path::starts_with` for descendant check

**File:** `src/vfs/mod.rs`, lines 142–144  
**Type:** Robustness (edge case)

```rust
if from_real != to_real && to_real.starts_with(&from_real) {
    return Err(VfsError::new(Errno::EINVAL));
}
```

`Path::starts_with` does component-wise matching, which is correct for most cases. However, if the root directory or any of its parents is a mount point or symlink farm where the same inode exists under multiple `PathBuf` representations, `starts_with` could produce false results. The VFS root is canonicalized at construction, so this is unlikely to manifest in practice.

**No action needed** — this is an acceptable guard that matches the plan's specification.

---

## 🟡 Minor: Dead `ErrorKind` mappings in `map_io_error`

**File:** `src/vfs/mod.rs`, lines 360–362  
**Type:** Maintenance (dead code)

```rust
NotADirectory => Errno::ENOTDIR,
IsADirectory => Errno::EISDIR,
DirectoryNotEmpty => Errno::ENOTEMPTY,
```

These `ErrorKind` variants exist in Rust 1.95 (stable since 1.75) and compile fine. However, they are redundant with the `map_io_error_other` fallback that matches the same raw OS error codes on Unix. The `ErrorKind` arms catch these errors first, so the raw errno fallback never fires for them. This is harmless but may confuse readers.

**No action needed** — belt-and-suspenders protection.

---

## 🟢 Note: `store_handle` consumes `MutexGuard` by value

**File:** `src/vfs/mod.rs`, line 75  
**Type:** Design clarity

```rust
fn store_handle(&self, mut table: MutexGuard<'_, HandleTable>, file: fs::File, mode: OpenMode) -> FileHandle {
```

Taking `MutexGuard` by value implicitly drops it when the function returns, releasing the lock. This is correct but unusual — callers may not realize the guard is consumed. A brief comment would help:

```rust
/// Consumes `table` (the handle-table lock is held for insertion only).
fn store_handle(...) -> FileHandle { ... }
```

---

## 🟢 Note: Single `Mutex<HandleTable>` limits concurrency

**File:** `src/vfs/mod.rs`, `HandleTable` design  
**Type:** Performance observation

All operations on open handles (`read_at`, `write_at`, `truncate`, `close`) acquire the same `Mutex<HandleTable>`, even when operating on different files. Two concurrent I/O operations on different files are serialized by this lock. For the project's expected scale (single sandbox, one tool call at a time), this is unlikely to be a bottleneck. If parallelism becomes important, a `RwLock<HandleTable>` (protecting the handle map with read-write locking) could allow concurrent reads on different handles.

---

## 🔍 Additional observations

### Testing coverage

The vendored conformance suite (`src/vfs/tests.rs`) covers all non-quota POSIX semantics. Notable gaps:

- **Symlink handling:** No test verifies that external symlinks are caught or filtered.
- **Error code precision:** No test checks that `open` returns `EACCES` vs. `ENOENT` for the parent-check case (though this is hard to test without controlling filesystem permissions).
- **Concurrent operations:** No concurrent read/write tests (reasonable for v1).

### `NormalizedPath` correctness

`src/vfs/normalized_paths.rs` correctly vendors the tinysandbox normalization logic:
- Rejects empty, non-absolute, and null-byte paths (`EINVAL`).
- Normalizes `..`, `.`, and repeated `/` away.
- Containment at root: `"../../foo"` → `"foo"`.

The `as_relative_path` method builds a relative `PathBuf` (always safe for `Path::join`).
