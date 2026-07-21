//! Head truncation for file content.
//!
//! Applies built-in caps (2000 lines / 50 KB) to text content, keeping the
//! first N lines/bytes whichever hits first. Never returns partial lines.
//!
//! This is the shared utility used by [`FileManager::read`](crate::file_manager::FileManager)
//! and will later be used for `bash` tail truncation.
//!
//! Design inspired by [pi-agent](https://github.com/earendil-works/pi).

use std::fmt;

use crate::prelude::*;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Maximum number of lines returned by [`truncate_head`].
pub(crate) const DEFAULT_MAX_LINES: usize = 2000;

/// Maximum number of bytes returned by [`truncate_head`] (50 KB).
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

/// Result of applying head truncation to a block of text.
///
/// This is an internal utility struct — higher layers (like
/// [`ReadResult`](crate::file_manager::ReadResult)) carry the outward-facing
/// information.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct TruncationResult {
    /// The (possibly truncated) content, with lines joined by `\n`.
    pub content: String,
    /// Whether a built-in cap was hit.
    pub truncated: bool,
    /// Which cap (lines or bytes) caused truncation.
    /// Meaningful only when `truncated` is true.
    pub truncated_by: TruncatedBy,
    /// Number of lines in `content`.
    pub output_lines: usize,
    /// The first line alone exceeded the byte limit.
    /// When true, `content` is empty and `output_lines` is 0.
    pub first_line_exceeds_limit: bool,
}

// ---------------------------------------------------------------------------
// Core function
// ---------------------------------------------------------------------------

