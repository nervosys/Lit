//! The hardened, self-hostable server and its administration commands.
//!
//! `lit serve` remains what it was: a loopback development server with an
//! optional shared token. `lit server serve` is the one intended to be hosted —
//! it authenticates named accounts, authorizes by role, expires sessions, can
//! terminate TLS, and writes an audit record for every decision it makes.
//!
//! The two are separate commands rather than flags on one because they have
//! different defaults and different failure modes, and conflating them is how a
//! development server ends up on a routable address.
//!
//! See `docs/NIST_800-171.md` for the control mapping and `docs/SELF_HOSTING.md`
//! for deployment.

use crate::commands::serve::{json_content_type, read_body, route_request, RateLimiter};
use crate::core::find_repo_root;
use crate::errors::LitError;
use crate::response::{ServeResponse, ServerAdminResponse, ServerTokenResponse};
use crate::server::audit::{AuditRecord, ServerEvent};
use crate::server::auth::{AuthOutcome, LockoutPolicy, Role, UserStore};
use crate::server::session::SessionError;
use crate::server::tls::TlsMaterial;
use crate::server::token::{TokenError, TokenStore, TOKEN_PREFIX};
use crate::server::{
    default_server_dir, is_public_route, required_role, Caller, ServerContext, ServerOptions,
};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use tiny_http::{Method, Response, Server, StatusCode};

/// Reply helper: a JSON body with a status code.
fn json_response(status: u16, body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(json_content_type())
}

/// Longest username accepted at the login route.
///
/// Anything longer cannot be an account, because `UserStore::add_user` would
/// never have created it — so hashing it is wasted work, and recording it is
/// worse than wasted. See [`audit_subject`].
const MAX_LOGIN_USERNAME: usize = 64;

/// What to record as the subject of a failed login.
///
/// The attempted username belongs in the record: `03.03.02` is about knowing
/// who tried, and a failed-login trail without names is not worth keeping. But
/// this string is caller-supplied, and the commonest way for it to be wrong is
/// a password typed into the username field — which would then sit in a log
/// that is retained, forwarded to a SIEM, and read by administrators.
///
/// Anything not shaped like an account name cannot be one, so it is recorded as
/// a marker rather than verbatim. That covers the mistyped-password case for
/// any password containing a space or a symbol outside the account charset, and
/// bounds what an anonymous caller can write into the log.
///
/// Line-format injection is separately impossible: records are serialized with
/// `serde_json`, which escapes newlines and quotes, so a crafted username
/// cannot forge a second `timestamp | event | json | hmac` line.
fn audit_subject(username: &str) -> String {
    let shaped = !username.is_empty()
        && username.len() <= MAX_LOGIN_USERNAME
        && username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'));
    if shaped {
        username.to_string()
    } else {
        "<malformed-username>".to_string()
    }
}

/// A structured error body. Messages here are deliberately terse: they go to
/// unauthenticated callers, so they say what to do without saying why it failed.
fn error_body(message: &str) -> String {
    serde_json::json!({
        "status": "error",
        "error": { "message": message }
    })
    .to_string()
}

/// The HTTP answer for a refused administrative change.
///
/// The split is the entire point of `AdminError`. A `Request` refusal is the
/// caller's own mistake and its text goes back, because an operator who typed a
/// 5-character password cannot fix it without being told the limit. A `Store`
/// refusal is the server's, and its text -- serde and io messages from the
/// account file -- goes to the audit record and no further, which is the rule
/// every other caller-facing path in this codebase follows.
///
/// Both used to be a 400 carrying the text verbatim, so a full disk was
/// reported as a bad request and the account store's internal messages went out
/// to the network.
fn admin_error_response(e: &crate::server::auth::AdminError) -> (u16, String) {
    use crate::server::auth::AdminError;
    match e {
        AdminError::Request(msg) => (400, error_body(msg)),
        // Through `LitError::Config`, which is where the suggestions for these
        // strings already live -- so a corrupt store still tells the operator
        // to restore it from a backup, without quoting the parse error.
        AdminError::Store(msg) => {
            crate::errors::error_http(&crate::errors::LitError::Config(msg.clone()))
        }
    }
}

/// Stops a running server. Cloneable, and safe to call from another thread.
///
/// The loop ends after the request it is currently serving, so a shutdown is
/// not a connection reset for whoever is mid-request.
#[derive(Clone)]
pub struct ShutdownHandle(Arc<Server>);

impl ShutdownHandle {
    pub fn shutdown(&self) {
        self.0.unblock();
    }
}

/// A server that has bound its port but is not yet serving.
///
/// Binding and running are separate because the bind is the part that fails —
/// a taken port, unreadable TLS material, an empty account store — and a caller
/// needs to hear about that before anything claims to be listening. It is also
/// what makes the server testable: bind port 0, ask which port you got, drive
/// real requests, then stop it.
pub struct BoundServer {
    server: Arc<Server>,
    context: ServerContext,
    repo_root: PathBuf,
}

impl BoundServer {
    /// The address actually bound, which is how a caller learns the port when
    /// it asked for 0.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.server.server_addr().to_ip()
    }

    /// A handle that stops [`BoundServer::run`].
    pub fn shutdown_handle(&self) -> ShutdownHandle {
        ShutdownHandle(Arc::clone(&self.server))
    }

    /// Tell the operator what was started, and what about it is weak.
    pub fn announce(&self) {
        let context = &self.context;
        let scheme = if context.options.tls.is_some() {
            "https"
        } else {
            "http"
        };
        eprintln!(
            "IronVCS server listening on {}://{}",
            scheme, context.options.bind
        );
        eprintln!("Repository: {}", self.repo_root.display());
        eprintln!(
            "Accounts:   {} ({} configured)",
            context.options.users_path.display(),
            context.users.lock().map(|u| u.len()).unwrap_or(0)
        );
        if context.options.tls.is_none() {
            eprintln!("WARNING: TLS is off. Credentials cross the wire in the clear.");
        }
        if !context.banner.customized {
            eprintln!(
                "WARNING: serving the default placeholder system use notification. \
                 Set server.banner_path (NIST SP 800-171r3 03.01.09)."
            );
        }
        if !context.recorder.is_enabled() {
            eprintln!("WARNING: audit logging is disabled (NIST SP 800-171r3 03.03.01).");
        }
        eprintln!("Press Ctrl+C to stop");
    }
}

