//! Integration tests for the CLI binary.
//!
//! Tests exercise the full onboarding flow:
//!
//! 1. `config init` — bootstrap config
//! 2. `users add` — create a user (interactive password prompt via PTY)
//! 3. `serve` — start the MCP server, wait for it to be ready
//! 4. Connect via rmcp client → `create_or_load_project` tool call
//! 5. Verify the project directory was created on disk
//!
//! Server process is killed when `PtySession` is dropped at end of test.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::{collections::HashMap, process::Command};

use assert_fs::TempDir;
use http::{HeaderName, HeaderValue};
use rexpect::spawn;
use rmcp::{
    ServiceExt,
    model::{
        CallToolRequestParams, ClientCapabilities, ClientInfo, ContentBlock,
        Implementation,
    },
    transport::streamable_http_client::{
        StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
    },
};

/// Port used by the test server. Chosen above 20 000 to minimise collisions.
const TEST_PORT: u16 = 21234;

/// Path to the project binary.
fn project_binary() -> std::path::PathBuf {
    assert_cmd::cargo::cargo_bin("tinysandbox-projects-mcp")
}

/// Run a one-shot CLI command and assert success.
fn run_cli(args: &[&str]) {
    let output = Command::new(project_binary())
        .args(args)
        .output()
        .expect("failed to run CLI command");

    assert!(
        output.status.success(),
        "CLI command '{args:?}' failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Encode a Basic auth header value for `user:pass`.
fn basic_auth_header(user: &str, pass: &str) -> String {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD
        .encode(format!("{user}:{pass}").as_bytes());
    format!("Basic {encoded}")
}

/// Build custom HTTP headers for the rmcp transport (Basic auth).
fn auth_custom_headers(
    user: &str,
    pass: &str,
) -> HashMap<HeaderName, HeaderValue> {
    let mut headers = HashMap::new();
    headers.insert(
        HeaderName::from_static("authorization"),
        HeaderValue::from_str(&basic_auth_header(user, pass))
            .expect("failed to create auth header value"),
    );
    headers
}

// ---------------------------------------------------------------------------
// Full onboarding flow
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_onboarding_flow() {
    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().join("state");
    let binary = project_binary();
    let listen = format!("127.0.0.1:{TEST_PORT}");

    // ---------------------------------------------------------------
    // Step 1: config init
    // ---------------------------------------------------------------
    run_cli(&[
        "config",
        "init",
        "--state-dir",
        &state_dir.to_string_lossy(),
    ]);
    assert!(
        state_dir.join("config.toml").exists(),
        "config.toml should exist after config init"
    );

    // ---------------------------------------------------------------
    // Step 2: users add — interactive via rexpect (PTY)
    // ---------------------------------------------------------------
    {
        let mut session = spawn(
            &format!(
                "{} users --state-dir {} add testuser",
                binary.to_string_lossy(),
                state_dir.to_string_lossy(),
            ),
            Some(30_000),
        )
        .expect("failed to spawn users add");

        session
            .exp_string("Password: ")
            .expect("expected password prompt");
        session
            .send_line("testpass123")
            .expect("failed to send password");
        session
            .exp_string("Created user 'testuser'")
            .expect("expected user creation confirmation");

        let remaining = session.exp_eof().expect("expected process to finish");
        eprintln!("[users add remaining output]: {remaining}");
    }

    // ---------------------------------------------------------------
    // Step 3: serve — start MCP server in background
    // ---------------------------------------------------------------
    let mut server = spawn(
        &format!(
            "{} serve --state-dir {} --listen {}",
            binary.to_string_lossy(),
            state_dir.to_string_lossy(),
            listen,
        ),
        Some(30_000),
    )
    .expect("failed to spawn server");

    server
        .exp_regex("listening")
        .expect("expected 'listening' in server output");

    eprintln!("[server is ready]");

    // ---------------------------------------------------------------
    // Step 4: Connect via rmcp client and call create_or_load_project
    // ---------------------------------------------------------------
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!(
            "http://{listen}/mcp"
        ))
        .custom_headers(auth_custom_headers("testuser", "testpass123")),
    );

    let client_info = ClientInfo::new(
        ClientCapabilities::default(),
        Implementation::new("test-client", "1.0.0"),
    );

    let client = client_info
        .serve(transport)
        .await
        .expect("failed to connect to MCP server");

    let tool_result = client
        .call_tool(
            CallToolRequestParams::new("create_or_load_project")
                .with_arguments(
                    serde_json::json!({
                        "name": "testproj",
                    })
                    .as_object()
                    .cloned()
                    .expect("json! macro always produces an object"),
                ),
        )
        .await
        .expect("failed to call create_or_load_project tool");

    eprintln!("[tool result]: {tool_result:#?}");

    // Verify the tool returned text containing the project name
    let content_text: String = tool_result
        .content
        .iter()
        .filter_map(|c| match c {
            ContentBlock::Text(tc) => Some(tc.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        content_text.contains("testproj"),
        "Expected tool result text to contain 'testproj', got:\n{content_text}"
    );

    // ---------------------------------------------------------------
    // Step 5: verify project directory was created on disk
    // ---------------------------------------------------------------
    let project_dir = state_dir
        .join("users")
        .join("testuser")
        .join("projects")
        .join("testproj");

    assert!(
        project_dir.exists(),
        "Project directory should exist on disk at: {}",
        project_dir.display(),
    );

    // Clean exit: drop server (kills the process) and let TempDir clean up.
    // `client.cancel()` is already called via drop when client goes out of scope.
    drop(client);
    drop(server);
    eprintln!("[onboarding flow test PASSED]");
}
