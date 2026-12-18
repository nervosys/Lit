use crate::commands;
use crate::commands::serve::RateLimiter;
use crate::ontology;
use crate::response::McpServeResponse;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read, Write};

const MAX_BODY_SIZE: usize = 1_048_576; // 1 MB

/// JSON-RPC 2.0 request
#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    id: Option<serde_json::Value>,
    method: String,
    #[serde(default)]
    params: serde_json::Value,
}

/// JSON-RPC 2.0 response
#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<serde_json::Value>,
}

/// A JSON-RPC error carrying the full sanitized payload in `data`.
///
/// `data` is JSON-RPC 2.0's own field for structured error information, and
/// every construction site in this file passed `None`. So an MCP client got a
/// one-line message with no code, no suggestions and no details, while the
/// `tools/call` path a few lines away had the whole object in hand. Nothing had
/// to be invented for this; the field was already there and already serialized.
fn rpc_error(e: &crate::errors::LitError) -> JsonRpcError {
    JsonRpcError {
        // -32602 is "invalid params", and it was sent for every failure --
        // including an unreadable repository, which tells a client its
        // parameters were wrong when they were fine. -32603 is "internal
        // error", which is what those are.
        code: match e.code() {
            crate::errors::ErrorCode::InvalidInput => -32602,
            _ => -32603,
        },
        message: e.user_message().to_string(),
        data: Some(crate::errors::error_object(e)),
    }
}

/// MCP tool definition
#[derive(Debug, Serialize)]
struct McpTool {
    name: String,
    description: String,
    #[serde(rename = "inputSchema")]
    input_schema: serde_json::Value,
}

/// Run MCP server over stdio (JSON-RPC 2.0)
pub fn execute_stdio() -> Result<McpServeResponse, crate::errors::LitError> {
    let stdin = io::stdin();
    let stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let request: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: None,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: format!("Parse error: {}", e),
                        data: None,
                    }),
                };
                write_response(&stdout, &resp);
                continue;
            }
        };

        if request.jsonrpc != "2.0" {
            let resp = JsonRpcResponse {
                jsonrpc: "2.0",
                id: request.id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: "Invalid Request: jsonrpc must be '2.0'".to_string(),
                    data: None,
                }),
            };
            write_response(&stdout, &resp);
            continue;
        }

        let response = handle_mcp_method(&request);
        write_response(&stdout, &response);
    }

    Ok(McpServeResponse {
        transport: "stdio".to_string(),
        message: "MCP server stopped".to_string(),
    })
}

/// Run MCP server over HTTP (uses tiny_http)
/// SECURITY: Binds to 127.0.0.1 only — localhost binding provides implicit
/// authentication since only local processes can connect. For remote access,
/// use a reverse proxy with proper authentication.
pub fn execute_http(port: u16) -> Result<McpServeResponse, crate::errors::LitError> {
    let bind_addr = format!("127.0.0.1:{}", port);
    let server = tiny_http::Server::http(&bind_addr)
        .map_err(|e| format!("Failed to start MCP HTTP server on {}: {}", bind_addr, e))?;

    eprintln!("IronVCS MCP server (HTTP) on http://{}", bind_addr);
    eprintln!("Press Ctrl+C to stop");

    let mut rate_limiter = RateLimiter::new();

    for mut request in server.incoming_requests() {
        // Rate limiting
        if let Some(ip) = request.remote_addr().map(|a| a.ip()) {
            if !rate_limiter.check(ip) {
                let _ = request.respond(tiny_http::Response::from_string(
                    r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"Rate limit exceeded"}}"#,
                ));
                continue;
            }
        }

        // `body_length()` is the *declared* Content-Length and is `None` for a
        // chunked request, so this check alone let a chunked body skip the cap
        // entirely -- the same hole `serve.rs::read_body` was fixed for, and
        // this copy was missed. The declared length is only an early reject
        // now; the real bound is on the read.
        if let Some(declared) = request.body_length() {
            if declared > MAX_BODY_SIZE {
                let _ = request.respond(tiny_http::Response::from_string(
                    r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Request body too large"}}"#,
                ));
                continue;
            }
        }

        // Read one byte past the cap so overshoot is detectable rather than
        // silently truncated: `take(MAX_BODY_SIZE)` cut the body off at the
        // limit and left it to fail as a *parse* error, which told the caller
        // its JSON was malformed when the JSON was fine and too long.
        let mut body = String::new();
        let mut limited = request.as_reader().take(MAX_BODY_SIZE as u64 + 1);
        if limited.read_to_string(&mut body).is_err() {
            // This used to `continue` without responding at all, leaving a
            // client waiting on a reply that was never going to come. A refusal
            // is a worse answer than a good one and a far better answer than
            // none.
            let _ = request.respond(tiny_http::Response::from_string(
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Request body could not be read"}}"#,
            ));
            continue;
        }
        if body.len() > MAX_BODY_SIZE {
            let _ = request.respond(tiny_http::Response::from_string(
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Request body too large"}}"#,
            ));
            continue;
        }

        let rpc_req: JsonRpcRequest = match serde_json::from_str(&body) {
            Ok(r) => r,
            Err(e) => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: None,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: format!("Parse error: {}", e),
                        data: None,
                    }),
                };
                let json = serde_json::to_string(&resp).unwrap_or_default();
                let http_resp = tiny_http::Response::from_string(json).with_header(
                    tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                );
                let _ = request.respond(http_resp);
                continue;
            }
        };

        let rpc_resp = handle_mcp_method(&rpc_req);
        let json = serde_json::to_string(&rpc_resp).unwrap_or_default();
        let http_resp = tiny_http::Response::from_string(json).with_header(
            tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
        );
        let _ = request.respond(http_resp);
    }

    Ok(McpServeResponse {
        transport: "http".to_string(),
        message: "MCP server stopped".to_string(),
    })
}

fn write_response(stdout: &io::Stdout, resp: &JsonRpcResponse) {
    let json = serde_json::to_string(resp).unwrap_or_default();
    let mut out = stdout.lock();
    let _ = writeln!(out, "{}", json);
    let _ = out.flush();
}

