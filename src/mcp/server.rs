//! MCP server setup including auth middleware and shared state.
//!
//! This module provides the Axum HTTP server with Basic auth middleware
//! that validates credentials against [`UserManager`].

#![allow(
    dead_code,
    reason = "Types and functions used once tool handler is wired."
)]

use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::Response,
};
use tracing::{instrument, warn};

use headers::authorization::Basic;
use headers::{Authorization, Header};

use crate::cmd::config::Config;
use crate::prelude::*;
use crate::users::UserManager;

// ---------------------------------------------------------------------------
// Shared types
// ---------------------------------------------------------------------------

/// Authenticated user info injected into request extensions by the auth
/// middleware.
///
/// Tool handlers extract this via `Extension<Parts>` → `parts.extensions()`
/// in the rmcp framework.
#[derive(Debug, Clone)]
pub struct UserInfo {
    /// The authenticated username, validated as a [`SafeName`].
    pub username: SafeName,
}

/// Shared application state passed to both the auth middleware and (via
/// `Arc`) the MCP tool handler.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Root directory for all state (users, projects, config).
    pub state_dir: PathBuf,
    /// Server configuration.
    pub config: Arc<Config>,
}

impl AppState {
    /// Create a new `AppState` for the given state directory.
    ///
    /// Loads the config from `config.toml` inside the state directory,
    /// using defaults if the file doesn't exist.
    pub fn new(state_dir: PathBuf) -> Result<Self> {
        let config = Config::load(&state_dir)?;
        Ok(Self {
            state_dir,
            config: Arc::new(config),
        })
    }

    /// Create a new `AppState` with CLI overrides applied.
    pub fn with_cli_overrides(
        state_dir: PathBuf,
        listen: Option<&str>,
    ) -> Result<Self> {
        let mut config = Config::load(&state_dir)?;
        config.apply_cli_overrides(listen);
        Ok(Self {
            state_dir,
            config: Arc::new(config),
        })
    }
}

// ---------------------------------------------------------------------------
// Auth middleware
// ---------------------------------------------------------------------------

/// Axum middleware that authenticates requests via HTTP Basic auth.
///
/// # How it works
///
/// 1. Extracts `Authorization: Basic <base64(user:pass)>` from the request.
/// 2. Decodes the base64 and splits at the first `:` to get username and
///    password.
/// 3. Validates the username is a valid [`SafeName`].
/// 4. Runs argon2 password verification on a blocking thread (via
///    [`tokio::task::spawn_blocking`]) to avoid blocking the async runtime.
/// 5. On success, injects a [`UserInfo`] struct into request extensions.
/// 6. On any failure, returns `401 Unauthorized`.
///
/// # Usage
///
/// ```ignore
/// use axum::middleware::from_fn_with_state;
///
/// Router::new()
///     .nest_service("/mcp", mcp_service)
///     .layer(from_fn_with_state(state, auth_middleware));
/// ```
#[instrument(level = "debug", skip_all, fields(username))]
pub async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Response {
    // Decode Basic auth credentials using the headers crate
    let auth = match Authorization::<Basic>::decode(
        &mut request
            .headers()
            .iter()
            .filter(|(name, _)| *name == header::AUTHORIZATION)
            .map(|(_, value)| value),
    ) {
        Ok(a) => a,
        Err(_) => {
            warn!("invalid Basic auth in Authorization header");
            return auth_failed();
        }
    };
    let username_str = auth.username();
    let password = auth.password().to_owned();

    // Validate username via SafeName (rejects empty, invalid chars, etc.)
    let username = match SafeName::new(username_str) {
        Ok(name) => name,
        Err(_) => {
            warn!("invalid username in Basic auth: contains unsafe characters");
            return auth_failed();
        }
    };

    // Verify password using argon2 (CPU-heavy, run on blocking pool)
    let user_manager = UserManager::new(&state.state_dir);
    let cloned_username = username.clone();
    let verified = tokio::task::spawn_blocking(move || {
        user_manager.verify_user(&cloned_username, &password)
    })
    .await;

    match verified {
        Ok(Ok(true)) => {
            // Inject authenticated user info — tool handlers extract this
            // via rmcp's Extension<Parts> forwarding.
            request.extensions_mut().insert(UserInfo { username });
            next.run(request).await
        }
        Ok(Ok(false)) => {
            warn!("authentication failed: wrong password or nonexistent user");
            auth_failed()
        }
        Ok(Err(e)) => {
            warn!(error = %e, "authentication error during password verification");
            auth_failed()
        }
        Err(e) => {
            // spawn_blocking join error (shouldn't happen in practice)
            warn!(error = %e, "internal error during authentication");
            auth_failed()
        }
    }
}

