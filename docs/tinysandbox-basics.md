# tinysandbox basics

## What it is

**tinysandbox** is a self-contained Rust crate (with Node.js bindings) that
provides a bash-compatible shell, GNU-faithful coreutils, and a secure
JavaScript runtime — all running in-process against a virtual filesystem.
No containers, no VMs, no host filesystem access.

A sandbox is a plain struct wrapping an in-memory VFS. Creation is instant
and idle instances cost ~6 KB each.

## Architecture

The crate has three major subsystems:

1. **Shell** — A hand-rolled parser and executor for a bash subset agents
   actually use: pipelines, redirects, quoting, variables, `&&`/`||`.
   Unsupported constructs (globs, heredocs, subshells) error loudly with
   positioned messages.

2. **Builtins** — Native Rust implementations of common tools running
   directly against the VFS: `cat`, `ls`, `cp`, `mv`, `rm`, `mkdir`, `touch`,
   `grep`, `head`, `tail`, `sort`, `uniq`, `wc`, `sed`, `echo`, `jq`, `js`,
   and others. GNU-faithful for supported flags, with golden tests pinning
   output against the real tools.

3. **JavaScript runtime** — The `js` command runs agent scripts on QuickJS
   compiled to WebAssembly and hosted by Wasmtime. Exposes a Node-compatible
   `fs` API (sync only), `require`, `console`, `process`, `Buffer`, and an
   embedder-provided `fetch`. Timers, event loop, `child_process`, and
   `node_modules` resolution are intentionally absent.

## VFS — the key abstraction

The filesystem is the `Vfs` trait — eleven synchronous, FUSE-style methods:

```rust
pub trait Vfs: Send + Sync {
    fn stat(&self, path: &str) -> VfsResult<Metadata>;
    fn readdir(&self, path: &str) -> VfsResult<Vec<DirEntry>>;
    fn mkdir(&self, path: &str) -> VfsResult<()>;
    fn rename(&self, from: &str, to: &str) -> VfsResult<()>;
    fn unlink(&self, path: &str) -> VfsResult<()>;
    fn rmdir(&self, path: &str) -> VfsResult<()>;
    fn open(&self, path: &str, mode: OpenMode) -> VfsResult<FileHandle>;
    fn read_at(&self, handle: FileHandle, offset: u64, buf: &mut [u8]) -> VfsResult<usize>;
    fn write_at(&self, handle: FileHandle, offset: u64, data: &[u8]) -> VfsResult<usize>;
    fn truncate(&self, handle: FileHandle, len: u64) -> VfsResult<()>;
    fn close(&self, handle: FileHandle) -> VfsResult<()>;
}
```

The default implementation is `InMemoryVfs`, which also implements the
`VfsSnapshot` trait for cheap copy-on-write snapshots (`snapshot()` /
`restore()` / `branch()`). A conformance test suite is provided so custom
VFS implementations can verify POSIX-like behaviour (open-mode enforcement,
rename-over-existing, unlink-while-open, quota accounting, path containment).

Blocking implementations are fine: the sandbox dispatches VFS calls to worker
threads unless `is_fast()` returns true.

## Sandbox usage

```rust
use tinysandbox::sandbox::Sandbox;

let sandbox = Sandbox::builder()
    .limits(/* configurable Limits struct */)
    .persist_session(false)  // don't persist cd/env changes across execs
    .build();

// Shell commands
let result = sandbox.exec("echo hello > /greeting.txt").await;
println!("{}", result.stdout);
println!("{}", result.exit_code);

// Direct host-side VFS access
let vfs = sandbox.vfs();  // Arc<dyn Vfs>
let handle = vfs.open("/greeting.txt", OpenMode::read_only())?;
let mut buf = vec![0; 64];
let n = vfs.read_at(handle, 0, &mut buf)?;
vfs.close(handle)?;
```

Key types:
- `ExecResult` — `stdout`, `stderr`, `exit_code`, `metrics`
- `Limits` — `wall_time`, `stdout_bytes`, `stderr_bytes`, `max_commands`,
  `wasm_memory_bytes`, `fetch_response_bytes`, `jq_input_bytes`
- `SandboxBuilder` — `vfs()`, `vfs_arc()`, `command()`, `limits()`,
  `cwd()`, `env()`, `persist_session()`, `build()`

## Available commands

### Shell builtins (handled by the shell, not separate binaries)

- `cd [dir]` — change directory (not available when session persistence is off)
- `export [name=value]` — set environment variable
- `unset name` — unset environment variable

### GNU-faithful coreutils

`cat`, `cp`, `echo`, `false`, `grep`, `head`, `ls`, `mkdir`, `mv`, `pwd`,
`rm`, `sed`, `sort`, `stat`, `tail`, `touch`, `true`, `uniq`, `wc`, `which`

