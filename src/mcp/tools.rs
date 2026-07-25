//! MCP tool handlers for project sandbox operations.
//!
//! Implements all project-facing tools: `project_read`, `project_write`,
//! `project_edit`, `project_bash`, `list_projects`, `create_or_load_project`,
//! `write_memory`, `read_memory`, and `list_memories`. Each extracts the authenticated user from the HTTP
//! request, decodes the session token, and delegates to the corresponding
//! internal API.
//!
//! All errors are returned as `[{message}]` per pi-agent convention.

// Everything in this module is unused until the handler is wired
// into a running server.
#![allow(dead_code)]

use std::sync::Arc;

use rmcp::{
    ServerHandler,
    handler::server::{
        router::tool::ToolRouter, tool::Extension, wrapper::Parameters,
    },
    model::{Implementation, ServerCapabilities, ServerInfo},
    schemars, tool, tool_handler, tool_router,
};

use crate::{
    files::Edit,
    mcp::server::{AppState, UserInfo},
    prelude::*,
    projects::ProjectManager,
    sandboxes::SandboxOutput,
    vfs::NormalizedPath,
};

/// Extension trait to wrap error messages in `[{message}]` format.
///
/// This is the pi-agent convention: errors returned to the MCP client
/// are plain bracketed text.
pub trait BracketError<T> {
    /// Map the error in a `Result` to a bracketed string.
    fn bracket_error(self) -> Result<T, String>;
}

impl<T, E: std::fmt::Display> BracketError<T> for Result<T, E> {
    fn bracket_error(self) -> Result<T, String> {
        self.map_err(|e| format!("[{e}]",))
    }
}

/// Shared handler carrying server configuration. Methods are collected
/// as MCP tools via `#[tool_router]`.
#[derive(Clone)]
pub struct McpHandler {
    pub state: Arc<AppState>,
    pub(crate) tool_router: ToolRouter<Self>,
}

impl McpHandler {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            tool_router: Self::tool_router(),
            state,
        }
    }
}

/// Parameters for the `create_or_load_project` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CreateOrLoadProjectParams {
    /// Project name. C identifier characters + `-`.
    pub name: String,
}

/// Parameters for the `project_read` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ReadParams {
    /// Project session token from create_or_load_project.
    pub session_token: String,
    /// Path inside the sandbox VFS (relative or absolute).
    pub path: String,
    /// Line number to start reading from (1-indexed).
    #[serde(default)]
    pub offset: Option<usize>,
    /// Maximum number of lines to read.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for the `project_write` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct WriteParams {
    /// Project session token from create_or_load_project.
    pub session_token: String,
    /// Path to the file to write.
    pub path: String,
    /// Content to write to the file.
    pub content: String,
}

/// Parameters for the `project_edit` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct EditParams {
    /// Project session token from create_or_load_project.
    pub session_token: String,
    /// Path to the file to edit.
    pub path: String,
    /// Edits to apply (MCP camelCase schema).
    pub edits: Vec<EditPatch>,
}

/// A single edit patch matching the MCP camelCase schema.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct EditPatch {
    /// Exact text to replace (must match exactly one region).
    #[serde(rename = "oldText")]
    pub old_text: String,
    /// Replacement text.
    #[serde(rename = "newText")]
    pub new_text: String,
}

/// Parameters for the `project_bash` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct BashParams {
    /// Project session token from create_or_load_project.
    pub session_token: String,
    /// Bash command to execute inside the project sandbox.
    pub command: String,
    /// Timeout in seconds (not yet implemented, currently uses
    /// sandbox default of 30s).
    #[serde(default)]
    pub timeout: Option<u64>,
}

/// Parameters for the `write_memory` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct WriteMemoryParams {
    /// Project session token from create_or_load_project.
    pub session_token: String,
    /// Memory name (used as the filename).
    pub name: String,
    /// One-line description shown to the model on session start.
    pub description: String,
    /// Markdown body (the memory content).
    pub body: String,
}

/// Parameters for the `read_memory` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ReadMemoryParams {
    /// Project session token from create_or_load_project.
    pub session_token: String,
    /// Memory name.
    pub name: String,
}

/// Parameters for the `list_memories` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ListMemoriesParams {
    /// Project session token from create_or_load_project.
    pub session_token: String,
}

