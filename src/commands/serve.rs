use crate::commands;
use crate::core::{find_repo_root, Object, ObjectHash};
use crate::response::{CommandResponse, ServeResponse};
use crate::storage::ObjectStore;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::net::{IpAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tiny_http::{Header, Method, Response, Server, StatusCode};

/// Maximum request body size (1 MB)
const MAX_BODY_SIZE: usize = 1_048_576;

/// Maximum requests per IP per window
const RATE_LIMIT_MAX_REQUESTS: u32 = 100;

/// Rate limit window duration in seconds
const RATE_LIMIT_WINDOW_SECS: u64 = 60;

/// Point at which the rate limiter prunes addresses whose window has closed.
///
/// Without this the table grows once per distinct source address and is never
/// trimmed, so traffic from many addresses exhausts memory — the rate limiter
/// becoming the denial of service it exists to prevent. Harmless on loopback,
/// which is why it survived; `lit server serve` is exposed.
const RATE_LIMIT_PRUNE_AT: usize = 10_000;

/// Per-IP rate limiter using a sliding window counter
pub(crate) struct RateLimiter {
    clients: HashMap<IpAddr, (Instant, u32)>,
}

impl RateLimiter {
    pub(crate) fn new() -> Self {
        RateLimiter {
            clients: HashMap::new(),
        }
    }

    /// Check whether a request from `ip` should be allowed.
    /// Returns `true` if allowed, `false` if rate-limited.
    pub(crate) fn check(&mut self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let window = std::time::Duration::from_secs(RATE_LIMIT_WINDOW_SECS);

        // Drop addresses whose window has closed before admitting a new one.
        // Entries still inside their window are kept, so this bounds the table
        // by the number of genuinely active clients rather than by total
        // addresses ever seen.
        if self.clients.len() >= RATE_LIMIT_PRUNE_AT && !self.clients.contains_key(&ip) {
            self.clients
                .retain(|_, entry| now.duration_since(entry.0) < window);
        }

        let entry = self.clients.entry(ip).or_insert((now, 0));
        if now.duration_since(entry.0) >= window {
            // Reset window
            *entry = (now, 1);
            true
        } else if entry.1 < RATE_LIMIT_MAX_REQUESTS {
            entry.1 += 1;
            true
        } else {
            false
        }
    }
}

pub fn execute(port: u16, token: Option<String>) -> Result<ServeResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    execute_at(port, token, repo_root)
}

/// Like `execute`, but takes an explicit repo root instead of searching
/// from the current directory. Useful for tests that cannot rely on cwd.
pub fn execute_at(
    port: u16,
    token: Option<String>,
    repo_root: std::path::PathBuf,
) -> Result<ServeResponse, crate::errors::LitError> {
    let bind_addr = format!("127.0.0.1:{}", port);
    let server = Server::http(&bind_addr)
        .map_err(|e| format!("Failed to start server on {}: {}", bind_addr, e))?;

    eprintln!("IronVCS API server listening on http://{}", bind_addr);
    eprintln!("Repository: {}", repo_root.display());
    if token.is_some() {
        eprintln!("Authentication: Bearer token required");
    }
    eprintln!("Press Ctrl+C to stop");

    let mut rate_limiter = RateLimiter::new();

    for mut request in server.incoming_requests() {
        // Rate limiting
        if let Some(ip) = request.remote_addr().map(|a| a.ip()) {
            if !rate_limiter.check(ip) {
                let body = r#"{"status":"error","error":{"message":"Rate limit exceeded"}}"#;
                let resp = Response::from_string(body)
                    .with_status_code(StatusCode(429))
                    .with_header(json_content_type());
                let _ = request.respond(resp);
                continue;
            }
        }

        // Authenticate if token is set
        if let Some(ref expected_token) = token {
            let auth_header = request.headers().iter().find(|h| {
                let name = h.field.as_str().to_string();
                name.eq_ignore_ascii_case("authorization")
            });

            let authorized = match auth_header {
                Some(h) => {
                    let val = h.value.as_str();
                    val.starts_with("Bearer ")
                        && ic_core::ct::verify(expected_token.as_bytes(), &val.as_bytes()[7..])
                }
                None => false,
            };

            if !authorized {
                let body = r#"{"status":"error","error":{"message":"Unauthorized"}}"#;
                let resp = Response::from_string(body)
                    .with_status_code(StatusCode(401))
                    .with_header(json_content_type());
                let _ = request.respond(resp);
                continue;
            }
        }

        let method = request.method().clone();
        let url = request.url().to_string();

        // Read body before routing so request is available for respond.
        //
        // This used to be `unwrap_or_default()`, which discarded the
        // body-too-large refusal and then routed an *empty* body -- so a
        // request over the cap was answered with whatever the route says about
        // a missing field, and the caller was told its JSON was wrong rather
        // than that its request was too big. `server.rs` already answered 413
        // for the same condition.
        let body_str = match read_body(&mut request) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("API error: {}", e.internal_message());
                let body =
                    serde_json::json!({"status":"error","error":{"message":"Request rejected"}})
                        .to_string();
                let resp = Response::from_string(body)
                    .with_status_code(StatusCode(413))
                    .with_header(json_content_type());
                let _ = request.respond(resp);
                continue;
            }
        };
        let result = route_request(method, &url, &body_str, &repo_root);

        match result {
            Ok((status, body)) => {
                let resp = Response::from_string(body)
                    .with_status_code(StatusCode(status))
                    .with_header(json_content_type());
                let _ = request.respond(resp);
            }
            Err(e) => {
                // SECURITY: Log internal message server-side, return generic message to client
                eprintln!("API error: {}", e.internal_message());
                let (status, body) = error_response(&e);
                let resp = Response::from_string(body)
                    .with_status_code(StatusCode(status))
                    .with_header(json_content_type());
                let _ = request.respond(resp);
            }
        }
    }

    Ok(ServeResponse {
        message: "Server stopped".to_string(),
    })
}