fn handle_mcp_method(req: &JsonRpcRequest) -> JsonRpcResponse {
    match req.method.as_str() {
        // MCP initialization
        "initialize" => JsonRpcResponse {
            jsonrpc: "2.0",
            id: req.id.clone(),
            result: Some(serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false }
                },
                "serverInfo": {
                    "name": "lit-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            error: None,
        },

        "notifications/initialized" => JsonRpcResponse {
            jsonrpc: "2.0",
            id: req.id.clone(),
            result: Some(serde_json::json!({})),
            error: None,
        },

        // List available tools
        "tools/list" => {
            let tools = get_mcp_tools();
            JsonRpcResponse {
                jsonrpc: "2.0",
                id: req.id.clone(),
                result: Some(serde_json::json!({ "tools": tools })),
                error: None,
            }
        }

        // Call a tool
        "tools/call" => {
            let tool_name = req
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let arguments = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or(serde_json::json!({}));

            match call_tool(tool_name, &arguments) {
                Ok(result) => JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: req.id.clone(),
                    result: Some(serde_json::json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&result).unwrap_or_default()
                        }]
                    })),
                    error: None,
                },
                Err(e) => {
                    // SECURITY: Log internal details server-side, return sanitized message to client (FINDING-002)
                    eprintln!("MCP tools/call error: {}", e.internal_message());
                    // The sanitized phrase on its own is useless to an agent:
                    // "Operation failed" and nothing else was all this path
                    // returned, so the MCP surface -- the agent-facing one --
                    // carried strictly less than the human CLI, which has
                    // printed the code and the suggestions for some time.
                    //
                    // The code and the suggestions are safe to send: the code
                    // is a fixed enum and the suggestions are curated static
                    // strings, neither derived from the internal message that
                    // FINDING-002 is about.
                    let detail = crate::errors::error_object(&e);
                    JsonRpcResponse {
                        jsonrpc: "2.0",
                        id: req.id.clone(),
                        result: Some(serde_json::json!({
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&detail)
                                    .unwrap_or_else(|_| e.user_message().to_string())
                            }],
                            "isError": true
                        })),
                        error: None,
                    }
                }
            }
        }

        // List resources
        "resources/list" => JsonRpcResponse {
            jsonrpc: "2.0",
            id: req.id.clone(),
            result: Some(serde_json::json!({
                "resources": [
                    {
                        "uri": "ironvcs://status",
                        "name": "Repository Status",
                        "description": "Current repository status including branch, staged, modified, and untracked files",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "ironvcs://branches",
                        "name": "Branches",
                        "description": "List of all branches in the repository",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "ironvcs://log",
                        "name": "Commit History",
                        "description": "Recent commit history",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "ironvcs://ontology",
                        "name": "IronVCS Ontology",
                        "description": "Machine-readable ontology for agent discovery",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "ironvcs://schema",
                        "name": "JSON Schema",
                        "description": "JSON Schema (draft 2020-12) generated from the IronVCS ontology for input validation",
                        "mimeType": "application/schema+json"
                    }
                ]
            })),
            error: None,
        },

        // Read a resource
        "resources/read" => {
            let uri = req.params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            match read_resource(uri) {
                Ok(content) => JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: req.id.clone(),
                    result: Some(serde_json::json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": content
                        }]
                    })),
                    error: None,
                },
                Err(e) => {
                    // SECURITY: Log internal details server-side, return sanitized message to client (FINDING-002)
                    eprintln!("MCP resources/read error: {}", e.internal_message());
                    JsonRpcResponse {
                        jsonrpc: "2.0",
                        id: req.id.clone(),
                        result: None,
                        error: Some(rpc_error(&e)),
                    }
                }
            }
        }

        _ => JsonRpcResponse {
            jsonrpc: "2.0",
            id: req.id.clone(),
            result: None,
            error: Some(JsonRpcError {
                code: -32601,
                message: format!("Method not found: {}", req.method),
                data: None,
            }),
        },
    }
}

/// The subcommands `ironvcs_stash` accepts.
///
/// A constant rather than a literal at the call site, because `suggestions()`
/// in errors.rs has to repeat this list (it returns `&'static str` and cannot
/// format) and a repeated list that nothing checks is how four stale claims
/// got into this release. `mcp_subcommand_lists_match_the_suggestions` pins
/// the two together.
pub(crate) const STASH_SUBCOMMANDS: [&str; 5] = ["push", "pop", "apply", "list", "drop"];

/// The subcommands `ironvcs_undo` accepts.
pub(crate) const UNDO_SUBCOMMANDS: [&str; 3] = ["list", "revert", "redo"];

/// The subcommands `ironvcs_config` accepts.
pub(crate) const CONFIG_SUBCOMMANDS: [&str; 3] = ["show", "get", "set"];

/// The subcommands `ironvcs_cad` accepts.
pub(crate) const CAD_SUBCOMMANDS: [&str; 4] = ["validate", "compare", "review", "comment"];

/// The subcommands `ironvcs_remote` accepts.
pub(crate) const REMOTE_SUBCOMMANDS: [&str; 3] = ["add", "remove", "list"];

/// The subcommands `ironvcs_bisect` accepts.
pub(crate) const BISECT_SUBCOMMANDS: [&str; 4] = ["start", "good", "bad", "reset"];

/// Read the subcommand selector an agent sent.
///
/// The published schema (generated from the ontology's parameter list) names
/// this `command`, and two handlers read `action` instead. Nothing connected
/// the two, so a conforming call fell through to the handler's default: a
/// `{"command":"list"}` stash request -- read-only as advertised -- ran
/// `stash push`, which moves the working tree into a stash and resets it.
/// Verified by driving the stdio server: an uncommitted file was reverted by a
/// request that asked only to list.
///
/// `action` is still accepted, because it is what the handlers have read until
/// now and something may be sending it. Neither key present, or a value that
/// is not recognized, is an error rather than a default -- the default was the
/// defect, and for `stash` the default wrote.
fn subcommand<'a>(
    args: &'a serde_json::Value,
    tool: &str,
    accepted: &[&str],
) -> Result<&'a str, crate::errors::LitError> {
    let raw = args
        .get("command")
        .or_else(|| args.get("action"))
        .ok_or_else(|| format!("{} needs `command`, one of: {}", tool, accepted.join(", ")))?;

    let value = raw.as_str().ok_or_else(|| {
        format!(
            "{}: `command` must be a string, one of: {}",
            tool,
            accepted.join(", ")
        )
    })?;

    if !accepted.contains(&value) {
        return Err(format!(
            "{}: `{}` is not a subcommand. Use one of: {}",
            tool,
            value,
            accepted.join(", ")
        )
        .into());
    }
    Ok(value)
}

/// Read an optional stash index strictly.
///
/// `as_u64().map(..)` turned a wrongly-typed value into `None`, and `None`
/// means "the most recent entry" -- so an agent that sent `"2"` as a string
/// and meant to drop entry 2 dropped the top of the stash instead, and was
/// told it succeeded.
fn optional_index(
    args: &serde_json::Value,
    tool: &str,
) -> Result<Option<usize>, crate::errors::LitError> {
    match args.get("index") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(i) => Ok(Some(i as usize)),
            None => Err(format!(
                "{}: `index` must be a non-negative integer, not {}. Leaving it out means the \
                 most recent entry, so a wrong type must not be read as that.",
                tool, v
            )
            .into()),
        },
    }
}

/// Read an optional operation id strictly.
///
/// Same reasoning as [`optional_index`]: `None` means "the most recent
/// operation", so a wrongly typed value must not become `None`, or an agent
/// that named an id would undo a different operation and be told it undid the
/// one it asked for.
fn optional_id(
    args: &serde_json::Value,
    tool: &str,
) -> Result<Option<u64>, crate::errors::LitError> {
    match args.get("id") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(id) => Ok(Some(id)),
            None => Err(wrong_type(
                tool,
                "id",
                "a non-negative whole number, as reported by `undo list`",
                value,
            )),
        },
    }
}

/// Read an optional non-negative whole number strictly.
fn optional_u64(
    args: &serde_json::Value,
    tool: &str,
    name: &str,
) -> Result<Option<u64>, crate::errors::LitError> {
    match args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(n) => Ok(Some(n)),
            None => Err(wrong_type(tool, name, "a non-negative whole number", value)),
        },
    }
}

