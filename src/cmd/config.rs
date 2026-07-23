//! Configuration subcommand for managing `config.toml`.

use std::path::Path;

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};

use crate::prelude::*;

/// Default configuration template, used as the source of truth for defaults
/// and written verbatim by `config init` (comments and all).
///
/// Must remain valid TOML that deserialises to [`Config`]. If you add a field
/// to [`Config`], add it here too — this is the sole source of default values.
const DEFAULT_CONFIG_TOML: &str = r##"# tinysandbox-projects-mcp configuration
# Created by `config init`. Edit this file to configure the server.

# Address and port for the MCP server to listen on.
listen = "127.0.0.1:9876"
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
                    miette::miette!(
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

    /// Write default config to `{state_dir}/config.toml`.
    ///
    /// Writes [`DEFAULT_CONFIG_TOML`] verbatim (comments and all) so that
    /// `config init` produces a self-documenting file. Creates the state
    /// directory if it doesn't exist.
    pub fn write_default(state_dir: &Path) -> Result<()> {
        let config_path = state_dir.join("config.toml");

        std::fs::create_dir_all(state_dir).map_err(|e| {
            miette::miette!(
                "failed to create state directory '{}': {e}",
                state_dir.display()
            )
        })?;

        std::fs::write(&config_path, DEFAULT_CONFIG_TOML).map_err(|e| {
            miette::miette!(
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
    let state_dir = super::resolve_state_dir(opts.state_dir)?;
    debug!(?state_dir, "initializing config");

    Config::write_default(&state_dir)?;

    let config_path = state_dir.join("config.toml");
    println!("Created default config at {}", config_path.display());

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
    }

    /// The template must survive a write-then-load round-trip.
    #[test]
    fn test_config_roundtrip() {
        let dir = TempDir::new().unwrap();
        Config::write_default(dir.path()).unwrap();

        let loaded = Config::load(dir.path()).unwrap();
        assert_eq!(loaded.listen, "127.0.0.1:9876");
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
        write_config(&dir, "listen = \"0.0.0.0:9999\"\n");

        let config = Config::load(dir.path()).unwrap();
        assert_eq!(config.listen, "0.0.0.0:9999");
    }

    #[test]
    fn test_config_load_missing_file_returns_default() {
        let dir = TempDir::new().unwrap();
        // No config.toml written

        let config = Config::load(dir.path()).unwrap();
        assert_eq!(config.listen, "127.0.0.1:9876");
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

        config.apply_cli_overrides(Some("0.0.0.0:8080"));
        assert_eq!(config.listen, "0.0.0.0:8080");

        // None should leave value unchanged
        config.apply_cli_overrides(None);
        assert_eq!(config.listen, "0.0.0.0:8080");
    }
}