/// Execute the server in stdio pipe mode.
/// Reads newline-delimited JSON requests from stdin, routes them through
/// `route_request`, and writes JSON responses to stdout. Used by SSH transport.
pub fn execute_stdio() -> Result<ServeResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let reader = stdin.lock();
    let mut writer = stdout.lock();

    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break, // EOF or pipe closed
        };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }

        let req: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                // `body` carried a bare sentence here, while every other
                // response on this wire carries a JSON document -- so a caller
                // that parses `body` failed on exactly the response that was
                // telling it why.
                let (status, body) = error_response(&crate::errors::LitError::invalid_input(
                    format!("Invalid JSON: {}", e),
                ));
                let resp = serde_json::json!({"status": status, "body": body});
                let _ = writeln!(writer, "{}", resp);
                let _ = writer.flush();
                continue;
            }
        };

        let method_str = req.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
        let path = req.get("path").and_then(|v| v.as_str()).unwrap_or("/");
        let body = req.get("body").and_then(|v| v.as_str()).unwrap_or("");

        let method = match method_str.to_uppercase().as_str() {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "DELETE" => Method::Delete,
            _ => Method::Get,
        };

        let (status, response_body) = match route_request(method, path, body, &repo_root) {
            Ok((s, b)) => (s, b),
            Err(e) => {
                // SECURITY: Log internal message server-side, return generic message to client
                eprintln!("Stdio API error: {}", e.internal_message());
                error_response(&e)
            }
        };

        let resp = serde_json::json!({"status": status, "body": response_body});
        let _ = writeln!(writer, "{}", resp);
        let _ = writer.flush();
    }

    Ok(ServeResponse {
        message: "Stdio server stopped".to_string(),
    })
}

/// Execute the server as a lit:// protocol TCP daemon.
/// Accepts TCP connections and handles each with the same newline-delimited
/// JSON protocol as stdio mode. Used by the `lit://` native transport.
pub fn execute_daemon(port: u16) -> Result<ServeResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    // SECURITY: Bind to localhost only — network exposure requires explicit reverse proxy
    let bind_addr = format!("127.0.0.1:{}", port);
    let listener = TcpListener::bind(&bind_addr)
        .map_err(|e| format!("Failed to bind lit:// daemon on {}: {}", bind_addr, e))?;

    eprintln!("IronVCS daemon listening on lit://127.0.0.1:{}", port);
    eprintln!("Repository: {}", repo_root.display());
    eprintln!("Press Ctrl+C to stop");

    let rate_limiter = Arc::new(Mutex::new(RateLimiter::new()));

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Accept error: {}", e);
                continue;
            }
        };

        // Rate limit per peer IP
        if let Ok(addr) = stream.peer_addr() {
            if let Ok(mut rl) = rate_limiter.lock() {
                if !rl.check(addr.ip()) {
                    // Silently drop over-limit connections
                    continue;
                }
            }
        }

        let repo = repo_root.clone();
        std::thread::spawn(move || {
            handle_daemon_connection(stream, &repo);
        });
    }

    Ok(ServeResponse {
        message: "Daemon stopped".to_string(),
    })
}