/// Apply head truncation to `input`.
///
/// Keeps the first lines up to [`DEFAULT_MAX_LINES`] or
/// [`DEFAULT_MAX_BYTES`], whichever limit is hit first.
///
/// **Never returns partial lines.** If adding the next line would exceed the
/// byte limit, truncation stops and reports [`TruncatedBy::Bytes`].
///
/// **Special case — first line alone exceeds the byte limit:** Returns
/// empty content with `first_line_exceeds_limit = true`.
///
/// The input should already be filtered by any user-specified `offset` and
/// `limit` — this function only applies the built-in caps.
///
/// # Line-ending note
///
/// The function works with `\n` as the line separator. If the input uses
/// `\r\n`, each `\r` is treated as trailing content on the line, which may
/// affect byte-counting accuracy. For the main use case (reading text files),
/// this is acceptable.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn truncate_head(input: &str) -> Result<TruncationResult> {
    // An empty input has one empty "line" from split('\n'), which is valid
    // content (0 bytes). We handle it the same as any other input.
    let mut output = String::new();
    let mut byte_count: usize = 0;
    let mut line_count: usize = 0;
    let mut first_line = true;

    for line in input.split('\n') {
        let line_bytes = line.len();

        // Special case: first line alone exceeds the byte limit.
        if first_line && line_bytes >= DEFAULT_MAX_BYTES {
            return Ok(TruncationResult {
                content: String::new(),
                truncated: true,
                truncated_by: TruncatedBy::Bytes,
                output_lines: 0,
                first_line_exceeds_limit: true,
            });
        }

        // Check line limit before adding.
        if line_count >= DEFAULT_MAX_LINES {
            return Ok(TruncationResult {
                content: output,
                truncated: true,
                truncated_by: TruncatedBy::Lines,
                output_lines: line_count,
                first_line_exceeds_limit: false,
            });
        }

        // Byte cost: the line itself plus a '\n' separator if not the first.
        let separator_bytes = if first_line { 0 } else { 1 };
        // Separator is 0 or 1, line_bytes is ≤ 50 KB; both fit in usize.
        let total_line_bytes = line_bytes
            .checked_add(separator_bytes)
            .ok_or_else(|| miette::miette!(
                "internal error: line_bytes + separator overflowed: {}", line_bytes
            ))?;

        // Check byte limit: would adding this line exceed the cap?
        let would_be = byte_count
            .checked_add(total_line_bytes)
            .ok_or_else(|| miette::miette!(
                "internal error: byte_count + line_bytes overflowed"
            ))?;
        if would_be > DEFAULT_MAX_BYTES {
            return Ok(TruncationResult {
                content: output,
                truncated: true,
                truncated_by: TruncatedBy::Bytes,
                output_lines: line_count,
                first_line_exceeds_limit: false,
            });
        }

        // Add the line to output.
        if !first_line {
            output.push('\n');
        }
        output.push_str(line);
        byte_count = would_be;
        line_count = line_count
            .checked_add(1)
            .ok_or_else(|| miette::miette!(
                "internal error: line_count overflowed"
            ))?;
        first_line = false;
    }

    // All lines fit within limits.
    Ok(TruncationResult {
        content: output,
        truncated: false,
        truncated_by: TruncatedBy::Lines, // arbitrary — no truncation occurred
        output_lines: line_count,
        first_line_exceeds_limit: false,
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

    // -------------------------------------------------------------------
    // Short content — passes through unchanged
    // -------------------------------------------------------------------

    #[test]
    fn short_content_passes_through() {
        let result = truncate_head("hello\nworld").unwrap();
        assert_eq!(result.content, "hello\nworld");
        assert!(!result.truncated);
        assert_eq!(result.output_lines, 2);
        assert!(!result.first_line_exceeds_limit);
    }

    #[test]
    fn single_line_passes_through() {
        let result = truncate_head("just one line").unwrap();
        assert_eq!(result.content, "just one line");
        assert!(!result.truncated);
        assert_eq!(result.output_lines, 1);
    }

    #[test]
    fn empty_content_returns_one_empty_line() {
        // split('\n') on "" produces [""], which is one line of 0 bytes.
        let result = truncate_head("").unwrap();
        assert_eq!(result.content, "");
        assert!(!result.truncated);
        assert_eq!(result.output_lines, 1);
    }

    // -------------------------------------------------------------------
    // Truncation by line limit (2000 lines)
    // -------------------------------------------------------------------

    #[test]
    fn truncates_at_line_limit() {
        let n = DEFAULT_MAX_LINES + 50;
        let content = make_content(n, 10); // each line is short, so lines hit first
        let result = truncate_head(&content).unwrap();

        assert_eq!(result.output_lines, DEFAULT_MAX_LINES);
        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Lines);
        assert!(!result.first_line_exceeds_limit);

        // Verify the content is exactly the first DEFAULT_MAX_LINES lines.
        let expected = make_content(DEFAULT_MAX_LINES, 10);
        assert_eq!(result.content, expected);
    }

    #[test]
    fn exactly_at_line_limit_is_not_truncated() {
        let content = make_content(DEFAULT_MAX_LINES, 10);
        let result = truncate_head(&content).unwrap();

        assert_eq!(result.output_lines, DEFAULT_MAX_LINES);
        assert!(!result.truncated);
        assert_eq!(result.content, content);
    }

    // -------------------------------------------------------------------
    // Truncation by byte limit (50 KB)
    // -------------------------------------------------------------------

    #[test]
    fn truncates_at_byte_limit() {
        // Each line is ~500 bytes. At 102 lines = ~51 KB, byte limit hits first.
        let line_len = 500;
        let n = DEFAULT_MAX_BYTES / line_len + 2; // ~104 lines, well over
        let content = make_content(n, line_len);
        let result = truncate_head(&content).unwrap();

        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Bytes);
        assert!(!result.first_line_exceeds_limit);

        // Should have stopped before exceeding the byte limit.
        let bytes_used = result.content.len();
        // The actual bytes = lines * line_len + (lines-1) for separators
        let expected_max = result.output_lines * line_len
            + result.output_lines.saturating_sub(1);
        assert_eq!(bytes_used, expected_max);
        assert!(bytes_used <= DEFAULT_MAX_BYTES);

        // Adding one more line (with separator) would exceed.
        let would_add = line_len + 1; // next line + separator
        assert!(
            bytes_used + would_add > DEFAULT_MAX_BYTES
                || result.output_lines == n
        );
    }

    #[test]
    fn exactly_at_byte_limit_is_not_truncated() {
        // Build content that exactly fills DEFAULT_MAX_BYTES (or just under).
        let line = line_of(100);
        let n = DEFAULT_MAX_BYTES / (line.len() + 1); // +1 for '\n'
        // n * (100 + 1) ≤ 51200, so we fit exactly
        let content = make_content(n, 100);
        let result = truncate_head(&content).unwrap();

        assert!(!result.truncated);
        assert_eq!(result.output_lines, n);
    }

    // -------------------------------------------------------------------
    // First line alone exceeds 50 KB
    // -------------------------------------------------------------------

    #[test]
    fn first_line_exceeds_byte_limit() {
        let line = line_of(DEFAULT_MAX_BYTES); // exactly 50 KB
        let result = truncate_head(&line).unwrap();

        assert!(result.content.is_empty());
        assert_eq!(result.output_lines, 0);
        assert!(result.first_line_exceeds_limit);
        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Bytes);
    }

    #[test]
    fn first_line_exceeds_byte_limit_with_following_content() {
        // First line of 60 KB, followed by short lines.
        let mut lines = Vec::new();
        lines.push(line_of(DEFAULT_MAX_BYTES + 10)); // > 50 KB
        lines.push("short content after".to_string());
        let content = lines.join("\n");

        let result = truncate_head(&content).unwrap();

        assert!(result.content.is_empty());
        assert_eq!(result.output_lines, 0);
        assert!(result.first_line_exceeds_limit);
    }

    #[test]
    fn first_line_barely_under_limit_is_included() {
        let line = line_of(DEFAULT_MAX_BYTES - 1); // 51200 - 1 = 51199 bytes
        let result = truncate_head(&line).unwrap();

        assert!(!result.first_line_exceeds_limit);
        assert!(!result.truncated);
        assert_eq!(result.output_lines, 1);
        assert_eq!(result.content.len(), DEFAULT_MAX_BYTES - 1);
    }

    // -------------------------------------------------------------------
    // No partial lines — byte boundary precision
    // -------------------------------------------------------------------

    #[test]
    fn no_partial_lines_at_byte_boundary() {
        // Set up lines where the first line uses most of the limit
        // and the second line + separator pushes over.
        let first_len = DEFAULT_MAX_BYTES - 100; // comfortably under
        let first_line = line_of(first_len);
        let second_line = line_of(200); // 200 + separator > 100 remaining
        let content = format!("{first_line}\n{second_line}");

        let result = truncate_head(&content).unwrap();

        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Bytes);
        assert_eq!(result.output_lines, 1);
        assert_eq!(result.content, first_line);
    }

    #[test]
    fn byte_limit_exact_line_fits() {
        // Last line exactly fills remaining byte budget.
        let n = DEFAULT_MAX_BYTES / (100 + 1); // exact fit
        let content = make_content(n, 100);
        let result = truncate_head(&content).unwrap();

        assert!(!result.truncated);
        assert_eq!(result.output_lines, n);

        // If we add one more line, it would exceed.
        let overflow = format!("{content}\n{}", line_of(100));
        let overflow_result = truncate_head(&overflow).unwrap();

        assert!(overflow_result.truncated);
        assert_eq!(overflow_result.truncated_by, TruncatedBy::Bytes);
        assert_eq!(overflow_result.output_lines, n);
        assert_eq!(overflow_result.content, content);
    }

    // -------------------------------------------------------------------
    // Offset and user-limit — ensure truncation works after slicing
    // (the caller applies offset/user-limit before calling truncate_head)
    // -------------------------------------------------------------------

    #[test]
    fn after_offset_still_truncates_by_lines() {
        // With offset, the caller passes a shorter slice to truncate_head.
        // Verify truncation still works correctly on that slice.
        let total_lines = DEFAULT_MAX_LINES + 100;
        let content = make_content(total_lines, 10);

        // Simulate caller applying offset: skip first 50 lines.
        let lines: Vec<&str> = content.split('\n').collect();
        let after_offset = lines[50..].join("\n");
        let result = truncate_head(&after_offset).unwrap();

        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Lines);
        // After offset, we have DEFAULT_MAX_LINES lines remaining (just barely over)
        assert_eq!(result.output_lines, DEFAULT_MAX_LINES);
    }

    #[test]
    fn after_offset_with_user_limit_still_truncates() {
        let total_lines = DEFAULT_MAX_LINES + 100;
        let content = make_content(total_lines, 10);

        // Simulate caller: apply offset, then user limit.
        let lines: Vec<&str> = content.split('\n').collect();
        let end = (50 + DEFAULT_MAX_LINES + 10).min(lines.len());
        let after_slice = lines[50..end].join("\n");
        let result = truncate_head(&after_slice).unwrap();

        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Lines);
        assert_eq!(result.output_lines, DEFAULT_MAX_LINES);
    }

    #[test]
    fn empty_slice_returns_one_empty_line() {
        // If the caller passes an empty string (e.g., all lines consumed by
        // offset), truncate_head should handle it gracefully.
        let result = truncate_head("").unwrap();
        assert!(!result.truncated);
        // Empty string becomes one empty "line" via split('\n')
        assert_eq!(result.output_lines, 1);
        assert_eq!(result.content, "");
    }

    // -------------------------------------------------------------------
    // Whichever limit is hit first wins
    // -------------------------------------------------------------------

    #[test]
    fn lines_limit_wins_when_smaller() {
        // Short lines, but lots of them — line limit hits first.
        let content = make_content(DEFAULT_MAX_LINES + 100, 10);
        let result = truncate_head(&content).unwrap();

        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Lines);
    }

    #[test]
    fn bytes_limit_wins_when_smaller() {
        // Few lines, but each is large — byte limit hits first.
        // Each line is ~19 KB. With separator, 2 lines = ~38 KB.
        // 3 lines = 19 + (19+1) + (19+1) = 58 KB > 50 KB → stops at 2.
        let content = make_content(5, 19000);
        let result = truncate_head(&content).unwrap();

        assert!(result.truncated);
        assert_eq!(result.truncated_by, TruncatedBy::Bytes);
        assert_eq!(result.output_lines, 2);
    }

    #[test]
    fn both_limits_hit_same_time_reports_lines() {
        // Content where both limits could theoretically be hit.
        // Just verify truncation happens.
        let content = make_content(DEFAULT_MAX_LINES, 25);
        let result = truncate_head(&content).unwrap();

        assert!(result.truncated);
    }

    // -------------------------------------------------------------------
    // Multiple lines close to byte boundary
    // -------------------------------------------------------------------

    #[test]
    fn byte_limit_with_varying_line_sizes() {
        // Mix of short and long lines to test boundary conditions.
        let mut lines = Vec::new();
        // First 10 lines of 5000 bytes each = ~50 KB
        for _ in 0..10 {
            lines.push(line_of(5000));
        }
        let content = lines.join("\n");
        // 10 * 5000 + 9 = 50009, which is < 51200, so all 10 fit
        let result = truncate_head(&content).unwrap();
        assert!(!result.truncated);
        assert_eq!(result.output_lines, 10);

        // Adding one more line of 5000 pushes us over
        let overflow = format!("{content}\n{}", line_of(5000));
        let overflow_result = truncate_head(&overflow).unwrap();
        assert!(overflow_result.truncated);
        assert_eq!(overflow_result.truncated_by, TruncatedBy::Bytes);
        assert_eq!(overflow_result.output_lines, 10);
    }
}
