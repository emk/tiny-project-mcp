# MCP Server v1 — Implementation Plan

> **Status:** Draft

This document records design decisions and maps each MCP tool to the
internal APIs it needs.

---

## Background references

These contain useful context, but in case of conflict, we _probably_
prefer the current file's design. Check with the user when in doubt.

- [MCP API](../docs/MCP_API.md): MCP API sketch with sample guidance from pi-agent.
- [`rmcp` basics](../docs/rmcp-basics/md): The basics of RMCP.
- [Server architecture](./server-architecture): Earlier plan on how we would put this together. Contains details missing from here.

---

## File layout

```
src/mcp/
  server.rs    — Axum server setup, auth middleware, config loading
  tools.rs     — Tool handler struct + #[tool]-annotated methods
```

`src/main.rs` adds `mod mcp;` (one new module, not two — `mcp/{server,tools}.rs`
are child modules under `src/mcp/mod.rs`).

---

## Architecture (per-call, fully stateless)

Every tool call follows the same sequence:

```
1. HTTP Basic Auth → UserManager::verify_user       (auth middleware)
2. session_token   → base64 decode → SafeName       (SessionToken::try_from)
3. ProjectManager (state_dir + auth user)            (ProjectManager::new)
4. ProjectManager::create_or_load_project            (ensures dir exists)
5. Sandbox / FileManager / MemoryManager             (per-call, no caching)
6. Call internal API, format result
```

All state lives on disk. No session stores, no handler-per-session
factories.

---

## Design decisions

1. **Bare tool names** — `read`, `bash`, `edit`, `write`, `write_memory`,
   `read_memory`, `list_memories`, `list_projects`, `create_or_load_project`.
   No `project_` prefix for v1.

2. **Output format** — pi-agent style:
   - Success: bare text (no decoration).
   - Error: `[{error_message}]` (brackets).
   - `create_or_load_project` returns a formatted text block (project
     prompt, file list, memory summaries, session token) that reads like
     natural-language instructions — not structured JSON.
     - This will require further refinement, pulling in tool guidance from
       pi-agent (see MCP_API.md), and providing similar ultra-short guidance
       for our memory tools and the actual CLI tools available inside
       tinysandbox. We can refine this after the initial implementation is
       done.
   - Other list tools (`list_projects`, `list_memories`) return simple
     line-per-item text.
   - `read`/`write`/`edit` use the exact message formats from
     `plans/file-manager.md`.

3. **Error handling** — Internal APIs return `miette::Result` with rich
   error messages. The tool handler wraps errors as
   `CallToolResult::error(format!("[{msg}]"))`.

4. **No TLS in v1** — HTTP only, local-network use during prototyping.

5. **Stateless sandboxes** — Created per-call via `Sandbox::new`.
   No session persistence (`persist_session(false)` already configured).

---

## Authentication

Axum middleware layer that:
1. Extracts `Authorization: Basic <base64(user:pass)>` header.
2. Validates against `UserManager::verify_user` (argon2 hash check,
   called on `tokio::task::spawn_blocking` since argon2 is CPU-heavy).
3. Injects `UserInfo { username: SafeName }` into the request extensions.
4. On failure: returns `401 Unauthorized`.

The auth middleware wraps the `StreamableHttpService`:

```rust
Router::new()
    .nest_service("/mcp", mcp_service)
    .layer(auth_middleware)
```

The authenticated username reaches tool handlers via rmcp's forwarding of
`http::request::Parts` → `Extension<Parts>` → `parts.extensions::<UserInfo>()`.

---

## Config loading

A `Config` struct (to be defined in `src/cmd/config.rs`) with:

```toml
listen = "127.0.0.1:9876"
```

The `run_serve` function loads config from:
- CLI overrides (`--state-dir`, `--listen`)
- Config file at `{state_dir}/config.toml`
- Sensible defaults

The `Config` struct is shared via `Arc<Config>` inside `AppState`.

---

## AppState

Shared state passed to both the auth middleware and the MCP handler:

```rust
struct AppState {
    state_dir: PathBuf,
    config: Arc<Config>,
}
```

---

## Tool implementations — internal API reference

