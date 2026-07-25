# MCP API

## Tools

### Project management

#### list_projects

List the user's existing projects.

```
tool list_projects
→ string[] — Project names. C identifier characters + `-`.
```

#### create_or_load_project

Open an existing project or create a new one. Returns a session token that must be passed to all subsequent agent and memory calls. Also returns the initial project state.

```
tool create_or_load_project
  name: string — Project name. C identifier characters + `-`.
→ {
    session_token: string,  // Opaque token for subsequent calls.
    project: string,        // Normalised project name.
    prompt?: string,        // Contents of /AGENTS.md, or null if absent.
    files: string[],        // Paths under /files/.
    memories: {             // Memories stored under /memories/.
      name: string,
      description: string
    }[]
  }
```

**NOT INCLUDED IN RUNTIME DOCS GIVEN TO THE LLM:** The `session_token` exists _only_ make sure the agent calls `create_or_load_project` to get the prompt, file list and memory summary before working with the project. It could be a per-project constant, or actually just an encoded version of the project name, unencoded by the server on every call. Think of it as a digital poka-yoke device, not as the session token it pretends to be for the caller.

### Agent tools

Standard `pi`-style agent tools, with a `session_token` first parameter. The guidelines below are from the `pi` agent design: they keep the prompt tiny and rely on the model's existing command-line knowledge.

#### project_read

Read the contents of a file. Supports text files. The original supports (jpg, png, gif, webp, bmp), which were sent as attachments, but we don't (yet). For text files, output is truncated to 2000 lines or 50 KB (whichever is hit first). Use offset/limit for large files.

**Pi-agent guidelines:** Use `project_read` to examine files instead of `cat` or `sed`.

```
tool project_read
  session_token: string  — Project session token from create_or_load_project.
  path: string           — Path inside the sandbox VFS (relative or absolute).
  offset?: number        — Line number to start reading from (1-indexed).
  limit?: number         — Maximum number of lines to read.
→ string
```

#### project_bash

Execute a bash command inside the project sandbox. Returns stdout and stderr. Output is truncated to the last 2000 lines or 50 KB.

```
tool project_bash
  session_token: string  — Project session token from create_or_load_project.
  command: string        — Bash command to execute.
  timeout?: number       — Timeout in seconds.
→ string
```

#### project_edit

Edit a single file using exact text replacement. Supports multiple disjoint, non-overlapping edits in one call. Each `oldText` must match a unique region of the original file. Invalid edits fail with a clear error message.

**Pi-agent guidelines:**
- Keep `edits[].oldText` as small as possible while still being unique in the file. Do not pad with large unchanged regions.
- Each `edits[].oldText` is matched against the original file, not after earlier edits are applied. Do not emit overlapping or nested edits. Merge nearby changes into one edit.
- When changing multiple separate locations in one file, use one tool call with multiple entries in `edits[]` instead of multiple tool calls.

```
tool project_edit
  session_token: string  — Project session token from create_or_load_project.
  path: string           — Path to the file to edit.
  edits: {
    oldText: string,     — Exact text to replace (must match exactly one region).
    newText: string      — Replacement text.
  }[]
→ string
```

#### project_write

Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories.

**Pi-agent guidelines:** Use `project_write` only for new files or complete rewrites. For targeted changes, prefer `project_edit`.

```
tool project_write
  session_token: string  — Project session token from create_or_load_project.
  path: string           — Path to the file to write.
  content: string        — Content to write to the file.
→ string
```

### Memory tools

#### write_memory

Create or update a memory. Memories are Markdown files with YAML front-matter stored under `/memories/{name}.md`.

```
tool write_memory
  session_token: string  — Project session token from create_or_load_project.
  name: string           — Memory name (used as the filename).
  description: string    — One-line description shown to the model on session start.
  body: string           — Markdown body (the memory content).
→ void
```

#### read_memory

Read a single memory by name.

```
tool read_memory
  session_token: string  — Project session token from create_or_load_project.
  name: string           — Memory name.
→ { description: string, body: string }
```

#### list_memories

List all memories with their names and descriptions.

```
tool list_memories
  session_token: string  — Project session token from create_or_load_project.
→ { name: string, description: string }[]
```

## Resources

#### project_files

Read a file from the project's VFS. Resources are read-only; use agent tools or memory tools to modify files.

```
resource project_files://{project}/{path}
  → text content
```