/// MCP tool name -> ontology command id -> one-line description.
///
/// Lifted out of `get_mcp_tools` so a test can check it against the
/// ontology. Each tool's published JSON Schema is generated from the
/// ontology entry named here, and that seam has produced four defects in
/// this release: the stash and config selectors, `schema` mapping to no
/// entry at all, and `ironvcs_undo` mapping to `undo list`, whose
/// parameters do not include the `command` the tool requires. The last of
/// those I introduced in the same session as the fix for the first, which
/// is the argument for checking this mechanically rather than carefully.
pub(crate) const TOOL_COMMANDS: &[(&str, &str, &str)] = &[
    // Core read
    (
        "ironvcs_status",
        "status",
        "Show repository status: current branch, staged/modified/untracked files",
    ),
    (
        "ironvcs_diff",
        "diff",
        "Show changes between working tree, index, and commits",
    ),
    ("ironvcs_log", "log", "Show commit history"),
    (
        "ironvcs_show",
        "show",
        "Show contents of a commit, tree, or blob object",
    ),
    (
        "ironvcs_blame",
        "blame",
        "Show what revision and author last modified each line of a file",
    ),
    (
        "ironvcs_reflog",
        "reflog",
        "Show reference log history (HEAD updates, branch moves)",
    ),
    // Core write
    ("ironvcs_add", "add", "Stage files for the next commit"),
    (
        "ironvcs_commit",
        "commit",
        "Record staged changes as a new commit",
    ),
    (
        "ironvcs_snapshot",
        "snapshot",
        "Atomic add-all + commit in one step (preferred for agents)",
    ),
    // Branching
    (
        "ironvcs_branch",
        "branch",
        "List, create, or delete branches",
    ),
    (
        "ironvcs_checkout",
        "checkout",
        "Switch branches or restore working tree files",
    ),
    (
        "ironvcs_merge",
        "merge",
        "Merge a branch into the current branch",
    ),
    (
        "ironvcs_resolve",
        "resolve",
        "Resolve merge conflicts using a specified strategy",
    ),
    (
        "ironvcs_rebase",
        "rebase",
        "Rebase current branch onto another base",
    ),
    (
        "ironvcs_cherry_pick",
        "cherry-pick",
        "Apply a commit from another branch",
    ),
    (
        "ironvcs_revert",
        "revert",
        "Revert a commit by creating a new inverse commit",
    ),
    (
        "ironvcs_reset",
        "reset",
        "Reset current HEAD to a specified state",
    ),
    ("ironvcs_stash", "stash", "Stash changes temporarily"),
    ("ironvcs_tag", "tag", "Create, list, delete, or verify tags"),
    // Remote
    (
        "ironvcs_push",
        "push",
        "Push commits to a remote repository",
    ),
    (
        "ironvcs_pull",
        "pull",
        "Fetch from and integrate with a remote repository",
    ),
    (
        "ironvcs_fetch",
        "fetch",
        "Download objects and refs from a remote repository",
    ),
    (
        "ironvcs_clone",
        "clone",
        "Clone a repository into a new directory",
    ),
    // Search & agent
    (
        "ironvcs_search",
        "search",
        "Search file contents, commit messages, or metadata",
    ),
    (
        "ironvcs_verify",
        "verify",
        "Check objects, refs, DAG reachability, the index, and packed-object checksums. Loose objects are re-hashed against their names; packed objects are checked against the checksums recorded with them. Not a content audit of every tree and blob",
    ),
    (
        "ironvcs_gc",
        "gc",
        "Garbage collection — pack loose objects into pack files",
    ),
    // Init & config
    (
        "ironvcs_init",
        "init",
        "Initialize a new IronVCS repository",
    ),
    (
        "ironvcs_config",
        "config",
        "Show or modify configuration settings",
    ),
    // Discovery
    (
        "ironvcs_ontology",
        "ontology",
        "Output the complete IronVCS ontology for agent discovery",
    ),
    (
        "ironvcs_undo",
        "undo",
        "List, undo or redo a recorded operation. `command` is list, revert or redo",
    ),
    (
        "ironvcs_schema",
        "schema",
        "Generate JSON Schema from the ontology",
    ),
    (
        "ironvcs_cad",
        "cad",
        "Validate, compare, review, or rebuild comments for CAD bundles (model.glb + review.json v1). `command` is validate, compare, review, or comment",
    ),
    // Remote, bisect, LFS, Git interop, transactions, and swarm coordination
    (
        "ironvcs_remote",
        "remote",
        "Add, remove, or list configured remote repositories. `command` is add, remove, or list",
    ),
    (
        "ironvcs_bisect",
        "bisect",
        "Binary search commit history to locate a regression. `command` is start, good, bad, or reset",
    ),
    (
        "ironvcs_lfs_track",
        "lfs track",
        "Track glob patterns for Large File Storage (.ironvcsattributes / .litattributes)",
    ),
    (
        "ironvcs_lfs_migrate",
        "lfs migrate",
        "Migrate large blobs to LFS pointer format using an optional byte threshold",
    ),
    (
        "ironvcs_import_git",
        "import-git",
        "Import a Git repository into IronVCS format",
    ),
    (
        "ironvcs_export_git",
        "export-git",
        "Export an IronVCS repository to a bare Git repository",
    ),
    (
        "ironvcs_tx_begin",
        "tx begin",
        "Begin a WAL-backed transaction that records pre-transaction state for rollback",
    ),
    (
        "ironvcs_tx_commit",
        "tx commit",
        "Commit and finalize the active transaction, discarding its write-ahead log",
    ),
    (
        "ironvcs_tx_rollback",
        "tx rollback",
        "Abort the active transaction and replay its write-ahead log to restore prior state",
    ),
    (
        "ironvcs_swarm_register",
        "swarm register",
        "Register an autonomous agent identity in the repository swarm",
    ),
    (
        "ironvcs_swarm_list",
        "swarm list",
        "List registered swarm agents",
    ),
    (
        "ironvcs_swarm_lease_acquire",
        "swarm lease-acquire",
        "Acquire an advisory file lease for a swarm agent",
    ),
    (
        "ironvcs_swarm_lease_release",
        "swarm lease-release",
        "Release a swarm agent's advisory file lease",
    ),
    (
        "ironvcs_swarm_lease_list",
        "swarm lease-list",
        "List active advisory file leases in the swarm",
    ),
];

/// Ontology command IDs intentionally omitted from the MCP tool surface, each
/// paired with the reason. Pinned by `published_schema_tests` so newly added
/// ontology commands cannot silently drift away from MCP exposure.
#[cfg(test)]
const MCP_OMITTED_COMMANDS: &[(&str, &str)] = &[
    (
        "batch",
        "reads streaming JSONL from stdin; MCP clients invoke tools directly over JSON-RPC",
    ),
    (
        "watch",
        "indefinite streaming filesystem event loop, not a request/response tool call",
    ),
    (
        "serve",
        "starts a long-running local HTTP/daemon server process",
    ),
    ("mcp-serve", "starts the MCP server itself"),
    (
        "server serve",
        "starts the long-running hardened HTTP/TLS server process",
    ),
    (
        "server user",
        "host account administration; account passwords must not traverse LLM tool arguments",
    ),
    (
        "server token",
        "host machine-token administration; operator-only CLI/Admin API minting long-lived secrets",
    ),
    (
        "migrate-encryption",
        "operator-only whole-repository cryptographic migration requiring passphrase access",
    ),
    (
        "rotate-key",
        "operator-only whole-repository key rotation requiring old and new passphrases",
    ),
    (
        "undo list",
        "exposed through the unified `ironvcs_undo` tool with `command: \"list\"`",
    ),
    (
        "undo revert",
        "exposed through the unified `ironvcs_undo` tool with `command: \"revert\"`",
    ),
];

