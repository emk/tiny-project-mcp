# Server Architecture

> **Status:** Historical design reference, partially superceded by [mcp-v1](./mcp-v1.md).
>
> **Key difference:** The v1 implementation uses Bearer token auth instead of
> Basic auth, with auto-generated passwords (256-bit hex) instead of
> interactive prompts. See [mcp-v1.md §Authentication](./mcp-v1.md) for the
> current design.

This document answers the three server-side design questions: configuration layout, CLI subcommands, and server integration. It also introduces the filesystem-backed VFS we need, since tinysandbox only ships `InMemoryVfs`.

---

## 1. Configuration & state directory

Everything lives under a single **state directory**, passed via `--state-dir` (or `TINYSANDBOX_PROJECTS_STATE_DIR` env var, defaulting to `$XDG_DATA_HOME/tinysandbox-projects-mcp` → `~/.local/share/tinysandbox-projects-mcp/` on Linux).

```
~/.local/share/tinysandbox-projects-mcp/
├── config.toml
└── users/
    └── alice/
        ├── password.argon2          # argon2id hash with embedded salt
        └── projects/
            ├── hello/
            │   ├── AGENTS.md
            │   ├── memories/
            │   │   └── auth-decision.md
            │   ├── files/
            │   │   └── README.md
            │   └── (other files created during agent sessions)
            ├── blog/
            └── scratch/
```

### `config.toml`

```toml
listen = "127.0.0.1:9876"

# Optional TLS won't be in v1, but we might add it later.
# tls_cert = "/path/to/cert.pem"
# tls_key  = "/path/to/key.pem"

# Default sandbox limits per-command. Passed to SandboxBuilder::limits().
# [limits]
# wall_time_secs = 30
# stdout_bytes = 1_000_000
# stderr_bytes = 1_000_000
# max_commands = 1024
# wasm_memory_bytes = 67_108_864
# sort_input_bytes = 8_388_608
# jq_input_bytes = 8_388_608
# fetch_response_bytes = 33_554_432
```

### User directory

Each user has one directory under `users/{username}/`. Usernames must match `[a-zA-Z0-9_.-]+` (filesystem-safe, easy to validate).

- **`password.argon2`** — Single self-contained string: algorithm, parameters, embedded salt, and hash. Written by `argon2`'s `PasswordHasher::hash_password`.
- **`projects/{name}/`** — Each project directory is a self-contained VFS root, created empty. The agent populates it during sessions.

Key details:

| Path | Purpose |
|------|---------|
| `AGENTS.md` | Project prompt (created on demand) |
| `memories/{name}.md` | Memory files |
| `files/*` | Reference files seeded by the user |
| Everything else | Files created by `bash`, `write`, `edit` tools |

### Non-goals for v1

- No project-level quotas (add later via `VfsQuota`)
- No rate limiting or API keys
- No database — the filesystem is the store

---

## 2. CLI subcommands

Binary name: `tinysandbox-projects-mcp`.

```
tinysandbox-projects-mcp [config|users|serve] [args...]
```

### `tinysandbox-projects-mcp config`

```
tinysandbox-projects-mcp config init [--state-dir PATH]       Create default config.toml
```

Implementation: `ConfigOpts` → `run_config`. Uses `serde` + `toml` on the `Config` struct.

### `tinysandbox-projects-mcp users`

```
tinysandbox-projects-mcp users add <username>         Create user (prints bearer token)
tinysandbox-projects-mcp users token <username>       Generate new token (prints bearer token)
tinysandbox-projects-mcp users list                   List user names
```

Password hashing with `argon2`:

```rust
let salt = SaltString::generate(&mut OsRng);
let hash = Argon2::default()
    .hash_password(password.as_bytes(), &salt)?
    .to_string();
// hash encodes algorithm, params, salt, and hash in one string.
fs::write(state_dir.join("users").join(&username).join("password.argon2"), &hash)?;
```

Verification:

```rust
let parsed = PasswordHash::new(&stored)?;
parsed.verify_password(&[&Argon2::default()], password.as_bytes())?;
```

### `tinysandbox-projects-mcp serve`

```
tinysandbox-projects-mcp serve [--state-dir PATH]     # Override default state dir
                [--listen ADDR]         # Override config.toml listen
                [--tls-cert FILE]       # Override config.toml TLS
                [--tls-key FILE]
```