/// Start the hardened server, serving until it is stopped.
pub fn execute_serve(options: ServerOptions) -> Result<ServeResponse, LitError> {
    let repo_root = find_repo_root()?;
    let bound = bind(options, repo_root)?;
    bound.announce();
    bound.run()
}

/// Bind the server's port and build its state, without serving anything yet.
///
/// # `repo_root`
///
/// The server serves the repository named here, and only that one. Every route
/// resolves through it — those reaching refs, the object store and `HEAD`
/// directly, and those delegating to `commands::*` via their `execute_at`
/// entry points. The process's working directory does not come into it, which
/// is what lets a long-lived server be started from anywhere and a test drive
/// a scratch repository that is not where the test process is running.
///
/// This was not always so: the `commands::*` routes used to resolve the
/// repository from the working directory, so a server handed one repository
/// could serve another. `a_repository_route_reads_the_repository_it_was_given`
/// in `tests/commands/server.rs` is what keeps it fixed.
pub fn bind(options: ServerOptions, repo_root: PathBuf) -> Result<BoundServer, LitError> {
    let context = ServerContext::new(options).map_err(LitError::Config)?;

    // Bind before announcing anything, so a port conflict is not reported as a
    // running server.
    let server = match &context.options.tls {
        Some(paths) => {
            let material = TlsMaterial::load(paths).map_err(LitError::Config)?;
            crate::server::tls::prepare_server().map_err(LitError::Config)?;
            Server::https(
                &context.options.bind,
                tiny_http::SslConfig {
                    certificate: material.certificate,
                    private_key: material.private_key,
                },
            )
            .map_err(|e| {
                LitError::Network(format!(
                    "Failed to start HTTPS server on {}: {}",
                    context.options.bind, e
                ))
            })?
        }
        None => Server::http(&context.options.bind).map_err(|e| {
            LitError::Network(format!(
                "Failed to start server on {}: {}",
                context.options.bind, e
            ))
        })?,
    };

    Ok(BoundServer {
        server: Arc::new(server),
        context,
        repo_root,
    })
}

impl BoundServer {
    /// Serve until [`ShutdownHandle::shutdown`] is called.
    pub fn run(self) -> Result<ServeResponse, LitError> {
        // Destructured so the request loop below reads against plain locals.
        let BoundServer {
            server,
            context,
            repo_root,
        } = self;

        context.record_startup();
        let mut rate_limiter = RateLimiter::new();

        for mut request in server.incoming_requests() {
            // Who the request is from, which decides both its rate-limit bucket
            // and what its audit records say. Behind a configured proxy this is
            // the forwarded client; otherwise it is the TCP peer, and the
            // forwarded header is ignored. See `server::proxy`.
            let peer: Option<IpAddr> = request.remote_addr().map(|a| a.ip());
            let forwarded = request
                .headers()
                .iter()
                .find(|h| {
                    h.field
                        .as_str()
                        .as_str()
                        .eq_ignore_ascii_case("x-forwarded-for")
                })
                .map(|h| h.value.as_str().to_string());
            let remote: Option<IpAddr> = crate::server::proxy::client_address(
                peer,
                forwarded.as_deref(),
                &context.options.trusted_proxies,
            );
            let method = request.method().clone();
            let url = request.url().to_string();
            let path = url.split('?').next().unwrap_or(&url).to_string();

            // 1. Rate limiting, before any work is done on the caller's behalf.
            if let Some(ip) = remote {
                if !rate_limiter.check(ip) {
                    context.recorder.record(
                        ServerEvent::RateLimited,
                        AuditRecord::failure("rate_limit_exceeded")
                            .source(remote)
                            .object(path.clone()),
                    );
                    let _ = request.respond(json_response(429, error_body("Rate limit exceeded")));
                    continue;
                }
            }

            // 2. Body, subject to the size cap.
            let body = match read_body(&mut request) {
                Ok(b) => b,
                Err(e) => {
                    context.recorder.record(
                        ServerEvent::RequestRejected,
                        AuditRecord::failure(e.to_string())
                            .source(remote)
                            .object(path.clone()),
                    );
                    let _ = request.respond(json_response(413, error_body("Request rejected")));
                    continue;
                }
            };

            // 3. Public routes: the banner, and login itself.
            if is_public_route(&method, &path) {
                let response = if method == Method::Get {
                    json_response(200, context.banner.to_json())
                } else {
                    handle_login(&context, &body, remote)
                };
                let _ = request.respond(response);
                continue;
            }

            // 4. Everything else needs a live session.
            let token = match bearer_token(&request) {
                Some(t) => t,
                None => {
                    context.recorder.record(
                        ServerEvent::SessionInvalid,
                        AuditRecord::failure("missing_bearer_token")
                            .source(remote)
                            .object(path.clone()),
                    );
                    let _ =
                        request.respond(json_response(401, error_body("Authentication required")));
                    continue;
                }
            };

            let caller = if token.starts_with(TOKEN_PREFIX) {
                let mut tokens = match context.tokens.lock() {
                    Ok(t) => t,
                    Err(poisoned) => poisoned.into_inner(),
                };
                match tokens.validate(&token) {
                    Ok(validated) => Caller {
                        username: validated.owner,
                        role: validated.role,
                        token_id: Some(validated.id),
                    },
                    Err(e) => {
                        drop(tokens);
                        let (subject, message) = match &e {
                            TokenError::Revoked { id, owner } => (
                                Some(format!("{}[{}]", owner, id)),
                                "Machine token has been revoked",
                            ),
                            TokenError::Expired { id, owner } => (
                                Some(format!("{}[{}]", owner, id)),
                                "Machine token has expired",
                            ),
                            TokenError::Unknown => (None, "Authentication required"),
                        };
                        context.recorder.record(
                            ServerEvent::SessionInvalid,
                            AuditRecord::failure(e.as_str())
                                .maybe_subject(subject)
                                .source(remote)
                                .object(path.clone()),
                        );
                        let _ = request.respond(json_response(401, error_body(message)));
                        continue;
                    }
                }
            } else {
                let mut sessions = match context.sessions.lock() {
                    Ok(s) => s,
                    Err(poisoned) => poisoned.into_inner(),
                };
                match sessions.validate(&token) {
                    Ok(session) => Caller {
                        username: session.username,
                        role: session.role,
                        token_id: None,
                    },
                    Err(e) => {
                        drop(sessions);
                        context.recorder.record(
                            ServerEvent::SessionInvalid,
                            AuditRecord::failure(e.as_str())
                                .source(remote)
                                .object(path.clone()),
                        );
                        let message = match e {
                            SessionError::IdleTimeout | SessionError::LifetimeExceeded => {
                                "Session expired; authenticate again"
                            }
                            SessionError::Unknown => "Authentication required",
                        };
                        let _ = request.respond(json_response(401, error_body(message)));
                        continue;
                    }
                }
            };

            // 4b. Re-check the account behind the session or machine token, every request.
            //
            // Interactive sessions take the account's live role; machine tokens
            // are capped at `min(token.role, owner_live_role)` so least-privilege
            // scoping holds even when owned by a higher-privileged account, and
            // demoting, disabling, or removing the owner bites immediately.
            let caller = {
                let state = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.account_state(&caller.username)
                };
                match state {
                    Some((live_role, true)) => {
                        let effective_role = if caller.token_id.is_some() {
                            std::cmp::min(caller.role, live_role)
                        } else {
                            live_role
                        };
                        Caller {
                            username: caller.username,
                            role: effective_role,
                            token_id: caller.token_id,
                        }
                    }
                    other => {
                        let reason = if other.is_none() {
                            "account_removed"
                        } else {
                            "account_disabled"
                        };
                        {
                            let mut sessions = match context.sessions.lock() {
                                Ok(s) => s,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            sessions.terminate_user(&caller.username);
                        }
                        context.recorder.record(
                            ServerEvent::AccessDenied,
                            AuditRecord::failure(reason)
                                .subject(caller.audit_subject())
                                .source(remote)
                                .object(format!("{:?} {}", method, path)),
                        );
                        let _ = request.respond(json_response(
                            403,
                            error_body("Account is no longer authorized"),
                        ));
                        continue;
                    }
                }
            };

            // 5. Authorization, decided in one place for every route.
            let needed = required_role(&method, &path);
            if caller.role < needed {
                context.recorder.record(
                    ServerEvent::AccessDenied,
                    AuditRecord::failure(format!("requires_{}", needed))
                        .subject(caller.audit_subject())
                        .source(remote)
                        .object(format!("{:?} {}", method, path)),
                );
                let _ = request.respond(json_response(403, error_body("Insufficient privilege")));
                continue;
            }

            // 6. Session-scoped and administrative routes, then the repository API.
            let response = if path == "/api/v1/auth/logout" {
                handle_logout(&context, &token, &caller, remote)
            } else if path == "/api/v1/auth/whoami" {
                json_response(200, whoami_body(&caller))
            } else if path.starts_with("/api/v1/admin/") {
                handle_admin(&context, &method, &path, &body, &caller, remote)
            } else {
                match route_request(method.clone(), &url, &body, &repo_root) {
                    Ok((status, body)) => {
                        context.recorder.record(
                            ServerEvent::ApiRequest,
                            AuditRecord::success()
                                .subject(caller.audit_subject())
                                .source(remote)
                                .object(format!("{:?} {} -> {}", method, path, status)),
                        );
                        json_response(status, body)
                    }
                    Err(e) => {
                        // The internal message stays server-side; the caller gets
                        // the sanitized one. Both reach the audit log, because an
                        // assessor reading it needs the detail.
                        eprintln!("API error: {}", e.internal_message());
                        context.recorder.record(
                            ServerEvent::ApiRequest,
                            AuditRecord::failure(e.internal_message())
                                .subject(caller.audit_subject())
                                .source(remote)
                                .object(format!("{:?} {}", method, path)),
                        );
                        let (status, body) = crate::errors::error_http(&e);
                        json_response(status, body)
                    }
                }
            };
            let _ = request.respond(response);
        }

        context
            .recorder
            .record(ServerEvent::ServerStop, AuditRecord::success());
        Ok(ServeResponse {
            message: "Server stopped".to_string(),
        })
    }
}

