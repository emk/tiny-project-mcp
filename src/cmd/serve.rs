//! MCP server subcommand.

use std::sync::Arc;

use clap::Args;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService,
    session::local::LocalSessionManager,
};

use crate::{
    cmd,
    mcp::{server, tools::McpHandler},
    prelude::*,
};

/// Start the MCP server
#[derive(Args)]
pub struct ServeOpts {
    /// Override the default state directory
    #[arg(long, default_value = None)]
    state_dir: Option<String>,

    /// Override config.toml listen address
    #[arg(long, default_value = None)]
    listen: Option<String>,
}

#[instrument(level = "debug", name = "serve", skip_all)]
pub async fn run_serve(opts: ServeOpts) -> Result<()> {
    debug!(?opts.state_dir, ?opts.listen, "starting server");

    // Resolve state directory using existing helper
    let state_dir = cmd::resolve_state_dir(opts.state_dir)?;

    // Load config (defaults if missing) and apply CLI overrides
    let state = Arc::new(server::AppState::with_cli_overrides(
        state_dir,
        opts.listen.as_deref(),
    )?);

    // Build the stateless StreamableHttpService — each request gets a fresh
    // McpHandler clone. No session persistence needed for v1.
    let service: StreamableHttpService<McpHandler, LocalSessionManager> =
        StreamableHttpService::new(
            {
                let state = state.clone();
                move || Ok(McpHandler::new(state.clone()))
            },
            Default::default(),
            StreamableHttpServerConfig::default()
                .with_sse_keep_alive(None)
                .with_json_response(true), // stateless mode — no SSE framing
        );

    // Wrap with auth middleware, then mount at /mcp
    let router = axum::Router::new().nest_service("/mcp", service).layer(
        axum::middleware::from_fn_with_state(
            state.clone(),
            server::auth_middleware,
        ),
    );

    // Resolve and bind to listen address
    let listener = tokio::net::TcpListener::bind(&state.config.listen)
        .await
        .map_err(|e| {
            miette!("failed to bind to '{}': {e}", state.config.listen)
        })?;

    let addr = listener
        .local_addr()
        .map_err(|e| miette!("failed to get listener address: {e}"))?;

    info!(listen = %addr, "MCP server listening");

    axum::serve(listener, router.into_make_service())
        .await
        .map_err(|e| miette!("server error: {e}"))?;

    Ok(())
}
