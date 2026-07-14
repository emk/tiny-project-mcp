use clap::{Args, Subcommand};

use crate::prelude::*;

/// Manage users
#[derive(Args)]
pub struct UsersOpts {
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
    match opts.command {
        UsersCommand::Add(opts) => run_add(opts).await,
        UsersCommand::Passwd(opts) => run_passwd(opts).await,
        UsersCommand::List => run_list().await,
    }
}

#[instrument(level = "debug", name = "users add", skip_all, fields(username))]
async fn run_add(opts: AddOpts) -> Result<()> {
    debug!(username = %opts.username, "creating user");
    // TODO: implement user creation with password prompt and argon2 hashing
    todo!("users add not yet implemented")
}

#[instrument(level = "debug", name = "users passwd", skip_all, fields(username))]
async fn run_passwd(opts: PasswdOpts) -> Result<()> {
    debug!(username = %opts.username, "changing password");
    // TODO: implement password change with argon2 verification and re-hashing
    todo!("users passwd not yet implemented")
}

#[instrument(level = "debug", name = "users list", skip_all)]
async fn run_list() -> Result<()> {
    debug!("listing users");
    // TODO: implement user listing by scanning state directory
    todo!("users list not yet implemented")
}
