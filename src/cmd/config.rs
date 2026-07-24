//! Configuration subcommand for managing `config.toml`.

use std::path::Path;

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};

use crate::prelude::*;

/// Extract the port number from a listen address like "127.0.0.1:9876",
/// "[::1]:9876", or "localhost:9876".
fn port_from_listen(listen: &str) -> Result<u16> {
    // Try full SocketAddr parse first (covers all IP-address forms).
    if let Ok(addr) = listen.parse::<std::net::SocketAddr>() {
        return Ok(addr.port());
    }
    // Fallback for hostname:port forms.
    let (_host, port_str) = listen.rsplit_once(':').ok_or_else(|| {
        miette!("could not extract port from listen address '{listen}'")
    })?;
    port_str
        .parse()
        .map_err(|_| miette!("port '{port_str}' is not a valid number"))
}

/// Default configuration template, used as the source of truth for defaults
/// and written verbatim by `config init` (comments and all).
///
/// Must remain valid TOML that deserialises to [`Config`]. If you add a field
/// to [`Config`], add it here too — this is the sole source of default values.
const DEFAULT_CONFIG_TOML: &str = r##"# tinysandbox-projects-mcp configuration
# Created by `config init`. Edit this file to configure the server.

# Address and port for the MCP server to listen on.
listen = "127.0.0.1:9876"

# Allowed hostnames in the Host header (DNS rebinding protection).
# Clients must send one of these to reach the server. Empty = allow all.
allowed_hostnames = ["localhost"]

# Allowed origins for CORS (the web UI's address).
# Format: ["http://host:port", ...], each must be a valid origin.
#   - Empty: No CORS headers sent (server-side check also disabled).
#   - ["*"]: Permissive — Access-Control-Allow-Origin: *
#   - ["http://localhost:8080"]: Strict — only that origin.
allowed_origins = ["http://localhost:8080"]
"##;

/// Server configuration loaded from `{state_dir}/config.toml`.
///
/// Defaults are derived from [`DEFAULT_CONFIG_TOML`], the template written by
/// `config init`. Unknown fields are rejected to catch typos.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Address to listen on (e.g., "127.0.0.1:9876").
    pub listen: String,
    /// Allowed hostnames in the Host header (DNS rebinding protection).
    /// Empty = allow all hosts.
    pub allowed_hostnames: Vec<String>,
    /// Allowed origins for CORS (e.g., ["http://localhost:8080"]).
    /// Empty = no CORS headers. ["*"] = permissive.
    pub allowed_origins: Vec<String>,
}

impl Default for Config {
    /// Parse [`DEFAULT_CONFIG_TOML`] to produce the canonical default.
    ///
    /// # Panics
    ///
    /// If the template string is invalid TOML or doesn't match [`Config`] —
    /// this is a programmer error.
    fn default() -> Self {
        #[expect(
            clippy::expect_used,
            reason = "DEFAULT_CONFIG_TOML is a compile-time constant; invalid TOML or a struct mismatch is a programmer error, not a runtime condition"
        )]
        toml::from_str(DEFAULT_CONFIG_TOML)
            .expect("DEFAULT_CONFIG_TOML is valid TOML matching Config")
    }
}

impl Config {
    /// Load config from `{state_dir}/config.toml`.
    ///
    /// Returns default config if the file doesn't exist. Errors on
    /// parse failures or I/O errors (other than missing file).
    pub fn load(state_dir: &Path) -> Result<Self> {
        let config_path = state_dir.join("config.toml");

        match std::fs::read_to_string(&config_path) {
            Ok(content) => {
                let config = toml::from_str(&content).map_err(|e| {
                    miette!(
                        "failed to parse config file '{}': {e}",
                        config_path.display()
                    )
                })?;
                Ok(config)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(Config::default())
            }
            Err(e) => miette::bail!(
                "failed to read config file '{}': {e}",
                config_path.display()
            ),
        }
    }

    /// Merge CLI overrides into this config.
    ///
    /// Only overrides that are `Some` are applied. Call after loading from
    /// file so that CLI values take precedence.
    pub fn apply_cli_overrides(&mut self, listen: Option<&str>) {
        if let Some(listen) = listen {
            self.listen = listen.to_string();
        }
    }

    /// Return the hostnames to pass to rmcp's `allowed_hosts`.
    ///
    /// Returns `None` when the list is empty, which disables Host header
    /// validation entirely.
    pub fn rmcp_allowed_hostnames(&self) -> Option<Vec<String>> {
        if self.allowed_hostnames.is_empty() {
            None
        } else {
            Some(self.allowed_hostnames.clone())
        }
    }

