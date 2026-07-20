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

//! Conformance tests for `DirectoryVfs`.
//!
//! Vendored from tinysandbox's `vfs/conformance.rs` and trimmed to remove
//! quota-specific and snapshot-specific tests.

use std::collections::BTreeSet;

use tinysandbox::vfs::{
    DirEntry, Errno, FileType, OpenMode, Vfs, VfsQuota, VfsResult,
};

use crate::vfs::DirectoryVfs;

#[test]
fn open_modes_and_errors() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    assert_errno(vfs.open("/missing", OpenMode::read_only()), Errno::ENOENT);
    assert_errno(vfs.open("/invalid", OpenMode::default()), Errno::EINVAL);

    let write_only = vfs
        .open("/file", OpenMode::write_only().create_new())
        .expect("create_new should create a missing file");
    assert_errno(
        vfs.open("/file", OpenMode::write_only().create_new()),
        Errno::EEXIST,
    );
    let plain_create = vfs
        .open("/file", OpenMode::write_only().create())
        .expect("plain create should open an existing file");
    vfs.close(plain_create).expect("close plain create");

    let mut buf = [0; 1];
    assert_errno(vfs.read_at(write_only, 0, &mut buf), Errno::EBADF);
    vfs.write_at(write_only, 0, b"abc")
        .expect("write-only handle should accept writes");
    vfs.close(write_only).expect("close succeeds");

    let read_only = vfs
        .open("/file", OpenMode::read_only())
        .expect("read-only open should find file");
    assert_errno(vfs.write_at(read_only, 0, b"x"), Errno::EBADF);
    assert_errno(vfs.truncate(read_only, 0), Errno::EINVAL);
    vfs.close(read_only).expect("close succeeds");

    let truncated = vfs
        .open("/file", OpenMode::write_only().truncate())
        .expect("truncate open should find file");
    vfs.close(truncated).expect("close succeeds");
    assert_eq!(vfs.stat("/file").expect("stat succeeds").len, 0);

    vfs.mkdir("/dir").expect("mkdir succeeds");
    assert_errno(vfs.open("/dir", OpenMode::read_only()), Errno::EISDIR);
    assert_errno(
        vfs.open("/file/child", OpenMode::read_only()),
        Errno::ENOTDIR,
    );
    assert_errno(
        vfs.open("/missing/file", OpenMode::write_only().create()),
        Errno::ENOENT,
    );
}

#[test]
fn append_mode_appends() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    write_file(&vfs, "/log", b"first").expect("write initial contents");

    let append = vfs
        .open("/log", OpenMode::write_only().append())
        .expect("append open succeeds");
    vfs.write_at(append, 0, b"-second")
        .expect("append write succeeds");
    vfs.close(append).expect("close append handle");

    assert_contents(&vfs, "/log", b"first-second");
}

#[test]
fn offsets_and_overwrite_semantics() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    let handle = vfs
        .open("/sparse", OpenMode::read_write().create_new())
        .expect("file opens");

    assert_eq!(vfs.write_at(handle, 4, b"x").expect("write succeeds"), 1);
    assert_eq!(vfs.stat("/sparse").expect("stat succeeds").len, 5);

    let mut buf = [9; 8];
    assert_eq!(vfs.read_at(handle, 10, &mut buf).expect("past EOF read"), 0);
    let read = vfs.read_at(handle, 0, &mut buf).expect("read succeeds");
    assert_eq!(read, 5);
    assert_eq!(&buf[..5], &[0, 0, 0, 0, b'x']);

    write_file(&vfs, "/overwrite", b"hello world").expect("write longer file");
    let overwrite = vfs
        .open("/overwrite", OpenMode::read_write())
        .expect("open for overwrite");
    vfs.write_at(overwrite, 0, b"X")
        .expect("prefix overwrite succeeds");
    vfs.close(overwrite).expect("close overwrite handle");
    assert_contents(&vfs, "/overwrite", b"Xello world");
}

#[test]
fn cross_handle_visibility() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    let writer = vfs
        .open("/shared", OpenMode::read_write().create_new())
        .expect("create shared file");
    let reader = vfs
        .open("/shared", OpenMode::read_only())
        .expect("open shared file through second handle");

    vfs.write_at(writer, 0, b"abc")
        .expect("write through first handle");
    let mut buf = [0; 8];
    let read = vfs
        .read_at(reader, 0, &mut buf)
        .expect("second handle sees write");
    assert_eq!(&buf[..read], b"abc");

    vfs.truncate(writer, 1)
        .expect("truncate through first handle");
    assert_eq!(vfs.stat("/shared").expect("stat shared file").len, 1);
    let read = vfs
        .read_at(reader, 0, &mut buf)
        .expect("second handle sees truncate");
    assert_eq!(&buf[..read], b"a");

    vfs.close(reader).expect("close reader handle");
    vfs.close(writer).expect("close writer handle");
}

