# MCP Server v1 — Implementation Plan

> **Status:** In Progress — partially implemented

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
  server.rs    — Axum server setup, auth middleware, config loading  ✅ DONE
  tools.rs     — Tool handler struct + #[tool]-annotated methods         🔄 IN PROGRESS
```

`src/main.rs` adds `mod mcp;` (one new module, not two — `mcp/{server,tools}.rs`
are child modules under `src/mcp/mod.rs`).  ✅ DONE

`src/mcp/mod.rs` declares `pub mod server;`. Needs `pub mod tools;` when tools.rs
is created.  ✅ DONE

---

## Architecture (per-call, fully stateless)

Every tool call follows the same sequence:

```
1. Bearer token → rewrite to Basic → UserManager::verify_user (auth middleware)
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

1. **Tool names** — `project_read`, `project_bash`, `project_edit`,
   `project_write`, `write_memory`, `read_memory`, `list_memories`,
   `list_projects`, `create_or_load_project`. File agent tools use a
   `project_` prefix; memory and project-management tools are bare.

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
   - `project_read`/`project_write`/`project_edit` use the exact message formats from
     `plans/file-manager.md`.

3. **Error handling** — Internal APIs return `miette::Result` with rich
   error messages. The tool handler wraps errors as
   `CallToolResult::error(format!("[{msg}]"))`.

4. **No TLS in v1** — HTTP only, local-network use during prototyping.

5. **Stateless sandboxes** — Created per-call via `Sandbox::new`.
   No session persistence (`persist_session(false)` already configured).

---

## Authentication  ✅ DONE

Axum middleware layer that:
1. Extracts `Authorization: Bearer <base64(user:pass)>` header (also accepts
   `Basic` for backward compat).
2. Rewrites `Bearer` → `Basic` in-memory to reuse the existing header parser.
3. Validates against `UserManager::verify_user` (argon2 hash check,
   called on `tokio::task::spawn_blocking` since argon2 is CPU-heavy).
4. Injects `UserInfo { username: SafeName }` into the request extensions.
5. On failure: returns `401 Unauthorized`.

The password is a randomly-generated 256-bit hex string, created by
`users add` / `users token`. The bearer token (base64(user:hex)) is printed once
and forgotten — only the argon2 hash is stored.

The auth middleware wraps the `StreamableHttpService`:

```rust
Router::new()
    .nest_service("/mcp", mcp_service)
    .layer(auth_middleware)
```

The authenticated username reaches tool handlers via rmcp's forwarding of
`http::request::Parts` → `Extension<Parts>` → `parts.extensions::<UserInfo>()`.

All of the above is implemented in `src/mcp/server.rs` with full test coverage.

---

## Config loading  ✅ DONE

A `Config` struct (defined in `src/cmd/config.rs`) with:

```toml
listen = "127.0.0.1:9876"
```

The `run_serve` function loads config from:
- CLI overrides (`--state-dir`, `--listen`)
- Config file at `{state_dir}/config.toml`
- Sensible defaults

The `Config` struct is shared via `Arc<Config>` inside `AppState`.

Implemented in `src/cmd/config.rs`:
- `Config` struct with `listen: String`, `serde(deny_unknown_fields)`
- `Config::load()`, `Config::apply_cli_overrides()`, `Config::write_default()`
- `ConfigOpts` with `config init` subcommand
- Full test suite (9 tests)

---

## AppState  ✅ DONE

Shared state passed to both the auth middleware and the MCP handler:

```rust
struct AppState {
    state_dir: PathBuf,
    config: Arc<Config>,
}
```

Implemented in `src/mcp/server.rs` with constructors `AppState::new()` and
`AppState::with_cli_overrides()`.

---

## Tool implementations — internal API reference