Each entry below maps one MCP tool to existing Rust APIs. New wiring
code (glue that didn't exist before) is marked with **(new)**.

### list_projects

No session token needed. Just auth user + state_dir.

| Step | API | Location |
|------|-----|----------|
| Extract authenticated user | `Extension<Parts>` → `parts.extensions::<UserInfo>` | `rmcp::handler::server::tool::Extension` |
| Build ProjectManager | `ProjectManager::new(state_dir, username)` | `src/projects.rs:52` |
| List projects | `mgr.list_projects()` → `Result<Vec<SafeName>>` | `src/projects.rs:118` |
| Format output | One `{name}` per line | **(new)** |

### create_or_load_project

The only tool that does **not** take a `session_token`. Returns one.

| Step | API | Location |
|------|-----|----------|
| Extract authenticated user | `Extension<Parts>` | as above |
| Validate project name | `SafeName::new(name)` | `src/safe_names.rs` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Create or load | `mgr.create_or_load_project(&project)` → `ProjectInfo` | `src/projects.rs:180` |
| Generate session token | `SessionToken::from(&project)` | `src/session_tokens.rs:22` |
| Format output | Text block: token, prompt, files, memories | **(new)** |

`ProjectInfo` fields (from `src/projects.rs:17`):
- `session_token: SessionToken`
- `project: SafeName`
- `prompt: Option<String>` (AGENTS.md content)
- `files: Vec<String>` (paths under /files/)
- `memories: Vec<MemoryInfo>` (name + description)

### read

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)` | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Get project dir | `mgr.project_dir(&project)` → `PathBuf` | `src/projects.rs:77` |
| Build FileManager | `FileManager::new(&project_dir)` → `Result<FileManager>` | `src/file_manager.rs:330` |
| Normalize path | `NormalizedPath::new(path)` → `VfsResult<NormalizedPath>` | `src/vfs/normalized_paths.rs:51` |
| Read file | `fm.read(&path, offset, limit)` → `Result<ReadResult, ReadError>` | `src/file_manager.rs:360` |
| Format output | Per file-manager.md §Expected output messages | **(new)** |

### bash

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)` | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Create sandbox | `mgr.create_sandbox(&project)` → `Result<Sandbox>` | `src/projects.rs:221` |
| Execute command | `sandbox.bash(command).await` → `ExecResult` | `src/sandboxes.rs:87` |
| Format output | stdout + stderr + exit_code | **(new)** |

`ExecResult` fields (from `tinysandbox::sandbox::ExecResult`):
- `exit_code: i32`
- `stdout: String`
- `stderr: String`

Format: return stdout + stderr as text content. Include exit code only
when non-zero, or follow pi-agent convention (check during implementation).

### edit

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)` | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Get project dir | `mgr.project_dir(&project)` → `PathBuf` | `src/projects.rs:77` |
| Build FileManager | `FileManager::new(&project_dir)` → `Result<FileManager>` | `src/file_manager.rs:330` |
| Normalize path | `NormalizedPath::new(path)` | `src/vfs/normalized_paths.rs:51` |
| Build Edit slices | `Vec<Edit>` from MCP edits parameter | `src/file_manager.rs:283` |
| Apply edits | `fm.edit(&path, &edits)` → `Result<EditResult, EditError>` | `src/file_manager.rs:445` |
| Format output | `"Successfully replaced {n} block(s) in {path}."` or `"[{error}]"` | plan |

### write

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)` | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Get project dir | `mgr.project_dir(&project)` → `PathBuf` | `src/projects.rs:77` |
| Build FileManager | `FileManager::new(&project_dir)` | `src/file_manager.rs:330` |
| Normalize path | `NormalizedPath::new(path)` | `src/vfs/normalized_paths.rs:51` |
| Write file | `fm.write(&path, content)` → `Result<WriteResult, WriteError>` | `src/file_manager.rs:387` |
| Format output | `"Successfully wrote {n} bytes to {path}"` | plan |

### write_memory

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)` | `src/session_tokens.rs:30` |
| Validate memory name | `SafeName::new(name)` | `src/safe_names.rs` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Build MemoryManager | `mgr.memory_manager(&project)` → `MemoryManager` | `src/projects.rs:82` |
| Write memory | `mem.write_memory(&name, &desc, &body)` → `Result<()>` | `src/memories.rs:186` |
| Format output | Confirmation text or `"[{error}]"` | **(new)** |

### read_memory

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)` | `src/session_tokens.rs:30` |
| Validate memory name | `SafeName::new(name)` | `src/safe_names.rs` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Build MemoryManager | `mgr.memory_manager(&project)` | `src/projects.rs:82` |
| Read memory | `mem.read_memory(&name)` → `Result<Memory>` | `src/memories.rs:170` |
| Format output | Description + body as text block | **(new)** |

### list_memories

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)` | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)` | `src/projects.rs:52` |
| Build MemoryManager | `mgr.memory_manager(&project)` | `src/projects.rs:82` |
| List memories | `mem.list_memories()` → `Vec<MemoryInfo>` | `src/memories.rs:89` |
| Format output | One `{name}: {description}` per line | **(new)** |

---

## Missing wiring that must be added

### New method on ProjectManager

`ProjectManager` already has `project_dir(&self, project)` (returns `PathBuf`),
but callers need to pass that to `FileManager::new`. No new method needed
for that — the existing `project_dir()` suffices.

However, `ProjectManager::file_manager(&self, project: &SafeName) -> Result<FileManager>`
would be a clean convenience. **(new)**, optional.

### Config struct

`Config` does not exist yet. It needs:
- A `Config` struct with `listen: String` (and maybe `state_dir`)
- `Config::load(state_dir: &Path) -> Result<Config>` that reads `config.toml`
- Default config creation for `config init`

