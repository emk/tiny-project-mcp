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

    // Build rmcp server config, threading our C/orS origins into rmcp's
    // built-in Host and Origin validation (DNS rebinding protection).
    let rmcp_config = build_rmcp_config(&state.config);

    // Build the stateless StreamableHttpService — each request gets a fresh
    // McpHandler clone. No session persistence needed for v1.
    let service: StreamableHttpService<McpHandler, LocalSessionManager> =
        StreamableHttpService::new(
            {
                let state = state.clone();
                move || Ok(McpHandler::new(state.clone()))
            },
            Default::default(),
            rmcp_config, // stateless mode — no SSE framing
        );

    // Wrap with auth middleware, then mount at /mcp
    let mut router = axum::Router::new().nest_service("/mcp", service).layer(
        axum::middleware::from_fn_with_state(
            state.clone(),
            server::auth_middleware,
        ),
    );

    // CORS layer must be outermost so preflight OPTIONS bypasses auth.
    // When allowed_origins is empty, cors_layer() returns None and no
    // CORS headers are sent.
    if let Some(cors) = state.config.cors_layer() {
        router = router.layer(cors);
    }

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

/// Build an rmcp [`StreamableHttpServerConfig`] from our application config.
///
/// Threads `allowed_hostnames` into rmcp's Host header validation (DNS
/// rebinding protection) and `allowed_origins` into rmcp's Origin validation.
/// The tower-http CorsLayer (added separately) handles browser preflight
/// response headers.
fn build_rmcp_config(
    config: &crate::cmd::config::Config,
) -> StreamableHttpServerConfig {
    let mut rmcp_config = StreamableHttpServerConfig::default()
        .with_sse_keep_alive(None)
        .with_json_response(true)
        .with_stateful_mode(false); // stateless — no SSE framing or session tracking

    // Host header validation (DNS rebinding protection)
    match config.rmcp_allowed_hostnames() {
        Some(hosts) => {
            rmcp_config = rmcp_config.with_allowed_hosts(hosts);
        }
        None => {
            rmcp_config = rmcp_config.disable_allowed_hosts();
        }
    }

    // Server-side Origin validation — probably redundant with the CorsLayer, but
    // kept as a belt-and-suspenders safety net for non-browser clients.
    match config.rmcp_allowed_origins() {
        Some(origins) => {
            rmcp_config = rmcp_config.with_allowed_origins(origins);
        }
        None => {
            rmcp_config = rmcp_config.disable_allowed_origins();
        }
    }

    rmcp_config
}