Implementation: `ServeOpts` → `run_serve`. Loads config, sets up axum with auth middleware + `StreamableHttpService`.

---

## 3. Server integration & auth flow

The SDK already supports passing HTTP request context into tool handlers — `StreamableHttpService` injects `http::request::Parts` into the MCP message's extensions, making it accessible via `RequestContext` in every tool handler. This means we can use standard axum middleware for auth and access the authenticated user directly inside tool calls.

### Auth flow

```
                    POST /mcp (JSON-RPC)
Client (LLM UI) ───────────────────────>  Axum Router
  Authorization: Basic <base64(user:pass)>  │
                                            │  auth_middleware (axum Layer)
                                            │    └─ validate user+pass
                                            │    └─ inject UserInfo into req.extensions()
                                            │
                                            │  nest_service("/mcp", StreamableHttpService)
                                            │    └─ extracts http::request::Parts
                                            │         (carrying UserInfo in its extensions)
                                            │    └─ injects Parts into MCP message extensions
                                            │
                                            │  tool handler reads user from Parts:
                                            │    let parts = ctx.extensions.get::<Parts>();
                                            │    let user = parts.extensions.get::<UserInfo>();
```

### Auth middleware

A standard axum middleware layer that validates Basic auth and injects the authenticated username into request extensions:

```rust
async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    mut request: Request<Body>,
    next: Next,
) -> Result<Response, StatusCode> {
    let (user, pass) = extract_basic_auth(request.headers())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    // Look up stored hash.
    let hash_path = state.state_dir.join("users").join(&user).join("password.argon2");
    let stored = tokio::fs::read_to_string(&hash_path).await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    // Verify (argon2 is CPU-heavy; run on blocking pool).
    let valid = tokio::task::spawn_blocking(move || {
        PasswordHash::new(&stored).ok()
            .and_then(|h| h.verify_password(&[&Argon2::default()], pass.as_bytes()).ok())
            .is_some()
    }).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    if !valid {
        return Err(StatusCode::UNAUTHORIZED);
    }

    // Inject authenticated user into request extensions.
    request.extensions_mut().insert(UserInfo { username: user });
    Ok(next.run(request).await)
}
```

### Handler reads user from HTTP parts

The `StreamableHttpService` stores `http::request::Parts` in the MCP message's extensions. Tool handlers access it via `Extension<http::request::Parts>` (from `rmcp::handler::server::tool::Extension`):

```rust
use rmcp::handler::server::tool::Extension;
use http::request::Parts;

#[tool(description = "Create or load a project")]
fn create_or_load_project(
    &self,
    Extension(parts): Extension<Parts>,
    Parameters(params): Parameters<CreateOrLoadParams>,
) -> Result<CallToolResult, McpError> {
    // Extract authenticated user from the HTTP request parts.
    let user: &UserInfo = parts.extensions.get::<UserInfo>()
        .expect("auth middleware must inject UserInfo");

    // Decode session_token, create sandbox, etc.
    let project_root = self.state.projects_dir(&user.username, &params.name);
    // ...
}

#[tool(description = "Read a file")]
fn read(
    &self,
    Extension(parts): Extension<Parts>,
    Parameters(params): Parameters<ReadParams>,
) -> Result<CallToolResult, McpError> {
    let user: &UserInfo = parts.extensions.get::<UserInfo>()
        .expect("auth middleware must inject UserInfo");
    // ...
}
```

### session_token encodes project name

The `session_token` is a opaque string that encodes just the project name (base64 or similar of the normalized name). It's **not** a session identifier — it's a poka-yoke device that ensures the agent calls `create_or_load_project` before using tools. The server decodes it on every call, never stores it.

```
session_token = base64(project_name)
```