/// Build a 401 Unauthorized response.
fn auth_failed() -> Response {
    let mut response = Response::new("Unauthorized".into());
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use assert_fs::TempDir;
    use axum::{
        Router, http::StatusCode, middleware::from_fn_with_state, routing::any,
    };
    use tower::util::ServiceExt;

    use super::*;
    use crate::users::UserManager;

    /// Build a test `AppState` backed by a temp directory.
    fn setup_test_state() -> (Arc<AppState>, TempDir) {
        let temp = TempDir::new().unwrap();
        let state = Arc::new(AppState {
            state_dir: temp.path().to_path_buf(),
            config: Arc::new(Config::default()),
        });
        (state, temp)
    }

    /// Helper to create a `SafeName` (panics on invalid input).
    fn safe(name: &str) -> SafeName {
        SafeName::new(name).unwrap()
    }

    /// Produce a Basic auth header value string for test requests.
    fn basic_auth_value(user: &str, pass: &str) -> String {
        let auth = Authorization::basic(user, pass);
        let mut values = Vec::new();
        auth.encode(&mut values);
        values[0].to_str().unwrap().to_string()
    }

    /// Build a test router with the auth middleware and a handler that
    /// checks for `UserInfo` in extensions.
    fn test_app(state: Arc<AppState>) -> Router {
        Router::new()
            .route(
                "/",
                any(|request: Request| async move {
                    // Verify UserInfo was injected by the auth middleware
                    match request.extensions().get::<UserInfo>() {
                        Some(_) => StatusCode::OK,
                        None => StatusCode::UNAUTHORIZED,
                    }
                }),
            )
            .layer(from_fn_with_state(state, super::auth_middleware))
    }

    /// Send a oneshot GET / request to the test app, optionally with a
    /// Basic auth header.
    async fn oneshot_request(
        app: Router,
        auth_header: Option<&str>,
    ) -> axum::response::Response {
        let mut req = Request::builder().uri("/");
        if let Some(value) = auth_header {
            req = req.header(header::AUTHORIZATION, value);
        }
        let req = req.body(axum::body::Body::empty()).unwrap();
        app.oneshot(req).await.unwrap()
    }

    // -----------------------------------------------------------------------
    // Auth middleware tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn test_auth_valid_credentials() {
        let (state, _dir) = setup_test_state();
        UserManager::new(&state.state_dir)
            .add_user(&safe("alice"), "hunter2")
            .unwrap();

        let response = oneshot_request(
            test_app(state),
            Some(&basic_auth_value("alice", "hunter2")),
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_auth_missing_header() {
        let (state, _dir) = setup_test_state();
        let response = oneshot_request(test_app(state), None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_auth_wrong_password() {
        let (state, _dir) = setup_test_state();
        UserManager::new(&state.state_dir)
            .add_user(&safe("alice"), "hunter2")
            .unwrap();

        let response = oneshot_request(
            test_app(state),
            Some(&basic_auth_value("alice", "wrongpassword")),
        )
        .await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_auth_nonexistent_user() {
        let (state, _dir) = setup_test_state();
        let response = oneshot_request(
            test_app(state),
            Some(&basic_auth_value("nobody", "anypass")),
        )
        .await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_auth_invalid_username() {
        let (state, _dir) = setup_test_state();
        let response = oneshot_request(
            test_app(state),
            Some(&basic_auth_value("../traversal", "password")),
        )
        .await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