    /// Return the origins to pass to rmcp's `allowed_origins`.
    ///
    /// Returns `None` when the list is empty or contains `"*"`, both of
    /// which disable rmcp's server-side Origin validation.
    pub fn rmcp_allowed_origins(&self) -> Option<Vec<String>> {
        if self.allowed_origins.is_empty()
            || self.allowed_origins.iter().any(|o| o == "*")
        {
            None
        } else {
            Some(self.allowed_origins.clone())
        }
    }

    /// Return server URLs that clients can use to reach the MCP endpoint.
    ///
    /// Combines the port from `listen` with each hostname in
    /// `allowed_hostnames`. When `allowed_hostnames` is empty (every host
    /// allowed), returns a single entry using a placeholder hostname.
    pub fn server_urls(&self) -> Result<Vec<String>> {
        let port = port_from_listen(&self.listen)?;

        if self.allowed_hostnames.is_empty() {
            // No host restriction — show a generic placeholder.
            return Ok(vec![format!("http://<your-hostname>:{port}/mcp")]);
        }

        let mut urls = Vec::with_capacity(self.allowed_hostnames.len());
        for hostname in &self.allowed_hostnames {
            urls.push(format!("http://{hostname}:{port}/mcp"));
        }
        urls.sort();
        urls.dedup();
        Ok(urls)
    }

    /// Return human-readable lines describing the CORS configuration.
    ///
    /// Each returned string is a bullet-point description of a single origin
    /// or a special-mode note.
    pub fn cors_summary_lines(&self) -> Vec<String> {
        if self.allowed_origins.is_empty() {
            return vec![
                "(disabled — no browser CORS headers will be sent)".to_string(),
            ];
        }

        if self.allowed_origins.iter().any(|o| o == "*") {
            return vec!["* (all origins allowed)".to_string()];
        }

        let mut lines: Vec<String> = self
            .allowed_origins
            .iter()
            .map(|o| format!("{o} (allowed)"))
            .collect();
        lines.sort();
        lines
    }

    /// Build a [`CorsLayer`] from the configured origins.
    ///
    /// Returns `None` when `allowed_origins` is empty — no CORS headers
    /// are sent, the browser blocks cross-origin requests, but non-browser
    /// clients (MCP proxies, curl, etc.) work fine.
    ///
    /// A `"*"` entry in the list acts as a sentinel for permissive mode
    /// (`Access-Control-Allow-Origin: *`).
    pub fn cors_layer(&self) -> Option<tower_http::cors::CorsLayer> {
        use axum::http::{HeaderName, Method, header};
        use tower_http::cors::{AllowOrigin, CorsLayer};

        if self.allowed_origins.is_empty() {
            return None;
        }

        let origins: Vec<axum::http::HeaderValue> = self
            .allowed_origins
            .iter()
            .map(|o| {
                #[expect(
                    clippy::expect_used,
                    reason = "allowed_origins values come from config.toml, written by the operator; invalid values are a config error, not a runtime condition"
                )]
                o.parse::<axum::http::HeaderValue>().expect(
                    "allowed_origins entries must be valid header values",
                )
            })
            .collect();

        let cors = if origins.iter().any(|o| o.as_bytes() == b"*") {
            CorsLayer::new().allow_origin(AllowOrigin::any())
        } else {
            CorsLayer::new().allow_origin(AllowOrigin::list(origins))
        };

        Some(
            cors.allow_methods([Method::GET, Method::POST])
                .allow_headers([
                    header::CONTENT_TYPE,
                    header::AUTHORIZATION,
                    HeaderName::from_static("mcp-protocol-version"),
                ]),
        )
    }

    /// Print server URLs and CORS summary to stdout.
    pub fn print_connection_info(&self) -> Result<()> {
        let urls = self.server_urls()?;
        let cors = self.cors_summary_lines();

        println!("Your MCP endpoint:");
        for url in &urls {
            println!("  {url}");
        }
        println!(
            "  → Paste this URL into your agent or tool's MCP server config."
        );
        println!();
        println!("Web UI access (CORS):");
        for line in &cors {
            println!("  {line}");
        }
        println!(
            "  → If you're using a browser-based UI, add its address here."
        );
        println!("    (Not needed for CLI-based agents like pi.)");
        println!();
        println!("Edit the config file to adjust any of these.");

        Ok(())
    }

    /// Write default config to `{state_dir}/config.toml`.
    ///
    /// Writes [`DEFAULT_CONFIG_TOML`] verbatim (comments and all) so that
    /// `config init` produces a self-documenting file. Creates the state
    /// directory if it doesn't exist.
    pub fn write_default(state_dir: &Path) -> Result<()> {
        let config_path = state_dir.join("config.toml");

        std::fs::create_dir_all(state_dir).map_err(|e| {
            miette!(
                "failed to create state directory '{}': {e}",
                state_dir.display()
            )
        })?;

        std::fs::write(&config_path, DEFAULT_CONFIG_TOML).map_err(|e| {
            miette!(
                "failed to write config file '{}': {e}",
                config_path.display()
            )
        })?;

        Ok(())
    }
}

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
    /// Show URLs for connecting to the MCP server and CORS config
    Urls(UrlsOpts),
}

