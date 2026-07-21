//! Truncation-aware file reading.
//!
//! Provides [`truncate_read`] for offset + user line limit + built-in cap
//! file reading in a single pass. Returns a [`ReadResult`]
//! ([`crate::file_manager::ReadResult`]) with a [`ReadStatus`]
//! ([`crate::file_manager::ReadStatus`]) that explains why processing stopped.
//!
//! The design is inspired by [pi-agent](https://github.com/earendil-works/pi).

use std::fmt;

use crate::file_manager::{ReadError, ReadResult, ReadStatus};
use crate::prelude::*;
use crate::vfs::NormalizedPath;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Maximum number of lines returned by [`truncate_read`].
pub(crate) const DEFAULT_MAX_LINES: usize = 2000;

/// Maximum number of bytes returned by [`truncate_read`] (50 KB).
pub(crate) const DEFAULT_MAX_BYTES: usize = 50 * 1024;

// ---------------------------------------------------------------------------
// Public (crate) types
// ---------------------------------------------------------------------------

/// Describes which built-in cap was hit during truncation.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum TruncatedBy {
    Lines,
    Bytes,
}

impl fmt::Display for TruncatedBy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TruncatedBy::Lines => write!(f, "lines"),
            TruncatedBy::Bytes => write!(f, "bytes"),
        }
    }
}

// ---------------------------------------------------------------------------
// truncate_read — offset + user limit + built-in caps
// ---------------------------------------------------------------------------

