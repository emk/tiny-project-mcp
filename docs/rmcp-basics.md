# RMCP Basics

Reference summary of the [official Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk) (`rmcp` v0.16+), for design work.

## Architecture

The SDK has two layers:

```
ServerHandler (your logic)
    |
ServiceExt::serve(transport)  — handles MCP lifecycle (init, capability negotiation)
    |
Transport  — pluggable I/O (stdio, Streamable HTTP, WebSocket, etc.)
```

For a web endpoint, we use the **Streamable HTTP** transport — a Tower service (`StreamableHttpService`) that we mount inside an axum router, with auth middleware wrapping it.

## Key Types

| Type | Role |
|------|------|
| `ServerHandler` trait | Your server logic. Implement `get_info()`, `list_resources()`, `read_resource()`, etc. Or use the `#[tool_router(server_handler)]` shortcut for tools-only servers. |
| `#[tool_router(server_handler)]` | Macro that generates a `ServerHandler` impl from tool methods. Use when you only need tools. |
| `#[tool_router]` + explicit `impl ServerHandler` | Use when you need resources/prompts alongside tools. The macro generates `ToolRouter` methods; you write `ServerHandler` manually. |
| `#[tool(description = "...")]` | Marks a method as an MCP tool. Auto-generates JSON Schema for parameters. |
| `StreamableHttpService<H, S>` | Tower `Service` that speaks the Streamable HTTP transport. Wraps your handler + session manager. |
| `LocalSessionManager` | Default in-memory session store. Sessions live in a `HashMap` — lost on restart. |
| `ServerInfo` / `ServerCapabilities` | Declare what features your server supports (tools, resources, prompts). |

## Two patterns for building a server

### Pattern A: Tools-only (shortcut)

Use `#[tool_router(server_handler)]` — one macro generates everything:

```rust
use rmcp::{schemars, tool, tool_router, ServiceExt, transport::stdio};
use rmcp::handler::server::wrapper::Parameters;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct AddParams { a: i32, b: i32 }

#[derive(Clone)]
struct Calculator;

#[tool_router(server_handler)]
impl Calculator {
    #[tool(description = "Add two numbers")]
    fn add(&self, Parameters(AddParams { a, b }): Parameters<AddParams>) -> String {
        (a + b).to_string()
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let service = Calculator.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
```

The macro generates a complete `ServerHandler` with `get_info()` returning `enable_tools()` capabilities.

### Pattern B: Tools + resources/prompts (explicit)

Use `#[tool_router]` to generate tool routing, then implement `ServerHandler` manually:

```rust
use rmcp::{schemars, tool, tool_router, tool_handler, ServerHandler, ServiceExt};
use rmcp::handler::server::wrapper::Parameters;

#[tool_router]
impl Calculator {
    #[tool(description = "Add two numbers")]
    fn add(&self, Parameters(AddParams { a, b }): Parameters<AddParams>) -> String {
        (a + b).to_string()
    }
}

#[tool_handler]
impl ServerHandler for Calculator {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::from_build_env())
    }

    async fn list_resources(&self, ...) -> Result<ListResourcesResult, McpError> { ... }
    async fn read_resource(&self, ...) -> Result<ReadResourceResponse, McpError> { ... }
}
```

## Tool parameter patterns

Tools can return synchronously or async, and accept parameters via `Parameters<T>`:

```rust
// No params
#[tool(description = "Get the current value")]
async fn get_value(&self) -> Result<CallToolResult, McpError> { ... }

// Typed params (JSON Schema auto-generated)
#[tool(description = "Add two numbers")]
fn sum(&self, Parameters(StructRequest { a, b }): Parameters<StructRequest>) -> String {
    (a + b).to_string()
}

// Raw JSON object
#[tool(description = "Echo input")]
fn echo(&self, Parameters(object): Parameters<JsonObject>) -> Result<CallToolResult, McpError> { ... }

// Access session/request context
#[tool(description = "Get session ID")]
fn get_session_id(&self, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> { ... }
```