#[test]
fn rename_semantics() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    write_file(&vfs, "/a", b"replacement").expect("write source");
    write_file(&vfs, "/b", b"old").expect("write target");

    vfs.rename("/a", "/b").expect("rename over file succeeds");
    assert_errno(vfs.stat("/a"), Errno::ENOENT);
    assert_contents(&vfs, "/b", b"replacement");

    assert_errno(vfs.rename("/missing", "/target"), Errno::ENOENT);
    assert_errno(vfs.rename("/also-missing", "/also-missing"), Errno::ENOENT);

    vfs.mkdir("/dir").expect("mkdir dir");
    write_file(&vfs, "/file", b"x").expect("write file");
    assert_errno(vfs.rename("/file", "/dir"), Errno::EISDIR);
    assert_errno(vfs.rename("/dir", "/file"), Errno::ENOTDIR);

    vfs.mkdir("/empty-source").expect("mkdir empty source");
    vfs.mkdir("/empty-target").expect("mkdir empty target");
    vfs.rename("/empty-source", "/empty-target")
        .expect("directory can replace empty directory");
    assert_errno(vfs.stat("/empty-source"), Errno::ENOENT);
    assert!(vfs.stat("/empty-target").expect("stat target").is_dir());

    vfs.mkdir("/source-dir").expect("mkdir source dir");
    vfs.mkdir("/non-empty-target").expect("mkdir target dir");
    write_file(&vfs, "/non-empty-target/child", b"x").expect("write child");
    assert_errno(
        vfs.rename("/source-dir", "/non-empty-target"),
        Errno::ENOTEMPTY,
    );

    vfs.mkdir("/parent").expect("mkdir parent");
    vfs.mkdir("/parent/child").expect("mkdir child");
    assert_errno(vfs.rename("/parent", "/parent/child/moved"), Errno::EINVAL);
}

#[test]
fn removal_semantics() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    vfs.mkdir("/dir").expect("mkdir succeeds");
    write_file(&vfs, "/dir/file", b"x").expect("write child");

    assert_errno(vfs.rmdir("/dir"), Errno::ENOTEMPTY);
    assert_errno(vfs.unlink("/dir"), Errno::EISDIR);
    vfs.unlink("/dir/file").expect("unlink child succeeds");
    vfs.rmdir("/dir").expect("empty directory removes");
    assert_errno(vfs.stat("/dir"), Errno::ENOENT);

    write_file(&vfs, "/file", b"x").expect("write file");
    assert_errno(vfs.rmdir("/file"), Errno::ENOTDIR);
    assert_errno(vfs.rmdir("/missing"), Errno::ENOENT);
    assert_errno(vfs.rmdir("/"), Errno::EBUSY);
}

#[test]
fn path_normalization_and_containment() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    vfs.mkdir("/workspace").expect("mkdir succeeds");
    write_file(&vfs, "/workspace//./file", b"x")
        .expect("normalized path writes");
    assert!(
        vfs.stat("/workspace/file")
            .expect("stat normalized")
            .is_file()
    );

    write_file(&vfs, "/../../contained", b"x")
        .expect("root-contained path writes");
    assert!(vfs.stat("/contained").expect("stat contained").is_file());
    assert_errno(vfs.stat("relative"), Errno::EINVAL);
}

#[test]
fn closed_handle_errors() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    let handle = vfs
        .open("/file", OpenMode::read_write().create_new())
        .expect("file opens");
    vfs.close(handle).expect("first close succeeds");

    let mut buf = [0; 1];
    assert_errno(vfs.read_at(handle, 0, &mut buf), Errno::EBADF);
    assert_errno(vfs.write_at(handle, 0, b"x"), Errno::EBADF);
    assert_errno(vfs.truncate(handle, 0), Errno::EBADF);
    assert_errno(vfs.close(handle), Errno::EBADF);
}

#[test]
fn truncate_grows_and_shrinks() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    let handle = vfs
        .open("/file", OpenMode::read_write().create_new())
        .expect("file opens");
    vfs.write_at(handle, 0, b"abc").expect("write succeeds");
    vfs.truncate(handle, 5).expect("truncate grows file");

    let mut buf = [9; 8];
    let read = vfs.read_at(handle, 0, &mut buf).expect("read grown file");
    assert_eq!(read, 5);
    assert_eq!(&buf[..5], b"abc\0\0");

    vfs.truncate(handle, 2).expect("truncate shrinks file");
    assert_eq!(vfs.stat("/file").expect("stat succeeds").len, 2);
    let read = vfs.read_at(handle, 0, &mut buf).expect("read shrunk file");
    assert_eq!(read, 2);
    assert_eq!(&buf[..2], b"ab");
}