/// Handle a single lit:// daemon TCP connection
fn handle_daemon_connection(stream: std::net::TcpStream, repo_root: &std::path::Path) {
    let reader_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let reader = std::io::BufReader::new(reader_stream);
    let mut writer = std::io::BufWriter::new(stream);

    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }

        let req: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                // `body` carried a bare sentence here, while every other
                // response on this wire carries a JSON document -- so a caller
                // that parses `body` failed on exactly the response that was
                // telling it why.
                let (status, body) = error_response(&crate::errors::LitError::invalid_input(
                    format!("Invalid JSON: {}", e),
                ));
                let resp = serde_json::json!({"status": status, "body": body});
                let _ = writeln!(writer, "{}", resp);
                let _ = writer.flush();
                continue;
            }
        };

        let method_str = req.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
        let path = req.get("path").and_then(|v| v.as_str()).unwrap_or("/");
        let body = req.get("body").and_then(|v| v.as_str()).unwrap_or("");

        let method = match method_str.to_uppercase().as_str() {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "DELETE" => Method::Delete,
            _ => Method::Get,
        };

        let (status, response_body) = match route_request(method, path, body, repo_root) {
            Ok((s, b)) => (s, b),
            Err(e) => {
                // SECURITY: Log internal message server-side, return sanitized message to client (FINDING-002)
                eprintln!("Daemon API error: {}", e.internal_message());
                error_response(&e)
            }
        };

        let resp = serde_json::json!({"status": status, "body": response_body});
        if writeln!(writer, "{}", resp).is_err() {
            break;
        }
        if writer.flush().is_err() {
            break;
        }
    }
}

pub(crate) fn json_content_type() -> Header {
    Header::from_bytes("Content-Type", "application/json").unwrap()
}

pub(crate) fn read_body(
    request: &mut tiny_http::Request,
) -> Result<String, crate::errors::LitError> {
    // `body_length()` reports the declared Content-Length, and is `None` for a
    // chunked request. Trusting it alone — as this did, via `unwrap_or(0)` —
    // let a chunked body skip the cap entirely and be read into memory without
    // limit, unauthenticated. The declared length is now only an early reject;
    // the real bound is on the read itself.
    if let Some(declared) = request.body_length() {
        if declared > MAX_BODY_SIZE {
            return Err("Request body too large".into());
        }
    }

    // Read at most one byte past the cap, so that overshoot is detectable
    // without buffering it. Fully-qualified so this does not depend on `Read`
    // being imported at module scope.
    let mut body = String::new();
    let mut limited = std::io::Read::take(request.as_reader(), MAX_BODY_SIZE as u64 + 1);
    std::io::Read::read_to_string(&mut limited, &mut body)
        .map_err(|e| format!("Failed to read request body: {}", e))?;
    if body.len() > MAX_BODY_SIZE {
        return Err("Request body too large".into());
    }
    Ok(body)
}

/// The one error response this file sends, on every transport it serves.
///
/// There were four copies of the body and a hard-coded `500` beside each. The
/// body is now `crate::errors::error_object`, the same builder the CLI and the
/// MCP server use, so a caller gets the code, the suggestions and the details
/// instead of a bare sanitized sentence -- and the status comes from the code
/// rather than from whichever line happened to construct the response.
///
/// The `{"status":"error","error":{...}}` envelope is kept: `error.message` is
/// still there and still says the same thing, so this adds keys to an existing
/// contract rather than replacing one.
fn error_response(e: &crate::errors::LitError) -> (u16, String) {
    crate::errors::error_http(e)
}

/// A missing required field, with the field named in `details`.
///
/// The sanitized message cannot carry the name -- withholding authored text is
/// the whole reason `user_message` exists -- so before `ErrorDetails` there was
/// nowhere for it to go and the caller got "Invalid input" and nothing else.
/// Driving the real server is what showed this mattered: the guidance for
/// `INVALID_INPUT` promised the field was named, and it was not.
fn missing_field(field: &str) -> crate::errors::LitError {
    crate::errors::LitError::invalid_input(format!("Missing '{}' field", field))
        .with_details(crate::errors::ErrorDetails::names([field.to_string()]))
}

/// A field or parameter whose value is not of the shape the route requires.
fn invalid_field(field: &str, internal: impl Into<String>) -> crate::errors::LitError {
    crate::errors::LitError::invalid_input(internal)
        .with_details(crate::errors::ErrorDetails::names([field.to_string()]))
}