#[derive(Args)]
struct InitOpts {
    /// State directory path
    #[arg(long, default_value = None)]
    state_dir: Option<String>,
}

#[derive(Args)]
struct UrlsOpts {
    /// State directory path
    #[arg(long, default_value = None)]
    state_dir: Option<String>,
}

#[instrument(level = "debug", name = "config", skip_all)]
pub async fn run_config(opts: ConfigOpts) -> Result<()> {
    match opts.command {
        ConfigCommand::Init(opts) => run_init(opts).await,
        ConfigCommand::Urls(opts) => run_urls(opts).await,
    }
}

#[instrument(
    level = "debug",
    name = "config init",
    skip_all,
    fields(state_dir)
)]
async fn run_init(opts: InitOpts) -> Result<()> {
    let state_dir = super::resolve_state_dir(opts.state_dir)?;
    debug!(?state_dir, "initializing config");

    Config::write_default(&state_dir)?;

    let config_path = state_dir.join("config.toml");
    println!("Created default config at {}", config_path.display());
    println!();

    let config = Config::load(&state_dir)?;
    config.print_connection_info()?;

    Ok(())
}

#[instrument(
    level = "debug",
    name = "config urls",
    skip_all,
    fields(state_dir)
)]
async fn run_urls(opts: UrlsOpts) -> Result<()> {
    let state_dir = super::resolve_state_dir(opts.state_dir)?;
    debug!(?state_dir, "printing connection URLs");

    let config = Config::load(&state_dir)?;
    config.print_connection_info()?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn write_config(dir: &TempDir, content: &str) {
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, content).unwrap();
    }

    /// Verify the template is valid TOML and deserialises correctly.
    /// This is the foundational assertion — if this fails, the constant broke.
    #[test]
    fn test_default_template_is_valid() {
        // This would panic if invalid — Config::default() calls expect().
        let config = Config::default();
        assert_eq!(config.listen, "127.0.0.1:9876");
        assert_eq!(config.allowed_hostnames, vec!["localhost"]);
        assert_eq!(config.allowed_origins, vec!["http://localhost:8080"]);
    }

    /// The template must survive a write-then-load round-trip.
    #[test]
    fn test_config_roundtrip() {
        let dir = TempDir::new().unwrap();
        Config::write_default(dir.path()).unwrap();

        let loaded = Config::load(dir.path()).unwrap();
        assert_eq!(loaded.listen, "127.0.0.1:9876");
        assert_eq!(loaded.allowed_hostnames, vec!["localhost"]);
        assert_eq!(loaded.allowed_origins, vec!["http://localhost:8080"]);
    }

    #[test]
    fn test_config_write_creates_directory() {
        let dir = TempDir::new().unwrap();
        let nested = dir.path().join("nested").join("deep");
        Config::write_default(&nested).unwrap();
        assert!(nested.join("config.toml").is_file());
    }

    #[test]
    fn test_config_load_from_file() {
        let dir = TempDir::new().unwrap();
        write_config(
            &dir,
            &[
                "listen = \"0.0.0.0:9999\"\n",
                "allowed_hostnames = [\"example.com\"]\n",
                "allowed_origins = [\"http://localhost:8080\"]\n",
            ]
            .concat(),
        );

        let config = Config::load(dir.path()).unwrap();
        assert_eq!(config.listen, "0.0.0.0:9999");
        assert_eq!(config.allowed_hostnames, vec!["example.com"]);
        assert_eq!(config.allowed_origins, vec!["http://localhost:8080"]);
    }

    #[test]
    fn test_config_load_missing_file_returns_default() {
        let dir = TempDir::new().unwrap();
        // No config.toml written

        let config = Config::load(dir.path()).unwrap();
        assert_eq!(config.listen, "127.0.0.1:9876");
        assert_eq!(config.allowed_hostnames, vec!["localhost"]);
        assert_eq!(config.allowed_origins, vec!["http://localhost:8080"]);
    }

    #[test]
    fn test_config_load_invalid_toml_errors() {
        let dir = TempDir::new().unwrap();
        write_config(&dir, "not valid toml [[[\n");

        let err = Config::load(dir.path()).unwrap_err();
        assert!(err.to_string().contains("failed to parse config"));
    }

    #[test]
    fn test_config_rejects_unknown_fields() {
        let dir = TempDir::new().unwrap();
        write_config(&dir, "listen = \"127.0.0.1:9876\"\npotato = \"yes\"\n");

        let err = Config::load(dir.path()).unwrap_err();
        assert!(
            err.to_string().contains("unknown field"),
            "expected 'unknown field' error, got: {err}"
        );
    }

    #[test]
    fn test_default_toml_constant_is_used_verbatim() {
        let dir = TempDir::new().unwrap();
        Config::write_default(dir.path()).unwrap();

        let written =
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert_eq!(written, DEFAULT_CONFIG_TOML);
    }

    #[test]
    fn test_config_apply_cli_overrides() {
        let mut config = Config::default();
        assert_eq!(config.listen, "127.0.0.1:9876");
        assert_eq!(config.allowed_hostnames, vec!["localhost"]);

        config.apply_cli_overrides(Some("0.0.0.0:8080"));
        assert_eq!(config.listen, "0.0.0.0:8080");

        // None should leave value unchanged
        config.apply_cli_overrides(None);
        assert_eq!(config.listen, "0.0.0.0:8080");
    }

    // -----------------------------------------------------------------------
    // cors_layer tests
    // -----------------------------------------------------------------------

    /// Helper to build a Config with specific fields for testing.
    fn test_config(hostnames: Vec<&str>, origins: Vec<&str>) -> Config {
        Config {
            listen: "127.0.0.1:9876".to_string(),
            allowed_hostnames: hostnames
                .into_iter()
                .map(|s| s.to_string())
                .collect(),
            allowed_origins: origins
                .into_iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }

    #[test]
    fn test_cors_layer_empty_allowed_origins() {
        let config = test_config(vec!["localhost"], vec![]);
        assert!(config.cors_layer().is_none(), "empty list => no CorsLayer");
    }

    #[test]
    fn test_cors_layer_specific_origins() {
        let config =
            test_config(vec!["localhost"], vec!["http://localhost:8080"]);
        assert!(config.cors_layer().is_some(), "non-empty list => CorsLayer");
    }

    #[test]
    fn test_cors_layer_wildcard_origin() {
        let config = test_config(vec!["localhost"], vec!["*"]);
        assert!(config.cors_layer().is_some(), "non-empty list => CorsLayer");
    }

    #[test]
    fn test_cors_layer_multiple_origins() {
        let config = test_config(
            vec!["localhost"],
            vec!["http://localhost:8080", "http://192.168.1.42:8080"],
        );
        assert!(config.cors_layer().is_some());
    }

    // -----------------------------------------------------------------------
    // rmcp_allowed_hostnames / rmcp_allowed_origins tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_rmcp_hostnames_empty_disables() {
        let config = test_config(vec![], vec!["http://localhost:8080"]);
        assert!(config.rmcp_allowed_hostnames().is_none());
    }

    #[test]
    fn test_rmcp_hostnames_populated() {
        let config = test_config(
            vec!["example.com", "localhost"],
            vec!["http://localhost:8080"],
        );
        let hosts = config.rmcp_allowed_hostnames().unwrap();
        assert_eq!(hosts, vec!["example.com", "localhost"]);
    }

    #[test]
    fn test_rmcp_origins_empty_disables() {
        let config = test_config(vec!["localhost"], vec![]);
        assert!(config.rmcp_allowed_origins().is_none());
    }

    #[test]
    fn test_rmcp_origins_wildcard_disables() {
        let config = test_config(vec!["localhost"], vec!["*"]);
        assert!(config.rmcp_allowed_origins().is_none());
    }

    #[test]
    fn test_rmcp_origins_populated() {
        let config = test_config(
            vec!["localhost"],
            vec!["http://localhost:8080", "http://example.com:8080"],
        );
        let origins = config.rmcp_allowed_origins().unwrap();
        assert_eq!(
            origins,
            vec!["http://localhost:8080", "http://example.com:8080"]
        );
    }
}