#[test]
fn offset_and_length_boundaries() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    let handle = vfs
        .open("/file", OpenMode::read_write().create_new())
        .expect("file opens");

    // Empty writes do not consult offset growth.
    assert_eq!(
        vfs.write_at(handle, u64::MAX, b"")
            .expect("empty writes do not consult offset growth"),
        0
    );
    // Non-empty writes at extreme offsets must fail.
    assert_errno(vfs.write_at(handle, u64::MAX, b"x"), Errno::EINVAL);
    // Truncate to extreme length must fail.
    assert_errno(vfs.truncate(handle, u64::MAX), Errno::ENOSPC);

    vfs.close(handle).expect("close handle");
}

#[test]
fn readdir_semantics() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    vfs.mkdir("/dir").expect("mkdir dir");
    write_file(&vfs, "/file", b"x").expect("write file");

    let entries = vfs.readdir("/").expect("read root directory");
    assert_entry(&entries, "dir", FileType::Directory);
    assert_entry(&entries, "file", FileType::File);

    vfs.unlink("/file").expect("unlink file");
    vfs.mkdir("/new").expect("mkdir new dir");
    let names: BTreeSet<_> = vfs
        .readdir("/")
        .expect("read mutated root")
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, BTreeSet::from(["dir".to_owned(), "new".to_owned()]));

    assert_errno(vfs.readdir("/dir/missing"), Errno::ENOENT);
    write_file(&vfs, "/dir/file", b"x").expect("write nested file");
    assert_errno(vfs.readdir("/dir/file"), Errno::ENOTDIR);
}

#[test]
fn mkdir_errors() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");
    vfs.mkdir("/dir").expect("mkdir succeeds");
    assert_errno(vfs.mkdir("/dir"), Errno::EEXIST);
    assert_errno(vfs.mkdir("/missing/child"), Errno::ENOENT);
    write_file(&vfs, "/file", b"x").expect("write file");
    assert_errno(vfs.mkdir("/file/child"), Errno::ENOTDIR);
}

/// Tests unlink-while-open and rename-over-open semantics.
///
/// Quota-dependent parts of the original test are removed; we keep the
/// core handle-identity behavior that the real filesystem provides.
#[test]
fn open_handle_identity_semantics() {
    let dir = assert_fs::TempDir::new().expect("tempdir must succeed");
    let vfs = DirectoryVfs::new(dir.to_path_buf(), generous_quota())
        .expect("VFS construction must succeed");

    // Unlink-while-open: the open handle still works after unlink.
    let held = vfs
        .open("/held", OpenMode::read_write().create_new())
        .expect("open held file");
    vfs.write_at(held, 0, b"1234").expect("write data");
    vfs.unlink("/held").expect("unlink open file");
    assert_errno(vfs.stat("/held"), Errno::ENOENT);

    let mut buf = [0; 4];
    assert_eq!(vfs.read_at(held, 0, &mut buf).expect("read unlinked"), 4);
    assert_eq!(&buf, b"1234");
    vfs.close(held).expect("close held handle");

    // Rename-over-open: old handle still reads original data.
    write_file(&vfs, "/path", b"old").expect("write old path");
    let old = vfs.open("/path", OpenMode::read_only()).expect("open old");
    write_file(&vfs, "/replacement", b"new").expect("write replacement");
    vfs.rename("/replacement", "/path")
        .expect("rename over open path");
    assert_contents(&vfs, "/path", b"new");

    let mut buf = [0; 8];
    let read = vfs.read_at(old, 0, &mut buf).expect("read old handle");
    assert_eq!(&buf[..read], b"old");
    vfs.close(old).expect("close old handle");
}

fn generous_quota() -> VfsQuota {
    VfsQuota {
        max_bytes: u64::MAX,
        max_files: u64::MAX,
        max_file_size: u64::MAX,
    }
}

fn write_file<V: Vfs>(vfs: &V, path: &str, data: &[u8]) -> VfsResult<()> {
    let handle = vfs.open(path, OpenMode::write_only().create_new())?;
    vfs.write_at(handle, 0, data)?;
    vfs.close(handle)
}

fn assert_contents<V: Vfs>(vfs: &V, path: &str, expected: &[u8]) {
    let handle = vfs
        .open(path, OpenMode::read_only())
        .expect("open for read");
    let mut buf = vec![0; expected.len().strict_add(8)];
    let read = vfs.read_at(handle, 0, &mut buf).expect("read contents");
    vfs.close(handle).expect("close read handle");
    assert_eq!(read, expected.len());
    assert_eq!(&buf[..read], expected);
}

fn assert_entry(entries: &[DirEntry], name: &str, file_type: FileType) {
    let entry = entries
        .iter()
        .find(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("missing directory entry {name}"));
    assert_eq!(entry.metadata.file_type, file_type);
}

fn assert_errno<T>(result: VfsResult<T>, errno: Errno) {
    match result {
        Ok(_) => panic!("expected {}, got Ok", errno.name()),
        Err(err) if err.errno() == errno => {}
        Err(err) => panic!("expected {}, got {}", errno.name(), err),
    }
}