impl McpHandler {
    /// Extract the authenticated user from HTTP request extensions.
    pub fn get_user(
        &self,
        parts: &http::request::Parts,
    ) -> Result<UserInfo, String> {
        parts
            .extensions
            .get::<UserInfo>()
            .ok_or_else(|| "[Authentication required]".to_string())
            .cloned()
    }

    /// Extract the authenticated user and validated project name from
    /// the HTTP request extensions and a session token string.
    pub fn get_user_and_project(
        &self,
        parts: &http::request::Parts,
        session_token: String,
    ) -> Result<(UserInfo, SafeName), String> {
        let user = self.get_user(parts)?;
        let token = SessionToken::from_raw(session_token);
        let project = SafeName::try_from(&token).bracket_error()?;
        Ok((user, project))
    }

    /// Normalize a raw path string, returning a `[Invalid path: ...]`
    /// error if the path is invalid.
    pub fn get_path(&self, path_str: &str) -> Result<NormalizedPath, String> {
        NormalizedPath::new(path_str)
            .map_err(|e| format!("[Invalid path: {}]", e))
    }
}

#[tool_router]
impl McpHandler {
    // -------------------------------------------------------------------
    // Project management tools (no session token required)
    // -------------------------------------------------------------------

    /// List existing projects for the authenticated user.
    #[tool(
        description = "List all projects for the authenticated user, one per line."
    )]
    fn list_projects(
        &self,
        Extension(parts): Extension<http::request::Parts>,
    ) -> Result<String, String> {
        let user = self.get_user(&parts)?;
        let pm = ProjectManager::new(&self.state.state_dir, user.username);
        let projects = pm.list_projects().bracket_error()?;

        if projects.is_empty() {
            Ok(String::new())
        } else {
            let mut lines = Vec::new();
            for p in &projects {
                lines.push(format!("{p}"));
            }
            Ok(lines.join("\n"))
        }
    }

    /// Open an existing project or create a new one. Returns a session
    /// token that must be passed to all subsequent agent and memory
    /// calls. Also returns the initial project state (AGENTS.md prompt,
    /// file list, memory summaries).
    #[tool(
        description = "Open an existing project or create a new one. Returns a session token, project prompt, file list, and memory summaries."
    )]
    fn create_or_load_project(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<CreateOrLoadProjectParams>,
    ) -> Result<String, String> {
        let user = self.get_user(&parts)?;

        // Validate the project name.
        let project = SafeName::new(&params.name)
            .map_err(|e| format!("[Invalid project name: {e}]"))?;

        let pm = ProjectManager::new(&self.state.state_dir, user.username);
        let info = pm.create_or_load_project(&project).bracket_error()?;

        Ok(info.to_string())
    }

    // -------------------------------------------------------------------
    // Agent tools (session token required)
    // -------------------------------------------------------------------

    /// Read the contents of a file. For text files, output is truncated
    /// to 2000 lines or 50 KB (whichever is hit first). Use offset/limit
    /// for large files.
    #[tool(
        description = "Read the contents of a file. Supports text files. Uses offset/limit for large files."
    )]
    fn project_read(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<ReadParams>,
    ) -> Result<String, String> {
        let (user, project) =
            self.get_user_and_project(&parts, params.session_token)?;
        let pm =
            ProjectManager::new(&self.state.state_dir, user.username.clone());
        let fm = pm.file_manager(&project).bracket_error()?;
        let path = self.get_path(&params.path)?;
        let result = fm
            .read(&path, params.offset, params.limit)
            .bracket_error()?;
        Ok(result.to_string())
    }

    /// Write content to a file. Creates the file if it doesn't exist,
    /// overwrites if it does. Automatically creates parent directories.
    #[tool(
        description = "Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories."
    )]
    fn project_write(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<WriteParams>,
    ) -> Result<String, String> {
        let (user, project) =
            self.get_user_and_project(&parts, params.session_token)?;
        let pm =
            ProjectManager::new(&self.state.state_dir, user.username.clone());
        let fm = pm.file_manager(&project).bracket_error()?;
        let path = self.get_path(&params.path)?;
        let result = fm.write(&path, &params.content).bracket_error()?;
        Ok(result.to_string())
    }

    /// Apply exact-text replacements to a file.
    #[tool(
        description = "Edit a single file using exact text replacement. Supports multiple disjoint, non-overlapping edits in one call. Each edits[].oldText must match a unique region of the original file. Invalid edits fail with a clear error message."
    )]
    fn project_edit(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<EditParams>,
    ) -> Result<String, String> {
        let (user, project) =
            self.get_user_and_project(&parts, params.session_token)?;
        let pm =
            ProjectManager::new(&self.state.state_dir, user.username.clone());
        let fm = pm.file_manager(&project).bracket_error()?;
        let path = self.get_path(&params.path)?;

        let edits: Vec<Edit> = params
            .edits
            .into_iter()
            .map(|p| Edit {
                old_text: p.old_text,
                new_text: p.new_text,
            })
            .collect();

        let result = fm.edit(&path, &edits).bracket_error()?;
        Ok(result.to_string())
    }

    /// Execute a bash command inside the project sandbox. Returns stdout
    /// and stderr. Output is truncated to the last 2000 lines or 50 KB.
    #[tool(
        description = "Execute a bash command inside the project sandbox. Returns stdout and stderr. Exit code is included only when non-zero."
    )]
    async fn project_bash(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<BashParams>,
    ) -> Result<String, String> {
        let (user, project) =
            self.get_user_and_project(&parts, params.session_token)?;
        let pm =
            ProjectManager::new(&self.state.state_dir, user.username.clone());
        let sandbox = pm.create_sandbox(&project).bracket_error()?;

        let result: SandboxOutput = sandbox.bash(&params.command).await.into();
        if result.is_error() {
            Err(result.to_string())
        } else {
            Ok(result.to_string())
        }
    }

    // -------------------------------------------------------------------
    // Memory tools (session token required)
    // -------------------------------------------------------------------

    /// Create or update a memory.
    #[tool(
        description = "Create or update a memory. Memories are Markdown files with YAML front-matter stored under /memories/{name}.md."
    )]
    fn write_memory(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<WriteMemoryParams>,
    ) -> Result<String, String> {
        let (user, project) =
            self.get_user_and_project(&parts, params.session_token)?;
        let memory_name = SafeName::new(&params.name)
            .map_err(|e| format!("[Invalid memory name: {e}]"))?;
        let pm =
            ProjectManager::new(&self.state.state_dir, user.username.clone());
        let mem = pm.memory_manager(&project);
        mem.write_memory(&memory_name, &params.description, &params.body)
            .bracket_error()?;
        Ok(format!("Successfully wrote memory '{memory_name}'."))
    }

    /// Read a single memory by name.
    #[tool(
        description = "Read a single memory by name. Returns the raw memory body."
    )]
    fn read_memory(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<ReadMemoryParams>,
    ) -> Result<String, String> {
        let (user, project) =
            self.get_user_and_project(&parts, params.session_token)?;
        let memory_name = SafeName::new(&params.name)
            .map_err(|e| format!("[Invalid memory name: {e}]"))?;
        let pm =
            ProjectManager::new(&self.state.state_dir, user.username.clone());
        let mem = pm.memory_manager(&project);
        let memory = mem.read_memory(&memory_name).bracket_error()?;
        Ok(memory.body)
    }

    /// List all memories with their names and descriptions.
    #[tool(
        description = "List all memories with their names and descriptions, one per line."
    )]
    fn list_memories(
        &self,
        Extension(parts): Extension<http::request::Parts>,
        Parameters(params): Parameters<ListMemoriesParams>,
    ) -> Result<String, String> {
        let (user, project) =
            self.get_user_and_project(&parts, params.session_token)?;
        let pm =
            ProjectManager::new(&self.state.state_dir, user.username.clone());
        let mem = pm.memory_manager(&project);
        let memories = mem.list_memories();
        if memories.is_empty() {
            Ok(String::new())
        } else {
            Ok(memories
                .iter()
                .map(|m| m.summary_text())
                .collect::<Vec<_>>()
                .join("\n"))
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for McpHandler {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_tools()
                .build(),
        )
        .with_server_info(
            Implementation::new("tiny-project", env!("CARGO_PKG_VERSION"))
                .with_title("Tiny Project MCP"),
        )
        .with_instructions(
            // pi-agent style tool usage instructions
            concat!(
                "Project sandbox environment.\n",
                "Available tools: list_projects, create_or_load_project,",
                "project_read, project_write, project_edit, project_bash,",
                "write_memory, read_memory, list_memories.\n",
                "Use create_or_load_project to open a project and get a session token.\n",
                "Pass the session_token to all subsequent tool calls.\n",
                "All file paths passed to read/write/edit begin with \"/\".\n",
            )
        )
    }
}
