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

    eprintln!("Lit MCP server (HTTP) on http://{}", bind_addr);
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

        let content_length = request.body_length().unwrap_or(0);
        if content_length > MAX_BODY_SIZE {
            let _ = request.respond(tiny_http::Response::from_string(
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Request body too large"}}"#,
            ));
            continue;
        }

        let mut body = String::new();
        if request
            .as_reader()
            .take(MAX_BODY_SIZE as u64)
            .read_to_string(&mut body)
            .is_err()
        {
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
                    let detail = serde_json::json!({
                        "code": e.error_code(),
                        "message": e.user_message(),
                        "suggestions": e.suggestions(),
                    });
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
                        "name": "Lit Ontology",
                        "description": "Machine-readable ontology for agent discovery",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "ironvcs://schema",
                        "name": "JSON Schema",
                        "description": "JSON Schema (draft 2020-12) generated from the Lit ontology for input validation",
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
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: e.user_message().to_string(),
                            data: None,
                        }),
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

/// The subcommands `ironvcs_config` accepts.
pub(crate) const CONFIG_SUBCOMMANDS: [&str; 3] = ["show", "get", "set"];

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

fn get_mcp_tools() -> Vec<McpTool> {
    // MCP tool name → ontology command ID
    let tool_commands: &[(&str, &str, &str)] = &[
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
            "Run full repository integrity check",
        ),
        (
            "ironvcs_gc",
            "gc",
            "Garbage collection — pack loose objects into pack files",
        ),
        // Init & config
        ("ironvcs_init", "init", "Initialize a new Lit repository"),
        (
            "ironvcs_config",
            "config",
            "Show or modify configuration settings",
        ),
        // Discovery
        (
            "ironvcs_ontology",
            "ontology",
            "Output the complete Lit ontology for agent discovery",
        ),
        (
            "ironvcs_schema",
            "schema",
            "Generate JSON Schema from the ontology",
        ),
    ];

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
                            t if t.starts_with("array<") => serde_json::json!({
                                "type": "array",
                                "items": { "type": "string" }
                            }),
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

    match name.as_ref() {
        "ironvcs_status" => {
            let resp = commands::status::execute()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_diff" => {
            let staged = args
                .get("staged")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let stat = args.get("stat").and_then(|v| v.as_bool()).unwrap_or(false);
            let resp = commands::diff::execute(staged, stat, false, None, None)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_log" => {
            let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
            let resp = commands::log::execute(count, false)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_commit" => {
            let message = args
                .get("message")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'message'")?
                .to_string();
            let author = args
                .get("author")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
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
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let delete = args
                .get("delete")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let list = name.is_none() && !delete;
            let resp = commands::branch::execute(name, delete, list)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_checkout" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'target'")?
                .to_string();
            let create = args
                .get("create")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let resp = commands::checkout::execute(target, create)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_merge" => {
            let branch = args
                .get("branch")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'branch'")?
                .to_string();
            let strategy = args
                .get("strategy")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resp = commands::merge::execute(branch, strategy)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_search" => {
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'query'")?
                .to_string();
            let messages = args
                .get("messages")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let metadata = args
                .get("metadata")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let max = args
                .get("max_results")
                .and_then(|v| v.as_u64())
                .unwrap_or(100) as usize;
            let resp = commands::search::execute(query, messages, metadata, max)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_snapshot" => {
            let message = args
                .get("message")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'message'")?
                .to_string();
            let author = args
                .get("author")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let metadata = args.get("metadata").cloned();
            let resp = commands::snapshot::execute(message, author, metadata)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_show" => {
            let object = args
                .get("object")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'object'")?
                .to_string();
            let resp = commands::show::execute(object)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_verify" => {
            let resp = commands::verify::execute()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_init" => {
            let bare = args.get("bare").and_then(|v| v.as_bool()).unwrap_or(false);
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resp = commands::init::execute(bare, path)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_tag" => {
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let message = args
                .get("message")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let annotate = args
                .get("annotate")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let delete = args
                .get("delete")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let sign = args.get("sign").and_then(|v| v.as_bool()).unwrap_or(false);
            let verify = args
                .get("verify")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let list = args.get("list").and_then(|v| v.as_bool()).unwrap_or(false);
            let commit = args
                .get("commit")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resp = commands::tag::execute(
                name, message, annotate, delete, sign, verify, list, commit,
            )?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_push" => {
            let remote = args
                .get("remote")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'remote'")?
                .to_string();
            let branch = args
                .get("branch")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'branch'")?
                .to_string();
            let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            let resp = commands::push::execute(remote, branch, force)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_pull" => {
            let remote = args
                .get("remote")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'remote'")?
                .to_string();
            let branch = args
                .get("branch")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'branch'")?
                .to_string();
            let resp = commands::pull::execute(remote, branch)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_fetch" => {
            let remote = args
                .get("remote")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'remote'")?
                .to_string();
            let branch = args
                .get("branch")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resp = commands::fetch::execute(remote, branch)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_clone" => {
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'url'")?
                .to_string();
            let directory = args
                .get("directory")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resp = commands::clone::execute(url, directory)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_stash" => {
            let message = args
                .get("message")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let action = subcommand(args, "ironvcs_stash", &STASH_SUBCOMMANDS)?;
            let stash_cmd = match action {
                "push" => Some(crate::StashCommands::Push { message }),
                "pop" => Some(crate::StashCommands::Pop),
                "list" => Some(crate::StashCommands::List),
                "apply" => Some(crate::StashCommands::Apply {
                    index: optional_index(args, "ironvcs_stash")?,
                }),
                "drop" => Some(crate::StashCommands::Drop {
                    index: optional_index(args, "ironvcs_stash")?,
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
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'target'")?
                .to_string();
            let soft = args.get("soft").and_then(|v| v.as_bool()).unwrap_or(false);
            let hard = args.get("hard").and_then(|v| v.as_bool()).unwrap_or(false);
            let resp = commands::reset::execute(target, soft, hard)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_revert" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'target'")?
                .to_string();
            let resp = commands::revert::execute(target)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_cherry_pick" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'target'")?
                .to_string();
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
            let base = args
                .get("base")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let interactive = args
                .get("interactive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let onto = args
                .get("onto")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let abort = args.get("abort").and_then(|v| v.as_bool()).unwrap_or(false);
            let cont = args
                .get("continue")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let resp = commands::rebase::execute(base, interactive, onto, abort, cont)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_blame" => {
            let file = args
                .get("file")
                .and_then(|v| v.as_str())
                .ok_or("Missing 'file'")?
                .to_string();
            let resp = commands::blame::execute(file)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_reflog" => {
            let ref_name = args
                .get("ref_name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let count = args.get("count").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
            let resp = commands::reflog::execute(ref_name, count)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_resolve" => {
            let file = args
                .get("file")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let strategy = args
                .get("strategy")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let all = args.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
            let finish = args
                .get("finish")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let resp = commands::resolve::execute(file, strategy, all, finish)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_gc" => {
            let resp = commands::gc::execute()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "ironvcs_config" => {
            let action = subcommand(args, "ironvcs_config", &CONFIG_SUBCOMMANDS)?;
            let config_cmd = match action {
                "get" => {
                    let key = args
                        .get("key")
                        .and_then(|v| v.as_str())
                        .ok_or("Missing 'key'")?
                        .to_string();
                    Some(crate::ConfigCommands::Get { key })
                }
                "set" => {
                    let key = args
                        .get("key")
                        .and_then(|v| v.as_str())
                        .ok_or("Missing 'key'")?
                        .to_string();
                    let value = args
                        .get("value")
                        .and_then(|v| v.as_str())
                        .ok_or("Missing 'value'")?
                        .to_string();
                    Some(crate::ConfigCommands::Set { key, value })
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
            let resp = commands::branch::execute(None, false, true)?;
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