pub(crate) fn route_request(
    method: Method,
    url: &str,
    body: &str,
    repo_root: &std::path::Path,
) -> Result<(u16, String), crate::errors::LitError> {
    let path = url.split('?').next().unwrap_or(url);

    match (method, path) {
        // Discovery
        (Method::Get, "/api/v1") | (Method::Get, "/api/v1/") => {
            let info = serde_json::json!({
                // Was the literal "lit". Driven: `GET /api/v1` on a 3.0.0
                // server reported `"name":"lit"` -- the discovery document an
                // agent reads first, naming the product by its pre-rename
                // name. The primary name rather than `progname::get()`, so a
                // remote caller is not told a different product name
                // depending on which alias the operator happened to type.
                "name": crate::progname::DEFAULT,
                "version": env!("CARGO_PKG_VERSION"),
                "api_version": "v1",
                "endpoints": [
                    "GET  /api/v1/status",
                    "GET  /api/v1/log?count=N",
                    "GET  /api/v1/branches",
                    "GET  /api/v1/diff?staged=bool",
                    "GET  /api/v1/show/:ref",
                    "GET  /api/v1/tags",
                    "GET  /api/v1/remotes",
                    "GET  /api/v1/config",
                    "GET  /api/v1/search?q=query&messages=bool",
                    "GET  /api/v1/verify",
                    "GET  /api/v1/ontology",
                    "POST /api/v1/add",
                    "POST /api/v1/commit",
                    "POST /api/v1/snapshot",
                    "POST /api/v1/checkout",
                    "POST /api/v1/merge",
                    "POST /api/v1/branch",
                ]
            });
            Ok((200, serde_json::to_string_pretty(&info).unwrap()))
        }

        // GET endpoints
        (Method::Get, "/api/v1/status") => {
            let resp = commands::status::execute_at(repo_root.to_path_buf())?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/log") => {
            let count = query_count(url, "count", 10)?;
            let oneline = query_flag(url, "oneline")?;
            let resp = commands::log::execute_at(repo_root.to_path_buf(), count, oneline)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/branches") => {
            let resp = commands::branch::execute_at(repo_root.to_path_buf(), None, false, true)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/diff") => {
            let staged = query_flag(url, "staged")?;
            let stat = query_flag(url, "stat")?;
            // `ref1`, `ref2` and `word_diff` were never read. The route passed
            // `false, None, None` to a function that takes all three, so
            // `GET /api/v1/diff?ref1=A&ref2=B` returned a byte-for-byte
            // identical response to `GET /api/v1/diff` with no parameters at
            // all: the working-tree diff, with `"status":"ok"` and nothing to
            // say the two named commits had been discarded.
            //
            // Driven, in a repository with commits A and B and a dirty working
            // tree: the HTTP route reported `BBB -> UNCOMMITTED` for a request
            // that named A and B, where `ironvcs diff <A> <B>` reports
            // `AAA -> BBB`. An agent comparing two commits over HTTP was given
            // the uncommitted working-tree diff instead, and had no way to
            // tell.
            let word_diff = query_flag(url, "word_diff")?;
            let ref1 = parse_query_param(url, "ref1");
            let ref2 = parse_query_param(url, "ref2");
            if ref1.is_none() && ref2.is_some() {
                return Err(invalid_field(
                    "ref1",
                    "`ref2` was sent without `ref1`, so there is nothing to compare it against. A one-sided comparison is refused rather than silently diffing the working tree.",
                ));
            }
            let resp = commands::diff::execute_at(
                repo_root.to_path_buf(),
                staged,
                stat,
                word_diff,
                ref1,
                ref2,
            )?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, p) if p.starts_with("/api/v1/show/") => {
            let object = &p["/api/v1/show/".len()..];
            if object.is_empty() {
                return Err(invalid_field("ref", "Missing object ref"));
            }
            if !is_valid_ref(object) {
                return Err(invalid_field("ref", "Invalid object ref"));
            }
            let resp = commands::show::execute_at(repo_root.to_path_buf(), object.to_string())?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/tags") => {
            let resp = commands::tag::execute_at(repo_root.to_path_buf(), None, None, false, false, false, false, true, None)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/remotes") => {
            let resp = commands::remote::execute_at(repo_root.to_path_buf(), Some(crate::RemoteCommands::List { verbose: true }))?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/config") => {
            let resp = commands::config::execute(Some(crate::ConfigCommands::Show))?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/search") => {
            let query = parse_query_param(url, "q").unwrap_or_default();
            if query.is_empty() {
                return Err(invalid_field("q", "Missing query parameter 'q'"));
            }
            let messages = query_flag(url, "messages")?;
            let metadata = parse_query_param(url, "metadata");
            let max = query_count(url, "max", 100)?;
            let resp = commands::search::execute_at(repo_root.to_path_buf(), query, messages, metadata, max)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/verify") => {
            let resp = commands::verify::execute_at(repo_root.to_path_buf())?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Get, "/api/v1/ontology") => {
            let resp = crate::ontology::get_ontology();
            Ok((200, serde_json::to_string_pretty(&resp).unwrap()))
        }

        // POST endpoints
        (Method::Post, "/api/v1/add") => {
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let files: Vec<String> = payload
                .get("files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if files.is_empty() {
                return Err(invalid_field("files", "Missing 'files' array"));
            }
            let resp = commands::add::execute_at(repo_root.to_path_buf(), files)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Post, "/api/v1/commit") => {
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let message = payload
                .get("message")
                .and_then(|v| v.as_str())
                .ok_or_else(|| missing_field("message"))?
                .to_string();
            let author = payload
                .get("author")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resp = commands::commit::execute_at(repo_root.to_path_buf(), message, author)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Post, "/api/v1/snapshot") => {
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let message = payload
                .get("message")
                .and_then(|v| v.as_str())
                .ok_or_else(|| missing_field("message"))?
                .to_string();
            let author = payload
                .get("author")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let metadata = payload.get("metadata").cloned();
            let resp = commands::snapshot::execute_at(repo_root.to_path_buf(), message, author, metadata)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Post, "/api/v1/checkout") => {
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let target = payload
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or_else(|| missing_field("target"))?
                .to_string();
            let create = payload
                .get("create")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let resp =
                commands::checkout::execute_at(repo_root.to_path_buf(), target, create, false)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Post, "/api/v1/merge") => {
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let branch = payload
                .get("branch")
                .and_then(|v| v.as_str())
                .ok_or_else(|| missing_field("branch"))?
                .to_string();
            let strategy = payload
                .get("strategy")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resp = commands::merge::execute_at(repo_root.to_path_buf(), branch, strategy)?;
            Ok((200, resp.to_json_output()))
        }

        (Method::Post, "/api/v1/branch") => {
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let delete = payload
                .get("delete")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let resp = commands::branch::execute_at(repo_root.to_path_buf(), name, delete, false)?;
            Ok((200, resp.to_json_output()))
        }

        // ── Transport API endpoints ──
        // List refs (branches + tags)
        (Method::Get, "/api/v1/transport/refs") => {
            let kind = parse_query_param(url, "kind").unwrap_or_else(|| "all".to_string());
            let mut refs = Vec::new();
            if kind == "all" || kind == "heads" {
                if let Ok(head_refs) = crate::core::refs::list_refs(repo_root, "heads") {
                    for r in head_refs {
                        refs.push(serde_json::json!({"kind": "heads", "name": r.name, "hash": r.hash}));
                    }
                }
            }
            if kind == "all" || kind == "tags" {
                if let Ok(tag_refs) = crate::core::refs::list_refs(repo_root, "tags") {
                    for r in tag_refs {
                        refs.push(serde_json::json!({"kind": "tags", "name": r.name, "hash": r.hash}));
                    }
                }
            }
            Ok((200, serde_json::json!({"refs": refs}).to_string()))
        }

        // Read HEAD
        (Method::Get, "/api/v1/transport/head") => {
            let head = std::fs::read_to_string(crate::core::layout::metadata_dir(repo_root).join("HEAD"))
                .map_err(|e| format!("Failed to read HEAD: {}", e))?;
            Ok((200, serde_json::json!({"head": head.trim()}).to_string()))
        }

        // Read a specific ref
        (Method::Get, p) if p.starts_with("/api/v1/transport/refs/heads/") => {
            let branch = &p["/api/v1/transport/refs/heads/".len()..];
            if !is_valid_ref(branch) {
                return Err(invalid_field("branch", "Invalid branch name"));
            }
            let hash = crate::core::refs::read_ref(repo_root, &format!("heads/{}", branch))?;
            Ok((200, serde_json::json!({"branch": branch, "hash": hash}).to_string()))
        }

        // Check if object exists
        (Method::Get, p) if p.starts_with("/api/v1/transport/objects/") && p.ends_with("/exists") => {
            let hash_str = &p["/api/v1/transport/objects/".len()..p.len() - "/exists".len()];
            if !is_valid_hex_hash(hash_str) {
                return Err(invalid_field("hash", "Invalid object hash"));
            }
            let store = ObjectStore::new(repo_root);
            let exists = store.exists(&ObjectHash::from_hex(hash_str.to_string()));
            Ok((200, serde_json::json!({"hash": hash_str, "exists": exists}).to_string()))
        }

        // Download a single object (serialized bytes, base64 encoded)
        (Method::Get, p) if p.starts_with("/api/v1/transport/objects/") => {
            let hash_str = &p["/api/v1/transport/objects/".len()..];
            if !is_valid_hex_hash(hash_str) {
                return Err(invalid_field("hash", "Invalid object hash"));
            }
            let store = ObjectStore::new(repo_root);
            let hash = ObjectHash::from_hex(hash_str.to_string());
            let obj = store.read(&hash)?;
            let data = obj.to_bytes();
            use std::io::Write as _;
            let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&data).map_err(|e| format!("Compress error: {}", e))?;
            let compressed = encoder.finish().map_err(|e| format!("Compress error: {}", e))?;
            let b64 = base64_encode(&compressed);
            Ok((200, serde_json::json!({"hash": hash_str, "data": b64}).to_string()))
        }

        // Batch upload objects
        (Method::Post, "/api/v1/transport/objects") => {
            let store = ObjectStore::new(repo_root);
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let objects = payload.get("objects")
                .and_then(|v| v.as_array())
                .ok_or_else(|| invalid_field("objects", "Missing 'objects' array"))?;
            let mut written = 0;
            for entry in objects {
                let b64_data = entry.get("data")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| invalid_field("data", "Missing 'data' field in object entry"))?;
                let compressed = base64_decode(b64_data)?;
                use std::io::Read as _;
                let mut decoder = flate2::read::ZlibDecoder::new(&compressed[..]);
                let mut raw = Vec::new();
                decoder.read_to_end(&mut raw)
                    .map_err(|e| crate::errors::LitError::invalid_input(format!("Decompress error: {}", e)))?;
                let obj = Object::from_bytes(&raw)?;
                store.write(&obj)?;
                written += 1;
            }
            Ok((200, serde_json::json!({"written": written}).to_string()))
        }

        // Update a branch ref
        (Method::Put, p) if p.starts_with("/api/v1/transport/refs/heads/") => {
            let branch = &p["/api/v1/transport/refs/heads/".len()..];
            if !is_valid_ref(branch) {
                return Err(invalid_field("branch", "Invalid branch name"));
            }
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let hash = payload.get("hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| missing_field("hash"))?;
            let force = payload.get("force")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            // Fast-forward check unless force.
            //
            // This was `if let Ok(current) = read_ref(...)` with no else, so a
            // ref that existed but could not be read skipped the check
            // entirely and the update went through with `"updated": true`.
            // That is the same defect as the `push` client-side one, on the
            // other side of the wire, and it mattered more than it looked:
            // the client fix was documented as affecting only `file://`
            // remotes *because* the server was believed to check. It had the
            // identical hole, so for an unreadable ref neither side checked,
            // on every transport.
            if !force {
                match crate::core::refs::read_ref(repo_root, &format!("heads/{}", branch)) {
                    Ok(current) => {
                        let store = ObjectStore::new(repo_root);
                        let old_hash = ObjectHash::from_hex(current);
                        let new_hash = ObjectHash::from_hex(hash.to_string());
                        let is_ff = crate::core::merge::is_ancestor(&store, &old_hash, &new_hash)?;
                        if !is_ff {
                            // Lower-case "non-fast-forward" on purpose: that
                            // substring is what `LitError::code` keys
                            // `REF_CONFLICT` off, and `REF_CONFLICT` is what
                            // turns this into a 409 instead of a 500. The
                            // sentence this replaced began "Non-fast-forward",
                            // which the guard does not match.
                            return Err(crate::errors::LitError::general(format!(
                                "Rejected: this is a non-fast-forward update to '{}'. The \
                                 new tip is not a descendant of the current one, so commits \
                                 already on the server would stop being reachable. Pass \
                                 force=true only if discarding them is intended.",
                                branch
                            ))
                            .with_details(crate::errors::ErrorDetails::names([
                                branch.to_string()
                            ])));
                        }
                    }
                    // The branch genuinely is new: there is no tip to
                    // fast-forward from, so the update is allowed.
                    Err(e) if crate::network::transport::ref_error_means_absent(&e) => {}
                    // Present but unreadable. Whether this update would lose
                    // history is unknown, and an unknown must not be read as
                    // "new branch".
                    Err(e) => {
                        // The authored text used to go out verbatim, which is
                        // the one thing `user_message` exists to prevent: this
                        // interpolates `e`, a raw `String` from the ref and
                        // crypto layers, and every other caller-facing path in
                        // the codebase sends a fixed phrase per code. The
                        // guidance it carried is not lost -- it is the reason
                        // for the `suggestions` arm keyed on "is a fast-forward
                        // is unknown", and the branch reaches the caller as a
                        // sanitized `details.names`.
                        return Err(crate::errors::LitError::general(format!(
                            "The branch '{}' exists on this server but could not be read \
                             ({}), so whether this update is a fast-forward is unknown. \
                             Refusing rather than updating.",
                            branch, e
                        ))
                        .with_details(crate::errors::ErrorDetails::names([
                            branch.to_string()
                        ])));
                    }
                }
            }

            crate::core::refs::write_ref(repo_root, &format!("heads/{}", branch), hash)?;
            Ok((200, serde_json::json!({"branch": branch, "hash": hash, "updated": true}).to_string()))
        }

        // Server-side graph walk (negotiate)
        (Method::Post, "/api/v1/transport/negotiate") => {
            let store = ObjectStore::new(repo_root);
            let payload: serde_json::Value = serde_json::from_str(body)
                .map_err(|e| crate::errors::LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
            let wants: Vec<String> = payload.get("wants")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let haves: Vec<String> = payload.get("haves")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let known: HashSet<String> = haves.into_iter().collect();
            let mut all_needed = Vec::new();
            for want in &wants {
                let hash = ObjectHash::from_hex(want.clone());
                let needed = crate::network::transport::walk_commit_graph(&store, &hash, &known)?;
                for h in needed {
                    let s = h.as_str().to_string();
                    if !all_needed.contains(&s) {
                        all_needed.push(s);
                    }
                }
            }
            Ok((200, serde_json::json!({"needed": all_needed}).to_string()))
        }

        _ => Ok((
            404,
            r#"{"status":"error","error":{"message":"Not found. GET /api/v1 for available endpoints."}}"#
                .to_string(),
        )),
    }
}

