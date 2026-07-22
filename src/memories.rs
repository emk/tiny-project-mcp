//! Persistent memory system backed by the sandbox VFS.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::prelude::*;

/// A single memory with its full body content.
#[derive(Debug, Clone, PartialEq)]
pub struct Memory {
    /// Canonical name from the filename (safe for filesystem use).
    pub name: SafeName,
    /// One-line description shown to the model on session start.
    pub description: String,
    /// Markdown body of the memory.
    pub body: String,
}

/// Summary info for a memory, returned by [`list_memories`](MemoryManager::list_memories).
///
/// Omits the body to keep list responses small.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryInfo {
    /// Canonical name from the filename.
    pub name: SafeName,
    /// One-line description.
    pub description: String,
}

/// YAML front-matter stored inside each memory file.
///
/// We deliberately omit `name` — it's redundant with the filename.
/// Unknown fields (like `name` from Claude-style memories) are silently
/// ignored by serde's default behaviour.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
struct MemoryFrontMatter {
    description: String,
}

/// Manages memories for a single project.
///
/// Memories are stored as Markdown files with YAML front-matter under
/// `{project_dir}/memories/{name}.md`. Because they're regular files in
/// the sandbox VFS, they can be edited directly by agents. This module
/// is deliberately defensive when reading to handle potentially
/// malformed or invalid files.
///
/// # Layout
///
/// ```text
/// {project_dir}/
///   memories/
///     {name}.md
///     {name2}.md
/// ```
#[derive(Debug, Clone)]
pub struct MemoryManager {
    memories_dir: PathBuf,
}

impl MemoryManager {
    /// Create a new `MemoryManager` for the project at `project_dir`.
    ///
    /// Memories directory: `{project_dir}/memories/`.
    pub fn new(project_dir: &Path) -> Self {
        Self {
            memories_dir: project_dir.join("memories"),
        }
    }

    /// Build the path to a specific memory file: `memories/{name}.md`.
    fn memory_path(&self, name: &SafeName) -> PathBuf {
        self.memories_dir.join(format!("{}.md", name.as_ref()))
    }

    /// List all valid memories, returning name and description for each.
    ///
    /// Invalid memory files are logged with `warn!` and silently skipped:
    ///
    /// | Condition | Handling |
    /// |---|---|
    /// | `memories/` directory doesn't exist | Return empty list |
    /// | Not a `.md` file | Skip |
    /// | Non-UTF-8 filename | `warn!` and skip |
    /// | Filename not a valid [`SafeName`] | `warn!` and skip |
    /// | Missing `---` delimiters or no front-matter | `warn!` and skip |
    /// | YAML parsing failure | `warn!` and skip |
    /// | Empty `description` in front-matter | `warn!` and skip |
    pub fn list_memories(&self) -> Vec<MemoryInfo> {
        let dir = match fs::read_dir(&self.memories_dir) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Vec::new();
            }
            Err(e) => {
                warn!("failed to read memories directory: {e}");
                return Vec::new();
            }
        };

        let mut memories = Vec::new();

        for entry in dir {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    warn!("failed to read entry in memories directory: {e}");
                    continue;
                }
            };

            let path = entry.path();

            // Only process .md files
            if path.extension().map(|e| e != "md").unwrap_or(true) {
                continue;
            }

            // Get the file stem as the memory name
            let name_str = match path.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s,
                None => {
                    warn!(
                        "skipping non-UTF-8 filename in memories/: {}",
                        path.display()
                    );
                    continue;
                }
            };

            // Validate the name is safe for filesystem use
            let name = match SafeName::new(name_str) {
                Ok(n) => n,
                Err(_) => {
                    warn!(
                        "skipping memory with invalid name '{}' in {}",
                        name_str,
                        path.display()
                    );
                    continue;
                }
            };

            // Read and parse the file
            match parse_memory_file(&path) {
                Some(memory) => {
                    memories.push(MemoryInfo {
                        name,
                        description: memory.description,
                    });
                }
                None => {
                    warn!("failed to parse memory file: {}", path.display());
                }
            }
        }

        // Sort by name for deterministic ordering
        memories.sort_by(|a, b| a.name.cmp(&b.name));
        memories
    }

    /// Read a single memory by name.
    ///
    /// Returns an error if the file doesn't exist or can't be parsed.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn read_memory(&self, name: &SafeName) -> Result<Memory> {
        let path = self.memory_path(name);
        parse_memory_file(&path).ok_or_else(|| {
            miette::miette!("memory '{name}' not found or could not be parsed")
        })
    }

    /// Write (create or update) a memory.
    ///
    /// Creates the `memories/` directory if it doesn't exist.
    /// Uses `serde_saphyr` to serialize the front-matter, so the
    /// `description` field is properly escaped.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn write_memory(
        &self,
        name: &SafeName,
        description: &str,
        body: &str,
    ) -> Result<()> {
        // Ensure the memories directory exists
        fs::create_dir_all(&self.memories_dir).map_err(|e| {
            miette::miette!("failed to create memories directory: {e}")
        })?;

        // Serialize front-matter via serde_saphyr
        let fm = MemoryFrontMatter {
            description: description.to_string(),
        };
        let yaml = serde_saphyr::to_string(&fm).map_err(|e| {
            miette::miette!("failed to serialize memory front-matter: {e}")
        })?;

        let content = format!("---\n{}---\n{}", yaml, body);

        fs::write(self.memory_path(name), &content).map_err(|e| {
            miette::miette!("failed to write memory '{name}': {e}")
        })?;

        Ok(())
    }

    /// Check whether a memory file exists.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn memory_exists(&self, name: &SafeName) -> bool {
        self.memory_path(name).is_file()
    }
}