fn get_mcp_tools() -> Vec<McpTool> {
    // MCP tool name → ontology command ID
    let tool_commands = TOOL_COMMANDS;

    let ont = ontology::get_ontology();

    tool_commands
        .iter()
        .map(|(tool_name, cmd_id, description)| {
            // Use ontology-generated schema if available, fall back to empty object
            let input_schema = ont
                .commands
                .iter()
                .find(|c| c.id == *cmd_id)
                .map(|cmd| {
                    let mut properties = serde_json::Map::new();
                    let mut required = Vec::new();
                    for param in &cmd.parameters {
                        let mut prop = match param.type_name.as_str() {
                            "string" | "String" => serde_json::json!({ "type": "string" }),
                            "boolean" | "bool" => serde_json::json!({ "type": "boolean" }),
                            "integer" | "usize" => serde_json::json!({ "type": "integer" }),
                            t if t.starts_with("array<") || t.ends_with("[]") => {
                                serde_json::json!({
                                    "type": "array",
                                    "items": { "type": "string" }
                                })
                            }
                            _ => serde_json::json!({ "type": "string" }),
                        };
                        if let Some(obj) = prop.as_object_mut() {
                            obj.insert(
                                "description".to_string(),
                                serde_json::Value::String(param.description.clone()),
                            );
                            if let Some(ref default) = param.default {
                                obj.insert(
                                    "default".to_string(),
                                    serde_json::Value::String(default.clone()),
                                );
                            }
                        }
                        properties.insert(param.name.clone(), prop);
                        if param.required {
                            required.push(serde_json::Value::String(param.name.clone()));
                        }
                    }
                    serde_json::json!({
                        "type": "object",
                        "properties": properties,
                        "required": required
                    })
                })
                .unwrap_or_else(|| {
                    serde_json::json!({
                        "type": "object",
                        "properties": {},
                        "required": []
                    })
                });

            McpTool {
                name: tool_name.to_string(),
                description: description.to_string(),
                input_schema,
            }
        })
        .collect()
}

/// Describe a JSON value by type, for an error message an agent can act on.
fn json_type(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}

fn wrong_type(
    tool: &str,
    name: &str,
    expected: &str,
    got: &serde_json::Value,
) -> crate::errors::LitError {
    format!(
        "{}: `{}` must be {}, but {} was sent. A wrongly typed argument is refused rather \
         than ignored, because ignoring it would run a different operation than the one \
         asked for and report success.",
        tool,
        name,
        expected,
        json_type(got)
    )
    .into()
}

/// Read a boolean flag strictly. Absent or null means false.
///
/// Every flag in this dispatch used `as_bool().unwrap_or(false)`, so a JSON
/// string `"true"` -- which several MCP clients produce, since they stringify
/// everything -- became `false` and the tool ran a different operation and
/// reported success. Driving the server confirmed three of these concretely:
///
/// * `ironvcs_tag` with `{"name":"v1","sign":"true","annotate":"true"}`
///   returned `{"action":"create","annotated":false}` and a hash. The tag was
///   lightweight and unsigned, and `tag --verify v1` then failed. An agent
///   that asked for a signature was told it succeeded and got none.
/// * `ironvcs_reset` with `{"target":"HEAD~1","hard":"true"}` performed a
///   mixed reset and left the working tree dirty, while reporting success.
/// * `ironvcs_rebase` with `{"base":"side","abort":"true"}` ignored the abort
///   and ran a rebase onto `side`.
///
/// Silently doing less than asked is not the safe direction when the caller
/// is a program that will act on the claim of success.
fn flag(args: &serde_json::Value, tool: &str, name: &str) -> Result<bool, crate::errors::LitError> {
    match args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(b)) => Ok(*b),
        Some(other) => Err(wrong_type(
            tool,
            name,
            "a boolean, `true` or `false` without quotes",
            other,
        )),
    }
}

/// Read an optional string strictly. Absent or null means absent.
fn text<'a>(
    args: &'a serde_json::Value,
    tool: &str,
    name: &str,
) -> Result<Option<&'a str>, crate::errors::LitError> {
    match args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(value)) => Ok(Some(value)),
        Some(other) => Err(wrong_type(tool, name, "a string", other)),
    }
}

/// Read a required string, distinguishing absent from wrongly typed.
///
/// These all used `.ok_or("...")`, which gave a missing argument and a
/// wrongly typed one the same message, so an agent that sent a number could
/// not tell it had sent the argument at all.
fn required_text<'a>(
    args: &'a serde_json::Value,
    tool: &str,
    name: &str,
) -> Result<&'a str, crate::errors::LitError> {
    match text(args, tool, name)? {
        Some(value) => Ok(value),
        None => Err(format!(
            "{}: `{}` is required and was not sent. `tools/list` reports which arguments \
             each tool requires.",
            tool, name
        )
        .into()),
    }
}

/// Read a required non-empty array of strings strictly.
fn required_string_list(
    args: &serde_json::Value,
    tool: &str,
    name: &str,
) -> Result<Vec<String>, crate::errors::LitError> {
    match args.get(name) {
        None | Some(serde_json::Value::Null) => Err(format!(
            "{}: `{}` is required and was not sent. `tools/list` reports which arguments \
             each tool requires.",
            tool, name
        )
        .into()),
        Some(serde_json::Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => {
                        return Err(wrong_type(tool, name, "an array of strings", item));
                    }
                }
            }
            Ok(out)
        }
        Some(other) => Err(wrong_type(tool, name, "an array of strings", other)),
    }
}

/// Read a bounded count strictly, falling back only when absent.
fn count(
    args: &serde_json::Value,
    tool: &str,
    name: &str,
    default: usize,
) -> Result<usize, crate::errors::LitError> {
    match args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(default),
        Some(value) => match value.as_u64() {
            Some(n) => Ok(n as usize),
            None => Err(wrong_type(tool, name, "a non-negative whole number", value)),
        },
    }
}

