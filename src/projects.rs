use std::fs;
use std::path::PathBuf;

use crate::prelude::*;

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
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::TempDir;
    use assert_fs::prelude::*;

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

    #[test]
    fn test_project_manager_is_clone_and_send() {
        // Compile-time check: ProjectManager derives Clone.
        // If it's also Send + Sync (which it should be, since it only
        // holds a PathBuf and a SafeName), that's a bonus for future use.
        let dir = TempDir::new().unwrap();
        let mgr = ProjectManager::new(dir.path(), safe("alice"));
        let _cloned = mgr.clone();
    }

    #[test]
    fn test_project_dir_structure() {
        let dir = TempDir::new().unwrap();
        let user = safe("charlie");
        let mgr = ProjectManager::new(dir.path(), user);
        let project = safe("my-project");
        let pdir = mgr.project_dir(&project);

        // Check the path components without creating anything
        let path_str = pdir.to_string_lossy();
        assert!(path_str.contains("users"));
        assert!(path_str.contains("charlie"));
        assert!(path_str.contains("projects"));
        assert!(path_str.contains("my-project"));
    }
}
