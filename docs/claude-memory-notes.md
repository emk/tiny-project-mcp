# Claude Code's memory subsystem, simplified

Memories are Markdown files with YAML front-matter:

```
---
name: memory-name-here
description: One-line description of this memory
---

Markdown memory content.
```

Claude will be shown a list of names and descriptions on session start.

Memory files are stored as "{name}.md".
