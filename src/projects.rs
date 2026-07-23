//! Project lifecycle management (create, load, read/write files).

use std::{fs, path::PathBuf};

use crate::{
    memories::{MemoryInfo, MemoryManager},
    prelude::*,
};

/// The response from `create_or_load_project`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectInfo {
    /// Opaque session token for subsequent MCP tool calls.
    pub session_token: SessionToken,
    /// The normalized project name.
    pub project: SafeName,
    /// Contents of `/AGENTS.md`, or `None` if the file doesn't exist.
    pub prompt: Option<String>,
    /// Paths under `/files/`, e.g. `["/files/todo.md", "/files/README.md"]`.
    pub files: Vec<String>,
    /// Memories stored under `/memories/`.
    pub memories: Vec<MemoryInfo>,
}

/// Manages projects for a specific user on disk.
///
/// Layout:
/// ```text
/// {state_dir}/
///   users/
///     {username}/
///       projects/
///         {project_name}/
///           AGENTS.md       (optional, created on demand)
///           memories/
///           files/
///           ...
///         {project_name2}/
/// ```
///
/// All project-name parameters are [`SafeName`] values, ensuring that only
/// validated names reach the filesystem.
#[derive(Debug, Clone)]
pub struct ProjectManager {
    state_dir: PathBuf,
    user: SafeName,
}

impl ProjectManager {
    /// Create a new `ProjectManager` for the given user.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn new(state_dir: impl Into<PathBuf>, user: SafeName) -> Self {
        Self {
            state_dir: state_dir.into(),
            user,
        }
    }

    /// The username this manager is scoped to.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn user(&self) -> &SafeName {
        &self.user
    }

    /// Path to this user's projects directory.
    pub fn projects_dir(&self) -> PathBuf {
        self.state_dir
            .join("users")
            .join(self.user.as_ref())
            .join("projects")
    }

    /// Path to a specific project directory.
    pub fn project_dir(&self, project: &SafeName) -> PathBuf {
        self.projects_dir().join(project.as_ref())
    }

    /// Create a [`MemoryManager`] for the given project.
    pub fn memory_manager(&self, project: &SafeName) -> MemoryManager {
        MemoryManager::new(&self.project_dir(project))
    }

    /// Create a [`FileManager`](crate::files::FileManager) for the given
    /// project.
    ///
    /// The project directory must already exist (created by
    /// [`create_project`](Self::create_project) or
    /// [`create_or_load_project`](Self::create_or_load_project)).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn file_manager(
        &self,
        project: &SafeName,
    ) -> Result<crate::files::FileManager> {
        let project_dir = self.project_dir(project);
        crate::files::FileManager::new(&project_dir)
    }

    /// Create a new project directory.
    ///
    /// Creates an empty project directory. Errors if the project already
    /// exists. The caller is responsible for seeding `AGENTS.md`, memories,
    /// files, etc.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn create_project(&self, project: &SafeName) -> Result<()> {
        let project_dir = self.project_dir(project);

        if project_dir.is_dir() {
            miette::bail!("project '{project}' already exists");
        }

        fs::create_dir_all(&project_dir).map_err(|e| {
            miette::miette!("failed to create project directory: {e}")
        })?;

        Ok(())
    }

    /// List all projects for this user.
    ///
    /// Only returns names that pass [`SafeName::new`] validation.
    /// Names that fail validation are silently skipped (they may be
    /// filesystem cruft from other tools).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn list_projects(&self) -> Result<Vec<SafeName>> {
        let projects_dir = self.projects_dir();

        if !projects_dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut projects = Vec::new();

        let entries = fs::read_dir(&projects_dir).map_err(|e| {
            miette::miette!("failed to read projects directory: {e}")
        })?;

        for entry in entries {
            let entry = entry.map_err(|e| {
                miette::miette!("failed to read directory entry: {e}")
            })?;
            let path = entry.path();

            // Skip non-directory entries
            if !path.is_dir() {
                continue;
            }

            let name_str =
                path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                    miette::miette!(
                        "non-UTF-8 filename in projects directory: {}",
                        path.display()
                    )
                })?;

            if let Ok(name) = SafeName::new(name_str) {
                projects.push(name);
            }
        }

        projects.sort();
        Ok(projects)
    }

    /// Check whether a project exists (has a directory in the user's
    /// projects dir).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn project_exists(&self, project: &SafeName) -> bool {
        self.project_dir(project).is_dir()
    }

    /// Create or load a project, returning its current state.
    ///
    /// If the project directory doesn't exist, it is created first.
    /// Then `AGENTS.md` is read (if present) and files under `files/`
    /// are listed. Non-UTF-8 filenames inside `files/` are skipped with
    /// a `warn!` log — they can be created by sandbox commands and
    /// are not worth erroring over.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn create_or_load_project(
        &self,
        project: &SafeName,
    ) -> Result<ProjectInfo> {
        let project_dir = self.project_dir(project);

        // Ensure the project directory exists.
        if !project_dir.is_dir() {
            fs::create_dir_all(&project_dir).map_err(|e| {
                miette::miette!("failed to create project directory: {e}")
            })?;
        }

        // Read AGENTS.md if present.
        let prompt = read_optional(&project_dir.join("AGENTS.md"))
            .map_err(|e| miette::miette!("failed to read AGENTS.md: {e}"))?;

        // List files under /files/.
        let files = list_files_dir(&project_dir.join("files"));

        // List memories.
        let memories = self.memory_manager(project).list_memories();

        Ok(ProjectInfo {
            session_token: SessionToken::from(project),
            project: project.clone(),
            prompt,
            files,
            memories,
        })
    }

    /// Create a sandbox for the given project directory.
    ///
    /// The project directory must already exist (created by
    /// [`create_project`](Self::create_project) or
    /// [`create_or_load_project`](Self::create_or_load_project)).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn create_sandbox(
        &self,
        project: &SafeName,
    ) -> Result<crate::sandboxes::Sandbox> {
        let project_dir = self.project_dir(project);

        if !project_dir.is_dir() {
            miette::bail!("project '{project}' does not exist");
        }

        crate::sandboxes::Sandbox::new(project_dir)
    }
}