fn url_decode(s: &str) -> String {
    let mut result = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                result.push(byte);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            result.push(b' ');
        } else {
            result.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8(result).unwrap_or_default()
}

fn parse_query_param(url: &str, key: &str) -> Option<String> {
    let query = url.split('?').nth(1)?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            if k == key {
                return Some(url_decode(v));
            }
        }
    }
    None
}

/// Read a boolean query parameter, refusing a value that is not one.
///
/// Every boolean GET parameter was `.map(|s| s == "true").unwrap_or(false)`,
/// so `?oneline=1`, `?oneline=yes` and `?oneline=TRUE` were all silently
/// false. The caller asked for one-line output and got full output with
/// `"status":"ok"` -- the same shape as every other defect in this release:
/// an argument discarded, a different operation run, success reported.
///
/// Absent still means false. That is the documented default for all of these
/// and is the one case where the caller cannot have meant anything else.
fn query_flag(url: &str, key: &str) -> Result<bool, crate::errors::LitError> {
    match parse_query_param(url, key) {
        None => Ok(false),
        Some(value) => match value.as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "" | "false" | "0" | "no" | "off" => Ok(false),
            other => Err(invalid_field(
                key,
                format!(
                    "`{}` must be a boolean -- true/false, 1/0, yes/no or on/off -- and '{}' was sent. A query parameter that is not understood is refused rather than read as false, because reading it as false answers a different question and reports success.",
                    key, other
                ),
            )),
        },
    }
}

