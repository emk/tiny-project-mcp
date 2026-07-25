//! Integration tests for the CLI binary.
//!
//! Tests exercise the full onboarding flow:
//!
//! 1. `config init` — bootstrap config
//! 2. `users add` — create a user (printed bearer token on stdout)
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

/// Run a one-shot CLI command and return stdout as a trimmed string.
/// Panics if the command fails.
fn run_cli_get_stdout(args: &[&str]) -> String {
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

    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Run a one-shot CLI command and assert success (ignoring output).
fn run_cli(args: &[&str]) {
    run_cli_get_stdout(args);
}

/// Extract a bearer token from `users add` / `users token` output.
///
/// Expected format:
/// ```text
/// Bearer token:
///   <base64>
///
///   → Set your client's auth mode to "Bearer" and paste this token.
///   → Save this token now — it won't be shown again.
/// ```
fn parse_bearer_token(stdout: &str) -> String {
    let lines: Vec<&str> = stdout.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if *line == "Bearer token:" {
            // Token is on the next line, indented with two spaces.
            if let Some(token_line) = lines.get(i.strict_add(1)) {
                return token_line.trim().to_string();
            }
        }
    }
    panic!(
        "could not find 'Bearer token:' followed by token in stdout:\n{stdout}"
    );
}

/// Build custom HTTP headers for the rmcp transport (Bearer auth).
fn auth_custom_headers(token: &str) -> HashMap<HeaderName, HeaderValue> {
    let mut headers = HashMap::new();
    headers.insert(
        HeaderName::from_static("authorization"),
        HeaderValue::from_str(&format!("Bearer {token}"))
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
    // Step 1: config init, then override for test environment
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

    // Override config for test: allow loopback IP and the web UI origin
    let listen_host = "127.0.0.1";
    std::fs::write(
        state_dir.join("config.toml"),
        format!(
            r#"
listen = "{listen_host}:{TEST_PORT}"
allowed_hostnames = ["{listen_host}", "localhost"]
allowed_origins = ["http://localhost:8080"]
"#
        ),
    )
    .expect("failed to write test config");

    // ---------------------------------------------------------------
    // Step 2: users add — prints a bearer token, no prompt needed
    // ---------------------------------------------------------------
    let add_output = run_cli_get_stdout(&[
        "users",
        "--state-dir",
        &state_dir.to_string_lossy(),
        "add",
        "testuser",
    ]);
    let bearer_token = parse_bearer_token(&add_output);
    assert!(!bearer_token.is_empty(), "bearer token should be non-empty");
    eprintln!("[got bearer token]");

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
        .custom_headers(auth_custom_headers(&bearer_token)),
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
    drop(client);
    drop(server);
    eprintln!("[onboarding flow test PASSED]");
}
