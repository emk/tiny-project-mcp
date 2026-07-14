# Pi agent background

This is a minimalist coding agent with only a few tools and a prompt smaller than 1.5k tokens. On benchmarks of local LLM models, it often _outperforms_ agents with more tools and 10k+ prompts. By keeping the tools and the prompt tiny, it seems to avoid confusing agents.

Key insight: `bash` replaces a great many tools, relying on the model's trained-in knowledge of the command-line.

## Commands

### read

Description: Read the contents of a file. Supports text files and images (jpg,
png, gif, webp, bmp). Images are sent as attachments. For text files, output
is truncated to 2000 lines or 50KB (whichever is hit first). Use offset/limit
for large files.

Parameters:
- path (string, required) — Path to the file to read (relative or absolute)
- offset (number, optional) — Line number to start reading from (1-indexed)
- limit (number, optional) — Maximum number of lines to read

### bash

Description: Execute a bash command in the current working directory. Returns
stdout and stderr. Output is truncated to the last 2000 lines or 50KB.

Parameters:
- command (string, required) — Bash command to execute
- timeout (number, optional) — Timeout in seconds

### edit

Description: Edit a single file using exact text replacement. Supports
multiple disjoint, non-overlapping edits in one call. Each oldText must match
a unique region of the original file.

IMPORTANT: Invalid edits fail with a clear error message.

Parameters:
- path (string, required) — Path to the file to edit
- edits (array, required) — Array of { oldText, newText } objects

### write

Description: Write content to a file. Creates the file if it doesn't exist,
overwrites if it does. Automatically creates parent directories.

Parameters:
- path (string, required) — Path to the file to write
- content (string, required) — Content to write to the file

## Prompt template

```
You are an expert coding assistant operating inside pi, a coding agent harness. You help users by reading files, executing commands, editing code, and writing new files.

Available tools:
${toolsList}

In addition to the tools above, you may have access to other custom tools depending on the project.

Guidelines:
${guidelines}

Pi documentation (read only when the user asks about pi itself, its SDK, extensions, themes, skills, or TUI):
- Main documentation: ${readmePath}
- Additional docs: ${docsPath}
- Examples: ${examplesPath} (extensions, custom tools, SDK)
- When reading pi docs or examples, resolve docs/... under Additional docs and examples/... under Examples, not the current working directory
- When asked about: extensions (docs/extensions.md, examples/extensions/), themes (docs/themes.md), skills (docs/skills.md), prompt templates (docs/prompt-templates.md), TUI components (docs/tui.md), keybindings (docs/keybindings.md), SDK integrations (docs/sdk.md), custom providers (docs/custom-provider.md), adding models (docs/models.md), pi packages (docs/packages.md)
- When working on pi topics, read the docs and examples, and follow .md cross-references before implementing
- Always read pi .md files completely and follow links to related docs (e.g., tui.md for TUI API details)`;
```

The Pi documentation stuff is irrelevant to us.

Guidelines are short and explain how to use tools where clarifications are helpful:

- `read`
  - "Use read to examine files instead of cat or sed."
- `write`:
  - "Use write only for new files or complete rewrites."
- `edit`
  - "Use edit for precise changes (edits[].oldText must match exactly)",
  - "When changing multiple separate locations in one file, use one edit call with multiple entries in edits[] instead of multiple edit calls"
  - "Each edits[].oldText is matched against the original file, not after earlier edits are applied. Do not emit overlapping or nested edits. Merge nearby changes into one edit."
  - "Keep edits[].oldText as small as possible while still being unique in the file. Do not pad with large unchanged regions."
- `bash` (none?)