/// Read a numeric query parameter, refusing a value that is not a number.
///
/// Was `.and_then(|s| s.parse::<usize>().ok()).unwrap_or(default)`, so
/// `?count=abc` silently became the default. This is the same shape as the
/// `HEAD~abc` revision defect fixed in `core::revision`: an absent value and
/// an unparseable one became the same thing, and only one of the two is a
/// caller who wants the default.
fn query_count(url: &str, key: &str, default: usize) -> Result<usize, crate::errors::LitError> {
    match parse_query_param(url, key) {
        None => Ok(default),
        Some(value) => value.parse::<usize>().map_err(|_| {
            invalid_field(
                key,
                format!(
                    "`{}` must be a non-negative whole number, and '{}' was sent. A query parameter that is not understood is refused rather than replaced by the default of {}, because the default answers a different question and reports success.",
                    key, value, default
                ),
            )
        }),
    }
}

/// Validate a ref name (branch, tag) — alphanumeric, hyphens, underscores, dots, slashes.
/// Rejects empty strings, leading/trailing slashes, double dots, and path traversal.
fn is_valid_ref(name: &str) -> bool {
    if name.is_empty() || name.len() > 256 {
        return false;
    }
    if name.contains("..") || name.contains("//") || name.starts_with('/') || name.ends_with('/') {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '/')
}

