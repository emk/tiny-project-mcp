# File Manager — Read, Write, Edit

> **Status:** Implemented. Clarifications:
> - Phase order: truncate.rs, then file_manager.rs, then Display impls, then wire-up.
> - `NormalizedPath` is a poka-yoke: callers must normalize before calling.
> - Return types are raw data structs with `Display` impls for MCP formatting.
> - `FirstLineExceedsLimit` is a [`ReadError`] variant, *not* a [`ReadResult`] variant.
> - Tests follow `MemoryManager` pattern; edit failure cases added.

## Implementation order (phased)

We work in phases, committing after each one, to stay within 128k context:

1. **Phase 1 — `truncate.rs`:** Head truncation utility with tests. No `FileManager` yet.
2. **Phase 2 — `file_manager.rs`:** `read`, `write`, `edit` with tests (including edit failure cases).
3. **Phase 3 — Display impls:** Add `Display` impls to `ReadResult`, `WriteResult`, and `EditResult` for MCP message formatting.
4. **Phase 4 — Wire up:** Expose via `ProjectManager::file_manager()`.

This document records the design for `FileManager`, a struct that provides
`read`, `write`, and `edit` operations on files inside a project's sandbox
directory. It follows the same pattern as [`MemoryManager`](../src/memories.rs).