Tool return types can be:
- A plain value (implements `Into<CallToolResult>`) — for simple servers
- `Result<CallToolResult, McpError>` — for full control over success/error

## Streamable HTTP transport

This is the transport for web endpoints. `StreamableHttpService` is a Tower service — you mount it in axum:

```rust
use rmcp::transport::{
    StreamableHttpServerConfig,
    streamable_http_server::{session::local::LocalSessionManager, tower::StreamableHttpService},
};
use axum::Router;

let mcp_service: StreamableHttpService<MyHandler, LocalSessionManager> =
    StreamableHttpService::new(
        || Ok(MyHandler::new()),           // handler factory
        LocalSessionManager::default().into(),  // session manager
        StreamableHttpServerConfig::default(),
    );

// IMPORTANT: use nest_service, not nest
let app = Router::new()
    .nest_service("/mcp", mcp_service);

axum::serve(listener, app).await?;
```

Key details:
- **`nest_service`** is required (not `nest`) because `StreamableHttpService` is a raw Tower service, not an axum router.
- The **handler factory** (`|| Ok(MyHandler::new())`) creates a fresh handler per session.
- Sessions are identified by `Mcp-Session-Id` header, managed by the session manager.
- MCP clients send POST to `/mcp` with JSON-RPC 2.0 messages.

## Adding authentication

Server-side auth is **not built into `rmcp`** — it's handled as axum middleware wrapping the MCP endpoint. For Basic auth, use `tower_http::auth::RequireAuthorizationLayer`:

```rust
use tower_http::auth::RequireAuthorizationLayer;

let app = Router::new()
    .nest_service("/mcp", mcp_service)
    .layer(RequireAuthorizationLayer::basic("MCP Realm", "username", "password"));
```

For more complex auth (token validation, user lookup), write custom middleware:

```rust
async fn auth_middleware(
    State(store): State<Arc<TokenStore>>,
    headers: HeaderMap,
    request: Request<Body>,
    next: Next,
) -> Result<Response, StatusCode> {
    match extract_basic_auth(&headers) {
        Some((user, pass)) if store.is_valid(user, pass) => Ok(next.run(request).await),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}
```

The [repo's `simple_auth_streamhttp.rs`](https://github.com/modelcontextprotocol/rust-sdk/tree/main/examples/servers/src/simple_auth_streamhttp.rs) shows the full pattern with Bearer token auth.

## Protocol flow

1. Client sends `initialize` → server responds with capabilities
2. Client sends `initialized` notification
3. Client sends `tools/list` → server returns tool list with JSON Schema
4. Client sends `tools/call` with tool name + params → server executes and returns result

All over HTTP POST to `/mcp` (or whatever path you mount at), with `Content-Type: application/json`, body is a JSON-RPC 2.0 request.

## Stdio transport (for local dev / testing)

Not our primary target, but useful for testing:

```rust
use rmcp::transport::stdio;

// Server side
let service = MyHandler.serve(stdio()).await?;

// Client side
let client = ().serve(TokioChildProcess::new(
    Command::new("npx").arg("-y").arg("@modelcontextprotocol/server-everything"),
)?).await?;
```

## Summary for our design decisions

- **Transport**: Streamable HTTP via `StreamableHttpService` mounted in axum with `nest_service`
- **Auth**: Axum middleware layer (Basic auth via `tower-http` or custom)
- **Handler pattern**: `#[tool_router(server_handler)]` for tools-only; explicit `ServerHandler` impl if we add resources/prompts
- **Tool return types**: Prefer `Result<CallToolResult, McpError>` for consistent error handling
- **Session state**: In-memory `LocalSessionManager` is fine for sandbox use; sessions die on restart
- **Tool schema**: Auto-generated from `#[derive(schemars::JsonSchema)]` on param structs