/// Extract a bearer token from the Authorization header.
fn bearer_token(request: &tiny_http::Request) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| {
            h.field
                .as_str()
                .as_str()
                .eq_ignore_ascii_case("authorization")
        })
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// `POST /api/v1/auth/login`
fn handle_login(
    context: &ServerContext,
    body: &str,
    remote: Option<IpAddr>,
) -> Response<std::io::Cursor<Vec<u8>>> {
    let payload: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return json_response(400, error_body("Invalid JSON")),
    };
    let username = payload
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let password = payload
        .get("password")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    if username.is_empty() || password.is_empty() {
        return json_response(
            400,
            error_body("Both 'username' and 'password' are required"),
        );
    }

    // Reject oversized credentials before doing any work on them. Neither can
    // belong to a real account, and without this an anonymous caller could
    // write close to the 1 MB body cap into the audit log on every failed
    // attempt — filling the disk that the audit trail depends on, one rejected
    // login at a time.
    if username.len() > MAX_LOGIN_USERNAME || password.len() > crate::server::auth::MAX_PASSWORD_LEN
    {
        context.recorder.record(
            ServerEvent::AuthFailure,
            AuditRecord::failure("oversized_credential")
                .source(remote)
                .object("/api/v1/auth/login"),
        );
        return json_response(400, error_body("Invalid credentials"));
    }

    let outcome = {
        let mut users = match context.users.lock() {
            Ok(u) => u,
            Err(poisoned) => poisoned.into_inner(),
        };
        users.authenticate(&username, &password)
    };

    match outcome {
        AuthOutcome::Success { username, role } => {
            let token = {
                let mut sessions = match context.sessions.lock() {
                    Ok(s) => s,
                    Err(poisoned) => poisoned.into_inner(),
                };
                sessions.create(&username, role, remote)
            };
            // The credentials were right, but no token could be minted. That
            // is a server fault, not a credential one, and it must not be
            // reported as a successful login.
            let token = match token {
                Ok(t) => t,
                Err(e) => {
                    context.recorder.record(
                        ServerEvent::AuthFailure,
                        AuditRecord::failure(&e)
                            .subject(username.clone())
                            .source(remote)
                            .object("/api/v1/auth/login"),
                    );
                    return json_response(500, error_body("Session creation failed"));
                }
            };
            context.recorder.record(
                ServerEvent::AuthSuccess,
                AuditRecord::success()
                    .subject(username.clone())
                    .source(remote)
                    .object("/api/v1/auth/login"),
            );
            let idle = context.options.session_policy.idle_timeout.as_secs();
            let lifetime = context.options.session_policy.max_lifetime.as_secs();
            json_response(
                200,
                serde_json::json!({
                    "status": "ok",
                    "token": token,
                    "username": username,
                    "role": role.as_str(),
                    "idle_timeout_secs": idle,
                    "max_lifetime_secs": lifetime,
                })
                .to_string(),
            )
        }
        AuthOutcome::Locked { until } => {
            context.recorder.record(
                ServerEvent::AuthLockout,
                AuditRecord::failure(format!("locked_until={}", until))
                    .subject(audit_subject(&username))
                    .source(remote)
                    .object("/api/v1/auth/login"),
            );
            // The caller is told the account is locked: withholding it just
            // produces support tickets, and an attacker who triggered the
            // lockout already knows.
            json_response(423, error_body("Account locked; contact an administrator"))
        }
        AuthOutcome::Disabled => {
            context.recorder.record(
                ServerEvent::AuthFailure,
                AuditRecord::failure("account_disabled")
                    .subject(audit_subject(&username))
                    .source(remote)
                    .object("/api/v1/auth/login"),
            );
            json_response(403, error_body("Account disabled"))
        }
        AuthOutcome::InvalidCredentials => {
            context.recorder.record(
                ServerEvent::AuthFailure,
                AuditRecord::failure("invalid_credentials")
                    .subject(audit_subject(&username))
                    .source(remote)
                    .object("/api/v1/auth/login"),
            );
            json_response(401, error_body("Invalid credentials"))
        }
    }
}

