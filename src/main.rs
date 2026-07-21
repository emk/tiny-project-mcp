//! CLI sandbox + project management MCP server for LLM chat UIs.
//!
//! This binary provides a command-line interface for managing sandboxed
//! projects and serving them via the MCP protocol.

use clap::{Parser, Subcommand};

mod cmd;
mod file_manager;
mod memories;
mod prelude;
mod projects;
mod safe_names;
mod sandboxes;
mod session_tokens;
mod truncate;
mod users;
mod vfs;

use prelude::*;

/// A CLI sandbox + project management MCP server for LLM chat UIs
#[derive(Parser)]
#[command(name = "tinysandbox-projects-mcp")]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: CliCommand,
}

#[derive(Subcommand)]
enum CliCommand {
    /// Manage server configuration
    Config(cmd::config::ConfigOpts),
    /// Manage users
    Users(cmd::users::UsersOpts),
    /// Start the MCP server
    Serve(cmd::serve::ServeOpts),
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize tracing with env-filter support for RUST_LOG
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| {
                    tracing_subscriber::EnvFilter::new(
                        "tinysandbox_projects_mcp=info,warn",
                    )
                }),
        )
        .init();

    let cli = Cli::parse();

    match cli.command {
        CliCommand::Config(opts) => cmd::config::run_config(opts).await,
        CliCommand::Users(opts) => cmd::users::run_users(opts).await,
        CliCommand::Serve(opts) => cmd::serve::run_serve(opts).await,
    }
}
