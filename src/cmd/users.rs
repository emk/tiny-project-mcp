//! User management subcommand (add, token, list).
//!
//! Users are created with auto-generated passwords that serve as the raw
//! material for bearer tokens. The bearer token (base64(user:pass)) is
//! printed once at creation and whenever it's rotated.

use base64::Engine;
use clap::{Args, Subcommand};

use crate::{
    cmd::resolve_state_dir,
    prelude::*,
    users::{UserManager, generate_token_password},
};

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
    /// Create a new user (prints bearer token)
    Add(AddOpts),
    /// Generate a new bearer token for an existing user
    Token(TokenOpts),
    /// List user names
    List,
}

#[derive(Args)]
struct AddOpts {
    /// Username to create
    username: String,
}

#[derive(Args)]
struct TokenOpts {
    /// Username to generate a new token for
    username: String,
}

#[instrument(level = "debug", name = "users", skip_all)]
pub async fn run_users(opts: UsersOpts) -> Result<()> {
    let state_dir = resolve_state_dir(opts.state_dir)?;
    let manager = UserManager::new(&state_dir);

    match opts.command {
        UsersCommand::Add(opts) => run_add(&manager, opts).await,
        UsersCommand::Token(opts) => run_token(&manager, opts).await,
        UsersCommand::List => run_list(&manager).await,
    }
}

#[instrument(level = "debug", name = "users add", skip_all, fields(username))]
async fn run_add(manager: &UserManager, opts: AddOpts) -> Result<()> {
    let name = SafeName::new(&opts.username)?;
    debug!(username = %name, "creating user");

    let password = generate_token_password();
    manager.add_user(&name, &password)?;
    print_bearer_token(&name, &password);
    Ok(())
}

#[instrument(level = "debug", name = "users token", skip_all, fields(username))]
async fn run_token(manager: &UserManager, opts: TokenOpts) -> Result<()> {
    let name = SafeName::new(&opts.username)?;
    debug!(username = %name, "generating new token");

    let new_password = generate_token_password();
    manager.change_password(&name, &new_password)?;
    print_bearer_token(&name, &new_password);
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

/// Print a bearer token for the given user and password.
///
/// The token is base64("user:password") — the same payload as Basic auth,
/// wrapped in a Bearer header format that MCP clients support natively.
fn print_bearer_token(name: &SafeName, password: &str) {
    let payload = format!("{name}:{password}");
    let encoded = base64::engine::general_purpose::STANDARD.encode(payload);
    println!("Bearer token:");
    println!("  {encoded}");
    println!();
    println!(
        "  → Set your client's auth mode to \"Bearer\" and paste this token."
    );
    println!("  → Save this token now — it won't be shown again.");
}
