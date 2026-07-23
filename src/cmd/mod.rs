//! CLI subcommand modules.

use std::path::PathBuf;

use crate::prelude::*;

pub mod config;
pub mod serve;
pub mod users;

/// Resolve the state directory from a CLI argument, falling back to environment
/// variable and XDG default.
pub fn resolve_state_dir(cli_path: Option<String>) -> Result<PathBuf> {
    if let Some(path) = cli_path {
        return Ok(PathBuf::from(path));
    }

    // Try TINYSANDBOX_PROJECTS_STATE_DIR env var
    if let Ok(path) = std::env::var("TINYSANDBOX_PROJECTS_STATE_DIR") {
        return Ok(PathBuf::from(path));
    }

    // XDG data directory via dirs crate
    let base = dirs::data_dir().ok_or_else(|| {
        miette::miette!(
            "could not determine data directory; pass --state-dir explicitly"
        )
    })?;

    Ok(base.join("tinysandbox-projects-mcp"))
}