/// Read a file's contents if it exists, returning `None` if absent.
fn read_optional(path: &std::path::Path) -> std::io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// List regular files inside `files/` as `"/files/{name}"` strings.
///
/// Non-UTF-8 filenames are skipped with a `warn!` — they can be created
/// by sandbox commands and are not worth erroring over.
fn list_files_dir(files_dir: &std::path::Path) -> Vec<String> {
    let dir = match fs::read_dir(files_dir) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Vec::new();
        }
        Err(e) => {
            warn!("failed to read files directory: {e}");
            return Vec::new();
        }
    };

    let mut files = Vec::new();
    for entry in dir {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                warn!("failed to read entry in files directory: {e}");
                continue;
            }
        };

        // Only include regular files.
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }

        let file_name = entry.file_name();
        let name_str = match file_name.to_str() {
            Some(s) => s,
            None => {
                warn!(
                    "skipping non-UTF-8 filename in files/: {}",
                    entry.path().display()
                );
                continue;
            }
        };

        // Skip hidden files and dotfiles (like .gitkeep) — they are not
        // user-visible content files.
        if name_str.starts_with('.') {
            continue;
        }

        files.push(format!("/files/{name_str}"));
    }

    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use assert_fs::{TempDir, prelude::*};

    use super::*;

    fn safe(name: &str) -> SafeName {
        SafeName::new(name).unwrap()
    }

    fn ensure_projects_dir(dir: &TempDir) {
        dir.child("users")
            .child("alice")
            .child("projects")
            .create_dir_all()
            .unwrap();
    }

    fn create_projects_dir_and_manager() -> (ProjectManager, TempDir) {
        let dir = TempDir::new().unwrap();
        let user = safe("alice");
        let mgr = ProjectManager::new(dir.path(), user);
        ensure_projects_dir(&dir);
        (mgr, dir)
    }

    #[test]
    fn test_create_project_creates_directory() {
        let (mgr, dir) = create_projects_dir_and_manager();
        let project = safe("hello");

        mgr.create_project(&project).unwrap();

        assert!(
            dir.child("users")
                .child("alice")
                .child("projects")
                .child("hello")
                .path()
                .is_dir()
        );
        // Project starts empty
        assert!(
            dir.child("users")
                .child("alice")
                .child("projects")
                .child("hello")
                .path()
                .read_dir()
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[test]
    fn test_create_project_duplicate() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        let project = safe("hello");

        mgr.create_project(&project).unwrap();
        let err = mgr.create_project(&project).unwrap_err();
        assert!(err.to_string().contains("already exists"));
    }

    #[test]
    fn test_list_projects_empty() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        let projects = mgr.list_projects().unwrap();
        assert!(projects.is_empty());
    }

    #[test]
    fn test_list_projects_sorted() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        let projects = &[safe("b"), safe("a"), safe("c")];
        for p in projects {
            mgr.create_project(p).unwrap();
        }

        let listed = mgr.list_projects().unwrap();
        assert_eq!(listed, vec![safe("a"), safe("b"), safe("c")]);
    }

    #[test]
    fn test_list_projects_skips_invalid_dirs() {
        let (mgr, dir) = create_projects_dir_and_manager();

        mgr.create_project(&safe("valid")).unwrap();

        // Simulate filesystem cruft
        let projects_dir = dir.child("users").child("alice").child("projects");
        projects_dir.child(".hidden").create_dir_all().unwrap();
        projects_dir
            .child("not-a-dir")
            .write_str("file content")
            .unwrap();

        let listed = mgr.list_projects().unwrap();
        assert_eq!(listed, vec![safe("valid")]);
    }

    #[test]
    fn test_list_projects_without_projects_dir_returns_empty() {
        // User exists but has never created a project — no projects dir
        let dir = TempDir::new().unwrap();
        dir.child("users").child("alice").create_dir_all().unwrap();
        let mgr = ProjectManager::new(dir.path(), safe("alice"));

        let listed = mgr.list_projects().unwrap();
        assert!(listed.is_empty());
    }

    #[test]
    fn test_project_exists_after_create() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        let project = safe("hello");

        assert!(!mgr.project_exists(&project));
        mgr.create_project(&project).unwrap();
        assert!(mgr.project_exists(&project));
    }

    #[test]
    fn test_project_exists_for_nonexistent() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        assert!(!mgr.project_exists(&safe("nonexistent")));
    }

    #[test]
    fn test_user_is_stored() {
        let dir = TempDir::new().unwrap();
        let mgr = ProjectManager::new(dir.path(), safe("bob"));
        assert_eq!(mgr.user().as_ref(), "bob");
    }

    // -------------------------------------------------------------------
    // create_or_load_project
    // -------------------------------------------------------------------

    #[test]
    fn test_create_or_load_project_creates_dir_and_returns_empty() {
        let (mgr, dir) = create_projects_dir_and_manager();
        let project = safe("fresh");

        let info = mgr.create_or_load_project(&project).unwrap();

        assert_eq!(info.project, project);
        assert!(info.prompt.is_none());
        assert!(info.files.is_empty());

        // Verify the directory was created
        assert!(
            dir.child("users")
                .child("alice")
                .child("projects")
                .child("fresh")
                .path()
                .is_dir()
        );
    }

    #[test]
    fn test_create_or_load_project_loads_existing() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        let project = safe("existing");

        // Create once
        let info1 = mgr.create_or_load_project(&project).unwrap();
        assert_eq!(info1.project, project);

        // Load again — should be a no-op
        let info2 = mgr.create_or_load_project(&project).unwrap();
        assert_eq!(info2, info1);
    }

    #[test]
    fn test_create_or_load_project_reads_agents_md() {
        let (mgr, dir) = create_projects_dir_and_manager();
        let project = safe("guided");

        // Create project and write AGENTS.md
        let project_dir = dir
            .child("users")
            .child("alice")
            .child("projects")
            .child("guided");
        project_dir.create_dir_all().unwrap();
        project_dir
            .child("AGENTS.md")
            .write_str("# agent prompt\n\nBe helpful.\n")
            .unwrap();

        let info = mgr.create_or_load_project(&project).unwrap();
        assert_eq!(
            info.prompt.as_deref(),
            Some("# agent prompt\n\nBe helpful.\n")
        );
    }

    #[test]
    fn test_create_or_load_project_lists_files() {
        let (mgr, dir) = create_projects_dir_and_manager();
        let project = safe("filed");

        // Create project and seed files/
        let project_dir = dir
            .child("users")
            .child("alice")
            .child("projects")
            .child("filed");
        project_dir.create_dir_all().unwrap();
        let files_dir = project_dir.child("files");
        files_dir.create_dir_all().unwrap();
        files_dir.child("todo.md").write_str("things").unwrap();
        files_dir.child("README.md").write_str("# read").unwrap();

        let info = mgr.create_or_load_project(&project).unwrap();
        assert_eq!(info.files, vec!["/files/README.md", "/files/todo.md"]);
    }

    #[test]
    fn test_create_or_load_project_skips_dotfiles_and_subdirs() {
        let (mgr, dir) = create_projects_dir_and_manager();
        let project = safe("skips");

        let project_dir = dir
            .child("users")
            .child("alice")
            .child("projects")
            .child("skips");
        project_dir.create_dir_all().unwrap();
        let files_dir = project_dir.child("files");
        files_dir.create_dir_all().unwrap();
        // Visible file
        files_dir.child("doc.md").write_str("ok").unwrap();
        // Dotfile (like .gitkeep)
        files_dir.child(".gitkeep").write_str("").unwrap();
        // Subdirectory (not a file)
        let sub = files_dir.child("sub");
        sub.create_dir_all().unwrap();
        sub.child("nested.md").write_str("nested").unwrap();

        let info = mgr.create_or_load_project(&project).unwrap();
        assert_eq!(info.files, vec!["/files/doc.md"]);
    }

    #[test]
    fn test_create_or_load_project_handles_missing_files_dir() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        let project = safe("nofiles");

        // Create project with no files/ dir
        mgr.create_or_load_project(&project).unwrap();

        // Loading again should still work
        let info = mgr.create_or_load_project(&project).unwrap();
        assert!(info.files.is_empty());
    }

    // -------------------------------------------------------------------
    // create_sandbox
    // -------------------------------------------------------------------

    #[test]
    fn test_create_sandbox_uses_correct_root_dir() {
        let (mgr, dir) = create_projects_dir_and_manager();
        let project = safe("my-project");

        // Ensure the project directory exists.
        mgr.create_project(&project).unwrap();

        let sandbox = mgr.create_sandbox(&project).unwrap();

        // The sandbox root should match the canonicalized project dir.
        let expected: std::path::PathBuf = dir
            .child("users")
            .child("alice")
            .child("projects")
            .child("my-project")
            .path()
            .canonicalize()
            .unwrap();
        assert_eq!(sandbox.root_dir(), expected);
    }

    // -------------------------------------------------------------------
    // file_manager
    // -------------------------------------------------------------------

    #[test]
    fn test_file_manager_uses_correct_root_dir() {
        let (mgr, dir) = create_projects_dir_and_manager();
        let project = safe("file-mgr-test");

        // Ensure the project directory exists.
        mgr.create_project(&project).unwrap();

        let fm = mgr.file_manager(&project).unwrap();

        // The file manager root should match the canonicalized project dir.
        let expected: std::path::PathBuf = dir
            .child("users")
            .child("alice")
            .child("projects")
            .child("file-mgr-test")
            .path()
            .canonicalize()
            .unwrap();
        assert_eq!(fm.root_dir(), expected);
    }

    #[test]
    fn test_create_sandbox_errors_for_nonexistent_project() {
        let (mgr, _dir) = create_projects_dir_and_manager();
        let project = safe("ghost");

        match mgr.create_sandbox(&project) {
            Err(err) => {
                let msg = format!("{err}");
                assert!(msg.contains("does not exist"), "{msg}");
            }
            Ok(_) => panic!("expected error for nonexistent project"),
        }
    }

    // -------------------------------------------------------------------
    // Helper: read_optional
    // -------------------------------------------------------------------

    #[test]
    fn test_read_optional_present() {
        let dir = TempDir::new().unwrap();
        let path = dir.child("test.txt").path().to_path_buf();
        std::fs::write(&path, "hello").unwrap();
        assert_eq!(read_optional(&path).unwrap(), Some("hello".into()));
    }

    #[test]
    fn test_read_optional_missing() {
        let dir = TempDir::new().unwrap();
        let path = dir.child("nonexistent.txt").path().to_path_buf();
        assert_eq!(read_optional(&path).unwrap(), None);
    }

    // -------------------------------------------------------------------
    // Helper: list_files_dir
    // -------------------------------------------------------------------

    #[test]
    fn test_list_files_dir_missing_dir_returns_empty() {
        let dir = TempDir::new().unwrap();
        let path = dir.child("not-a-dir").path().to_path_buf();
        let files = list_files_dir(&path);
        assert!(files.is_empty());
    }
}