/// `POST /api/v1/auth/logout`
fn handle_logout(
    context: &ServerContext,
    token: &str,
    caller: &Caller,
    remote: Option<IpAddr>,
) -> Response<std::io::Cursor<Vec<u8>>> {
    if caller.token_id.is_some() {
        return json_response(
            400,
            error_body("Machine tokens are revoked administratively, not via session logout"),
        );
    }
    {
        let mut sessions = match context.sessions.lock() {
            Ok(s) => s,
            Err(poisoned) => poisoned.into_inner(),
        };
        sessions.terminate(token);
    }
    context.recorder.record(
        ServerEvent::SessionEnd,
        AuditRecord::success()
            .subject(caller.audit_subject())
            .source(remote)
            .object("/api/v1/auth/logout"),
    );
    json_response(
        200,
        r#"{"status":"ok","message":"Session terminated"}"#.to_string(),
    )
}

/// `GET /api/v1/auth/whoami`
fn whoami_body(caller: &Caller) -> String {
    use crate::server::auth::Permission;
    let mut permissions = Vec::new();
    for (name, permission) in [
        ("read", Permission::Read),
        ("write", Permission::Write),
        ("administer", Permission::Administer),
    ] {
        if caller.role.grants(permission) {
            permissions.push(name);
        }
    }
    let mut body = serde_json::json!({
        "status": "ok",
        "username": caller.username,
        "role": caller.role.as_str(),
        "permissions": permissions,
        "auth_type": if caller.token_id.is_some() { "machine_token" } else { "session" },
    });
    if let Some(ref id) = caller.token_id {
        body["token_id"] = serde_json::json!(id);
    }
    body.to_string()
}

/// Parsed route shape under `/api/v1/admin/users`.
#[derive(Debug, PartialEq, Eq)]
enum AdminUserRoute<'a> {
    Collection,
    User(&'a str),
    Action(&'a str, &'a str),
}

/// Parse `/api/v1/admin/users` and its single-user / action sub-routes without
/// accepting empty usernames or stray extra path segments.
fn parse_admin_user_route(path: &str) -> Option<AdminUserRoute<'_>> {
    if path == "/api/v1/admin/users" {
        return Some(AdminUserRoute::Collection);
    }
    let rest = path.strip_prefix("/api/v1/admin/users/")?;
    if rest.is_empty() {
        return None;
    }
    match rest.split_once('/') {
        None => Some(AdminUserRoute::User(rest)),
        Some((user, action)) if !user.is_empty() && !action.is_empty() && !action.contains('/') => {
            Some(AdminUserRoute::Action(user, action))
        }
        _ => None,
    }
}

