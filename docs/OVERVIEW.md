# tinysandbox-projects-mcp

The goal of this project: Provide a single, self-contained MCP that upgrades basic web-based LLM chat UIs with a notion of project state and a simple CLI sandbox.

Projects are inspired by the Claude web UI. In the original design, they include:

- A set of conversations.
- A per-project prompt.
- Per-project file storage.
- Per-project memories.

The "set of associated conversations" requires integrated support from the web UI, and it can't be simulated with an MCP.

The initial target web chat UI is `llama-server`'s built-in web UI, which relies entirely on client-side storage to store state. It's actually really nice, but you can't access conversations from multiple devices.

## `tinysandbox`: A neat sandbox tool with VFS and JS support

See [tinysandbox](https://github.com/danthegoodman1/tinysandbox) for an overview. This uses Rust to emulate a `bash` shell, basic GNU CLI commands, `jq` and a `js` command that uses a WASM sandbox to run a JS interpreter (available as the `js` command on the CLI, a bit like a super-basic `node` clone with an `fs` module).

This has a VFS layer that can be configured to use persistent storage.

## MCP design notes

Sandbox authentication uses bearer tokens. Bearer tokens are base64("user:password"),
where the password is a 256-bit random hex string. The server stores only the argon2
hash and validates the Bearer token by decoding it to user+pass and running the
standard verification. This gives MCP clients a clean Bearer auth flow without storing
cleartext tokens.

Each user has their own sandboxes, and the MCP

```
/// List the user's project names. Names are C identifier characers + `-`.
list_projects(name: string) -> string[]

/// Start using a specific project. Returns a token used to call other APIs.
create_or_load_project(name: string)
  → {
      session_token: string,     // Used to access the project.
      project: string,           // "hello"
      prompt?: string,           // content of /AGENTS.md, or null
      files: string[],           // ["/files/todo.md", "/files/README.md", ...]
      memories: {                // [{name, description}, ...]
        name: string,            // "auth-decision"
        description: string      // "OAuth2 with PKCE decision"
      }[]
    }
```

Sandbox filesystem:

- `AGENTS.md`: Prompt
- `memories/{name}.md`: Memory files.
- `files/*`: Reference files that are listed on startup.
- Anything else, including the top-level is fine.

Agent API:

- Use [`pi`'s agent API](./pi-agent-background.md), but add a first parameter `session_token`.

Memory API:

See [Claude memory notes](./claude-memory-notes.md).

- `write_memory(session_token: string, name: string, description: string, body: string)`
- `read_memory(session_token: string, name: string) -> { description: string, body: string }`
- `list_memory(session_token: string) -> { name: string, description: string }[]`

Anything more complicated with files and memories uses `bash`.