Each entry below maps one MCP tool to existing Rust APIs. New wiring
code (glue that didn't exist before) is marked with **(new)**.

### list_projects

No session token needed. Just auth user + state_dir.

| Step | API | Location |
|------|-----|----------|
| Extract authenticated user | `Extension<Parts>` → `parts.extensions::<UserInfo>` | `rmcp::handler::server::tool::Extension` |
| Build ProjectManager | `ProjectManager::new(state_dir, username)`  ✅ DONE | `src/projects.rs:52` |
| List projects | `mgr.list_projects()` → `Result<Vec<SafeName>>`  ✅ DONE | `src/projects.rs:118` |
| Format output | One `{name}` per line | ✅ DONE |

### create_or_load_project

The only tool that does **not** take a `session_token`. Returns one.

| Step | API | Location |
|------|-----|----------|
| Extract authenticated user | `Extension<Parts>` | as above |
| Validate project name | `SafeName::new(name)`  ✅ DONE | `src/safe_names.rs` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Create or load | `mgr.create_or_load_project(&project)` → `ProjectInfo`  ✅ DONE | `src/projects.rs:180` |
| Generate session token | `SessionToken::from(&project)`  ✅ DONE | `src/session_tokens.rs:22` |
| Format output | Text block: token, prompt, files, memories | ✅ DONE — `ProjectInfo::Display` impl in `src/projects.rs` |

`ProjectInfo` fields (from `src/projects.rs:17`):
- `session_token: SessionToken`
- `project: SafeName`
- `prompt: Option<String>` (AGENTS.md content)
- `files: Vec<String>` (paths under /files/)
- `memories: Vec<MemoryInfo>` (name + description)

`ProjectInfo::Display` is implemented and tested (`test_display_*` in `src/projects.rs`).

### read

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)`  ✅ DONE | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Get project dir | `mgr.project_dir(&project)` → `PathBuf`  ✅ DONE | `src/projects.rs:77` |
| Build FileManager | `FileManager::new(&project_dir)` → `Result<FileManager>`  ✅ DONE | `src/file_manager.rs:330` |
| Normalize path | `NormalizedPath::new(path)` → `VfsResult<NormalizedPath>`  ✅ DONE | `src/vfs/normalized_paths.rs:51` |
| Read file | `fm.read(&path, offset, limit)` → `Result<ReadResult, ReadError>`  ✅ DONE | `src/file_manager.rs:360` |
| Format output | `ReadResult::Display` — raw content with optional `[Showing lines ...]` / `[N more lines ...]` suffix | ✅ DONE |

### bash

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)`  ✅ DONE | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Create sandbox | `mgr.create_sandbox(&project)` → `Result<Sandbox>`  ✅ DONE | `src/projects.rs:221` |
| Execute command | `sandbox.bash(command).await` → `ExecResult`  ✅ DONE | `src/sandboxes.rs:87` |
| Format output | `SandboxOutput::Display` — stdout + stderr + `Command exited with code N` on non-zero | ✅ DONE |

### edit

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)`  ✅ DONE | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Get project dir | `mgr.project_dir(&project)` → `PathBuf`  ✅ DONE | `src/projects.rs:77` |
| Build FileManager | `FileManager::new(&project_dir)` → `Result<FileManager>`  ✅ DONE | `src/file_manager.rs:330` |
| Normalize path | `NormalizedPath::new(path)`  ✅ DONE | `src/vfs/normalized_paths.rs:51` |
| Build Edit slices | `Vec<Edit>` from MCP edits parameter  ✅ DONE | `src/file_manager.rs:283` |
| Apply edits | `fm.edit(&path, &edits)` → `Result<EditResult, EditError>`  ✅ DONE | `src/file_manager.rs:445` |
| Format output | `EditResult::Display` — `"Successfully replaced {n} block(s) in {path}."` | ✅ DONE |

### write

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)`  ✅ DONE | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Get project dir | `mgr.project_dir(&project)` → `PathBuf`  ✅ DONE | `src/projects.rs:77` |
| Build FileManager | `FileManager::new(&project_dir)`  ✅ DONE | `src/file_manager.rs:330` |
| Normalize path | `NormalizedPath::new(path)`  ✅ DONE | `src/vfs/normalized_paths.rs:51` |
| Write file | `fm.write(&path, content)` → `Result<WriteResult, WriteError>`  ✅ DONE | `src/file_manager.rs:387` |
| Format output | `WriteResult::Display` — `"Successfully wrote {n} bytes to {path}"` | ✅ DONE |

### write_memory

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)`  ✅ DONE | `src/session_tokens.rs:30` |
| Validate memory name | `SafeName::new(name)`  ✅ DONE | `src/safe_names.rs` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Build MemoryManager | `mgr.memory_manager(&project)` → `MemoryManager`  ✅ DONE | `src/projects.rs:82` |
| Write memory | `mem.write_memory(&name, &desc, &body)` → `Result<()>`  ✅ DONE | `src/memories.rs:186` |
| Format output | Confirmation text or `"[{error}]"` | ✅ DONE |

### read_memory

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)`  ✅ DONE | `src/session_tokens.rs:30` |
| Validate memory name | `SafeName::new(name)`  ✅ DONE | `src/safe_names.rs` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Build MemoryManager | `mgr.memory_manager(&project)`  ✅ DONE | `src/projects.rs:82` |
| Read memory | `mem.read_memory(&name)` → `Result<Memory>`  ✅ DONE | `src/memories.rs:170` |
| Format output | Description + body as text block | ✅ DONE |