### Data processing

- `jq` — JSON query tool (GNU-faithful subset)

### JavaScript (when `js` feature is enabled)

- `js` — run JavaScript (QuickJS via WASM). Exposes `fs`, `require`,
  `console`, `process`, `Buffer`, and an embedder-provided `fetch`.
  No timers, event loop, `child_process`, or `node_modules` resolution.

## Snapshots (for rollback / branching)

The `InMemoryVfs` supports copy-on-write snapshots:

```rust
use tinysandbox::vfs::{InMemoryVfs, VfsQuota, Vfs, VfsSnapshot};

let vfs = InMemoryVfs::new(VfsQuota::unlimited());
let snap = vfs.snapshot()?;
// ... make changes ...
vfs.restore(&snap)?;             // roll back
let branch = vfs.branch(&snap)?; // fork off independent VFS
```

Snapshots capture path-visible filesystem state, not open file handles.
Restoring invalidates handles opened before the restore.

## Custom commands

Register host-side Rust functions as sandbox commands indistinguishable from
builtins (appear in `/bin`, compose in pipelines):

```rust
Sandbox::builder()
    .command("greet", |ctx: CommandContext| async move {
        let name = ctx.args.first().map_or("world", String::as_str);
        ctx.stdout.write_all(format!("hello {name}\n").as_bytes()).await;
        CommandResult::success()
    })
    .build();
```

## What matters for the MCP API

### One sandbox per project-session

Each `create_or_load_project` call creates a new `Sandbox` with its own VFS.
The `session_token` is an opaque identifier that maps to that sandbox
instance on the server side. The sandbox VFS is the project's persistent
file storage.

### Direct host file access via `sandbox.vfs()`

We don't need to go through the shell for file operations. The host code (the
MCP server) can read and write files directly using `vfs::open()`,
`vfs::read_at()`, `vfs::write_at()`, `vfs::stat()`, `vfs::readdir()`, etc.
This is how we implement the `read`, `write`, and `edit` tools — they're
host functions that manipulate the VFS directly, not shell commands.

### Seed project files on creation

When a project is created, we can populate the VFS with:
- `/AGENTS.md` — the project prompt (or empty if none)
- `/memories/{name}.md` — memory files with YAML front-matter
- `/files/` — reference files seeded by the user

These are just VFS writes done from the host before handing the sandbox
to the agent.

### Agent tools → host VFS operations

The `read`, `bash`, `edit`, and `write` tools map cleanly:

| Tool | Implementation |
|------|---------------|
| `bash` | `sandbox.exec(command)` — shell command runs inside sandbox, returns stdout/stderr/exit_code |
| `read` | Host-side: `vfs.open()`, `vfs.read_at()`, `vfs.close()` — read file contents directly |
| `write` | Host-side: `vfs.open()` with write/create, `vfs.write_at()`, `vfs.close()` — write full file |
| `edit` | Host-side read + string replacement + write-back — read file, apply patches, write |

### Memory tools → VFS file operations

Memories are files at `/memories/{name}.md` with YAML front-matter:

- `write_memory` — write the markdown file with front-matter
- `read_memory` — read and parse the file
- `list_memories` — `vfs.readdir("/memories")` and strip `.md` extensions

### Session persistence

We _could_ use `SandboxBuilder::persist_session(true)` so `cd`, `export`, and `$?`
changes survive across `bash` tool calls. Without this, every `exec` would reset
the working directory to `/`.

But honestly, even frontier agents constantly mess up dealing with `cd` and the current directory, so maybe it's simpler to just start at the root each time. It's not a big file system!

### Sandbox limits

Set conservative defaults via `Limits`:
- `wall_time` — per-command timeout (e.g. 30s)
- `stdout_bytes` / `stderr_bytes` — cap output size (e.g. 1 MB)
- `max_commands` — prevent runaway loops (e.g. 1000)
- `wasm_memory_bytes` — cap JS memory (e.g. 64 MB)

### VFS quota

Set a per-project byte/file quota via `VfsQuota` to prevent one project from
consuming all storage. Pass it to the `InMemoryVfs` constructor or implement
quota enforcement in a custom VFS.

### No need for the JS runtime in agent tools

The `js` command is available inside the sandbox for the agent to use, but
the MCP server itself (the host) doesn't need it. The host talks to the VFS
directly; only sandboxed code uses the JS runtime.

### Auth is handled at the MCP transport layer

tinysandbox has no authentication. User identity and session validity are
managed by the MCP server (or the HTTP transport wrapping it). The
`sandbox` itself needs no auth — access control is about who gets a
`session_token` pointing to which sandbox.