/// Administrative routes under `/api/v1/admin/`. Reaching here means the
/// caller already holds `Admin`.
fn handle_admin(
    context: &ServerContext,
    method: &Method,
    path: &str,
    body: &str,
    caller: &Caller,
    remote: Option<IpAddr>,
) -> Response<std::io::Cursor<Vec<u8>>> {
    let audit = |outcome: Result<&str, String>, object: String| match outcome {
        Ok(_) => context.recorder.record(
            ServerEvent::AccountChange,
            AuditRecord::success()
                .subject(caller.audit_subject())
                .source(remote)
                .object(object),
        ),
        Err(reason) => context.recorder.record(
            ServerEvent::AccountChange,
            AuditRecord::failure(reason)
                .subject(caller.audit_subject())
                .source(remote)
                .object(object),
        ),
    };

    if let Some(user_route) = parse_admin_user_route(path) {
        return match (method, user_route) {
            (Method::Get, AdminUserRoute::Collection) => {
                let mut users = match context.users.lock() {
                    Ok(u) => u,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let list = serde_json::to_value(users.list()).unwrap_or(serde_json::Value::Null);
                json_response(
                    200,
                    serde_json::json!({"status": "ok", "users": list}).to_string(),
                )
            }

            (Method::Post, AdminUserRoute::Collection) => {
                let payload: serde_json::Value = match serde_json::from_str(body) {
                    Ok(v) => v,
                    Err(_) => return json_response(400, error_body("Invalid JSON")),
                };
                let username = payload
                    .get("username")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let password = payload
                    .get("password")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let role = payload
                    .get("role")
                    .and_then(|v| v.as_str())
                    .unwrap_or("reader");
                let role = match Role::parse(role) {
                    Ok(r) => r,
                    Err(e) => return json_response(400, error_body(&e)),
                };
                let result = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.add_user(username, password, role)
                };
                match result {
                    Ok(()) => {
                        audit(
                            Ok("created"),
                            format!("create user={} role={}", username, role),
                        );
                        json_response(
                            201,
                            serde_json::json!({"status":"ok","message":"Account created"})
                                .to_string(),
                        )
                    }
                    Err(e) => {
                        audit(
                            Err(e.message().to_string()),
                            format!("create user={}", username),
                        );
                        let (status, body) = admin_error_response(&e);
                        json_response(status, body)
                    }
                }
            }

            (Method::Get, AdminUserRoute::User(username)) => {
                let summary = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.get_summary(username)
                };
                match summary {
                    Some(user) => json_response(
                        200,
                        serde_json::json!({"status": "ok", "user": user}).to_string(),
                    ),
                    None => {
                        json_response(404, error_body(&format!("No such account '{}'", username)))
                    }
                }
            }

            (Method::Delete, AdminUserRoute::User(username)) => {
                let result = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.remove_user(username)
                };
                match result {
                    Ok(()) => {
                        // Removing an account must also remove its reach: a live
                        // session would otherwise outlive the account it belongs to.
                        let terminated = {
                            let mut sessions = match context.sessions.lock() {
                                Ok(s) => s,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            sessions.terminate_user(username)
                        };
                        let tokens_revoked = {
                            let mut tokens = match context.tokens.lock() {
                                Ok(t) => t,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            tokens.revoke_owner(username).unwrap_or(0)
                        };
                        audit(
                            Ok("removed"),
                            format!(
                                "remove user={} sessions_terminated={} tokens_revoked={}",
                                username, terminated, tokens_revoked
                            ),
                        );
                        json_response(
                            200,
                            serde_json::json!({
                                "status": "ok",
                                "message": "Account removed",
                                "sessions_terminated": terminated,
                                "tokens_revoked": tokens_revoked
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => {
                        audit(
                            Err(e.message().to_string()),
                            format!("remove user={}", username),
                        );
                        let (status, body) = admin_error_response(&e);
                        json_response(status, body)
                    }
                }
            }

            (Method::Post, AdminUserRoute::Action(username, "disable")) => {
                let result = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.set_disabled(username, true)
                };
                match result {
                    Ok(()) => {
                        // Terminate open interactive sessions immediately; machine
                        // tokens are already blocked on the next request while the
                        // owner is disabled and resume only if re-enabled.
                        let terminated = {
                            let mut sessions = match context.sessions.lock() {
                                Ok(s) => s,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            sessions.terminate_user(username)
                        };
                        audit(
                            Ok("disabled"),
                            format!(
                                "disable user={} sessions_terminated={}",
                                username, terminated
                            ),
                        );
                        json_response(
                            200,
                            serde_json::json!({
                                "status": "ok",
                                "message": "Account disabled",
                                "username": username,
                                "disabled": true,
                                "sessions_terminated": terminated
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => {
                        audit(
                            Err(e.message().to_string()),
                            format!("disable user={}", username),
                        );
                        let (status, body) = admin_error_response(&e);
                        json_response(status, body)
                    }
                }
            }

            (Method::Post, AdminUserRoute::Action(username, "enable")) => {
                let result = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.set_disabled(username, false)
                };
                match result {
                    Ok(()) => {
                        audit(Ok("enabled"), format!("enable user={}", username));
                        json_response(
                            200,
                            serde_json::json!({
                                "status": "ok",
                                "message": "Account enabled",
                                "username": username,
                                "disabled": false
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => {
                        audit(
                            Err(e.message().to_string()),
                            format!("enable user={}", username),
                        );
                        let (status, body) = admin_error_response(&e);
                        json_response(status, body)
                    }
                }
            }

            (Method::Post | Method::Put, AdminUserRoute::Action(username, "role")) => {
                let payload: serde_json::Value = match serde_json::from_str(body) {
                    Ok(v) => v,
                    Err(_) => return json_response(400, error_body("Invalid JSON")),
                };
                let role_str = match payload
                    .get("role")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(r) => r,
                    None => return json_response(400, error_body("'role' is required")),
                };
                let role = match Role::parse(role_str) {
                    Ok(r) => r,
                    Err(e) => return json_response(400, error_body(&e)),
                };
                let result = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.set_role(username, role)
                };
                match result {
                    Ok(()) => {
                        let sessions_updated = {
                            let mut sessions = match context.sessions.lock() {
                                Ok(s) => s,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            sessions.update_user_role(username, role)
                        };
                        audit(
                            Ok("role_updated"),
                            format!("role user={} role={}", username, role),
                        );
                        json_response(
                            200,
                            serde_json::json!({
                                "status": "ok",
                                "message": "Account role updated",
                                "username": username,
                                "role": role.as_str(),
                                "sessions_updated": sessions_updated
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => {
                        audit(
                            Err(e.message().to_string()),
                            format!("role user={} role={}", username, role),
                        );
                        let (status, body) = admin_error_response(&e);
                        json_response(status, body)
                    }
                }
            }

            (Method::Post | Method::Put, AdminUserRoute::Action(username, "password")) => {
                let payload: serde_json::Value = match serde_json::from_str(body) {
                    Ok(v) => v,
                    Err(_) => return json_response(400, error_body("Invalid JSON")),
                };
                let password = match payload
                    .get("password")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    Some(pw) => pw,
                    None => return json_response(400, error_body("'password' is required")),
                };
                let result = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.set_password(username, password)
                };
                match result {
                    Ok(()) => {
                        // A password rotation invalidates open sessions minted under
                        // the previous credential; the password itself is never logged.
                        let terminated = {
                            let mut sessions = match context.sessions.lock() {
                                Ok(s) => s,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            sessions.terminate_user(username)
                        };
                        audit(
                            Ok("password_updated"),
                            format!(
                                "password user={} sessions_terminated={}",
                                username, terminated
                            ),
                        );
                        json_response(
                            200,
                            serde_json::json!({
                                "status": "ok",
                                "message": "Password updated",
                                "username": username,
                                "sessions_terminated": terminated
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => {
                        audit(
                            Err(e.message().to_string()),
                            format!("password user={}", username),
                        );
                        let (status, body) = admin_error_response(&e);
                        json_response(status, body)
                    }
                }
            }

            (Method::Post, AdminUserRoute::Action(username, "unlock")) => {
                let result = {
                    let mut users = match context.users.lock() {
                        Ok(u) => u,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    users.unlock(username)
                };
                match result {
                    Ok(()) => {
                        audit(Ok("unlocked"), format!("unlock user={}", username));
                        json_response(
                            200,
                            serde_json::json!({
                                "status": "ok",
                                "message": "Account unlocked",
                                "username": username,
                                "locked": false
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => {
                        audit(
                            Err(e.message().to_string()),
                            format!("unlock user={}", username),
                        );
                        let (status, body) = admin_error_response(&e);
                        json_response(status, body)
                    }
                }
            }

            _ => json_response(404, error_body("Unknown administrative route")),
        };
    }

    match (method, path) {
        (Method::Get, "/api/v1/admin/sessions") => {
            let sessions = match context.sessions.lock() {
                Ok(s) => s,
                Err(poisoned) => poisoned.into_inner(),
            };
            let list = serde_json::to_value(sessions.list()).unwrap_or(serde_json::Value::Null);
            json_response(
                200,
                serde_json::json!({"status": "ok", "sessions": list}).to_string(),
            )
        }

        (Method::Get, "/api/v1/admin/tokens") => {
            let mut tokens = match context.tokens.lock() {
                Ok(t) => t,
                Err(poisoned) => poisoned.into_inner(),
            };
            let list = serde_json::to_value(tokens.list(None)).unwrap_or(serde_json::Value::Null);
            json_response(
                200,
                serde_json::json!({"status": "ok", "tokens": list}).to_string(),
            )
        }

        (Method::Post, "/api/v1/admin/tokens") => {
            let payload: serde_json::Value = match serde_json::from_str(body) {
                Ok(v) => v,
                Err(_) => return json_response(400, error_body("Invalid JSON")),
            };
            let owner = payload
                .get("owner")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let label = payload
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if owner.is_empty() || label.is_empty() {
                return json_response(400, error_body("Both 'owner' and 'label' are required"));
            }
            let role_str = payload
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("reader");
            let role = match Role::parse(role_str) {
                Ok(r) => r,
                Err(e) => return json_response(400, error_body(&e)),
            };
            let expires_days = match payload.get("expires_days") {
                None | Some(serde_json::Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(d) => Some(d),
                    None => {
                        return json_response(
                            400,
                            error_body("'expires_days' must be a positive integer"),
                        )
                    }
                },
            };

            let owner_state = {
                let mut users = match context.users.lock() {
                    Ok(u) => u,
                    Err(poisoned) => poisoned.into_inner(),
                };
                users.account_state(owner)
            };
            let Some((owner_role, true)) = owner_state else {
                let msg = if owner_state.is_none() {
                    format!("Unknown account '{}'", owner)
                } else {
                    format!("Account '{}' is disabled", owner)
                };
                audit(Err(msg.clone()), format!("create token owner={}", owner));
                return json_response(400, error_body(&msg));
            };

            let result = {
                let mut tokens = match context.tokens.lock() {
                    Ok(t) => t,
                    Err(poisoned) => poisoned.into_inner(),
                };
                tokens.create(owner, owner_role, label, role, expires_days)
            };
            match result {
                Ok(created) => {
                    audit(
                        Ok("created"),
                        format!(
                            "create token={} owner={} label={} role={}",
                            created.summary.id, owner, label, role
                        ),
                    );
                    json_response(
                        201,
                        serde_json::json!({
                            "status": "ok",
                            "message": "Machine token created",
                            "token": created.token,
                            "record": created.summary
                        })
                        .to_string(),
                    )
                }
                Err(e) => {
                    audit(
                        Err(e.message().to_string()),
                        format!("create token owner={} label={}", owner, label),
                    );
                    let (status, body) = admin_error_response(&e);
                    json_response(status, body)
                }
            }
        }

        (Method::Delete, p) if p.starts_with("/api/v1/admin/tokens/") => {
            let id = p.trim_start_matches("/api/v1/admin/tokens/").to_string();
            let result = {
                let mut tokens = match context.tokens.lock() {
                    Ok(t) => t,
                    Err(poisoned) => poisoned.into_inner(),
                };
                tokens.revoke(&id)
            };
            match result {
                Ok(summary) => {
                    audit(Ok("revoked"), format!("revoke token={}", id));
                    json_response(
                        200,
                        serde_json::json!({
                            "status": "ok",
                            "message": "Machine token revoked",
                            "record": summary
                        })
                        .to_string(),
                    )
                }
                Err(e) => {
                    audit(Err(e.message().to_string()), format!("revoke token={}", id));
                    let (status, body) = admin_error_response(&e);
                    json_response(status, body)
                }
            }
        }

        (Method::Post, p) if p.starts_with("/api/v1/admin/tokens/") && p.ends_with("/revoke") => {
            let id = p
                .trim_start_matches("/api/v1/admin/tokens/")
                .trim_end_matches("/revoke")
                .to_string();
            let result = {
                let mut tokens = match context.tokens.lock() {
                    Ok(t) => t,
                    Err(poisoned) => poisoned.into_inner(),
                };
                tokens.revoke(&id)
            };
            match result {
                Ok(summary) => {
                    audit(Ok("revoked"), format!("revoke token={}", id));
                    json_response(
                        200,
                        serde_json::json!({
                            "status": "ok",
                            "message": "Machine token revoked",
                            "record": summary
                        })
                        .to_string(),
                    )
                }
                Err(e) => {
                    audit(Err(e.message().to_string()), format!("revoke token={}", id));
                    let (status, body) = admin_error_response(&e);
                    json_response(status, body)
                }
            }
        }

        _ => json_response(404, error_body("Unknown administrative route")),
    }
}

// ---------------------------------------------------------------------------
// Administration from the CLI
// ---------------------------------------------------------------------------

/// Where the account store lives unless the operator says otherwise.
fn users_path(explicit: Option<PathBuf>) -> Result<PathBuf, LitError> {
    match explicit {
        Some(p) => Ok(p),
        None => Ok(default_server_dir()
            .map_err(LitError::Config)?
            .join("users.json")),
    }
}

fn open_store(path: Option<PathBuf>) -> Result<UserStore, LitError> {
    let path = users_path(path)?;
    UserStore::open(&path, LockoutPolicy::default()).map_err(LitError::Config)
}

/// `lit server user add`
pub fn user_add(
    username: String,
    password: String,
    role: String,
    store_path: Option<PathBuf>,
) -> Result<ServerAdminResponse, LitError> {
    let role = Role::parse(&role).map_err(LitError::Config)?;
    let mut store = open_store(store_path)?;
    store.add_user(&username, &password, role)?;
    Ok(ServerAdminResponse {
        action: "user-add".to_string(),
        message: format!("Created account '{}' with role {}", username, role),
        users: None,
    })
}

/// `lit server user list`
pub fn user_list(store_path: Option<PathBuf>) -> Result<ServerAdminResponse, LitError> {
    let mut store = open_store(store_path)?;
    let users = store.list();
    let count = users.len();
    Ok(ServerAdminResponse {
        action: "user-list".to_string(),
        message: format!("{} account(s)", count),
        users: Some(serde_json::to_value(users).unwrap_or(serde_json::Value::Null)),
    })
}

/// `lit server user role`
pub fn user_role(
    username: String,
    role: String,
    store_path: Option<PathBuf>,
) -> Result<ServerAdminResponse, LitError> {
    let role = Role::parse(&role).map_err(LitError::Config)?;
    let mut store = open_store(store_path)?;
    store.set_role(&username, role)?;
    Ok(ServerAdminResponse {
        action: "user-role".to_string(),
        message: format!(
            "Account '{}' now holds role {}. Existing sessions take the new role on their next request.",
            username, role
        ),
        users: None,
    })
}

/// `lit server user password`
pub fn user_password(
    username: String,
    password: String,
    store_path: Option<PathBuf>,
) -> Result<ServerAdminResponse, LitError> {
    let mut store = open_store(store_path)?;
    store.set_password(&username, &password)?;
    Ok(ServerAdminResponse {
        action: "user-password".to_string(),
        message: format!(
            "Password changed for '{}'; any lockout is cleared",
            username
        ),
        users: None,
    })
}

/// `lit server user disable` / `enable`
pub fn user_set_disabled(
    username: String,
    disabled: bool,
    store_path: Option<PathBuf>,
) -> Result<ServerAdminResponse, LitError> {
    let mut store = open_store(store_path)?;
    store.set_disabled(&username, disabled)?;
    Ok(ServerAdminResponse {
        action: if disabled {
            "user-disable"
        } else {
            "user-enable"
        }
        .to_string(),
        message: format!(
            "Account '{}' {}",
            username,
            if disabled { "disabled" } else { "enabled" }
        ),
        users: None,
    })
}

/// `lit server user remove`
pub fn user_remove(
    username: String,
    store_path: Option<PathBuf>,
) -> Result<ServerAdminResponse, LitError> {
    let resolved_users = users_path(store_path)?;
    let mut store =
        UserStore::open(&resolved_users, LockoutPolicy::default()).map_err(LitError::Config)?;
    store.remove_user(&username)?;
    let sibling_tokens = resolved_users.with_file_name("tokens.json");
    if sibling_tokens.exists() {
        if let Ok(mut tokens) = TokenStore::open(&sibling_tokens) {
            let _ = tokens.revoke_owner(&username);
        }
    }
    Ok(ServerAdminResponse {
        action: "user-remove".to_string(),
        message: format!("Removed account '{}'", username),
        users: None,
    })
}

/// Resolve the machine token store path (explicit `--tokens`, or sibling of `--users`,
/// or `~/.ironvcs/server/tokens.json`).
fn resolve_tokens_path(
    users_explicit: Option<PathBuf>,
    tokens_explicit: Option<PathBuf>,
) -> Result<PathBuf, LitError> {
    if let Some(p) = tokens_explicit {
        return Ok(p);
    }
    let u = users_path(users_explicit)?;
    Ok(u.with_file_name("tokens.json"))
}

/// `ironvcs server token create`
pub fn token_create(
    owner: String,
    label: String,
    role: String,
    expires_days: Option<u64>,
    users_store: Option<PathBuf>,
    tokens_store: Option<PathBuf>,
) -> Result<ServerTokenResponse, LitError> {
    let role = Role::parse(&role).map_err(LitError::Config)?;
    let resolved_users = users_path(users_store)?;
    let mut users =
        UserStore::open(&resolved_users, LockoutPolicy::default()).map_err(LitError::Config)?;
    let owner_state = users.account_state(&owner);
    let Some((owner_role, true)) = owner_state else {
        let msg = if owner_state.is_none() {
            format!("Unknown account '{}'", owner)
        } else {
            format!("Account '{}' is disabled", owner)
        };
        return Err(LitError::Config(msg));
    };

    let resolved_tokens = resolve_tokens_path(Some(resolved_users), tokens_store)?;
    let mut tokens = TokenStore::open(&resolved_tokens).map_err(LitError::Config)?;
    let created = tokens.create(&owner, owner_role, &label, role, expires_days)?;
    Ok(ServerTokenResponse {
        action: "token-create".to_string(),
        message: format!(
            "Created machine token '{}' ({}) for '{}' with role {}",
            created.summary.id, label, owner, role
        ),
        token: Some(created.token),
        record: Some(serde_json::to_value(&created.summary).unwrap_or(serde_json::Value::Null)),
        tokens: None,
    })
}

/// `ironvcs server token list`
pub fn token_list(
    owner: Option<String>,
    users_store: Option<PathBuf>,
    tokens_store: Option<PathBuf>,
) -> Result<ServerTokenResponse, LitError> {
    let resolved_tokens = resolve_tokens_path(users_store, tokens_store)?;
    let mut tokens = TokenStore::open(&resolved_tokens).map_err(LitError::Config)?;
    let list = tokens.list(owner.as_deref());
    let count = list.len();
    Ok(ServerTokenResponse {
        action: "token-list".to_string(),
        message: format!("{} machine token(s)", count),
        token: None,
        record: None,
        tokens: Some(serde_json::to_value(list).unwrap_or(serde_json::Value::Null)),
    })
}

/// `ironvcs server token revoke`
pub fn token_revoke(
    id: String,
    users_store: Option<PathBuf>,
    tokens_store: Option<PathBuf>,
) -> Result<ServerTokenResponse, LitError> {
    let resolved_tokens = resolve_tokens_path(users_store, tokens_store)?;
    let mut tokens = TokenStore::open(&resolved_tokens).map_err(LitError::Config)?;
    let summary = tokens.revoke(&id)?;
    Ok(ServerTokenResponse {
        action: "token-revoke".to_string(),
        message: format!("Revoked machine token '{}'", id),
        token: None,
        record: Some(serde_json::to_value(&summary).unwrap_or(serde_json::Value::Null)),
        tokens: None,
    })
}

/// `lit server user unlock`
pub fn user_unlock(
    username: String,
    store_path: Option<PathBuf>,
) -> Result<ServerAdminResponse, LitError> {
    let mut store = open_store(store_path)?;
    store.unlock(&username)?;
    Ok(ServerAdminResponse {
        action: "user-unlock".to_string(),
        message: format!("Cleared the lockout on '{}'", username),
        users: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_failure_is_a_server_error_and_does_not_quote_the_store() {
        use crate::server::auth::AdminError;
        let (status, body) = admin_error_response(&AdminError::Store(
            "Failed to write account store: Access is denied. (os error 5)".to_string(),
        ));
        assert_eq!(status, 500, "a failed disk write is not a bad request");
        assert!(
            !body.contains("os error 5") && !body.contains("Access is denied"),
            "the account store's internal message reached the caller: {body}"
        );
        // The guidance survives the sanitizing, through the `LitError::Config`
        // suggestions table -- which is the reason for routing it that way.
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(
            !parsed["error"]["suggestions"]
                .as_array()
                .expect("suggestions is an array")
                .is_empty(),
            "a refusal that offers no way forward: {body}"
        );
    }

    #[test]
    fn a_bad_request_is_a_client_error_and_says_what_was_wrong() {
        use crate::server::auth::AdminError;
        let (status, body) = admin_error_response(&AdminError::request(
            "Password must be at least 15 characters",
        ));
        assert_eq!(status, 400);
        assert!(
            body.contains("15 characters"),
            "an operator cannot fix this without the limit: {body}"
        );
    }
    use tempfile::TempDir;

    #[test]
    fn the_cli_creates_lists_and_removes_accounts() {
        let dir = TempDir::new().unwrap();
        let path = Some(dir.path().join("users.json"));

        user_add(
            "root".into(),
            "correct horse battery staple".into(),
            "admin".into(),
            path.clone(),
        )
        .unwrap();
        user_add(
            "reader".into(),
            "correct horse battery staple".into(),
            "reader".into(),
            path.clone(),
        )
        .unwrap();

        let listed = user_list(path.clone()).unwrap();
        assert_eq!(listed.message, "2 account(s)");

        user_remove("reader".into(), path.clone()).unwrap();
        assert_eq!(user_list(path.clone()).unwrap().message, "1 account(s)");
    }

    #[test]
    fn an_unknown_role_name_is_refused_before_the_store_is_touched() {
        let dir = TempDir::new().unwrap();
        let path = Some(dir.path().join("users.json"));
        assert!(user_add(
            "root".into(),
            "correct horse battery staple".into(),
            "superuser".into(),
            path.clone(),
        )
        .is_err());
        assert!(!dir.path().join("users.json").exists());
    }

    #[test]
    fn a_well_formed_username_is_audited_verbatim() {
        assert_eq!(audit_subject("alice"), "alice");
        assert_eq!(audit_subject("ci-bot_1.x@example"), "ci-bot_1.x@example");
    }

    #[test]
    fn a_password_typed_into_the_username_field_is_not_stored() {
        // The case this exists for: most passwords carry a space or a symbol
        // outside the account charset, and an audit log is retained and
        // forwarded.
        assert_eq!(
            audit_subject("correct horse battery staple"),
            "<malformed-username>"
        );
        assert_eq!(audit_subject("hunter2!"), "<malformed-username>");
    }

    #[test]
    fn an_oversized_or_empty_username_is_not_stored() {
        assert_eq!(audit_subject(""), "<malformed-username>");
        assert_eq!(
            audit_subject(&"a".repeat(MAX_LOGIN_USERNAME + 1)),
            "<malformed-username>"
        );
        // The boundary itself is still a plausible account name.
        let at_limit = "a".repeat(MAX_LOGIN_USERNAME);
        assert_eq!(audit_subject(&at_limit), at_limit);
    }

    #[test]
    fn a_username_cannot_forge_a_second_audit_line() {
        // Serialization is what protects the `ts | event | json | hmac` format.
        // A crafted username must come back escaped, on one line.
        let crafted = "a\n2099-01-01T00:00:00Z | AUTH_SUCCESS | {} | deadbeef";
        let record = AuditRecord::failure("invalid_credentials").subject(audit_subject(crafted));
        let json = serde_json::to_string(&record).unwrap();
        assert!(
            !json.contains('\n'),
            "record must stay on one line: {}",
            json
        );
        // This particular input is malformed anyway, so it never reaches the log.
        assert!(json.contains("<malformed-username>"));

        // Even a shaped name is escaped rather than trusted.
        let record = AuditRecord::failure("invalid_credentials").subject("alice");
        let json = serde_json::to_string(&record).unwrap();
        assert!(!json.contains('\n'));
    }

    #[test]
    fn whoami_reports_the_permissions_the_role_carries() {
        let reader = Caller {
            username: "r".into(),
            role: Role::Reader,
            token_id: None,
        };
        let body = whoami_body(&reader);
        assert!(body.contains("\"read\""));
        assert!(!body.contains("\"write\""));

        let admin = Caller {
            username: "a".into(),
            role: Role::Admin,
            token_id: None,
        };
        let body = whoami_body(&admin);
        assert!(body.contains("\"administer\""));
    }

    #[test]
    fn admin_user_route_parser_handles_actions_and_rejects_malformed_paths() {
        assert_eq!(
            parse_admin_user_route("/api/v1/admin/users"),
            Some(AdminUserRoute::Collection)
        );
        assert_eq!(
            parse_admin_user_route("/api/v1/admin/users/alice"),
            Some(AdminUserRoute::User("alice"))
        );
        for action in ["disable", "enable", "role", "password", "unlock"] {
            let path = format!("/api/v1/admin/users/alice/{}", action);
            assert_eq!(
                parse_admin_user_route(&path),
                Some(AdminUserRoute::Action("alice", action))
            );
        }
        assert_eq!(parse_admin_user_route("/api/v1/admin/users/"), None);
        assert_eq!(parse_admin_user_route("/api/v1/admin/users/alice/"), None);
        assert_eq!(parse_admin_user_route("/api/v1/admin/users//disable"), None);
        assert_eq!(
            parse_admin_user_route("/api/v1/admin/users/alice/disable/extra"),
            None
        );
        assert_eq!(parse_admin_user_route("/api/v1/admin/tokens"), None);
    }

    #[test]
    fn a_server_with_no_accounts_refuses_to_start() {
        let dir = TempDir::new().unwrap();
        let mut options = ServerOptions::local(0).unwrap();
        options.users_path = dir.path().join("users.json");
        options.audit_enabled = false;
        // `ServerContext` holds the account store, so it is deliberately not
        // `Debug`; take the error rather than unwrapping through it.
        let err = match ServerContext::new(options) {
            Ok(_) => panic!("a server with no accounts should refuse to start"),
            Err(e) => e,
        };
        assert!(err.contains("No accounts exist"));
        assert!(err.contains("ironvcs server user add"));
    }
}
