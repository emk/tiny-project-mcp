//! Configuration subcommand for managing `config.toml`.

use clap::{Args, Subcommand};

use crate::prelude::*;

/// Manage server configuration
#[derive(Args)]
pub struct ConfigOpts {
    #[command(subcommand)]
    command: ConfigCommand,
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Create default config.toml
    Init(InitOpts),
}

#[derive(Args)]
struct InitOpts {
    /// State directory path
    #[arg(long, default_value = None)]
    state_dir: Option<String>,
}

#[instrument(level = "debug", name = "config", skip_all)]
pub async fn run_config(opts: ConfigOpts) -> Result<()> {
    match opts.command {
        ConfigCommand::Init(opts) => run_init(opts).await,
    }
}

#[instrument(
    level = "debug",
    name = "config init",
    skip_all,
    fields(state_dir)
)]
async fn run_init(opts: InitOpts) -> Result<()> {
    debug!(state_dir = ?opts.state_dir, "initializing config");
    // TODO: implement config initialization
    todo!("config init not yet implemented")
}
