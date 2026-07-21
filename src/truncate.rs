//! Truncation-aware file reading.
//!
//! Provides [`truncate_read`] for offset + user line limit + built-in cap
//! file reading in a single pass. Returns a [`TruncatedRead`] with a [`StoppedBy`]
//! that explains why processing stopped.
//!
//! The design is inspired by [pi-agent](https://github.com/earendil-works/pi).

use std::fmt;

use crate::prelude::*;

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

/// Describes why [`truncate_read`] stopped processing lines.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum StoppedBy {
    /// All available lines fit within every limit.
    Complete,
    /// The first content line alone exceeds the byte cap.
    FirstLineExceedsLimit {
        /// Byte count of that first line.
        line_bytes: u64,
    },
    /// A built-in cap (lines or bytes) was hit.
    BuiltinCaps {
        /// Which cap triggered the stop.
        which: TruncatedBy,
    },
    /// The user-specified line limit stopped before the file ended.
    UserLimit {
        /// Lines remaining after the returned content.
        remaining_lines: usize,
    },
}

/// Result of [`truncate_read`], carrying everything needed to build
/// a [`ReadResult`](crate::file_manager::ReadResult).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct TruncatedRead {
    /// Output text (possibly truncated, possibly empty).
    pub content: String,
    /// Number of lines in `content`.
    pub output_lines: usize,
    /// The 1-indexed offset that was applied.
    pub offset: usize,
    /// Total lines in the full input (before offset/truncation).
    pub total_lines: usize,
    /// Total bytes in the full input.
    pub total_bytes: usize,
    /// Why processing stopped.
    pub stopped_by: StoppedBy,
}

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
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn truncate_read(
    input: &str,
    offset: Option<usize>,
    user_limit: Option<usize>,
) -> Result<TruncatedRead> {
    let all_lines: Vec<&str> = input.split('\n').collect();
    let total_lines = all_lines.len();
    let total_bytes = input.len();
    let offset = offset.unwrap_or(1);

    // Validate offset.
    if offset == 0 {
        miette::bail!("offset must be >= 1, got 0");
    }
    if offset > total_lines {
        miette::bail!("offset {offset} exceeds file length {total_lines}");
    }

    let start = offset.saturating_sub(1); // 0-indexed
    // start <= total_lines - 1 because offset <= total_lines after validation.
    let available = total_lines.checked_sub(start).ok_or_else(|| {
        miette::miette!(
            "internal error: start {start} exceeds total_lines {total_lines}"
        )
    })?;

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
            return Ok(TruncatedRead {
                content: String::new(),
                output_lines: 0,
                offset,
                total_lines,
                total_bytes,
                stopped_by: StoppedBy::FirstLineExceedsLimit {
                    line_bytes: line_bytes as u64,
                },
            });
        }

        // The '\n' before this line (none for the first output line).
        let separator = if line_count == 0 { 0 } else { 1 };
        let total_bytes_for_line =
            line_bytes.checked_add(separator).ok_or_else(|| {
                miette::miette!(
                    "internal error: line_bytes + separator overflowed: {}",
                    line_bytes
                )
            })?;
        let would_be = byte_count
            .checked_add(total_bytes_for_line)
            .ok_or_else(|| {
                miette::miette!(
                    "internal error: byte_count + line_bytes overflowed"
                )
            })?;

        if would_be > DEFAULT_MAX_BYTES {
            return Ok(TruncatedRead {
                content: output,
                output_lines: line_count,
                offset,
                total_lines,
                total_bytes,
                stopped_by: StoppedBy::BuiltinCaps {
                    which: TruncatedBy::Bytes,
                },
            });
        }

        // Emit the line.
        if line_count > 0 {
            output.push('\n');
        }
        output.push_str(line);
        byte_count = would_be;
        // line_count is at most line_budget (<= total_lines).
        line_count = line_count.checked_add(1).ok_or_else(|| {
            miette::miette!(
                "internal error: line_count overflowed at {}",
                line_count
            )
        })?;
    }

    // All lines fit within the byte cap. Determine why the loop stopped.
    let stopped_by = if user_limit_is_binding {
        // line_count <= available because line_budget <= available.
        let remaining = available.checked_sub(line_count).ok_or_else(|| {
            miette::miette!(
                "internal error: line_count {line_count} exceeds available {available}"
            )
        })?;
        StoppedBy::UserLimit {
            remaining_lines: remaining,
        }
    } else if tool_cap_is_binding {
        StoppedBy::BuiltinCaps {
            which: TruncatedBy::Lines,
        }
    } else {
        StoppedBy::Complete
    };

    Ok(TruncatedRead {
        content: output,
        output_lines: line_count,
        offset,
        total_lines,
        total_bytes,
        stopped_by,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -------------------------------------------------------------------
    // Helper: generate a long line of given length
    // -------------------------------------------------------------------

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
        let result = truncate_read("hello\nworld", None, None).unwrap();
        assert_eq!(result.content, "hello\nworld");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 1);
        assert_eq!(result.total_lines, 2);
        assert_eq!(result.total_bytes, 11);
        assert_eq!(result.stopped_by, StoppedBy::Complete);
    }

    #[test]
    fn read_empty_input_returns_one_empty_line() {
        let result = truncate_read("", None, None).unwrap();
        assert_eq!(result.content, "");
        assert_eq!(result.output_lines, 1);
        assert_eq!(result.offset, 1);
        assert_eq!(result.total_lines, 1);
        assert_eq!(result.total_bytes, 0);
        assert_eq!(result.stopped_by, StoppedBy::Complete);
    }

    // -------------------------------------------------------------------
    // Offset
    // -------------------------------------------------------------------

    #[test]
    fn read_offset_skips_lines() {
        let result = truncate_read("a\nb\nc\nd", Some(3), None).unwrap();
        assert_eq!(result.content, "c\nd");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 3);
        assert_eq!(result.total_lines, 4);
        assert_eq!(result.stopped_by, StoppedBy::Complete);
    }

    #[test]
    fn read_offset_beyond_file_errors() {
        let err = truncate_read("a\nb", Some(10), None).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("offset 10 exceeds file length 2"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn read_offset_zero_errors() {
        let err = truncate_read("a\nb", Some(0), None).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("offset must be >= 1, got 0"),
            "unexpected error: {msg}"
        );
    }

    // -------------------------------------------------------------------
    // User limit
    // -------------------------------------------------------------------

    #[test]
    fn read_limit_stops_early() {
        let result = truncate_read("a\nb\nc\nd\ne", None, Some(3)).unwrap();
        assert_eq!(result.content, "a\nb\nc");
        assert_eq!(result.output_lines, 3);
        assert_eq!(result.offset, 1);
        assert_eq!(result.total_lines, 5);
        assert_eq!(
            result.stopped_by,
            StoppedBy::UserLimit { remaining_lines: 2 }
        );
    }

    #[test]
    fn read_limit_exactly_available() {
        let result = truncate_read("a\nb\nc", None, Some(3)).unwrap();
        assert_eq!(result.content, "a\nb\nc");
        assert_eq!(result.output_lines, 3);
        assert_eq!(result.stopped_by, StoppedBy::Complete);
    }

    #[test]
    fn read_limit_larger_than_file_is_noop() {
        let result = truncate_read("a\nb", None, Some(100)).unwrap();
        assert_eq!(result.content, "a\nb");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.stopped_by, StoppedBy::Complete);
    }

    // -------------------------------------------------------------------
    // Offset + limit combined
    // -------------------------------------------------------------------

    #[test]
    fn read_offset_and_limit() {
        let result = truncate_read("a\nb\nc\nd\ne", Some(2), Some(2)).unwrap();
        assert_eq!(result.content, "b\nc");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 2);
        assert_eq!(result.total_lines, 5);
        assert_eq!(
            result.stopped_by,
            StoppedBy::UserLimit { remaining_lines: 2 }
        );
    }

    #[test]
    fn read_offset_and_limit_exactly_consumes_file() {
        let result = truncate_read("a\nb\nc\nd", Some(3), Some(2)).unwrap();
        assert_eq!(result.content, "c\nd");
        assert_eq!(result.output_lines, 2);
        assert_eq!(result.offset, 3);
        assert_eq!(result.total_lines, 4);
        assert_eq!(result.stopped_by, StoppedBy::Complete);
    }

    // -------------------------------------------------------------------
    // Built-in line cap
    // -------------------------------------------------------------------

    #[test]
    fn read_truncated_by_line_limit() {
        let n = DEFAULT_MAX_LINES + 50;
        let content = make_content(n, 10);
        let result = truncate_read(&content, None, None).unwrap();

        assert_eq!(result.output_lines, DEFAULT_MAX_LINES);
        assert_eq!(
            result.stopped_by,
            StoppedBy::BuiltinCaps {
                which: TruncatedBy::Lines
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
        let result = truncate_read(&content, None, None).unwrap();

        assert_eq!(
            result.stopped_by,
            StoppedBy::BuiltinCaps {
                which: TruncatedBy::Bytes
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
        let result = truncate_read(&big_line, None, None).unwrap();

        assert!(result.content.is_empty());
        assert_eq!(result.output_lines, 0);
        assert_eq!(
            result.stopped_by,
            StoppedBy::FirstLineExceedsLimit {
                line_bytes: (DEFAULT_MAX_BYTES + 10) as u64
            }
        );
        assert_eq!(result.total_lines, 1);
    }

    #[test]
    fn read_first_line_exceeds_limit_with_offset() {
        let content = format!("small\n{}", line_of(DEFAULT_MAX_BYTES + 10));
        let result = truncate_read(&content, Some(2), None).unwrap();

        assert!(result.content.is_empty());
        assert_eq!(result.output_lines, 0);
        assert_eq!(
            result.stopped_by,
            StoppedBy::FirstLineExceedsLimit {
                line_bytes: (DEFAULT_MAX_BYTES + 10) as u64
            }
        );
        assert_eq!(result.offset, 2);
    }

    // -------------------------------------------------------------------
    // No partial lines — byte boundary
    // -------------------------------------------------------------------

    #[test]
    fn read_no_partial_lines_at_byte_boundary() {
        let first = make_content(1, DEFAULT_MAX_BYTES - 100);
        let second = line_of(200);
        let content = format!("{first}\n{second}");
        let result = truncate_read(&content, None, None).unwrap();

        assert_eq!(result.output_lines, 1);
        assert_eq!(
            result.stopped_by,
            StoppedBy::BuiltinCaps {
                which: TruncatedBy::Bytes
            }
        );
        assert_eq!(result.content, first);
    }
}