fn call_tool(
    name: &str,
    args: &serde_json::Value,
) -> Result<serde_json::Value, crate::errors::LitError> {
    // Tools are advertised as `ironvcs_*` and answered under either prefix.
    // An MCP client may hold the old names in a cached tool list, a saved
    // agent config, or a prompt written months ago, and a tool that stops
    // existing reads to a model as a capability the repository does not have
    // rather than as a rename -- so it works around the absence instead of
    // reporting it.
    let name = match name.strip_prefix("lit_") {
        Some(rest) => std::borrow::Cow::Owned(format!("ironvcs_{}", rest)),
        None => std::borrow::Cow::Borrowed(name),
    };

    // The name the agent actually sent, for error messages. A distinct
    // binding because two arms shadow `name` with their own `name` argument.
    let tool: &str = name.as_ref();

    match name.as_ref() {
        "ironvcs_status" => {
            let resp = commands::status::execute()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_diff" => {
            let staged = flag(args, tool, "staged")?;
            let stat = flag(args, tool, "stat")?;
            // `ref1` and `ref2` are advertised in the ontology and were
            // passed as `None`, so `{"ref1":"main","ref2":"side"}` returned
            // the working-tree diff and reported success. A command that
            // answers a different question than the one asked, and says it
            // answered, is worse than one that refuses.
            let ref1 = text(args, tool, "ref1")?.map(str::to_string);
            let ref2 = text(args, tool, "ref2")?.map(str::to_string);
            let word_diff = flag(args, tool, "word_diff")?;
            let resp = commands::diff::execute(staged, stat, word_diff, ref1, ref2)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_log" => {
            let count = count(args, tool, "count", 10)?;
            let oneline = flag(args, tool, "oneline")?;
            let resp = commands::log::execute(count, oneline)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_commit" => {
            let message = required_text(args, tool, "message")?.to_string();
            let author = text(args, tool, "author")?.map(str::to_string);
            let resp = commands::commit::execute(message, author)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_add" => {
            let files: Vec<String> = args
                .get("files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if files.is_empty() {
                return Err("Missing 'files' array".into());
            }
            let resp = commands::add::execute(files)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_branch" => {
            let name = text(args, tool, "name")?.map(str::to_string);
            let delete = flag(args, tool, "delete")?;
            // `execute`'s third parameter is `all`, not `list`. It was
            // `list` when this arm was written, and when the signature
            // changed the local name stayed -- both are `bool`, so nothing
            // failed to compile. The result: `{}` passed `all = true` and
            // listed remote-tracking refs as though they were local
            // branches, the advertised `all` was never read, and
            // `{"all":false}` could not turn it off. Verified by driving the
            // stdio server against a repository with one local branch and
            // one `refs/remotes/origin/master`.
            let all = flag(args, tool, "all")?;
            let resp = commands::branch::execute(name, delete, all)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_checkout" => {
            let target = required_text(args, tool, "target")?.to_string();
            // The ontology advertises `b`, after git's `-b`; the handler read
            // only `create`, which the ontology does not list. So the
            // advertised flag did nothing -- `{"target":"new","b":true}` came
            // back "That name is not a local branch" -- while the flag that
            // worked was one no conforming caller would ever send. Same seam
            // as the stash selector, caught before it could write.
            let create = flag(args, tool, "b")? || flag(args, tool, "create")?;
            let resp = commands::checkout::execute(target, create, false)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_merge" => {
            let branch = required_text(args, tool, "branch")?.to_string();
            let strategy = text(args, tool, "strategy")?.map(str::to_string);
            let resp = commands::merge::execute(branch, strategy)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_search" => {
            let query = required_text(args, tool, "query")?.to_string();
            let messages = flag(args, tool, "messages")?;
            let metadata = text(args, tool, "metadata")?.map(str::to_string);
            let max = count(args, tool, "max_results", 100)?;
            let resp = commands::search::execute(query, messages, metadata, max)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_snapshot" => {
            let message = required_text(args, tool, "message")?.to_string();
            let author = text(args, tool, "author")?.map(str::to_string);
            let metadata = args.get("metadata").cloned();
            let resp = commands::snapshot::execute(message, author, metadata)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_show" => {
            let object = required_text(args, tool, "object")?.to_string();
            let resp = commands::show::execute(object)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_verify" => {
            let resp = commands::verify::execute()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_init" => {
            let bare = flag(args, tool, "bare")?;
            let path = text(args, tool, "path")?.map(str::to_string);
            let encrypt = flag(args, tool, "encrypt")?;
            let resp = commands::init::execute_with_options(
                bare,
                path,
                crate::core::layout::Layout::default_for_new(),
                encrypt,
            )?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_tag" => {
            let name = text(args, tool, "name")?.map(str::to_string);
            let message = text(args, tool, "message")?.map(str::to_string);
            let annotate = flag(args, tool, "annotate")?;
            let delete = flag(args, tool, "delete")?;
            let sign = flag(args, tool, "sign")?;
            let verify = flag(args, tool, "verify")?;
            let list = flag(args, tool, "list")?;
            let commit = text(args, tool, "commit")?.map(str::to_string);
            let resp = commands::tag::execute(
                name, message, annotate, delete, sign, verify, list, commit,
            )?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_push" => {
            let remote = required_text(args, tool, "remote")?.to_string();
            let branch = required_text(args, tool, "branch")?.to_string();
            let force = flag(args, tool, "force")?;
            let resp = commands::push::execute(remote, branch, force)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_pull" => {
            let remote = required_text(args, tool, "remote")?.to_string();
            let branch = required_text(args, tool, "branch")?.to_string();
            let resp = commands::pull::execute(remote, branch)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_fetch" => {
            let remote = required_text(args, tool, "remote")?.to_string();
            let branch = text(args, tool, "branch")?.map(str::to_string);
            let resp = commands::fetch::execute(remote, branch)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_clone" => {
            let url = required_text(args, tool, "url")?.to_string();
            let directory = text(args, tool, "directory")?.map(str::to_string);
            let branch = text(args, tool, "branch")?.map(str::to_string);
            let rev = text(args, tool, "rev")?.map(str::to_string);
            let depth = optional_u64(args, tool, "depth")?.map(|d| d as usize);
            let resp = commands::clone::execute_with_options(
                url,
                directory,
                commands::clone::CloneOptions { branch, rev, depth },
            )?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_stash" => {
            let message = text(args, tool, "message")?.map(str::to_string);
            let action = subcommand(args, tool, &STASH_SUBCOMMANDS)?;
            let stash_cmd = match action {
                "push" => Some(crate::StashCommands::Push { message }),
                "pop" => Some(crate::StashCommands::Pop),
                "list" => Some(crate::StashCommands::List),
                "apply" => Some(crate::StashCommands::Apply {
                    index: optional_index(args, tool)?,
                }),
                "drop" => Some(crate::StashCommands::Drop {
                    index: optional_index(args, tool)?,
                }),
                // `subcommand` has already rejected anything else. Falling
                // through to a write here is what made the old default
                // dangerous, so there is no fallthrough.
                other => return Err(format!("unreachable stash subcommand: {}", other).into()),
            };
            let resp = commands::stash::execute(stash_cmd)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_reset" => {
            let target = required_text(args, tool, "target")?.to_string();
            let soft = flag(args, tool, "soft")?;
            let hard = flag(args, tool, "hard")?;
            let resp = commands::reset::execute(target, soft, hard)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_revert" => {
            let target = required_text(args, tool, "target")?.to_string();
            let resp = commands::revert::execute(target)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_cherry_pick" => {
            let target = required_text(args, tool, "target")?.to_string();
            let resp = commands::cherry_pick::execute(target)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_rebase" => {
            // Optional for the same reason as on the CLI: `abort` and
            // `continue` act on the rebase already in progress and never read
            // a base, so requiring one meant an agent could not get itself out
            // of a stuck rebase without naming a base it had lost track of.
            // `execute` refuses with an actionable message if a form that does
            // need one is called without it.
            let base = text(args, tool, "base")?.map(str::to_string);
            let interactive = flag(args, tool, "interactive")?;
            let onto = text(args, tool, "onto")?.map(str::to_string);
            let abort = flag(args, tool, "abort")?;
            let cont = flag(args, tool, "continue")?;
            let resp = commands::rebase::execute(base, interactive, onto, abort, cont)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_blame" => {
            let file = required_text(args, tool, "file")?.to_string();
            let resp = commands::blame::execute(file)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_reflog" => {
            let ref_name = text(args, tool, "ref_name")?.map(str::to_string);
            let count = count(args, tool, "count", 20)?;
            let resp = commands::reflog::execute(ref_name, count)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_resolve" => {
            let file = text(args, tool, "file")?.map(str::to_string);
            let strategy = text(args, tool, "strategy")?.map(str::to_string);
            let all = flag(args, tool, "all")?;
            let finish = flag(args, tool, "finish")?;
            let resp = commands::resolve::execute(file, strategy, all, finish)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_gc" => {
            let resp = commands::gc::execute()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_config" => {
            let action = subcommand(args, tool, &CONFIG_SUBCOMMANDS)?;
            let config_cmd = match action {
                "get" => {
                    let key = required_text(args, tool, "key")?.to_string();
                    Some(crate::ConfigCommands::Get { key })
                }
                "set" => {
                    let key = required_text(args, tool, "key")?.to_string();
                    let value = required_text(args, tool, "value")?.to_string();
                    let global = flag(args, tool, "global")?;
                    Some(crate::ConfigCommands::Set { key, value, global })
                }
                "show" => Some(crate::ConfigCommands::Show),
                other => return Err(format!("unreachable config subcommand: {}", other).into()),
            };
            let resp = commands::config::execute(config_cmd)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_ontology" => {
            let ont = crate::ontology::get_ontology();
            serde_json::to_value(&ont).map_err(|e| e.to_string().into())
        }
        "ironvcs_undo" => {
            let action = subcommand(args, tool, &UNDO_SUBCOMMANDS)?;
            let resp = match action {
                "list" => commands::undo::execute_list(count(args, tool, "count", 20)?)?,
                "revert" => commands::undo::execute_undo(optional_id(args, tool)?)?,
                "redo" => commands::undo::execute_redo(optional_id(args, tool)?)?,
                // `subcommand` refuses anything else, so there is no default
                // that acts. A default that acts is what made the stash
                // selector destructive.
                other => unreachable!("subcommand accepted {other}"),
            };
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_schema" => {
            let command = args.get("command").and_then(|v| v.as_str());
            let schema = if let Some(cmd_id) = command {
                match crate::ontology::generate_command_schema(cmd_id) {
                    Some(s) => s,
                    None => return Err(format!("Unknown command: {}", cmd_id).into()),
                }
            } else {
                crate::ontology::generate_schemas()
            };
            Ok(schema)
        }
        "ironvcs_cad" => {
            let action = subcommand(args, tool, &CAD_SUBCOMMANDS)?;
            let resp = match action {
                "validate" => {
                    let bundle = required_text(args, tool, "bundle")?;
                    commands::cad::execute_validate(bundle)?
                }
                "compare" => {
                    let before = required_text(args, tool, "before")?;
                    let after = required_text(args, tool, "after")?;
                    let out = text(args, tool, "out")?.map(str::to_string);
                    let base_commit = text(args, tool, "base_commit")?.map(str::to_string);
                    let head_commit = text(args, tool, "head_commit")?.map(str::to_string);
                    let title = text(args, tool, "title")?.unwrap_or("Assembly").to_string();
                    let no_render = flag(args, tool, "no_render")?;
                    commands::cad::execute_compare(
                        before,
                        after,
                        out,
                        base_commit,
                        head_commit,
                        title,
                        no_render,
                    )?
                }
                "review" => {
                    let bundle = required_text(args, tool, "bundle")?;
                    let base = text(args, tool, "base")?.map(str::to_string);
                    let head = text(args, tool, "head")?.map(str::to_string);
                    let out = text(args, tool, "out")?.map(str::to_string);
                    let title = text(args, tool, "title")?.unwrap_or("Assembly").to_string();
                    let no_render = flag(args, tool, "no_render")?;
                    let pr = optional_u64(args, tool, "pr")?;
                    commands::cad::execute_review(bundle, base, head, out, title, no_render, pr)?
                }
                "comment" => {
                    let manifest = required_text(args, tool, "manifest")?;
                    let title = text(args, tool, "title")?.unwrap_or("Assembly").to_string();
                    let link = text(args, tool, "link")?.map(str::to_string);
                    let attachments = text(args, tool, "attachments")?.map(str::to_string);
                    let missing_secret = text(args, tool, "missing_secret")?.map(str::to_string);
                    let out = text(args, tool, "out")?.map(str::to_string);
                    commands::cad::execute_comment(
                        manifest,
                        title,
                        link,
                        attachments,
                        missing_secret,
                        out,
                    )?
                }
                other => unreachable!("subcommand accepted {other}"),
            };
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_remote" => {
            let action = subcommand(args, tool, &REMOTE_SUBCOMMANDS)?;
            let remote_cmd = match action {
                "add" => {
                    let name = required_text(args, tool, "name")?.to_string();
                    let url = required_text(args, tool, "url")?.to_string();
                    Some(crate::RemoteCommands::Add { name, url })
                }
                "remove" => {
                    let name = required_text(args, tool, "name")?.to_string();
                    Some(crate::RemoteCommands::Remove { name })
                }
                "list" => {
                    let verbose = flag(args, tool, "verbose")?;
                    Some(crate::RemoteCommands::List { verbose })
                }
                other => unreachable!("subcommand accepted {other}"),
            };
            let resp = commands::remote::execute(remote_cmd)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_bisect" => {
            let action = subcommand(args, tool, &BISECT_SUBCOMMANDS)?;
            let bisect_cmd = match action {
                "start" => Some(crate::BisectCommands::Start),
                "good" => {
                    let commit = required_text(args, tool, "commit")?.to_string();
                    Some(crate::BisectCommands::Good { commit })
                }
                "bad" => {
                    let commit = required_text(args, tool, "commit")?.to_string();
                    Some(crate::BisectCommands::Bad { commit })
                }
                "reset" => Some(crate::BisectCommands::Reset),
                other => unreachable!("subcommand accepted {other}"),
            };
            let resp = commands::bisect::execute(bisect_cmd)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_lfs_track" => {
            let patterns = required_string_list(args, tool, "patterns")?;
            let resp = commands::lfs::execute_track(patterns)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_lfs_migrate" => {
            let threshold = optional_u64(args, tool, "threshold")?;
            let resp = commands::lfs::execute_migrate(threshold)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_import_git" => {
            let source = required_text(args, tool, "source")?.to_string();
            let resp = commands::import_git::execute(source)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_export_git" => {
            let destination = required_text(args, tool, "destination")?.to_string();
            let resp = commands::export_git::execute(destination)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_tx_begin" => {
            let resp = commands::transaction::execute_begin()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_tx_commit" => {
            let resp = commands::transaction::execute_commit_tx()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_tx_rollback" => {
            let resp = commands::transaction::execute_rollback()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_swarm_register" => {
            let agent_id = required_text(args, tool, "agent_id")?.to_string();
            let resp = commands::swarm::execute_register(agent_id)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_swarm_list" => {
            let resp = commands::swarm::execute_list()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_swarm_lease_acquire" => {
            let agent_id = required_text(args, tool, "agent_id")?.to_string();
            let path = required_text(args, tool, "path")?.to_string();
            let duration = optional_u64(args, tool, "duration")?.unwrap_or(300);
            let resp = commands::swarm::execute_lease_acquire(agent_id, path, duration)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_swarm_lease_release" => {
            let agent_id = required_text(args, tool, "agent_id")?.to_string();
            let path = required_text(args, tool, "path")?.to_string();
            let resp = commands::swarm::execute_lease_release(agent_id, path)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_swarm_lease_list" => {
            let resp = commands::swarm::execute_lease_list()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        _ => Err(format!("Unknown tool: {}", name).into()),
    }
}

fn read_resource(uri: &str) -> Result<String, crate::errors::LitError> {
    // Resources are advertised under `ironvcs://` and answered under either
    // spelling. An MCP client may have cached the resource list from an
    // earlier session, or have it written into a prompt or a config file, and
    // a URI that stops resolving looks to the model like the repository has
    // no status rather than like the server was renamed.
    let uri = match uri.strip_prefix("lit://") {
        Some(rest) => std::borrow::Cow::Owned(format!("ironvcs://{}", rest)),
        None => std::borrow::Cow::Borrowed(uri),
    };

    match uri.as_ref() {
        "ironvcs://status" => {
            let resp = commands::status::execute()?;
            serde_json::to_string_pretty(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs://branches" => {
            // `false` for `all`: this resource answers the same question as
            // `branch` with no arguments, and listing remote-tracking refs
            // here would describe branches the repository does not have.
            let resp = commands::branch::execute(None, false, false)?;
            serde_json::to_string_pretty(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs://log" => {
            let resp = commands::log::execute(50, false)?;
            serde_json::to_string_pretty(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs://ontology" => {
            let ontology = crate::ontology::get_ontology();
            serde_json::to_string_pretty(&ontology).map_err(|e| e.to_string().into())
        }
        "ironvcs://schema" => {
            let schema = ontology::generate_schemas();
            serde_json::to_string_pretty(&schema).map_err(|e| e.to_string().into())
        }
        _ => Err(format!("Unknown resource: {}", uri).into()),
    }
}

#[cfg(test)]
mod strict_argument_tests {
    use super::*;
    use serde_json::json;

    /// The defect these replace: every flag was `as_bool().unwrap_or(false)`,
    /// so a JSON string `"true"` became `false` and the tool ran a different
    /// operation and reported success. Confirmed against the running server
    /// before the fix: `ironvcs_tag` with `{"sign":"true"}` returned ok and a
    /// hash for an unsigned, lightweight tag, and `tag --verify` then failed.
    #[test]
    fn a_flag_refuses_a_string_that_looks_like_a_boolean() {
        let args = json!({"sign": "true"});
        let err = flag(&args, "ironvcs_tag", "sign").expect_err("\"true\" was accepted");
        let text = format!("{:?}", err);
        assert!(text.contains("sign"), "{text}");
        assert!(
            !flag(&json!({}), "ironvcs_tag", "sign").unwrap(),
            "an absent flag must still mean false"
        );
        assert!(flag(&json!({"sign": true}), "ironvcs_tag", "sign").unwrap());
        assert!(!flag(&json!({"sign": false}), "ironvcs_tag", "sign").unwrap());
        assert!(
            !flag(&json!({"sign": null}), "ironvcs_tag", "sign").unwrap(),
            "null is absent, not an error"
        );
    }

    #[test]
    fn a_count_refuses_a_string_and_a_negative_number() {
        for bad in [json!("5"), json!(-1), json!(1.5), json!(true)] {
            let args = json!({"count": bad});
            assert!(
                count(&args, "ironvcs_log", "count", 10).is_err(),
                "{bad} was accepted as a count"
            );
        }
        assert_eq!(count(&json!({}), "ironvcs_log", "count", 10).unwrap(), 10);
        assert_eq!(
            count(&json!({"count": 3}), "ironvcs_log", "count", 10).unwrap(),
            3
        );
    }

    #[test]
    fn text_refuses_a_non_string_rather_than_dropping_it() {
        assert!(text(&json!({"author": 7}), "ironvcs_commit", "author").is_err());
        assert_eq!(text(&json!({}), "ironvcs_commit", "author").unwrap(), None);
        assert_eq!(
            text(&json!({"author": "a"}), "ironvcs_commit", "author").unwrap(),
            Some("a")
        );
    }

    /// A missing argument and a wrongly typed one used to share one message,
    /// so an agent that sent a number could not tell it had sent the
    /// argument at all.
    #[test]
    fn required_text_distinguishes_absent_from_wrongly_typed() {
        let absent = required_text(&json!({}), "ironvcs_commit", "message")
            .expect_err("absent was accepted");
        let wrong = required_text(&json!({"message": 1}), "ironvcs_commit", "message")
            .expect_err("a number was accepted");
        assert_ne!(
            format!("{absent:?}"),
            format!("{wrong:?}"),
            "an absent argument and a wrongly typed one still read the same"
        );
    }

    /// Every refusal above must reach the caller with advice attached. The
    /// sanitizing layer reduces messages to a fixed phrase per code, so an
    /// arm in `suggestions()` is the only thing that carries detail out --
    /// without one these became `{"message":"Operation failed"}`, which is
    /// how the air-gap gate came to be unverifiable from outside the binary.
    #[test]
    fn a_refusal_reaches_the_caller_with_advice() {
        let errs = [
            flag(&json!({"hard": "true"}), "ironvcs_reset", "hard").unwrap_err(),
            count(&json!({"count": "5"}), "ironvcs_log", "count", 10).unwrap_err(),
            text(&json!({"author": 7}), "ironvcs_commit", "author").unwrap_err(),
            required_text(&json!({}), "ironvcs_commit", "message").unwrap_err(),
        ];
        for err in errs {
            assert!(
                !err.suggestions().is_empty(),
                "this refusal reaches an agent as only \"Operation failed\": {err:?}"
            );
        }
    }
}

/// Does the published schema match the handler?
///
/// `published_schema_tests` checks the tool -> ontology mapping. This checks
/// the property I had recorded as uncheckable: that every parameter a tool
/// advertises is a key its handler actually reads. The handler is a `match`
/// arm, so nothing can introspect it at runtime -- but its *source text* is
/// available with `include_str!`, and a script over exactly that text is what
/// found `ironvcs_branch` passing its local `list` flag into `execute`'s
/// `all` parameter. Both are `bool`, so nothing failed to compile; the tool
/// listed remote-tracking refs for every call and the advertised `all` was
/// never read.
///
/// This is text matching, not analysis. It knows only the four accessors and
/// the three fixed-key readers. A handler that reads an argument some other
/// way has to be named in `READS_ANYWAY` below, with the reason -- which is
/// the point: the exception becomes visible instead of silent.
#[cfg(test)]
mod handler_conformance_tests {
    use super::*;

    const SOURCE: &str = include_str!("mcp_serve.rs");

    /// Arguments a handler reads by some means this scanner cannot see, and
    /// why that is deliberate.
    const READS_ANYWAY: &[(&str, &str)] = &[
        // Deserialized straight into `Vec<String>` rather than through an
        // accessor, because the accessors handle scalars only.
        ("ironvcs_add", "files"),
        // Passed through as an opaque `serde_json::Value`.
        ("ironvcs_snapshot", "metadata"),
        // Read with `as_str()` because an absent value means "the whole
        // ontology" rather than a default.
        ("ironvcs_schema", "command"),
    ];

    /// The body of one `match` arm of `call_tool`, as source text.
    fn arm(tool: &str) -> &'static str {
        let open = format!("        \"{tool}\" => {{");
        let start = SOURCE
            .find(&open)
            .unwrap_or_else(|| panic!("{tool} is published but has no handler arm"));
        let rest = &SOURCE[start + open.len()..];
        // Arms end where the next one begins, or at the catch-all.
        let end = rest
            .find("\n        \"ironvcs_")
            .or_else(|| rest.find("\n        _ => Err("))
            .expect("call_tool has a catch-all arm");
        &rest[..end]
    }

    /// Argument names the arm reads, as far as the text shows.
    fn reads(tool: &str) -> Vec<String> {
        let body = arm(tool);
        let mut found = Vec::new();
        for (_, after) in body
            .match_indices(", tool, \"")
            .map(|(i, m)| (i, &body[i + m.len()..]))
        {
            if let Some(close) = after.find('"') {
                found.push(after[..close].to_string());
            }
        }
        // The fixed-key readers name their key internally.
        for (needle, key) in [
            ("optional_index(args", "index"),
            ("optional_id(args", "id"),
            ("subcommand(args", "command"),
        ] {
            if body.contains(needle) {
                found.push(key.to_string());
            }
        }
        for (t, key) in READS_ANYWAY {
            if *t == tool {
                found.push((*key).to_string());
            }
        }
        found
    }

    #[test]
    fn every_advertised_argument_is_one_the_handler_reads() {
        let mut unread: Vec<String> = Vec::new();
        for tool in get_mcp_tools() {
            let read = reads(&tool.name);
            let advertised = tool
                .input_schema
                .get("properties")
                .and_then(|p| p.as_object())
                .cloned()
                .unwrap_or_default();
            for name in advertised.keys() {
                if !read.iter().any(|r| r == name) {
                    unread.push(format!("{}.{}", tool.name, name));
                }
            }
        }
        assert!(
            unread.is_empty(),
            "these arguments are advertised by `tools/list` and never read by the handler, so \
             a conforming caller that sends one is told it was honoured: {unread:?}"
        );
    }

    /// The other direction. An argument a handler reads but never advertises
    /// is not a lie, but it is unreachable from the schema: no conforming
    /// caller would send it. `ironvcs_checkout` reads `create` as a
    /// deliberate alias for the advertised `b`, which is why this test lists
    /// the exceptions rather than forbidding them outright.
    #[test]
    fn an_unadvertised_argument_is_a_deliberate_alias() {
        const ALIASES: &[(&str, &str)] = &[
            // Kept because it is what the handler read before `b` was wired
            // up, and something may still be sending it.
            ("ironvcs_checkout", "create"),
            // `subcommand` accepts `action` as well as `command`, for the
            // same reason.
            ("ironvcs_stash", "action"),
            ("ironvcs_config", "action"),
            ("ironvcs_undo", "action"),
            ("ironvcs_cad", "action"),
            ("ironvcs_remote", "action"),
            ("ironvcs_bisect", "action"),
        ];
        let mut extra: Vec<String> = Vec::new();
        for tool in get_mcp_tools() {
            let advertised = tool
                .input_schema
                .get("properties")
                .and_then(|p| p.as_object())
                .cloned()
                .unwrap_or_default();
            for name in reads(&tool.name) {
                let known = advertised.contains_key(&name)
                    || ALIASES.iter().any(|(t, a)| *t == tool.name && *a == name);
                if !known {
                    extra.push(format!("{}.{}", tool.name, name));
                }
            }
        }
        assert!(
            extra.is_empty(),
            "these arguments are read by a handler and advertised by no schema, so no \
             conforming caller can reach them; add an alias entry with the reason, or \
             advertise them: {extra:?}"
        );
    }

    /// The scanner is only worth having if it can see a real handler. If a
    /// refactor renames the accessors or changes the arm layout, every tool
    /// reads nothing and both tests above pass vacuously.
    #[test]
    fn the_scanner_can_still_see_the_handlers() {
        let seen = reads("ironvcs_tag");
        assert!(
            seen.len() >= 8,
            "the scanner found {} arguments in the `ironvcs_tag` arm, which reads eight; it \
             has stopped matching the source and the conformance tests above now pass \
             vacuously: {seen:?}",
            seen.len()
        );
    }
}

#[cfg(test)]
mod published_schema_tests {
    use super::*;

    fn ontology_command(id: &str) -> Option<crate::ontology::CommandDef> {
        crate::ontology::get_ontology()
            .commands
            .into_iter()
            .find(|c| c.id == id)
    }

    /// `schema` was published as a tool while mapping to an ontology command
    /// that did not exist, so the generator fell back to an empty properties
    /// object. The handler reads `command`; no conforming caller would ever
    /// send it, which made that branch unreachable from the advertised schema.
    #[test]
    fn every_published_tool_maps_to_a_real_ontology_command() {
        let missing: Vec<&str> = TOOL_COMMANDS
            .iter()
            .filter(|(_, cmd_id, _)| ontology_command(cmd_id).is_none())
            .map(|(tool, _, _)| *tool)
            .collect();
        assert!(
            missing.is_empty(),
            "these tools map to no ontology command, so they publish an empty schema and \
             every argument they read is unreachable from it: {missing:?}"
        );
    }

    /// A tool that requires a subcommand selector has to advertise it. The
    /// first version of `ironvcs_undo` mapped to `undo list`, whose only
    /// parameter is `count`, so `tools/list` showed `count` and not the
    /// `command` the handler demands -- an agent reading the schema would
    /// send `{}` and be refused.
    #[test]
    fn a_tool_with_a_subcommand_selector_advertises_it_as_required() {
        for (tool, accepted) in [
            ("ironvcs_stash", STASH_SUBCOMMANDS.as_slice()),
            ("ironvcs_config", CONFIG_SUBCOMMANDS.as_slice()),
            ("ironvcs_undo", UNDO_SUBCOMMANDS.as_slice()),
            ("ironvcs_cad", CAD_SUBCOMMANDS.as_slice()),
            ("ironvcs_remote", REMOTE_SUBCOMMANDS.as_slice()),
            ("ironvcs_bisect", BISECT_SUBCOMMANDS.as_slice()),
        ] {
            let (_, cmd_id, _) = TOOL_COMMANDS
                .iter()
                .find(|(name, _, _)| *name == tool)
                .unwrap_or_else(|| panic!("{tool} is not published at all"));
            let def = ontology_command(cmd_id)
                .unwrap_or_else(|| panic!("{tool} maps to the missing command {cmd_id}"));

            let selector = def
                .parameters
                .iter()
                .find(|p| p.name == "command")
                .unwrap_or_else(|| {
                    panic!(
                        "{tool} needs a `command` argument, and the schema generated for it \
                         from `{cmd_id}` advertises none of it: {:?}",
                        def.parameters.iter().map(|p| &p.name).collect::<Vec<_>>()
                    )
                });
            assert!(
                selector.required,
                "{tool} refuses a call with no `command`, but its schema says `command` is \
                 optional"
            );
            for value in accepted {
                assert!(
                    selector.description.contains(*value),
                    "the advertised description of {tool}'s `command` does not mention the \
                     accepted value `{value}`, so the handler and the schema have drifted: \
                     {:?}",
                    selector.description
                );
            }
        }
    }

    /// Reconcile the entire ontology command list against MCP tools + explicit
    /// CLI-only omissions so adding a command to the ontology can never leave
    /// an unnoticed gap between what agents discover and what MCP serves.
    #[test]
    fn every_ontology_command_is_either_exposed_or_deliberately_omitted() {
        let exposed: std::collections::BTreeSet<&str> =
            TOOL_COMMANDS.iter().map(|(_, cmd_id, _)| *cmd_id).collect();
        let omitted: std::collections::BTreeSet<&str> =
            MCP_OMITTED_COMMANDS.iter().map(|(id, _)| *id).collect();

        let mut unaccounted = Vec::new();
        for cmd in crate::ontology::get_ontology().commands {
            if !exposed.contains(cmd.id.as_str()) && !omitted.contains(cmd.id.as_str()) {
                unaccounted.push(cmd.id);
            }
        }
        assert!(
            unaccounted.is_empty(),
            "these ontology commands are neither exposed by `TOOL_COMMANDS` nor justified in \
             `MCP_OMITTED_COMMANDS`: {unaccounted:?}"
        );
    }

    #[test]
    fn omitted_commands_exist_and_are_disjoint_from_exposed_tools() {
        let ontology_ids: std::collections::BTreeSet<String> = crate::ontology::get_ontology()
            .commands
            .into_iter()
            .map(|c| c.id)
            .collect();
        let exposed: std::collections::BTreeSet<&str> =
            TOOL_COMMANDS.iter().map(|(_, cmd_id, _)| *cmd_id).collect();

        for (id, reason) in MCP_OMITTED_COMMANDS {
            assert!(
                !reason.trim().is_empty(),
                "omitted command `{id}` needs a reason"
            );
            assert!(
                ontology_ids.contains(*id),
                "`{id}` is listed in `MCP_OMITTED_COMMANDS` but does not exist in the ontology"
            );
            assert!(
                !exposed.contains(*id),
                "`{id}` is both exposed in `TOOL_COMMANDS` and listed in `MCP_OMITTED_COMMANDS`"
            );
        }
    }
}