/// Apply user offset, user line limit, and built-in caps in a single pass.
///
/// Splits `input` once, walks the relevant slice (after offset, capped by
/// user limit), and stops when the first limit is hit.
///
/// **Never returns partial lines.** If adding the next line would exceed the
/// byte cap, truncation stops cleanly.
///
/// # Parameters
///
/// - `input`: The full file content as a UTF-8 string.
/// - `offset`: 1-indexed line number to start from. Defaults to 1 if `None`.
/// - `user_limit`: Maximum number of lines to return. Defaults to the
///   remainder of the file after offset if `None`.
/// - `path`: Sandbox-normalized path, used to build typed error returns.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn truncate_read(
    input: &str,
    offset: Option<usize>,
    user_limit: Option<usize>,
    path: &NormalizedPath,
) -> Result<ReadResult, ReadError> {
    let all_lines: Vec<&str> = input.split('\n').collect();
    let total_lines = all_lines.len();
    let total_bytes = input.len();
    let resolved_offset = offset.unwrap_or(1);

    // Validate offset.
    if resolved_offset == 0 {
        return Err(ReadError::OffsetZero);
    }
    if resolved_offset > total_lines {
        return Err(ReadError::OffsetOutOfRange {
            offset: resolved_offset,
            total_lines,
        });
    }

    let start = resolved_offset.saturating_sub(1); // 0-indexed
    // start <= total_lines - 1 because resolved_offset <= total_lines after
    // validation above.

    // All `.expect()` calls inside this block are safe because the values
    // are bounded by small constants (line_count ≤ 2000, byte_count ≤ ~100 KB).
    #[allow(clippy::expect_used)]
    {
        let available = total_lines
            .checked_sub(start)
            .expect("start <= total_lines after offset validation");

        // Unified line budget: the smallest of user limit, tool cap, and available.
        let user_limit = user_limit.unwrap_or(available);
        let line_budget = user_limit.min(DEFAULT_MAX_LINES).min(available);

        // Which constraint sets the line budget (for status determination).
        let user_limit_is_binding =
            user_limit < available && user_limit < DEFAULT_MAX_LINES;
        let tool_cap_is_binding =
            !user_limit_is_binding && DEFAULT_MAX_LINES < available;
        let mut output = String::new();
        let mut byte_count: usize = 0;
        let mut line_count: usize = 0;

        for line in all_lines.iter().skip(start) {
            if line_count >= line_budget {
                break;
            }

            let line_bytes = line.len();

            // First line alone exceeds the byte cap.
            if line_count == 0 && line_bytes >= DEFAULT_MAX_BYTES {
                return Err(ReadError::FirstLineExceedsLimit {
                    path: path.clone(),
                    line: resolved_offset,
                    line_bytes: line_bytes as u64,
                });
            }

            // The '\n' before this line (none for the first output line).
            let separator = if line_count == 0 { 0 } else { 1 };
            // separator is 0 or 1, and line_bytes < DEFAULT_MAX_BYTES (otherwise
            // we'd have returned FirstLineExceedsLimit above), so the sum is tiny.
            let total_bytes_for_line = line_bytes
                .checked_add(separator)
                .expect("line_bytes + 1 can't overflow with sub-50KB lines");
            // byte_count is at most DEFAULT_MAX_BYTES at this point (we stop
            // before exceeding it in the check below), so the sum is at most
            // ~100 KB — well within usize range.
            let would_be = byte_count.checked_add(total_bytes_for_line).expect(
                "byte_count + line_bytes can't overflow (at most ~100 KB)",
            );

            if would_be > DEFAULT_MAX_BYTES {
                return Ok(ReadResult {
                    content: output,
                    output_lines: line_count,
                    offset: resolved_offset,
                    total_lines,
                    total_bytes,
                    status: ReadStatus::Truncated {
                        truncated_by: TruncatedBy::Bytes,
                    },
                });
            }

            // Emit the line.
            if line_count > 0 {
                output.push('\n');
            }
            output.push_str(line);
            byte_count = would_be;
            // line_count is at most line_budget (<= total_lines), which is at
            // most ~2000 — no overflow risk.
            line_count = line_count.checked_add(1).expect(
                "line_count bounded by line_budget (<=2000), can't overflow",
            );
        }

        // All lines fit within the byte cap. Determine why the loop stopped.
        let status = if user_limit_is_binding {
            // line_count <= available because line_budget <= available.
            let remaining = available
                .checked_sub(line_count)
                .expect("line_count <= available by construction");
            ReadStatus::UserLimitReached {
                remaining_lines: remaining,
            }
        } else if tool_cap_is_binding {
            ReadStatus::Truncated {
                truncated_by: TruncatedBy::Lines,
            }
        } else {
            ReadStatus::Complete
        };

        Ok(ReadResult {
            content: output,
            output_lines: line_count,
            offset: resolved_offset,
            total_lines,
            total_bytes,
            status,
        })
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------

    /// Construct a NormalizedPath for test use.
    fn tp(path_str: &str) -> NormalizedPath {
        NormalizedPath::new(path_str).unwrap()
    }

    /// Create a string with `length` ASCII bytes (all 'x').
    fn line_of(length: usize) -> String {
        "x".repeat(length)
    }

    /// Create `n` lines, each `line_len` bytes, joined by `\n`.
    fn make_content(n: usize, line_len: usize) -> String {
        let line = line_of(line_len);
        let mut lines = Vec::with_capacity(n);
        for _ in 0..n {
            lines.push(line.clone());
        }
        lines.join("\n")
    }

    // -----------------------------------------------------------------------
    // truncate_read tests
    // -----------------------------------------------------------------------

    #[test]
    fn read_no_offset_no_limit_returns_all() {
        let result =
            truncate_read("hello\nworld", None, None, &tp("/f.txt")).unwrap();
        assert_eq!(result.content, "hello\nworld");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 1);
        assert_eq!(result.total_lines, 2);
        assert_eq!(result.total_bytes, 11);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    #[test]
    fn read_empty_input_returns_one_empty_line() {
        let result = truncate_read("", None, None, &tp("/f.txt")).unwrap();
        assert_eq!(result.content, "");
        assert_eq!(result.output_lines, 1);
        assert_eq!(result.offset, 1);
        assert_eq!(result.total_lines, 1);
        assert_eq!(result.total_bytes, 0);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    // -------------------------------------------------------------------
    // Offset
    // -------------------------------------------------------------------

    #[test]
    fn read_offset_skips_lines() {
        let result =
            truncate_read("a\nb\nc\nd", Some(3), None, &tp("/f.txt")).unwrap();
        assert_eq!(result.content, "c\nd");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 3);
        assert_eq!(result.total_lines, 4);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    #[test]
    fn read_offset_beyond_file_errors() {
        let err =
            truncate_read("a\nb", Some(10), None, &tp("/f.txt")).unwrap_err();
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
    fn read_offset_zero_errors() {
        let err =
            truncate_read("a\nb", Some(0), None, &tp("/f.txt")).unwrap_err();
        match &err {
            ReadError::OffsetZero => {}
            other => panic!("expected OffsetZero, got {other}"),
        }
    }

    // -------------------------------------------------------------------
    // User limit
    // -------------------------------------------------------------------

    #[test]
    fn read_limit_stops_early() {
        let result =
            truncate_read("a\nb\nc\nd\ne", None, Some(3), &tp("/f.txt"))
                .unwrap();
        assert_eq!(result.content, "a\nb\nc");
        assert_eq!(result.output_lines, 3);
        assert_eq!(result.offset, 1);
        assert_eq!(result.total_lines, 5);
        assert_eq!(
            result.status,
            ReadStatus::UserLimitReached { remaining_lines: 2 }
        );
    }

    #[test]
    fn read_limit_exactly_available() {
        let result =
            truncate_read("a\nb\nc", None, Some(3), &tp("/f.txt")).unwrap();
        assert_eq!(result.content, "a\nb\nc");
        assert_eq!(result.output_lines, 3);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    #[test]
    fn read_limit_larger_than_file_is_noop() {
        let result =
            truncate_read("a\nb", None, Some(100), &tp("/f.txt")).unwrap();
        assert_eq!(result.content, "a\nb");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    // -------------------------------------------------------------------
    // Offset + limit combined
    // -------------------------------------------------------------------

    #[test]
    fn read_offset_and_limit() {
        let result =
            truncate_read("a\nb\nc\nd\ne", Some(2), Some(2), &tp("/f.txt"))
                .unwrap();
        assert_eq!(result.content, "b\nc");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 2);
        assert_eq!(result.total_lines, 5);
        assert_eq!(
            result.status,
            ReadStatus::UserLimitReached { remaining_lines: 2 }
        );
    }

    #[test]
    fn read_offset_and_limit_exactly_consumes_file() {
        let result =
            truncate_read("a\nb\nc\nd", Some(3), Some(2), &tp("/f.txt"))
                .unwrap();
        assert_eq!(result.content, "c\nd");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 3);
        assert_eq!(result.total_lines, 4);
        assert_eq!(result.status, ReadStatus::Complete);
    }

    // -------------------------------------------------------------------
    // Built-in line cap
    // -------------------------------------------------------------------

    #[test]
    fn read_truncated_by_line_limit() {
        let n = DEFAULT_MAX_LINES + 50;
        let content = make_content(n, 10);
        let result =
            truncate_read(&content, None, None, &tp("/f.txt")).unwrap();

        assert_eq!(result.output_lines, DEFAULT_MAX_LINES);
        assert_eq!(
            result.status,
            ReadStatus::Truncated {
                truncated_by: TruncatedBy::Lines
            }
        );
        assert_eq!(result.total_lines, n);
    }

    // -------------------------------------------------------------------
    // Built-in byte cap
    // -------------------------------------------------------------------

    #[test]
    fn read_truncated_by_byte_limit() {
        let line_len = 500;
        let n = DEFAULT_MAX_BYTES / line_len + 2;
        let content = make_content(n, line_len);
        let result =
            truncate_read(&content, None, None, &tp("/f.txt")).unwrap();

        assert_eq!(
            result.status,
            ReadStatus::Truncated {
                truncated_by: TruncatedBy::Bytes
            }
        );
        assert!(result.content.len() <= DEFAULT_MAX_BYTES);
    }

    // -------------------------------------------------------------------
    // First line exceeds limit
    // -------------------------------------------------------------------

    #[test]
    fn read_first_line_exceeds_limit() {
        let big_line = line_of(DEFAULT_MAX_BYTES + 10);
        let err =
            truncate_read(&big_line, None, None, &tp("/f.txt")).unwrap_err();

        match &err {
            ReadError::FirstLineExceedsLimit {
                line, line_bytes, ..
            } => {
                assert_eq!(*line, 1);
                assert_eq!(*line_bytes, (DEFAULT_MAX_BYTES + 10) as u64);
            }
            other => panic!("expected FirstLineExceedsLimit, got {other}"),
        }
    }

    #[test]
    fn read_first_line_exceeds_limit_with_offset() {
        let content = format!("small\n{}", line_of(DEFAULT_MAX_BYTES + 10));
        let err =
            truncate_read(&content, Some(2), None, &tp("/f.txt")).unwrap_err();

        match &err {
            ReadError::FirstLineExceedsLimit {
                line, line_bytes, ..
            } => {
                assert_eq!(*line, 2);
                assert_eq!(*line_bytes, (DEFAULT_MAX_BYTES + 10) as u64);
            }
            other => panic!("expected FirstLineExceedsLimit, got {other}"),
        }
    }

    // -------------------------------------------------------------------
    // No partial lines — byte boundary
    // -------------------------------------------------------------------

    #[test]
    fn read_no_partial_lines_at_byte_boundary() {
        let first = make_content(1, DEFAULT_MAX_BYTES - 100);
        let second = line_of(200);
        let content = format!("{first}\n{second}");
        let result =
            truncate_read(&content, None, None, &tp("/f.txt")).unwrap();

        assert_eq!(result.output_lines, 1);
        assert_eq!(
            result.status,
            ReadStatus::Truncated {
                truncated_by: TruncatedBy::Bytes
            }
        );
        assert_eq!(result.content, first);
    }
}