The design is closely inspired by [pi-agent](https://github.com/earendil-works/pi) —
a minimalist coding agent whose tool set and prompt template we are following.
Pi-agent gets measurably better results from local models than agents with
larger prompts and more tools, thanks to its ultra-terse ~1k token system
prompt and its reliance on the model's existing command-line knowledge.

(This plan was generated with access to the pi source code, but the
implementation will be handled by a separate agent without access to the
source code, just this plan.)

---

## 1. FileManager struct

Lives in its own module: `src/file_manager.rs`.

```rust
/// Manages file read/write/edit for a single project.
///
/// Operates directly on the host filesystem at `project_dir`,
/// **not** through the VFS layer. This is safe because
/// [`DirectoryVfs`](crate::vfs::DirectoryVfs) maps to the same
/// files — host-side tools and sandbox commands (via `bash`) see
/// the same data.
pub struct FileManager {
    /// Canonicalized project root directory.
    root: PathBuf,
}
```

### Construction

```rust
impl FileManager {
    /// Create a FileManager rooted at `project_dir`.
    ///
    /// The directory must already exist (it is created by
    /// `ProjectManager::create_or_load_project`).
    pub fn new(project_dir: &Path) -> Result<Self>;
}
```

**Path normalisation — caller must provide `NormalizedPath`:**

All public methods accept a `NormalizedPath` (from `crate::vfs::normalized_paths`),
joined to `root` via `normalized.real_path(&self.root)`.

This is a deliberate **poka-yoke** device: callers must normalize before calling.
`NormalizedPath::new(raw)` returns `VfsResult`, so callers handle the error
explicitly at the boundary. `FileManager` never touches a raw string path.
(The same pattern as `SafeName` in `MemoryManager` — the caller validates
before our code sees the value.)

### Public API

```rust
impl FileManager {
    /// Read a file, returning text content.
    /// Images are out of scope for v1 — see §Skipped for v1.
    pub fn read(
        &self,
        path: &NormalizedPath,
        offset: Option<usize>,   // 1-indexed line number
        limit: Option<usize>,    // Max lines to return
    ) -> Result<ReadResult>;

    /// Write content to a file (creates parent directories, overwrites
    /// existing). Returns bytes written.
    pub fn write(
        &self,
        path: &NormalizedPath,
        content: &str,
    ) -> Result<WriteResult>;

    /// Edit a file with exact-text replacements. Each oldText must
    /// appear exactly once. Multiple disjoint edits per call are
    /// supported. See §Error messages for exact error formats.
    pub fn edit(
        &self,
        path: &NormalizedPath,
        edits: &[Edit],
    ) -> Result<EditResult>;
}
```

### Return types are raw data structs

FileManager methods return **raw information** needed to format output
text, **not** pre-formatted strings. The result structs carry the data
needed for message formatting; each has a `Display` impl that produces
the agent-facing message (see §Expected output messages).

This keeps FileManager testable and the message formatting logic
co-located with the types that carry the data, while letting callers
work with structured data when they need it.

```rust
pub struct ReadResult {
    /// Truncated text content (raw lines joined with \n, or empty
    /// in the first-line-exceeds-limit case).
    pub content: String,
    /// Total lines in the full file (before offset/truncation).
    pub total_lines: usize,
    /// Total bytes in the full file.
    pub total_bytes: usize,
    /// The 1-indexed offset from the request (default 1).
    pub offset: usize,
    /// Number of lines in `content` (= output line count).
    pub output_lines: usize,
    /// Describes why `read` stopped reading.
    pub status: ReadStatus,
}

pub enum ReadStatus {
    /// Everything fits — content contains all requested/available
    /// lines and none were truncated.
    Complete,
    /// The built-in truncation cap (2000 lines / 50 KB) was hit.
    Truncated { truncated_by: TruncatedBy },
    /// A user-specified `limit` stopped before the end of the file.
    UserLimitReached { remaining_lines: usize },
}

pub enum TruncatedBy {
    Lines,
    Bytes,
}

pub struct WriteResult {
    pub bytes_written: usize,
    pub path: String,
}

pub struct EditResult {
    /// Number of replacements applied.
    pub patches_applied: usize,
    /// The normalized path that was edited.
    pub path: NormalizedPath,
}

pub struct Edit {
    pub old_text: String,
    pub new_text: String,
}
```

### Expected output messages (from `Display` impls)

Pi-agent returns to the model the minimal text below — no extra
preamble, no line numbers, no diff, just content + continuation
guidance when needed. Confirmed by actually reading a file under
pi-agent — the output is raw file content, no per-line prefixes.

Agent-facing output messages are reproduced verbatim because they
are (or will be) present in public training data that will find its
way into future agents, and because they're part of the agent-facing
interface.

**`read` — four message variants (from `ReadResult::Display`):**

| Variant | Message |
|---|---|
| `Complete` | `{content}` (bare text, no suffix) |
| `Truncated { Lines }` | `{content}\n\n[Showing lines {start}-{end} of {total}. Use offset={next} to continue.]` |
| `Truncated { Bytes }` | `{content}\n\n[Showing lines {start}-{end} of {total} (50KB limit). Use offset={next} to continue.]` |
| `UserLimitReached` | `{content}\n\n[{remaining} more lines in file. Use offset={next} to continue.]` |

The `FirstLineExceedsLimit` case is not a `ReadStatus` — it is an
**error** variant on [`ReadError`] and its `Display` message is:

```
[Line {line} is {size}, exceeds 50KB limit. Use bash: ...]
```

(Exact format in `src/files/mod.rs`; the bash command may vary by
platform.)

**`write` (from `WriteResult::Display`):** `Successfully wrote {n} bytes to {path}`

**`edit` (from `EditResult::Display`):** `Successfully replaced {n} block(s) in {path}.`

No diff or patch is sent to the LLM — those are TUI-only metadata.

### Exposed via ProjectManager

```rust
impl ProjectManager {
    pub fn file_manager(&self, project: &SafeName) -> Result<FileManager>;
}
```

---

## 2. Truncation behaviour

Inspired by pi-agent's [`truncate.ts`](/packages/agent/src/harness/utils/truncate.ts)
and copied in the coding-agent package at
`packages/coding-agent/src/core/tools/truncate.ts`.

### Limits

| Constant | Value |
|---|---|
| `DEFAULT_MAX_LINES` | 2000 |
| `DEFAULT_MAX_BYTES` | 50 KB (50 × 1024) |

Whichever limit is hit first wins. The cap applies to the **output**,
after any user-specified `offset`/`limit`.

### TruncationResult (internal to truncate.rs)

The truncation utility used by `FileManager::read` (and later `bash`)
returns only the fields needed to decide which message variant applies.
The `ReadStatus` enum above carries these outward; the intermediate
struct stays internal.

```rust
pub(crate) struct TruncationResult {
    pub content: String,              // The (possibly truncated) text
    pub truncated: bool,              // Whether a built-in cap was hit
    pub truncated_by: TruncatedBy,    // Which cap (lines or bytes)
    pub output_lines: usize,          // Lines in content
    pub first_line_exceeds_limit: bool,
}

pub(crate) enum TruncatedBy {
    Lines,
    Bytes,
}
```

Fields **not** replicated from pi-agent's `TruncationResult` because
they're unused in message formatting:
- `totalLines` / `totalBytes` (read from the original file, not the
  truncated result)
- `outputBytes` (not needed for any agent-facing message)
- `lastLinePartial` (tail-truncation edge case, unused by read)
- `maxLines` / `maxBytes` (message formatting uses the constants,
  not the result fields)

### Head truncation (for `read`)

Never returns partial lines. If adding the next line would exceed the
byte limit, truncation stops and reports `TruncatedBy::Bytes`.

**Special case — first line alone exceeds 50 KB:** Return empty content
and set `first_line_exceeds_limit = true`.

### Implementation location

The truncation logic lives in `src/truncate.rs`, its own module, so it
can be shared between `read` and `bash` (which may later use tail
truncation).

### Tests required

Cover head truncation thoroughly:
- Short content passes through unchanged.
- Truncation by line limit (2000 lines).
- Truncation by byte limit (50 KB).
- Whichever limit is hit first wins.
- First line alone exceeds 50 KB → empty output, `first_line_exceeds_limit`.
- No partial lines: exactly hits the byte limit boundary.
- User-specified `limit` < available lines.
- `offset` shifts the start point; truncation applies after offset.
- Combined `offset` + `limit`.

---

## 3. Edit algorithm

Inspired by pi-agent's `edit.ts` and `edit-diff.ts` at
`packages/coding-agent/src/core/tools/`.

### Normalization steps (applied before matching)

1. **Line-ending normalisation:** Convert all `\r\n` and `\r` to `\n`
   in both the file content and each `edit.oldText`/`edit.newText`.
   This prevents CRLF mismatches between what the model generates and
   what the file contains.

2. **No BOM stripping for v1** — see §Skipped for v1.

3. **No fuzzy matching for v1** — see §Skipped for v1.

### Validation (applied in order)

For each edit `i`:

1. **Empty oldText check:** If `old_text.is_empty()`, error with:
   - Single edit: `"oldText must not be empty in {path}."`
   - Multiple edits: `"edits[{i}].oldText must not be empty in {path}."`

2. **Existence check:** Find `old_text` (after LF-normalisation) in the
   file content. If not found:
   - Single edit: `"Could not find the exact text in {path}. The old text must match exactly including all whitespace and newlines."`
   - Multiple edits: `"Could not find edits[{i}] in {path}. The oldText must match exactly including all whitespace and newlines."`

3. **Uniqueness check:** Count occurrences. If > 1:
   - Single edit: `"Found {n} occurrences of the text in {path}. The text must be unique. Please provide more context to make it unique."`
   - Multiple edits: `"Found {n} occurrences of edits[{i}] in {path}. Each oldText must be unique. Please provide more context to make it unique."`

4. **Overlap check:** Sort matched edits by position, then verify
   `prev.match_index + prev.match_length <= current.match_index`.
   If overlap:
   - `"edits[{i}] and edits[{j}] overlap in {path}. Merge them into one edit or target disjoint regions."`

5. **No-change check:** After applying all replacements, if the result
   is identical to the original:
   - Single edit: `"No changes made to {path}. The replacement produced identical content. This might indicate an issue with special characters or the text not existing as expected."`
   - Multiple edits: `"No changes made to {path}. The replacements produced identical content."`

### Application

Edits are applied in reverse order (right-to-left by match index) so
that earlier offsets remain valid after later replacements. Since
overlaps are already rejected, this is clean.

### Return value

Return number of patches applied. Future: also return a diff/patch
string for the MCP result (e.g. the `diff` and `patch` fields from
pi-agent's `EditToolDetails`). Not yet.

---

## 4. Write behaviour

1. Create parent directories with `std::fs::create_dir_all`.
2. Write file with `std::fs::write` (overwrites if exists, creates if not).
3. Return `WriteResult { bytes_written, path }`.
   Display produces: `Successfully wrote {n} bytes to {path}`

## 5. Tests (file_manager.rs)

Follow the `MemoryManager` pattern:
- `setup_manager()` helper returning `(FileManager, TempDir)`.
- `normalized(path: &str)` helper for constructing `NormalizedPath` in tests.

### read tests

- Normal file read returns full content with `Complete` status.
- Offset shifts start; limit caps lines.
- Empty file returns empty content with `Complete`.
- Nonexistent file → error.
- File with first line exceeding 50 KB.
- Truncation by line/byte limits.
- Binary file (non-UTF-8) → appropriate error.

### write tests

- Write creates file with correct content.
- Write creates parent directories automatically.
- Write overwrites existing file.
- Write returns correct `bytes_written`.

### edit tests — success cases

- Single edit replaces text.
- Multiple disjoint edits applied in one call.
- Edits with CRLF in file content (LF-normalisation).

### edit tests — failure cases (critical for a good model experience)

Each of these must produce the exact error message from §Validation:

- **Empty oldText** (single): error message includes "oldText must not be empty".
- **Empty oldText** (multiple): error message includes "edits[{i}].oldText must not be empty".
- **Text not found** (single): error message includes "Could not find the exact text".
- **Text not found** (multiple): error message includes "Could not find edits[{i}]".
- **Non-unique text** (single): error message includes "Found {n} occurrences".
- **Non-unique text** (multiple): error message includes "occurrences of edits[{i}]".
- **Overlapping edits**: error message includes "overlap in {path}".
- **No changes** (single): error message includes "produced identical content".
- **No changes** (multiple): error message includes "produced identical content".

---

## 6. Skipped for v1 (documented for later)

These are explicitly out of scope for the initial implementation. They
should be added in later iterations.

### Image support in `read`

Pi-agent's `read` supports images (jpg, png, gif, webp, bmp) and sends
them as MCP `ImageContent` attachments. This requires:
- MIME-type detection from file extension
- Binary read for image files vs UTF-8 read for text
- MCP protocol support for `ImageContent`
- Optional image resizing (pi-agent has `autoResizeImages`)

Not needed initially because the sandbox has no image creation tools
at runtime.

### Fuzzy matching in `edit`

Pi-agent's `edit` tries a fuzzy match when exact match fails:
- Strips trailing whitespace from each line
- Normalises Unicode smart quotes (`'` `"` `«` `»`) to ASCII equivalents
- Normalises dashes (en-dash, em-dash, etc.) to ASCII hyphen `-`
- Normalises Unicode spaces (NBSP, thin space, etc.) to regular space

When fuzzy matching is used, replacements are computed in normalised
space and then overlaid onto the original content, preserving
unchanged line blocks in their original byte form.

For v1 we only do exact string matching after LF-normalisation.

### BOM stripping in `edit`

Pi-agent strips a UTF-8 BOM (`\uFEFF`) before matching, because the
model won't include an invisible BOM in `oldText`. The BOM is
prepended to the output after replacements.

For v1, files with BOM will simply fail the exact match — the model
will need to use `bash` with `sed` to edit them. This is acceptable
for now.

### Tail truncation for `bash`

Pi-agent's `bash` uses `truncateTail` (keep last N lines/bytes) to
show errors at the end of command output. This is a separate function
from `truncateHead` and should be added when `bash` output is wired
up (already partially done via `tinysandbox::ExecResult`).

Tail truncation may return a partial last line if the last line alone
exceeds the byte limit, appending just the tail of that line.

We may not really need this urgently, because the sandbox will only
be working with small things written by the LLM, not with compilers,
etc.

---

## 7. Attribution

The design of `read`, `write`, and `edit` tools — including truncation
limits, error message format, and edit validation — is directly
inspired by [pi-agent](https://github.com/earendil-works/pi),
specifically the `packages/coding-agent/src/core/tools/` module.

The header comment on the `FileManager` module and the key constant
declarations should include:

```rust
//! File read/write/edit operations.
//!
//! Design inspired by [pi-agent](https://github.com/earendil-works/pi),
//! specifically the `packages/coding-agent/src/core/tools/` module.
//!
//! Pi-agent is copyright (c) 2025 Mario Zechner and licensed under
//! the MIT License.
```

---

## 8. Open questions

- For `write`, should we accept binary content? (Not needed for v1, but
  pi-agent's `write` is string-only too.)