### list_memories

| Step | API | Location |
|------|-----|----------|
| Decode session token | `SafeName::try_from(&token)`  ✅ DONE | `src/session_tokens.rs:30` |
| Build ProjectManager | `ProjectManager::new(state_dir, user)`  ✅ DONE | `src/projects.rs:52` |
| Build MemoryManager | `mgr.memory_manager(&project)`  ✅ DONE | `src/projects.rs:82` |
| List memories | `mem.list_memories()` → `Vec<MemoryInfo>`  ✅ DONE | `src/memories.rs:89` |
| Format output | One `{name}: {description}` per line | ✅ DONE |

---

## Missing wiring that must be added

### New method on ProjectManager  ✅ DONE

`ProjectManager::file_manager(&self, project: &SafeName) -> Result<FileManager>`
is implemented in `src/projects.rs:82` (alongside the existing `project_dir()`,
`memory_manager()`, etc.). No additional wiring needed.

### Config struct  ✅ DONE

Implemented in `src/cmd/config.rs` — see §Config loading above.

### Tool handler struct  ✅ DONE

```rust
#[derive(Clone)]
struct McpHandler {
    state: Arc<AppState>,
}
```

Methods annotated with `#[tool(description = "...")]`, collected via
`#[tool_router(server_handler)]` (tools-only pattern — no resources).

The struct and macros are wired up in `src/mcp/tools.rs`. Has handlers
for `project_read`, `project_write`, `project_edit`, `project_bash`,
`list_projects`, `create_or_load_project`, `write_memory`, `read_memory`,
and `list_memories`.

---

## Dependencies to add to Cargo.toml  ✅ DONE

All listed crates are now in `Cargo.toml`. We use `headers` crate for auth header
parsing (accepts `Bearer`).

| Crate | Feature set / notes |
|-------|---------------------|
| `rmcp` | `tool, tool_router, schemars` — MCP SDK |
| `axum` | Router, middleware — HTTP framework |
| `tower-http` | Middleware utilities |
| `tower` | Service trait for middleware |
| `headers` | Auth header parsing (Bearer rewritten to Basic internally) |
| `tokio` | Async runtime (full features) |
| `serde` | Serialization |
| `miette` | Error handling |
| `base64` | Base64 encoding |
| `tracing` | Structured logging |

⚠️ `rmcp` features (`tool`, `tool_router`, `schemars`) are not explicitly
   enabled in `Cargo.toml` — they appear to be pulled in via dependency
   resolution (check during `tools.rs` implementation).

---

## Implementation order (suggested)

1. Add `rmcp` + `axum` + `tower-http` deps  ✅ DONE
2. Create `src/mcp/mod.rs`, `src/mcp/server.rs`, `src/mcp/tools.rs`
   - `mod.rs`  ✅ DONE
   - `server.rs`  ✅ DONE
   - `tools.rs`  🔄 IN PROGRESS
3. Build `Config` struct + load from file  ✅ DONE
4. Build `AppState` and auth middleware  ✅ DONE
5. Implement `create_or_load_project` tool  ✅ DONE
6. Implement `list_projects` tool  ✅ DONE
7. Implement `project_bash` tool  ✅ DONE
8. Implement `project_read`, `project_write`, `project_edit` tools  ✅ DONE
9. Implement `write_memory`, `read_memory`, `list_memories` tools  ✅ DONE
10. Wire up `run_serve` in `src/cmd/serve.rs`  🔄 IN PROGRESS
11. Integration test  ❌ NOT YET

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
  which has a `Display` impl on `ProjectInfo` in `src/projects.rs`
  with its own tests there.  ✅ DONE
- **Unit tests live in source files** (`#[cfg(test)]` in `src/mcp/tools.rs`,
  `src/mcp/server.rs`, etc.). The `tests/` directory is reserved for
  binary-level integration (`tests/cli.rs`).
  - `src/mcp/server.rs` tests  ✅ DONE (8 auth tests)

### What gets tested where

