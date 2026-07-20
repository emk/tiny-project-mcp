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

//! Path normalization for the VFS.
//!
//! Vendored from tinysandbox's `vfs/path.rs` and wrapped in a `NormalizedPath`
//! newtype to prevent accidental use of unnormalized paths.

use std::fmt;
use std::path::PathBuf;

use tinysandbox::vfs::{Errno, VfsError, VfsResult};

/// A normalized, absolute path whose components have been validated and
/// `..`/`.` resolved. This is the only way to obtain a normalized path —
/// the raw normalization function is not exported.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct NormalizedPath(Vec<String>);

impl fmt::Display for NormalizedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "/{}", self.0.join("/"))
    }
}

impl NormalizedPath {
    /// Normalizes `raw` and validates it.
    ///
    /// Errors: `EINVAL` for empty, non-absolute, or null-byte paths.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(raw: &str) -> VfsResult<Self> {
        Ok(Self(normalize_path_inner(raw)?))
    }

    /// Joins components into a relative path like `"foo/bar/baz"`
    /// (suitable for appending to root via `Path::join`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn as_relative_path(&self) -> PathBuf {
        let mut result = PathBuf::new();
        for component in &self.0 {
            result.push(component);
        }
        result
    }

    /// Build the real filesystem path by joining `root` with the normalized
    /// components. Call this at the last possible moment, directly at the
    /// filesystem API call site, so that the normalization guarantee is
    /// visually present in the code.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn real_path(&self, root: &std::path::Path) -> PathBuf {
        let mut result = root.to_path_buf();
        for component in &self.0 {
            result.push(component);
        }
        result
    }

    /// Returns the components for direct iteration.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn components(&self) -> &[String] {
        &self.0
    }
}

/// Internal normalization function (vendored from tinysandbox).
#[cfg_attr(not(test), allow(dead_code))]
fn normalize_path_inner(path: &str) -> VfsResult<Vec<String>> {
    if path.is_empty() || !path.starts_with('/') || path.contains('\0') {
        return Err(VfsError::new(Errno::EINVAL));
    }

    let mut components = Vec::new();

    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            name => components.push(name.to_owned()),
        }
    }

    Ok(components)
}

#[cfg(test)]
mod tests {
    use super::NormalizedPath;
    use tinysandbox::vfs::Errno;

    #[test]
    fn normalization_resolves_dots_and_collapses_slashes() {
        let path = NormalizedPath::new("/workspace//./src/../out")
            .expect("path normalizes");
        assert_eq!(path.components(), &["workspace", "out"]);
    }

    #[test]
    fn parent_components_are_contained_at_root() {
        let path = NormalizedPath::new("/../../workspace")
            .expect("path stays contained");
        assert_eq!(path.components(), &["workspace"]);
        let path = NormalizedPath::new("/..").expect("root parent is root");
        assert!(path.components().is_empty());
    }

    #[test]
    fn relative_paths_are_rejected() {
        let err = NormalizedPath::new("workspace/file")
            .expect_err("relative paths are invalid");
        assert_eq!(err.errno(), Errno::EINVAL);
    }

    #[test]
    fn absolute_path_works() {
        let path = NormalizedPath::new("/").expect("root is valid");
        assert_eq!(path.components(), &[] as &[String]);
        assert_eq!(path.as_relative_path().as_os_str(), "");
    }

    #[test]
    fn empty_path_rejected() {
        let err = NormalizedPath::new("").expect_err("empty path is invalid");
        assert_eq!(err.errno(), Errno::EINVAL);
    }

    #[test]
    fn null_byte_rejected() {
        let err =
            NormalizedPath::new("/foo\0bar").expect_err("null byte is invalid");
        assert_eq!(err.errno(), Errno::EINVAL);
    }
}
