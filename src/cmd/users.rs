//! User management subcommand (add, passwd, list, delete).

use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::{prelude::*, users::UserManager};

/// Manage users
#[derive(Args)]
pub struct UsersOpts {
    /// State directory path
    #[arg(long, default_value = None)]
    state_dir: Option<String>,

    #[command(subcommand)]
    command: UsersCommand,
}

#[derive(Subcommand)]
enum UsersCommand {
    /// Create a new user (prompts for password)
    Add(AddOpts),
    /// Change a user's password (prompts for password)
    Passwd(PasswdOpts),
    /// List user names
    List,
}

#[derive(Args)]
struct AddOpts {
    /// Username to create
    username: String,
}

#[derive(Args)]
struct PasswdOpts {
    /// Username whose password to change
    username: String,
}

#[instrument(level = "debug", name = "users", skip_all)]
pub async fn run_users(opts: UsersOpts) -> Result<()> {
    let state_dir = resolve_state_dir(opts.state_dir)?;
    let manager = UserManager::new(&state_dir);

    match opts.command {
        UsersCommand::Add(opts) => run_add(&manager, opts).await,
        UsersCommand::Passwd(opts) => run_passwd(&manager, opts).await,
        UsersCommand::List => run_list(&manager).await,
    }
}

#[instrument(level = "debug", name = "users add", skip_all, fields(username))]
async fn run_add(manager: &UserManager, opts: AddOpts) -> Result<()> {
    let name = SafeName::new(&opts.username)?;
    debug!(username = %name, "creating user");

    let password = read_password("Password: ")?;

    manager.add_user(&name, &password)?;
    println!("Created user '{name}'");
    Ok(())
}

#[instrument(
    level = "debug",
    name = "users passwd",
    skip_all,
    fields(username)
)]
async fn run_passwd(manager: &UserManager, opts: PasswdOpts) -> Result<()> {
    let name = SafeName::new(&opts.username)?;
    debug!(username = %name, "changing password");

    let new_password = read_password("New password: ")?;

    manager.change_password(&name, &new_password)?;
    println!("Changed password for user '{name}'");
    Ok(())
}

#[instrument(level = "debug", name = "users list", skip_all)]
async fn run_list(manager: &UserManager) -> Result<()> {
    debug!("listing users");

    let users = manager.list_users()?;

    if users.is_empty() {
        println!("No users configured");
    } else {
        for user in &users {
            println!("{user}");
        }
    }

    Ok(())
}

/// Prompt for a password (with given prompt text), trimming whitespace and
/// rejecting empty input.
fn read_password(prompt: &str) -> Result<String> {
    let password = rpassword::prompt_password(prompt)
        .map_err(|e| miette::miette!("failed to read password: {e}"))?;
    let trimmed = password.trim().to_string();

    if trimmed.is_empty() {
        miette::bail!("password must not be empty");
    }

    Ok(trimmed)
}

/// Resolve the state directory from a CLI argument, falling back to environment
/// variable and XDG default.
fn resolve_state_dir(cli_path: Option<String>) -> Result<PathBuf> {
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