| Location | What's tested | Status |
|----------|---------------|--------|
| `src/projects.rs` `#[cfg(test)]` | `ProjectInfo::Display` (complex formatting for `create_or_load_project`) | ✅ DONE (multiple `test_display_*` tests) |
| `src/mcp/tools.rs` `#[cfg(test)]` | Wiring glue — decoding session token, calling internal API, returning result/error. One success + one error per tool, unless there's new logic | ❌ NOT YET — low priority, tools.rs is thin wiring |
| | Handler integration — `ToolRouter::call` with a manually-constructed `ToolCallContext` (following rmcp's own test pattern). Verifies `#[tool]` / `#[tool_router]` macros wired correctly. One success per tool. | ❌ NOT YET — low priority |
| `src/mcp/server.rs` `#[cfg(test)]` | Auth middleware — valid Bearer, missing header, wrong password, nonexistent user, invalid base64, invalid username (via `axum::test::TestServer`). | ✅ DONE (8 tests) |
| | Config loading — file parsing, CLI overrides, missing file defaults. | ✅ DONE (in `src/cmd/config.rs`, 9 tests) |
| `tests/cli.rs` | Binary life cycle — server boots, responds to HTTP, one full session flow, auth failure. | ❌ NOT YET |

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

---

## Research findings (2026-07-23)

Concrete results from examining `rmcp` v2.2.0 source before coding the
tool handler:

### Macro API pattern

The `rmcp` calculator example at
`src/transport/streamable_http_server/tower.rs:537-542` (doc comment)
and `tests/common/calculator.rs` shows the canonical pattern:

```rust
use rmcp::{schemars, tool, tool_router, handler::server::{
    wrapper::Parameters,
    tool::Extension,
}};

#[derive(Clone)]
struct McpHandler {
    state: Arc<AppState>,
}

#[tool_router(server_handler)]  // emits #[tool_handler], tools-only
impl McpHandler {
    #[tool(description = "...")]
    async fn my_tool(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<MyParams>,
    ) -> Result<String, String> {
        // Extension<Parts> extracts the HTTP request's Parts from the
        // rmcp context. Parts.extensions.get::<UserInfo>() gives us the
        // authenticated user (injected by auth middleware).
        let user = parts.extensions.get::<UserInfo>().unwrap();
        // ...
    }
}
```

Key details:
- **`Extension<T>`** is at `rmcp::handler::server::tool::Extension`.
  It extracts `T: Send + Sync + 'static + Clone` from the request
  context's extensions map.
- **`Parameters<X>`** is at `rmcp::handler::server::wrapper::Parameters`.
  It deserializes `X: DeserializeOwned + JsonSchema` from the MCP
  call arguments.
- **`http::request::Parts`** (http 1.x) implements `Clone`, so
  `Extension<http::request::Parts>` compiles and works. The rmcp
  tower code (`tower.rs:1077-1090`) inserts `Parts` (from the HTTP
  request, which carries our `UserInfo` in `parts.extensions`) into
  each JSON-RPC message's extensions before processing.
- **Return types**: `String` and `Result<String, String>` both
  implement `IntoCallToolResult` (via `IntoContents`). The `Err`
  variant sets `is_error = Some(true)` so the MCP client sees a
  tool-level error. No explicit `CallToolResult` construction needed
  for the simple case.
- **`schemars`**: enabled by rmcp's default `server` feature.
  `rmcp::schemars` re-exports the crate. Use `rmcp::schemars::JsonSchema`
  or `use rmcp::schemars`.
- **No `tool_router` field needed**: with `#[tool_router(server_handler)]`,
  the router is created statically via `Self::tool_router()`.
- **`Extension` + `Parameters` ordering**: Both can appear in the same
  function signature. `#[tool]` calls `FromContextPart` for each
  parameter in order.

### Auth propagation

1. Auth middleware injects `UserInfo` into HTTP request extensions.
2. `StreamableHttpService` extracts `http::request::Parts` (which
   includes the request's `Extensions` with `UserInfo`).
3. `Parts` is cloned (it derives `Clone`) and inserted into each
   JSON-RPC message's extensions before routing.
4. Tool handler extracts `Extension<http::request::Parts>` and reads
   `parts.extensions.get::<UserInfo>().unwrap()`.

All confirmed by reading rmcp source — no need for workarounds.

### Changes needed to existing code

- **`SessionToken`**: inner field changed to `pub(crate)` so the tool
  handler can construct one from a raw base64 string received from the
  MCP client. (`src/session_tokens.rs:22`)