Since the `session_token` is under LLM control (it's a tool parameter), encoding the user in it would be an attack vector — an attacker could swap tokens between users. User identity comes exclusively from the HTTP auth layer.

The handler decodes the project name from the session_token and routes to `users/{authenticated_user}/projects/{decoded_project}/`.

### Auth in v1 (replaces section above)

The v1 implementation accepts `Authorization: Bearer <base64(user:password)>`
and rewrites it to Basic internally. Passwords are 256-bit random hex strings,
generated by `users add` or `users token`. The bearer token is printed once,
then forgotten — only the argon2 hash is retained.

For details, see [mcp-v1.md §Authentication](./mcp-v1.md).

### Sandbox creation: lazy, per-request, stateless

Sandboxes are very lightweight (idle sandbox ~6 KB). Each tool call that needs one creates it:

```rust
fn project_sandbox(&self, user: &str, project: &str) -> Sandbox {
    let root = self.state.projects_dir(user, project);
    std::fs::create_dir_all(&root).unwrap();
    Sandbox::builder()
        .vfs(RealFsVfs::new(&root))
        .limits(self.state.config.limits())
        .persist_session(false)  // No persistent cwd — confuses frontier agents
        .build()
}
```

No session caching, no sandbox pooling. The project directory on disk is the only persistent state.

---

## 4. Filesystem-backed VFS: `RealFsVfs`

tinysandbox only ships `InMemoryVfs`. We need our own implementation so sandbox commands (`cat`, `ls`, `cp`) operate on real files, and host-side tools (`read`, `write`, `edit`) see the same data through `sandbox.vfs()`.

### VFS method → `std::fs` mapping

The `Vfs` trait uses handle+offset I/O (`read_at(handle, offset, buf)`). We use `seek` + `read`/`write` — the file's internal position is always at the last access point, and since each sandbox is single-threaded there's no interleaving concern.

| VFS method | `std::fs` equivalent |
|---|---|
| `stat(path)` | `symlink_metadata(root/path)` → `Metadata` |
| `readdir(path)` | `read_dir(root/path)` → `DirEntry`s |
| `mkdir(path)` | `create_dir(root/path)` |
| `rename(from, to)` | `rename(root/from, root/to)` |
| `unlink(path)` | `remove_file(root/path)` |
| `rmdir(path)` | `remove_dir(root/path)` |
| `open(path, mode)` | `OpenOptions(...)` on `root/path` → `File` |
| `read_at(handle, offset, buf)` | `file.seek(SeekFrom::Start(offset))` + `file.read(buf)` |
| `write_at(handle, offset, data)` | `file.seek(SeekFrom::Start(offset))` + `file.write(data)` |
| `truncate(handle, len)` | `file.set_len(len)` |
| `close(handle)` | `drop(file)` |
| `is_fast()` → `true` | No worker threads needed |

**Testing note:** I believe `tinysandbox` has a test suite for VFS implementations.

### Path traversal protection

Reject paths containing `..` and require absolute paths (starting with `/`). Same policy as `InMemoryVfs`.

Be careful with any corner cases, because this is security stuff. Verify assumptions.

### Error mapping

| `std::io::ErrorKind` | `VfsError` |
|---|---|
| `NotFound` | `ENOENT` |
| `AlreadyExists` | `EEXIST` |
| `PermissionDenied` | `EACCES` |
| `InvalidInput` | `EINVAL` |
| `IsDirectory` / `NotADirectory` | `EISDIR` / `ENOTDIR` |
| Other | `EIO` (wrapped as `ENOENT` per convention) |

### OpenMode mapping

| `OpenMode` flag | `OpenOptions` method |
|---|---|
| `read` | `.read(true)` |
| `write` | `.write(true)` |
| `create` | `.create(true)` |
| `create_new` | `.create_new(true)` |
| `truncate` | `.truncate(true)` |
| `append` | `.append(true)` |

---

## 5. Integration checklist

| Concern | Solution |
|---|---|
| Auth middleware | Standard axum `Layer`, validates Basic auth, injects `UserInfo` into request extensions |
| User → handler | SDK automatically forwards `http::request::Parts` (with extensions) into `RequestContext` |
| MCP endpoint | `StreamableHttpService` mounted via `nest_service` at `/mcp` |
| session_token | Encodes project name only (base64). Decoded per-call. User comes from auth layer. |
| Project storage | `RealFsVfs` backed by `users/{user}/projects/{project}/` directory |
| Sandbox lifecycle | Created lazily per tool call, no caching, no session state |
| Tool implementation | `bash` → `sandbox.exec()`, others → `sandbox.vfs()` directly |
| State directory | Single `--state-dir`, no external dependencies |
| TLS | Optional via `rustls`/axum, configured in `config.toml` |
