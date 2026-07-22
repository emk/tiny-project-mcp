//! MCP server subcommand.

use clap::Args;

use crate::prelude::*;

/// Start the MCP server
#[derive(Args)]
pub struct ServeOpts {
    /// Override the default state directory
    #[arg(long, default_value = None)]
    state_dir: Option<String>,

    /// Override config.toml listen address
    #[arg(long, default_value = None)]
    listen: Option<String>,

    /// TLS certificate file
    #[arg(long, default_value = None)]
    tls_cert: Option<String>,

    /// TLS key file
    #[arg(long, default_value = None)]
    tls_key: Option<String>,
}

#[instrument(level = "debug", name = "serve", skip_all)]
pub async fn run_serve(opts: ServeOpts) -> Result<()> {
    debug!(?opts.state_dir, ?opts.listen, "starting server");
    // TODO: implement server mode
    todo!("server mode not yet implemented")
}