This lives in `src/cmd/config.rs` alongside the existing `ConfigOpts`.

### Tool handler struct

```rust
#[derive(Clone)]
struct McpHandler {
    state: Arc<AppState>,
}
```

Methods annotated with `#[tool(description = "...")]`, collected via
`#[tool_router(server_handler)]` (tools-only pattern — no resources).

---

## Dependencies to add to Cargo.toml

| Crate | Feature set / notes |
|-------|---------------------|
| `rmcp` | `tool, tool_router, schemars` — MCP SDK |
| `axum` | Router, middleware — HTTP framework |
| `tower-http` | `auth` feature — Basic auth middleware (or custom) |
| `tower` | Service trait for middleware |
| `http` | Request types, header types |
| `tokio-util` | May be needed for transport |

Existing deps we already have and will use: `tokio`, `serde`, `tracing`,
`miette`, `base64`.

---

## Implementation order (suggested)

1. Add `rmcp` + `axum` + `tower-http` deps
2. Create `src/mcp/mod.rs`, `src/mcp/server.rs`, `src/mcp/tools.rs`
3. Build `Config` struct + load from file
4. Build `AppState` and auth middleware
5. Implement `create_or_load_project` tool (most complex output formatting)
6. Implement `list_projects` tool (simplest, no session token)
7. Implement `bash` tool (core sandbox interaction)
8. Implement `read`, `write`, `edit` tools (file operations)
9. Implement `write_memory`, `read_memory`, `list_memories` tools
10. Wire up `run_serve` in `src/cmd/serve.rs`
11. Integration test

---

## Testing strategy

### Principles

- **No mocking, no dependency injection.** Every test exercises real code
  wired to real filesystem state (via `assert_fs::TempDir`). This keeps
  complexity low and confidence high.
- **Each layer tests its own concern.** Lower layers (FileManager,
  MemoryManager, ProjectManager, etc.) get thorough coverage of their own
  edge cases. The MCP handler layer tests only what's new — wiring,
  output formatting — without re-testing lower-layer logic.
- **One success + one meaningful failure per tool boundary.** At the
  handler level, a single success case proves the wiring is correct, and
  one representative error (e.g., file not found, invalid session token)
  proves error propagation works. The error text comes from the internal
  API's `Display` impl, which is already tested. The exception to this
  would be if a tool has extra logic for some reason, which might
  force more tests. But mostly these are thin wrappers.
- **Formatting tests are minimal.** Success output is either trivial
  (one name per line, confirmation text) or raw content — inline code,
  no separate formatting helpers. Errors carry their own `Display` impls
  (tested below). The only complex formatting is `create_or_load_project`,
  which should get a `Display` impl on `ProjectInfo` in `src/projects.rs`
  with its own tests there.
- **Unit tests live in source files** (`#[cfg(test)]` in `src/mcp/tools.rs`,
  `src/mcp/server.rs`, etc.). The `tests/` directory is reserved for
  binary-level integration (`tests/cli.rs`).

### What gets tested where

| Location | What's tested |
|----------|---------------|
| `src/projects.rs` `#[cfg(test)]` | `ProjectInfo::Display` (complex formatting for `create_or_load_project`) |
| `src/mcp/tools.rs` `#[cfg(test)]` | Wiring glue — decoding session token, calling internal API, returning result/error. One success + one error per tool, unless there's new logic
| | Handler integration — `ToolRouter::call` with a manually-constructed `ToolCallContext` (following rmcp's own test pattern). Verifies `#[tool]` / `#[tool_router]` macros wired correctly. One success per tool. |
| `src/mcp/server.rs` `#[cfg(test)]` | Auth middleware — valid credentials, missing header, wrong password, invalid base64 (via `axum::test::TestServer`).
| | Config loading — file parsing, CLI overrides, missing file defaults. |
| `tests/cli.rs` | Binary life cycle — server boots, responds to HTTP, one full session flow, auth failure. |

### What we don't test at the MCP layer

- **File truncation, line limits, offsets** — tested in `src/file_manager.rs`.
- **Edit validation** (empty oldText, overlaps, uniqueness) — tested there.
- **Memory YAML parsing, invalid front-matter** — tested in `src/memories.rs`.
- **Project directory creation, AGENTS.md listing, file discovery** —
  tested in `src/projects.rs`.
- **Session token encoding/decoding** — tested in `src/session_tokens.rs`.

---

## Prompt polishing

Ideally, the fixed portion of this "project prompt" should fit in roughly 1k tokens or less. Modern agentic models work better with smaller prompts.

- A short "project prompt" containing instructions on how to use the tools. See our notes on pi-agent's "guidance", for example.
- Equivalents for memory ops, and maybe short advice on when to create memories.
- A brief overview of the sandbox CLI commands, including flags. `tinysandbox` may have constant strings in the API for this.
- A brief list of `js` modules available. Again, `tinysandbox` may export one of these.
- The project's AGENTS.md, memory summaries, file list, etc.