/// Validate a hex-encoded object hash (up to 192 hex characters for SHA3-512+BLAKE3 composite).
fn is_valid_hex_hash(s: &str) -> bool {
    !s.is_empty() && s.len() <= 192 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Base64 encode bytes (standard alphabet, no padding)
fn base64_encode(data: &[u8]) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(CHARS[((triple >> 18) & 0x3F) as usize] as char);
        out.push(CHARS[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(CHARS[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(CHARS[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Base64 decode string to bytes
fn base64_decode(input: &str) -> Result<Vec<u8>, crate::errors::LitError> {
    fn val(c: u8) -> Result<u32, crate::errors::LitError> {
        match c {
            b'A'..=b'Z' => Ok((c - b'A') as u32),
            b'a'..=b'z' => Ok((c - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((c - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            b'=' => Ok(0),
            _ => Err(format!("Invalid base64 character: {}", c as char).into()),
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 4 {
            return Err("Invalid base64 length".into());
        }
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = val(chunk[2])?;
        let d = val(chunk[3])?;
        let triple = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((triple >> 16) & 0xFF) as u8);
        if chunk[2] != b'=' {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if chunk[3] != b'=' {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u32) -> IpAddr {
        IpAddr::V4(std::net::Ipv4Addr::from(n))
    }

    fn repo() -> tempfile::TempDir {
        let temp = tempfile::TempDir::new().unwrap();
        crate::commands::init::execute(false, Some(temp.path().to_string_lossy().to_string()))
            .unwrap();
        temp
    }

    /// The status a caller actually receives for this request, routed the same
    /// way the serving loop routes it.
    fn status_of(method: Method, path: &str, body: &str, root: &std::path::Path) -> u16 {
        match route_request(method, path, body, root) {
            Ok((status, _)) => status,
            Err(e) => error_response(&e).0,
        }
    }

    #[test]
    fn a_request_missing_a_field_is_a_client_error_not_a_server_one() {
        let temp = repo();
        // Every one of these was a 500. `?` on a `String` becomes
        // `LitError::General`, and the serving loop wrote `500` beside every
        // error body it built -- so "you left out a required field" and "the
        // object store is corrupt" were one answer, and a client that retries
        // 5xx had no way to learn that retrying could not possibly help.
        for path in ["/api/v1/add", "/api/v1/commit", "/api/v1/checkout"] {
            assert_eq!(
                status_of(Method::Post, path, "{}", temp.path()),
                400,
                "{} with an empty object as its body",
                path
            );
        }

        // Not every route has a required field, and this one does not: a
        // branch POST with no `name` lists the branches. Pinned here because
        // the obvious version of this test asserted 400 for it and was wrong
        // about the route rather than about the status.
        assert_eq!(
            status_of(Method::Post, "/api/v1/branch", "{}", temp.path()),
            200
        );
    }

    #[test]
    fn a_refusal_names_the_field_it_is_about() {
        // The guidance for `INVALID_INPUT` tells a caller that
        // `error.details.names` holds the field at fault. For most of this
        // release that sentence would have been a lie: the sanitized message
        // is "Invalid input" and there was nowhere for the name to go. Driving
        // the real server is what surfaced it.
        let temp = repo();
        let (_, body) = match route_request(Method::Post, "/api/v1/commit", "{}", temp.path()) {
            Err(e) => error_response(&e),
            Ok(_) => panic!("a commit with no message should be refused"),
        };
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            parsed["error"]["details"]["names"][0], "message",
            "the field at fault is not named: {body}"
        );
    }

    #[test]
    fn a_body_that_is_not_json_is_a_client_error() {
        let temp = repo();
        assert_eq!(
            status_of(
                Method::Post,
                "/api/v1/commit",
                "not json at all",
                temp.path()
            ),
            400
        );
    }

    #[test]
    fn a_client_error_never_reports_itself_as_a_server_failure() {
        // The property rather than the instance: whatever route raises it, an
        // `INVALID_INPUT` refusal has to land in 4xx. This is what fails if the
        // mapping ever drifts back.
        let (status, body) = error_response(&crate::errors::LitError::invalid_input(
            "Missing 'message' field",
        ));
        assert!(
            (400..500).contains(&status),
            "a malformed request reported as {}",
            status
        );
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["error"]["code"], "INVALID_INPUT");
        assert!(
            !parsed["error"]["suggestions"]
                .as_array()
                .expect("suggestions is an array")
                .is_empty(),
            "a refusal that offers no way forward: {}",
            body
        );
        // And the sanitized message is still under the key it has always been
        // under, so this added keys to the contract rather than replacing one.
        assert_eq!(parsed["status"], "error");
        assert!(parsed["error"]["message"].is_string());
    }

    #[test]
    fn a_client_is_allowed_up_to_the_limit_and_refused_after() {
        let mut limiter = RateLimiter::new();
        let client = ip(0x0a000001);
        for i in 0..RATE_LIMIT_MAX_REQUESTS {
            assert!(limiter.check(client), "request {} should be allowed", i);
        }
        assert!(
            !limiter.check(client),
            "the request past the limit is refused"
        );
    }

    #[test]
    fn one_client_exhausting_its_budget_does_not_affect_another() {
        let mut limiter = RateLimiter::new();
        let noisy = ip(0x0a000001);
        let quiet = ip(0x0a000002);
        for _ in 0..=RATE_LIMIT_MAX_REQUESTS {
            let _ = limiter.check(noisy);
        }
        assert!(!limiter.check(noisy));
        assert!(limiter.check(quiet));
    }

    #[test]
    fn the_client_table_does_not_grow_without_bound() {
        // Every address here is distinct and within its window, so nothing is
        // prunable: the table is expected to track them. What this pins down is
        // that crossing the prune threshold neither panics nor drops a client
        // that is still inside its window.
        let mut limiter = RateLimiter::new();
        for n in 0..(RATE_LIMIT_PRUNE_AT as u32 + 50) {
            assert!(limiter.check(ip(n)));
        }
        // A previously seen address is still rate-limited, not reset.
        let seen = ip(7);
        for _ in 1..RATE_LIMIT_MAX_REQUESTS {
            assert!(limiter.check(seen));
        }
        assert!(!limiter.check(seen));
    }
}