// ---------------------------------------------------------------------------
// Internal helpers — no public items below this line
// ---------------------------------------------------------------------------

/// Split `---`-delimited YAML front-matter from markdown body.
///
/// Expects the standard format:
///
/// ```text
/// ---\n
/// <YAML>\n
/// ---\n
/// <body>
/// ```
///
/// Returns `(front_matter_text, body_text)` or `None` if the input doesn't
/// start with a `---` delimiter.
fn split_front_matter(content: &str) -> Option<(&str, &str)> {
    let parts: Vec<&str> = content.splitn(3, "---\n").collect();

    // Must start with "---\n" -> first part is empty string
    if parts.len() < 3 || !parts[0].is_empty() {
        return None;
    }

    Some((parts[1].trim(), parts[2]))
}

/// Read and parse a memory from a file at the given path.
/// Returns `None` if the file doesn't exist or can't be parsed.
fn parse_memory_file(path: &Path) -> Option<Memory> {
    let content = fs::read_to_string(path).ok()?;

    // Split front-matter from body
    let (yaml_text, body) = split_front_matter(&content)?;

    // If YAML is empty, there's no valid front-matter
    if yaml_text.is_empty() {
        return None;
    }

    // Parse YAML front-matter via serde_saphyr
    let fm: MemoryFrontMatter = serde_saphyr::from_str(yaml_text).ok()?;

    // Description must be non-empty
    if fm.description.is_empty() {
        return None;
    }

    // Extract name from filename (strip extension)
    let name_str = path.file_stem().and_then(|s| s.to_str())?;
    let name = SafeName::new(name_str).ok()?;

    Some(Memory {
        name,
        description: fm.description,
        body: body.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use assert_fs::{TempDir, prelude::*};

    use super::*;

    // -------------------------------------------------------------------
    // Helper
    // -------------------------------------------------------------------

    fn safe(name: &str) -> SafeName {
        SafeName::new(name).unwrap()
    }

    fn setup_manager() -> (MemoryManager, TempDir) {
        let dir = TempDir::new().unwrap();
        let project_dir = dir.child("my-project");
        project_dir.create_dir_all().unwrap();
        let mgr = MemoryManager::new(project_dir.path());
        (mgr, dir)
    }

    fn write_raw(path: &std::path::Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    // -------------------------------------------------------------------
    // split_front_matter
    // -------------------------------------------------------------------

    #[test]
    fn split_standard() {
        let (yaml, body) =
            split_front_matter("---\ndesc: hi\n---\nbody text").unwrap();
        assert_eq!(yaml, "desc: hi");
        assert_eq!(body, "body text");
    }

    #[test]
    fn split_empty_body() {
        let (yaml, body) = split_front_matter("---\ndesc: hi\n---\n").unwrap();
        assert_eq!(yaml, "desc: hi");
        assert_eq!(body, "");
    }

    #[test]
    fn split_no_delimiter_returns_none() {
        assert!(split_front_matter("just plain text").is_none());
    }

    #[test]
    fn split_opening_only_returns_none() {
        assert!(split_front_matter("---\ndesc: hi").is_none());
    }

    #[test]
    fn split_no_yaml() {
        let parts: Vec<&str> =
            "---\n---\nbody text".splitn(3, "---\n").collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "");
        assert_eq!(parts[1], "");
        assert_eq!(parts[2], "body text");
        let (yaml, body) = split_front_matter("---\n---\nbody text").unwrap();
        assert_eq!(yaml, "");
        assert_eq!(body, "body text");
    }

    // -------------------------------------------------------------------
    // MemoryManager: write_memory / read_memory
    // -------------------------------------------------------------------

    #[test]
    fn write_then_read_roundtrip() {
        let (mgr, _dir) = setup_manager();
        let name = safe("test-memory");

        mgr.write_memory(&name, "A test memory", "## Content\n\nHello!")
            .unwrap();

        let mem = mgr.read_memory(&name).unwrap();
        assert_eq!(mem.name, name);
        assert_eq!(mem.description, "A test memory");
        assert_eq!(mem.body, "## Content\n\nHello!");
    }

    #[test]
    fn read_nonexistent_errors() {
        let (mgr, _dir) = setup_manager();
        let err = mgr.read_memory(&safe("ghost")).unwrap_err();
        assert!(err.to_string().contains("not found"));
    }

    #[test]
    fn memory_exists_after_write() {
        let (mgr, _dir) = setup_manager();
        let name = safe("present");

        assert!(!mgr.memory_exists(&name));
        mgr.write_memory(&name, "exists", "body").unwrap();
        assert!(mgr.memory_exists(&name));
    }

    // -------------------------------------------------------------------
    // MemoryManager: list_memories
    // -------------------------------------------------------------------

    #[test]
    fn list_memories_empty_when_no_dir() {
        let dir = TempDir::new().unwrap();
        let mgr = MemoryManager::new(dir.child("empty-project").path());
        assert!(mgr.list_memories().is_empty());
    }

    #[test]
    fn list_memories_returns_sorted() {
        let (mgr, _dir) = setup_manager();

        mgr.write_memory(&safe("z-last"), "Z", "z body").unwrap();
        mgr.write_memory(&safe("a-first"), "A", "a body").unwrap();
        mgr.write_memory(&safe("m-middle"), "M", "m body").unwrap();

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 3);
        assert_eq!(mems[0].name, safe("a-first"));
        assert_eq!(mems[1].name, safe("m-middle"));
        assert_eq!(mems[2].name, safe("z-last"));
    }

    // -------------------------------------------------------------------
    // Defensive parsing: skip invalid files with warn!
    // -------------------------------------------------------------------

    #[test]
    fn skips_dotfiles_in_memories() {
        let (mgr, dir) = setup_manager();
        let mem_dir = dir.child("my-project").child("memories");
        mem_dir.create_dir_all().unwrap();

        write_raw(
            mem_dir.child(".hidden.md").path(),
            "---\ndescription: hidden\n---\nbody",
        );
        write_raw(
            mem_dir.child("visible.md").path(),
            "---\ndescription: visible\n---\nbody",
        );

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 1);
        assert_eq!(mems[0].name, safe("visible"));
    }

    #[test]
    fn skips_invalid_safe_name() {
        let (mgr, dir) = setup_manager();
        let mem_dir = dir.child("my-project").child("memories");
        mem_dir.create_dir_all().unwrap();

        // Name with invalid characters (SafeName rejects these)
        write_raw(
            mem_dir.child("bad name!.md").path(),
            "---\ndescription: x\n---\nbody",
        );
        write_raw(
            mem_dir.child("valid.md").path(),
            "---\ndescription: ok\n---\nbody",
        );

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 1);
        assert_eq!(mems[0].name, safe("valid"));
    }

    #[test]
    fn skips_non_md_files() {
        let (mgr, dir) = setup_manager();
        let mem_dir = dir.child("my-project").child("memories");
        mem_dir.create_dir_all().unwrap();

        write_raw(mem_dir.child("readme.txt").path(), "not a memory");
        write_raw(
            mem_dir.child("real.md").path(),
            "---\ndescription: real\n---\nbody",
        );

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 1);
        assert_eq!(mems[0].name, safe("real"));
    }

    #[test]
    fn skips_no_front_matter() {
        let (mgr, dir) = setup_manager();
        let mem_dir = dir.child("my-project").child("memories");
        mem_dir.create_dir_all().unwrap();

        write_raw(
            mem_dir.child("nofm.md").path(),
            "just plain text without front-matter",
        );
        write_raw(
            mem_dir.child("withfm.md").path(),
            "---\ndescription: good\n---\nbody",
        );

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 1);
        assert_eq!(mems[0].name, safe("withfm"));
    }

    #[test]
    fn skips_empty_description() {
        let (mgr, dir) = setup_manager();
        let mem_dir = dir.child("my-project").child("memories");
        mem_dir.create_dir_all().unwrap();

        write_raw(
            mem_dir.child("empty-desc.md").path(),
            "---\ndescription: ''\n---\nbody",
        );
        write_raw(
            mem_dir.child("good.md").path(),
            "---\ndescription: nice\n---\nbody",
        );

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 1);
        assert_eq!(mems[0].name, safe("good"));
    }

    #[test]
    fn skips_bad_yaml() {
        let (mgr, dir) = setup_manager();
        let mem_dir = dir.child("my-project").child("memories");
        mem_dir.create_dir_all().unwrap();

        write_raw(
            mem_dir.child("badyaml.md").path(),
            "---\n[[[[bad yaml\n---\nbody",
        );
        write_raw(
            mem_dir.child("good.md").path(),
            "---\ndescription: fine\n---\nbody",
        );

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 1);
        assert_eq!(mems[0].name, safe("good"));
    }

    #[test]
    fn ignores_unknown_fields() {
        // Claude-style memories include `name`, which we should ignore
        let (mgr, dir) = setup_manager();
        let mem_dir = dir.child("my-project").child("memories");
        mem_dir.create_dir_all().unwrap();

        write_raw(
            mem_dir.child("claude-style.md").path(),
            "---\nname: some-name\ndescription: from claude\n---\nbody text",
        );

        let mems = mgr.list_memories();
        assert_eq!(mems.len(), 1);
        assert_eq!(mems[0].description, "from claude");
    }

    // -------------------------------------------------------------------
    // File format verification
    // -------------------------------------------------------------------

    #[test]
    fn written_file_has_correct_format() {
        let (mgr, dir) = setup_manager();
        let name = safe("format-check");

        mgr.write_memory(&name, "My desc", "**bold**").unwrap();

        let path = dir
            .child("my-project")
            .child("memories")
            .child("format-check.md");
        let content = std::fs::read_to_string(path.path()).unwrap();

        // Should start with front-matter
        assert!(content.starts_with("---\ndescription:"));
        // Should have closing delimiter
        assert!(content.contains("---\n"));
        // Should contain body
        assert!(content.contains("**bold**"));
    }

    #[test]
    fn write_updates_existing() {
        let (mgr, _dir) = setup_manager();
        let name = safe("updatable");

        mgr.write_memory(&name, "v1 description", "v1 body")
            .unwrap();
        let v1 = mgr.read_memory(&name).unwrap();
        assert_eq!(v1.description, "v1 description");

        mgr.write_memory(&name, "v2 description", "v2 body")
            .unwrap();
        let v2 = mgr.read_memory(&name).unwrap();
        assert_eq!(v2.description, "v2 description");
        assert_eq!(v2.body, "v2 body");
    }
}
