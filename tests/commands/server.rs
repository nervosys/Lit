//! End-to-end tests for `lit server serve`.
//!
//! These drive a **real server over a real socket**: bind port 0, learn the
//! port, send actual HTTP, assert on the status codes a client would see. That
//! matters because every control in `docs/NIST_800-171.md` is a claim about what
//! happens to a request, and the unit tests only cover the pieces in isolation —
//! they cannot catch a route wired to the wrong check, or an authorization
//! decision that never runs.
//!
//! Each test gets its own port, its own account store and its own audit log, so
//! they are independent and need no `--test-threads=1`.
//!
//! One shared thing remains: `AuditLog` keeps its HMAC signing key at a fixed
//! path under `~/.lit`, created on first use. If these tests ever turn flaky in
//! a way that points at the audit log, that key is the first thing to suspect —
//! it is the only state they do not own.
//!
//! Repository routes are covered too, but only just — see
//! `a_repository_route_reads_the_repository_it_was_given`. That one test is
//! load-bearing: `route_request` used to resolve the repository from the
//! process's working directory for every route that delegates to `commands::*`,
//! so a server could be handed one repository and serve another. The commands
//! now take an explicit root, and that test is what keeps it that way — it
//! passes a scratch repository that is deliberately *not* the working
//! directory, so a regression to the old behaviour fails it.

use ironvcs::commands::server::{bind, BoundServer, ShutdownHandle};
use ironvcs::server::auth::{LockoutPolicy, Role, UserStore};
use ironvcs::server::session::SessionPolicy;
use ironvcs::server::ServerOptions;
use std::path::PathBuf;
use std::time::Duration;
use tempfile::TempDir;

const PW_ADMIN: &str = "a very long administrator password";
const PW_READER: &str = "a very long reader password";

/// A server running in a background thread, stopped when the test ends.
struct TestServer {
    base: String,
    shutdown: ShutdownHandle,
    thread: Option<std::thread::JoinHandle<()>>,
    users_path: PathBuf,
    /// The repository handed to `bind`, for tests that need to put something
    /// in it and then prove the server read *that* one.
    repo: PathBuf,
    /// Held so the temporary directory outlives the server.
    _dir: TempDir,
}

impl TestServer {
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// A second `UserStore` over the same file, standing in for the CLI acting
    /// against a running server.
    fn cli(&self) -> UserStore {
        UserStore::open(&self.users_path, LockoutPolicy::default()).unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.shutdown();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Start a server with one admin and one reader account.
fn start(customize: impl FnOnce(&mut ServerOptions)) -> TestServer {
    let dir = TempDir::new().unwrap();
    let users_path = dir.path().join("users.json");

    {
        let mut store = UserStore::open(&users_path, LockoutPolicy::default()).unwrap();
        store.add_user("admin1", PW_ADMIN, Role::Admin).unwrap();
        store.add_user("read1", PW_READER, Role::Reader).unwrap();
    }

    let mut options = ServerOptions::local(0).unwrap();
    // Port 0 lets the OS pick a free port, so tests never collide.
    options.bind = "127.0.0.1:0".to_string();
    options.users_path = users_path.clone();
    // Keep each test's audit trail to itself, and out of ~/.lit.
    options.audit_path = Some(dir.path().join("audit.log").to_string_lossy().into_owned());
    customize(&mut options);

    let bound: BoundServer = bind(options, dir.path().to_path_buf()).expect("server should bind");
    let addr = bound.local_addr().expect("an IP port");
    let shutdown = bound.shutdown_handle();
    let thread = std::thread::spawn(move || {
        let _ = bound.run();
    });

    TestServer {
        base: format!("http://{}", addr),
        shutdown,
        thread: Some(thread),
        users_path,
        repo: dir.path().to_path_buf(),
        _dir: dir,
    }
}

/// Start a server over a real, initialized repository.
///
/// `start` hands the server a bare scratch directory, which is enough for every
/// test that never reaches the repository. This one initializes an actual
/// repository there, so the routes that read it have something to read.
fn start_with_repo() -> TestServer {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    ironvcs::commands::init::execute(false, Some(repo.to_string_lossy().into_owned())).unwrap();

    let users_path = dir.path().join("users.json");
    {
        let mut store = UserStore::open(&users_path, LockoutPolicy::default()).unwrap();
        store.add_user("admin1", PW_ADMIN, Role::Admin).unwrap();
        store.add_user("read1", PW_READER, Role::Reader).unwrap();
    }

    let mut options = ServerOptions::local(0).unwrap();
    options.bind = "127.0.0.1:0".to_string();
    options.users_path = users_path.clone();
    options.audit_path = Some(dir.path().join("audit.log").to_string_lossy().into_owned());

    let bound = bind(options, repo.clone()).expect("server should bind");
    let addr = bound.local_addr().expect("an IP port");
    let shutdown = bound.shutdown_handle();
    let thread = std::thread::spawn(move || {
        let _ = bound.run();
    });

    TestServer {
        base: format!("http://{}", addr),
        shutdown,
        thread: Some(thread),
        users_path,
        // The repository actually served, which is a *subdirectory* of the
        // scratch dir — not the scratch dir itself.
        repo,
        _dir: dir,
    }
}

/// Status code of a GET, with an optional bearer token.
fn get(url: &str, token: Option<&str>) -> u16 {
    get_with_body(url, token).0
}

/// Status code and response body of a GET, with an optional bearer token.
fn get_with_body(url: &str, token: Option<&str>) -> (u16, String) {
    let mut req = ureq::get(url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {}", t));
    }
    match req.call() {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(e) => panic!("transport error for {}: {}", url, e),
    }
}

/// Status code and body of a POST.
fn post(url: &str, token: Option<&str>, body: serde_json::Value) -> (u16, String) {
    let mut req = ureq::post(url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {}", t));
    }
    match req.send_json(body) {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(e) => panic!("transport error for {}: {}", url, e),
    }
}

/// Status code and body of a POST with an empty body (e.g. `curl -X POST`).
fn post_empty(url: &str, token: Option<&str>) -> (u16, String) {
    let mut req = ureq::post(url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {}", t));
    }
    match req.call() {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(e) => panic!("transport error for {}: {}", url, e),
    }
}

/// Status code and body of a PUT.
fn put(url: &str, token: Option<&str>, body: serde_json::Value) -> (u16, String) {
    let mut req = ureq::put(url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {}", t));
    }
    match req.send_json(body) {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(e) => panic!("transport error for {}: {}", url, e),
    }
}

fn delete(url: &str, token: Option<&str>) -> u16 {
    let mut req = ureq::delete(url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {}", t));
    }
    match req.call() {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("transport error for {}: {}", url, e),
    }
}

/// Log in and return the bearer token.
fn login(server: &TestServer, username: &str, password: &str) -> String {
    let (status, body) = post(
        &server.url("/api/v1/auth/login"),
        None,
        serde_json::json!({"username": username, "password": password}),
    );
    assert_eq!(status, 200, "login should succeed, body: {}", body);
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    parsed["token"].as_str().expect("a token").to_string()
}

// ---------------------------------------------------------------------------
// 03.01.09 — system use notification
// ---------------------------------------------------------------------------

#[test]
fn the_banner_is_served_before_authentication() {
    let server = start(|_| {});
    let response = ureq::get(&server.url("/api/v1/banner"))
        .call()
        .expect("the banner must not require a session");
    assert_eq!(response.status(), 200);
    let body = response.into_string().unwrap();
    assert!(body.contains("03.01.09"));
    assert!(
        body.contains("\"customized\":false"),
        "the shipped default must announce itself as a placeholder: {}",
        body
    );
}

#[test]
fn an_operator_banner_replaces_the_placeholder() {
    let dir = TempDir::new().unwrap();
    let banner = dir.path().join("banner.txt");
    std::fs::write(&banner, "AUTHORIZED USE ONLY - Contoso Federal").unwrap();

    let server = start(|o| o.banner_path = Some(banner.clone()));
    let body = ureq::get(&server.url("/api/v1/banner"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(body.contains("Contoso Federal"));
    assert!(body.contains("\"customized\":true"));
}

// ---------------------------------------------------------------------------
// 03.05.01 — identification and authentication
// ---------------------------------------------------------------------------

#[test]
fn an_unauthenticated_request_is_refused() {
    let server = start(|_| {});
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), None), 401);
}

#[test]
fn a_bad_password_is_refused_and_a_good_one_yields_a_session() {
    let server = start(|_| {});
    let (status, _) = post(
        &server.url("/api/v1/auth/login"),
        None,
        serde_json::json!({"username": "read1", "password": "wrong"}),
    );
    assert_eq!(status, 401);

    let token = login(&server, "read1", PW_READER);
    assert_eq!(token.len(), 64, "a 256-bit token, hex encoded");
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 200);
}

#[test]
fn a_forged_token_is_refused() {
    let server = start(|_| {});
    let forged = "0".repeat(64);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&forged)), 401);
}

#[test]
fn whoami_reports_the_account_and_its_permissions() {
    let server = start(|_| {});
    let token = login(&server, "read1", PW_READER);
    let body = ureq::get(&server.url("/api/v1/auth/whoami"))
        .set("Authorization", &format!("Bearer {}", token))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(body.contains("\"username\":\"read1\""));
    assert!(body.contains("\"role\":\"reader\""));
    assert!(body.contains("\"read\""));
    assert!(!body.contains("\"write\""));
}

// ---------------------------------------------------------------------------
// 03.01.02 / 03.01.05 / 03.01.07 — access enforcement and least privilege
// ---------------------------------------------------------------------------

#[test]
fn a_reader_cannot_write_and_cannot_administer() {
    let server = start(|_| {});
    let token = login(&server, "read1", PW_READER);

    // Refused on privilege, before the request ever reaches the repository.
    let (status, _) = post(
        &server.url("/api/v1/commit"),
        Some(&token),
        serde_json::json!({"message": "nope"}),
    );
    assert_eq!(status, 403, "a reader must not be able to commit");

    assert_eq!(get(&server.url("/api/v1/admin/users"), Some(&token)), 403);
}

#[test]
fn an_admin_can_administer() {
    let server = start(|_| {});
    let token = login(&server, "admin1", PW_ADMIN);
    assert_eq!(get(&server.url("/api/v1/admin/users"), Some(&token)), 200);
    assert_eq!(
        get(&server.url("/api/v1/admin/sessions"), Some(&token)),
        200
    );
}

#[test]
fn an_unlisted_route_fails_closed_even_for_a_reader() {
    let server = start(|_| {});
    let token = login(&server, "read1", PW_READER);
    // Not in the route table, so it requires Admin and a reader is refused.
    assert_eq!(
        get(&server.url("/api/v1/does-not-exist"), Some(&token)),
        403
    );
}

// ---------------------------------------------------------------------------
// 03.01.11 — session termination
// ---------------------------------------------------------------------------

#[test]
fn logging_out_invalidates_the_token() {
    let server = start(|_| {});
    let token = login(&server, "read1", PW_READER);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 200);

    let (status, _) = post(
        &server.url("/api/v1/auth/logout"),
        Some(&token),
        serde_json::json!({}),
    );
    assert_eq!(status, 200);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 401);
}

#[test]
fn an_idle_session_is_refused_once_the_timeout_has_passed() {
    let server = start(|o| {
        o.session_policy = SessionPolicy {
            idle_timeout: Duration::from_millis(150),
            max_lifetime: Duration::from_secs(3600),
            ..SessionPolicy::default()
        };
    });
    let token = login(&server, "read1", PW_READER);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 200);

    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        get(&server.url("/api/v1/auth/whoami"), Some(&token)),
        401,
        "an idle session must be refused, not merely swept later"
    );
}

// ---------------------------------------------------------------------------
// 03.05.08 — unsuccessful logon attempts
// ---------------------------------------------------------------------------

#[test]
fn repeated_failures_lock_the_account_and_the_right_password_does_not_help() {
    let server = start(|o| {
        o.lockout_policy = LockoutPolicy {
            max_attempts: 3,
            window_secs: 900,
            lockout_secs: 900,
        };
    });

    for _ in 0..2 {
        let (status, _) = post(
            &server.url("/api/v1/auth/login"),
            None,
            serde_json::json!({"username": "read1", "password": "wrong"}),
        );
        assert_eq!(status, 401);
    }

    let (status, _) = post(
        &server.url("/api/v1/auth/login"),
        None,
        serde_json::json!({"username": "read1", "password": "wrong"}),
    );
    assert_eq!(status, 423, "the threshold attempt should report a lock");

    let (status, _) = post(
        &server.url("/api/v1/auth/login"),
        None,
        serde_json::json!({"username": "read1", "password": PW_READER}),
    );
    assert_eq!(
        status, 423,
        "a lock must not be bypassable with the real password"
    );
}

// ---------------------------------------------------------------------------
// 03.01.01 / 03.09.02 — account management and personnel termination
//
// This is the section that matters most: it is what an assessor tests, and the
// behaviour it pins down was broken twice during development.
// ---------------------------------------------------------------------------

#[test]
fn an_account_created_by_the_cli_can_log_in_without_a_restart() {
    let server = start(|_| {});
    server
        .cli()
        .add_user("late", PW_READER, Role::Reader)
        .unwrap();

    let token = login(&server, "late", PW_READER);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 200);
}

#[test]
fn disabling_an_account_from_the_cli_kills_the_session_it_already_holds() {
    let server = start(|_| {});
    let token = login(&server, "read1", PW_READER);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 200);

    server.cli().set_disabled("read1", true).unwrap();

    assert_eq!(
        get(&server.url("/api/v1/auth/whoami"), Some(&token)),
        403,
        "a revoked account must lose its open session on the next request, \
         not when the session happens to expire"
    );
    // And it cannot simply log in again.
    let (status, _) = post(
        &server.url("/api/v1/auth/login"),
        None,
        serde_json::json!({"username": "read1", "password": PW_READER}),
    );
    assert_eq!(status, 403);
}

#[test]
fn removing_an_account_from_the_cli_kills_the_session_it_already_holds() {
    let server = start(|_| {});
    let token = login(&server, "read1", PW_READER);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 200);

    server.cli().remove_user("read1").unwrap();

    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 403);
}

#[test]
fn demoting_an_account_downgrades_the_session_it_already_holds() {
    // Demotion is checked on the admin surface rather than on a maintainer
    // route, because every maintainer route reaches the repository and so
    // depends on the process's working directory. `/admin/users` needs `admin`
    // and touches nothing but the account store, which makes it the honest
    // place to observe a privilege change taking effect.
    let server = start(|_| {});
    server
        .cli()
        .add_user("second", PW_ADMIN, Role::Admin)
        .unwrap();

    let token = login(&server, "second", PW_ADMIN);
    assert_eq!(
        get(&server.url("/api/v1/admin/users"), Some(&token)),
        200,
        "an admin should reach the admin surface"
    );

    // Demote from the CLI while the session is open. `admin1` is still an
    // admin, so this is not the last-admin case.
    server.cli().set_role("second", Role::Reader).unwrap();

    assert_eq!(
        get(&server.url("/api/v1/admin/users"), Some(&token)),
        403,
        "the open session must drop to the account's current role, \
         not keep the one it was issued with"
    );
}

#[test]
fn an_admin_can_create_and_delete_accounts_over_the_api() {
    let server = start(|_| {});
    let admin = login(&server, "admin1", PW_ADMIN);

    let (status, _) = post(
        &server.url("/api/v1/admin/users"),
        Some(&admin),
        serde_json::json!({"username": "api1", "password": PW_READER, "role": "contributor"}),
    );
    assert_eq!(status, 201);

    // The new account works immediately.
    let token = login(&server, "api1", PW_READER);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 200);

    // Deleting it terminates its session.
    assert_eq!(
        delete(&server.url("/api/v1/admin/users/api1"), Some(&admin)),
        200
    );

    // 401 here, where the CLI tests above expect 403, and the difference is
    // real rather than incidental. Revocation reaches an open session by two
    // different routes:
    //
    //   - over the API, the delete runs inside the server, so it removes the
    //     session outright. The token is then simply unknown: 401, "authenticate
    //     again", which is the honest answer.
    //   - from the CLI, the server cannot touch its own session table, so the
    //     session survives until the per-request re-check notices the account
    //     has gone and refuses it: 403.
    //
    // Both end with the caller locked out on the next request. Asserting the
    // exact code on each keeps the two mechanisms from quietly collapsing into
    // one, which is how the second of them would get lost.
    assert_eq!(
        get(&server.url("/api/v1/auth/whoami"), Some(&token)),
        401,
        "an API delete terminates the session, so the token is unknown"
    );
}

#[test]
fn a_weak_password_is_refused_over_the_api() {
    let server = start(|_| {});
    let admin = login(&server, "admin1", PW_ADMIN);
    let (status, body) = post(
        &server.url("/api/v1/admin/users"),
        Some(&admin),
        serde_json::json!({"username": "weak", "password": "short", "role": "reader"}),
    );
    assert_eq!(status, 400);
    assert!(body.contains("15 characters"), "body: {}", body);
}

// ---------------------------------------------------------------------------
// The repository the server was handed is the one it serves
// ---------------------------------------------------------------------------

#[test]
fn a_repository_route_reads_the_repository_it_was_given() {
    // The test process's working directory is the Lit checkout, not the scratch
    // repository handed to `bind`. Before the commands took an explicit root,
    // `/status` resolved the repository from that working directory, so this
    // request would have reported on the wrong repository — or, run from
    // somewhere without one, failed outright. A regression to that behaviour
    // fails here.
    let server = start_with_repo();

    // Put something in the scratch repository that could not possibly be in the
    // working directory's repository. A 200 alone would not prove much — the
    // Lit checkout is a valid repository too, so the old code path would also
    // have answered 200, just about the wrong thing. The marker is what makes
    // this test able to fail.
    let marker = "only-in-the-scratch-repository.txt";
    std::fs::write(server.repo.join(marker), "marker").unwrap();

    let token = login(&server, "read1", PW_READER);
    let response = ureq::get(&server.url("/api/v1/status"))
        .set("Authorization", &format!("Bearer {}", token))
        .call();

    let body = match response {
        Ok(r) => {
            assert_eq!(r.status(), 200);
            r.into_string().unwrap()
        }
        Err(ureq::Error::Status(code, r)) => panic!(
            "status route failed with {}: {}",
            code,
            r.into_string().unwrap_or_default()
        ),
        Err(e) => panic!("transport error: {}", e),
    };

    assert!(
        body.contains(marker),
        "status reported on the wrong repository — the untracked marker file \
         written into the served repository is absent from the response: {}",
        body
    );
}

#[test]
fn a_reader_still_cannot_write_to_a_real_repository() {
    // The same authorization boundary, now with a repository behind it — so
    // this proves the refusal is the role check and not the command failing for
    // want of a repository.
    let server = start_with_repo();
    let token = login(&server, "read1", PW_READER);
    let (status, _) = post(
        &server.url("/api/v1/commit"),
        Some(&token),
        serde_json::json!({"message": "nope"}),
    );
    assert_eq!(status, 403);
}

// ---------------------------------------------------------------------------
// 03.03.01 / 03.03.02 — audit
// ---------------------------------------------------------------------------

#[test]
fn every_decision_reaches_the_audit_log_attributed() {
    let dir = TempDir::new().unwrap();
    let users_path = dir.path().join("users.json");
    let audit_path = dir.path().join("audit.log");
    {
        let mut store = UserStore::open(&users_path, LockoutPolicy::default()).unwrap();
        store.add_user("admin1", PW_ADMIN, Role::Admin).unwrap();
        store.add_user("read1", PW_READER, Role::Reader).unwrap();
    }

    let mut options = ServerOptions::local(0).unwrap();
    options.bind = "127.0.0.1:0".to_string();
    options.users_path = users_path;
    options.audit_path = Some(audit_path.to_string_lossy().into_owned());

    let bound = bind(options, dir.path().to_path_buf()).unwrap();
    let addr = bound.local_addr().unwrap();
    let shutdown = bound.shutdown_handle();
    let thread = std::thread::spawn(move || {
        let _ = bound.run();
    });
    let base = format!("http://{}", addr);

    // One failure, one success, one refusal on privilege.
    let _ = post(
        &format!("{}/api/v1/auth/login", base),
        None,
        serde_json::json!({"username": "read1", "password": "wrong"}),
    );
    let (_, body) = post(
        &format!("{}/api/v1/auth/login", base),
        None,
        serde_json::json!({"username": "read1", "password": PW_READER}),
    );
    let token = serde_json::from_str::<serde_json::Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = get(&format!("{}/api/v1/admin/users", base), Some(&token));

    shutdown.shutdown();
    let _ = thread.join();

    let log = std::fs::read_to_string(&audit_path).expect("an audit log");

    assert!(log.contains("SERVER_START"));
    assert!(
        log.contains("AUTH_FAILURE"),
        "a failed login must be recorded"
    );
    assert!(log.contains("AUTH_SUCCESS"));
    assert!(
        log.contains("ACCESS_DENIED"),
        "a refusal on privilege must be recorded"
    );
    assert!(log.contains("SERVER_STOP"));

    // 03.03.02: the record names who, from where, and what — not just what.
    assert!(
        log.contains("\"subject\":\"read1\""),
        "records must be attributed to an account, log:\n{}",
        log
    );
    assert!(log.contains("\"source\":\"127.0.0.1\""));
    assert!(log.contains("/api/v1/admin/users"));

    // Every line carries its HMAC, which is what makes tampering detectable.
    for line in log.lines().filter(|l| !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split(" | ").collect();
        assert_eq!(fields.len(), 4, "malformed audit line: {}", line);
        assert_eq!(fields[3].len(), 128, "expected HMAC-SHA-512: {}", line);
        assert!(fields[3].bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

// ---------------------------------------------------------------------------
// 03.13.08 — transmission confidentiality
// ---------------------------------------------------------------------------

#[test]
fn binding_a_routable_address_without_tls_is_refused() {
    let dir = TempDir::new().unwrap();
    let users_path = dir.path().join("users.json");
    {
        let mut store = UserStore::open(&users_path, LockoutPolicy::default()).unwrap();
        store.add_user("admin1", PW_ADMIN, Role::Admin).unwrap();
    }

    let mut options = ServerOptions::local(0).unwrap();
    options.bind = "0.0.0.0:0".to_string();
    options.users_path = users_path.clone();
    options.audit_enabled = false;

    // The refusal happens at bind, so nothing ever listens.
    //
    // `Display` on `LitError` is deliberately sanitized — it says only
    // "Configuration error" — so the detail has to come from
    // `internal_message`, which is the half that never reaches a client.
    let err = match bind(options.clone(), dir.path().to_path_buf()) {
        Ok(_) => panic!("plaintext on a routable address should be refused"),
        Err(e) => e.internal_message().to_string(),
    };
    assert!(
        err.contains("03.13.08"),
        "error should cite the control: {}",
        err
    );

    // And the override is honoured when the operator asks for it explicitly.
    let mut allowed = options;
    allowed.allow_plaintext = true;
    assert!(bind(allowed, dir.path().to_path_buf()).is_ok());
}

#[test]
fn a_server_with_no_accounts_refuses_to_bind() {
    let dir = TempDir::new().unwrap();
    let mut options = ServerOptions::local(0).unwrap();
    options.bind = "127.0.0.1:0".to_string();
    options.users_path = dir.path().join("users.json");
    options.audit_enabled = false;

    match bind(options, dir.path().to_path_buf()) {
        Ok(_) => panic!("a server with no accounts should refuse to start"),
        Err(e) => {
            let msg = e.internal_message();
            assert!(msg.contains("No accounts exist"), "{}", msg);
            // Asserted against `progname` rather than a literal: the message
            // names whichever of the two installed commands the caller
            // invoked, and pinning the spelling here would make this test
            // fail for `lit` users while passing for `ironvcs` ones.
            let expected = format!("{} server user add", ironvcs::progname::get());
            assert!(
                msg.contains(&expected),
                "the refusal should say how to fix it, naming `{}`: {}",
                expected,
                msg
            );
        }
    }
}

/// End-to-end verification (closing `HANDOFF.md` §-2) that a `Reader` account
/// can clone over live HTTP (including `--branch` and `--depth 1`) while being
/// refused when trying to push back to the server.
#[test]
fn a_reader_can_clone_over_http_and_is_refused_on_push() {
    use ironvcs::core::ObjectHash;
    use ironvcs::storage::ObjectStore;
    use std::process::Command;

    let server = start_with_repo();

    // Populate the served repository with 2 commits on `main` and 1 on `feature`
    // using the real binary so we never mutate the test process's cwd.
    let run_in = |dir: &std::path::Path, args: &[&str], token: Option<&str>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ironvcs"));
        cmd.current_dir(dir).args(args);
        if let Some(t) = token {
            cmd.env("IRONVCS_TOKEN", t);
        }
        cmd.output().expect("ironvcs binary should execute")
    };

    std::fs::write(server.repo.join("a.txt"), "first\n").unwrap();
    assert!(run_in(&server.repo, &["add", "a.txt"], None)
        .status
        .success());
    let c1_out = run_in(&server.repo, &["commit", "-m", "first"], None);
    assert!(c1_out.status.success());
    let c1_json: serde_json::Value = serde_json::from_slice(&c1_out.stdout).unwrap();
    let c1_hash = c1_json["hash"].as_str().unwrap().to_string();

    std::fs::write(server.repo.join("b.txt"), "second\n").unwrap();
    assert!(run_in(&server.repo, &["add", "b.txt"], None)
        .status
        .success());
    assert!(run_in(&server.repo, &["commit", "-m", "second"], None)
        .status
        .success());

    assert!(run_in(&server.repo, &["branch", "feature"], None)
        .status
        .success());
    assert!(run_in(&server.repo, &["checkout", "feature"], None)
        .status
        .success());
    std::fs::write(server.repo.join("feat.txt"), "feature\n").unwrap();
    assert!(run_in(&server.repo, &["add", "feat.txt"], None)
        .status
        .success());
    let feat_out = run_in(&server.repo, &["commit", "-m", "feature commit"], None);
    assert!(feat_out.status.success());
    let feat_json: serde_json::Value = serde_json::from_slice(&feat_out.stdout).unwrap();
    let feat_hash = feat_json["hash"].as_str().unwrap().to_string();
    assert!(run_in(&server.repo, &["checkout", "main"], None)
        .status
        .success());

    // Authenticate as the non-admin `read1` (Role::Reader) account.
    let reader_token = login(&server, "read1", PW_READER);

    // Clone over live HTTP as Reader with `--branch feature --depth 1`.
    let client_dir = TempDir::new().unwrap();
    let clone_dest = client_dir.path().join("cloned");
    let clone_out = run_in(
        client_dir.path(),
        &[
            "clone",
            &server.base,
            clone_dest.to_str().unwrap(),
            "--branch",
            "feature",
            "--depth",
            "1",
        ],
        Some(&reader_token),
    );
    assert!(
        clone_out.status.success(),
        "Reader account must be allowed to clone over HTTP; stderr: {}",
        String::from_utf8_lossy(&clone_out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(clone_dest.join("feat.txt")).unwrap(),
        "feature\n"
    );
    assert_eq!(ironvcs::core::read_head(&clone_dest).unwrap(), feat_hash);

    // Shallow `--depth 1` over HTTP did NOT download the root commit `c1`.
    let client_store = ObjectStore::new(&clone_dest);
    assert!(client_store.exists(&ObjectHash::from_hex(feat_hash.clone())));
    assert!(
        !client_store.exists(&ObjectHash::from_hex(c1_hash)),
        "depth=1 HTTP clone must not download older ancestors"
    );

    // Now make a commit locally and try to push back with the Reader token -> MUST be refused!
    std::fs::write(clone_dest.join("rogue.txt"), "nope\n").unwrap();
    assert!(run_in(&clone_dest, &["add", "rogue.txt"], None)
        .status
        .success());
    assert!(run_in(&clone_dest, &["commit", "-m", "reader push"], None)
        .status
        .success());
    let push_out = run_in(
        &clone_dest,
        &["push", "origin", "feature"],
        Some(&reader_token),
    );
    assert!(
        !push_out.status.success(),
        "Reader account must be refused when pushing over HTTP"
    );

    // Server's `feature` ref remains untouched at `feat_hash`.
    assert_eq!(
        ironvcs::core::refs::read_ref(&server.repo, "heads/feature").unwrap(),
        feat_hash
    );
}

#[test]
fn a_machine_token_clones_over_http_caps_role_at_reader_and_honors_live_revocation() {
    use std::process::Command;

    let server = start_with_repo();

    // Seed a commit in the served repository.
    std::fs::write(server.repo.join("hello.txt"), "machine-token\n").unwrap();
    assert!(Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(&server.repo)
        .args(["add", "hello.txt"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(&server.repo)
        .args(["commit", "-m", "seed"])
        .output()
        .unwrap()
        .status
        .success());

    let admin_session = login(&server, "admin1", PW_ADMIN);

    // Refuses minting an `admin`-scoped machine token (least privilege).
    let (bad_status, _) = post(
        &server.url("/api/v1/admin/tokens"),
        Some(&admin_session),
        serde_json::json!({"owner": "admin1", "label": "too-strong", "role": "admin"}),
    );
    assert_eq!(bad_status, 400);

    // Mint a `reader` machine token owned by `admin1`.
    let (status, body) = post(
        &server.url("/api/v1/admin/tokens"),
        Some(&admin_session),
        serde_json::json!({"owner": "admin1", "label": "ci-cloner", "role": "reader"}),
    );
    assert_eq!(status, 201, "create machine token failed: {body}");
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    let machine_token = parsed["token"].as_str().unwrap().to_string();
    let token_id = parsed["record"]["id"].as_str().unwrap().to_string();
    assert!(machine_token.starts_with("ivcs_tok_"));
    assert!(token_id.starts_with("tok-"));

    // Plaintext secret is NOT listed by `/api/v1/admin/tokens`.
    let (list_status, list_body) =
        get_with_body(&server.url("/api/v1/admin/tokens"), Some(&admin_session));
    assert_eq!(list_status, 200);
    assert!(list_body.contains(&token_id));
    assert!(!list_body.contains(&machine_token));

    // `whoami` reports the capped `reader` role and `machine_token` auth_type.
    let (who_status, who_body) =
        get_with_body(&server.url("/api/v1/auth/whoami"), Some(&machine_token));
    assert_eq!(who_status, 200, "whoami failed: {who_body}");
    let who: serde_json::Value = serde_json::from_str(&who_body).unwrap();
    assert_eq!(who["username"], "admin1");
    assert_eq!(who["role"], "reader");
    assert_eq!(who["auth_type"], "machine_token");
    assert_eq!(who["token_id"], token_id);

    // Even though owned by `admin1`, the `reader` token is refused on admin routes (403).
    assert_eq!(
        get(&server.url("/api/v1/admin/users"), Some(&machine_token)),
        403
    );

    // `logout` refuses honestly rather than pretending the machine token was revoked.
    let (logout_status, _) = post(
        &server.url("/api/v1/auth/logout"),
        Some(&machine_token),
        serde_json::json!({}),
    );
    assert_eq!(logout_status, 400);

    // Clone over live HTTP directly with `IRONVCS_TOKEN=<machine_token>` (no password login).
    let client_dir = TempDir::new().unwrap();
    let dest = client_dir.path().join("cloned");
    let clone_out = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(client_dir.path())
        .env("IRONVCS_TOKEN", &machine_token)
        .args(["clone", &server.base, dest.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        clone_out.status.success(),
        "machine token clone failed: {}",
        String::from_utf8_lossy(&clone_out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("hello.txt")).unwrap(),
        "machine-token\n"
    );

    // Revoke from the CLI while the server is running -> takes effect on the next request!
    let rev_out = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .args([
            "server",
            "token",
            "revoke",
            &token_id,
            "--users",
            server.users_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rev_out.status.success(),
        "CLI token revoke failed: {}",
        String::from_utf8_lossy(&rev_out.stderr)
    );

    let (after_revoke, after_body) =
        get_with_body(&server.url("/api/v1/auth/whoami"), Some(&machine_token));
    assert_eq!(
        after_revoke, 401,
        "revoked machine token must be rejected immediately: {after_body}"
    );
}

#[test]
fn a_machine_token_tracks_owner_demotion_and_disable_immediately() {
    use std::process::Command;

    let server = start(|_| {});
    server
        .cli()
        .add_user("ci-bot", "correct horse battery staple", Role::Contributor)
        .unwrap();

    // Mint a `contributor` machine token via the CLI binary.
    let create_out = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .args([
            "server",
            "token",
            "create",
            "ci-bot",
            "--label",
            "builder",
            "--role",
            "contributor",
            "--users",
            server.users_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        create_out.status.success(),
        "CLI token create failed: {}",
        String::from_utf8_lossy(&create_out.stderr)
    );
    let created: serde_json::Value = serde_json::from_slice(&create_out.stdout).unwrap();
    let token = created["token"].as_str().unwrap().to_string();

    let (s1, b1) = get_with_body(&server.url("/api/v1/auth/whoami"), Some(&token));
    assert_eq!(s1, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&b1).unwrap()["role"],
        "contributor"
    );

    // Demoting `ci-bot` to `reader` immediately caps the live machine token to `reader`.
    server.cli().set_role("ci-bot", Role::Reader).unwrap();
    let (s2, b2) = get_with_body(&server.url("/api/v1/auth/whoami"), Some(&token));
    assert_eq!(s2, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&b2).unwrap()["role"],
        "reader"
    );

    // Disabling `ci-bot` immediately blocks the machine token (403).
    server.cli().set_disabled("ci-bot", true).unwrap();
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&token)), 403);
}

#[test]
fn admin_api_supports_disable_enable_role_password_and_unlock_with_session_and_audit_controls() {
    let dir = TempDir::new().unwrap();
    let audit_path = dir.path().join("admin-actions-audit.log");
    let audit_str = audit_path.to_string_lossy().into_owned();

    let server = start(|o| {
        o.audit_path = Some(audit_str.clone());
        o.lockout_policy = LockoutPolicy {
            max_attempts: 3,
            window_secs: 900,
            lockout_secs: 900,
        };
    });

    let admin = login(&server, "admin1", PW_ADMIN);
    let reader = login(&server, "read1", PW_READER);

    // 1. Non-admin sessions are refused on every new admin user route (403).
    assert_eq!(
        get(&server.url("/api/v1/admin/users/read1"), Some(&reader)),
        403
    );
    assert_eq!(
        post_empty(
            &server.url("/api/v1/admin/users/read1/disable"),
            Some(&reader)
        )
        .0,
        403
    );
    assert_eq!(
        post_empty(
            &server.url("/api/v1/admin/users/read1/enable"),
            Some(&reader)
        )
        .0,
        403
    );
    assert_eq!(
        put(
            &server.url("/api/v1/admin/users/read1/role"),
            Some(&reader),
            serde_json::json!({"role": "admin"}),
        )
        .0,
        403
    );
    assert_eq!(
        put(
            &server.url("/api/v1/admin/users/read1/password"),
            Some(&reader),
            serde_json::json!({"password": "attempt to hijack password"}),
        )
        .0,
        403
    );
    assert_eq!(
        post_empty(
            &server.url("/api/v1/admin/users/read1/unlock"),
            Some(&reader)
        )
        .0,
        403
    );

    // 2. Single-user GET returns summary without secret material; unknown user is 404.
    let (s, body) = get_with_body(&server.url("/api/v1/admin/users/read1"), Some(&admin));
    assert_eq!(s, 200, "body: {body}");
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["user"]["username"], "read1");
    assert_eq!(parsed["user"]["role"], "reader");
    assert_eq!(parsed["user"]["disabled"], false);
    assert_eq!(parsed["user"]["locked"], false);
    assert!(!body.contains("verifier") && !body.contains("salt"));
    assert_eq!(
        get(&server.url("/api/v1/admin/users/ghost"), Some(&admin)),
        404
    );

    // 3. Disable terminates open sessions immediately and blocks login; last admin stays protected.
    let (s, body) = post_empty(
        &server.url("/api/v1/admin/users/read1/disable"),
        Some(&admin),
    );
    assert_eq!(s, 200, "disable failed: {body}");
    let dis: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(dis["disabled"], true);
    assert_eq!(dis["sessions_terminated"], 1);
    assert_eq!(
        get(&server.url("/api/v1/auth/whoami"), Some(&reader)),
        401,
        "API disable must terminate the user's open session immediately"
    );
    assert_eq!(
        post(
            &server.url("/api/v1/auth/login"),
            None,
            serde_json::json!({"username": "read1", "password": PW_READER}),
        )
        .0,
        403
    );
    let (last_admin_s, last_admin_body) = post_empty(
        &server.url("/api/v1/admin/users/admin1/disable"),
        Some(&admin),
    );
    assert_eq!(last_admin_s, 400, "body: {last_admin_body}");
    assert!(last_admin_body.contains("only enabled admin"));

    // 4. Enable restores login.
    let (s, body) = post_empty(
        &server.url("/api/v1/admin/users/read1/enable"),
        Some(&admin),
    );
    assert_eq!(s, 200, "enable failed: {body}");
    let reader = login(&server, "read1", PW_READER);
    assert_eq!(get(&server.url("/api/v1/auth/whoami"), Some(&reader)), 200);

    // 5. Role update works via both PUT and POST, updates live session listing and enforcement,
    //    and protects the last enabled admin.
    let (s, body) = put(
        &server.url("/api/v1/admin/users/read1/role"),
        Some(&admin),
        serde_json::json!({"role": "admin"}),
    );
    assert_eq!(s, 200, "role promotion failed: {body}");
    let promoted: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(promoted["role"], "admin");
    assert_eq!(promoted["sessions_updated"], 1);
    assert_eq!(
        get(&server.url("/api/v1/admin/users"), Some(&reader)),
        200,
        "promoted session should immediately hold admin privileges"
    );
    let (sess_s, sess_body) = get_with_body(&server.url("/api/v1/admin/sessions"), Some(&admin));
    assert_eq!(sess_s, 200);
    let sessions_json: serde_json::Value = serde_json::from_str(&sess_body).unwrap();
    let read1_sess = sessions_json["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["username"] == "read1")
        .expect("read1 session should be listed");
    assert_eq!(read1_sess["role"], "admin");

    // Demote back to contributor via POST.
    let (s, body) = post(
        &server.url("/api/v1/admin/users/read1/role"),
        Some(&admin),
        serde_json::json!({"role": "contributor"}),
    );
    assert_eq!(s, 200, "role demotion failed: {body}");
    assert_eq!(
        get(&server.url("/api/v1/admin/users"), Some(&reader)),
        403,
        "demoted session must lose admin privileges immediately"
    );
    let (who_s, who_body) = get_with_body(&server.url("/api/v1/auth/whoami"), Some(&reader));
    assert_eq!(who_s, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&who_body).unwrap()["role"],
        "contributor"
    );
    // Last-admin demotion guard and invalid role rejection.
    assert_eq!(
        put(
            &server.url("/api/v1/admin/users/admin1/role"),
            Some(&admin),
            serde_json::json!({"role": "reader"}),
        )
        .0,
        400
    );
    assert_eq!(
        put(
            &server.url("/api/v1/admin/users/read1/role"),
            Some(&admin),
            serde_json::json!({"role": "superuser"}),
        )
        .0,
        400
    );
    assert_eq!(
        put(
            &server.url("/api/v1/admin/users/read1/role"),
            Some(&admin),
            serde_json::json!({}),
        )
        .0,
        400
    );

    // 6. Password rotation enforces policy, terminates open sessions, and never logs the secret.
    let (weak_s, weak_body) = put(
        &server.url("/api/v1/admin/users/read1/password"),
        Some(&admin),
        serde_json::json!({"password": "too short"}),
    );
    assert_eq!(weak_s, 400, "weak password body: {weak_body}");
    assert!(weak_body.contains("15 characters"));
    assert_eq!(
        get(&server.url("/api/v1/auth/whoami"), Some(&reader)),
        200,
        "failed password change must not drop existing sessions"
    );

    let new_password = "a brand new very strong passphrase";
    let (pw_s, pw_body) = post(
        &server.url("/api/v1/admin/users/read1/password"),
        Some(&admin),
        serde_json::json!({"password": new_password}),
    );
    assert_eq!(pw_s, 200, "password update failed: {pw_body}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&pw_body).unwrap()["sessions_terminated"],
        1
    );
    assert_eq!(
        get(&server.url("/api/v1/auth/whoami"), Some(&reader)),
        401,
        "password rotation must invalidate sessions minted under the old password"
    );
    assert_eq!(
        post(
            &server.url("/api/v1/auth/login"),
            None,
            serde_json::json!({"username": "read1", "password": PW_READER}),
        )
        .0,
        401
    );
    let _fresh = login(&server, "read1", new_password);

    // 7. Lockout + API unlock.
    for _ in 0..3 {
        let _ = post(
            &server.url("/api/v1/auth/login"),
            None,
            serde_json::json!({"username": "read1", "password": "wrong password attempt"}),
        );
    }
    assert_eq!(
        post(
            &server.url("/api/v1/auth/login"),
            None,
            serde_json::json!({"username": "read1", "password": new_password}),
        )
        .0,
        423
    );
    let (_, locked_body) = get_with_body(&server.url("/api/v1/admin/users/read1"), Some(&admin));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&locked_body).unwrap()["user"]["locked"],
        true
    );

    let (unlock_s, unlock_body) = post_empty(
        &server.url("/api/v1/admin/users/read1/unlock"),
        Some(&admin),
    );
    assert_eq!(unlock_s, 200, "unlock failed: {unlock_body}");
    let _unlocked_session = login(&server, "read1", new_password);

    // 8. Unknown actions, extra path segments, and unknown accounts return clean errors.
    assert_eq!(
        post_empty(&server.url("/api/v1/admin/users/read1/bogus"), Some(&admin)).0,
        404
    );
    assert_eq!(
        post_empty(
            &server.url("/api/v1/admin/users/read1/disable/extra"),
            Some(&admin)
        )
        .0,
        404
    );
    assert_eq!(
        post_empty(
            &server.url("/api/v1/admin/users/ghost/disable"),
            Some(&admin)
        )
        .0,
        400
    );

    // 9. Every administrative change reached the audit log attributed to `admin1`,
    //    and the plaintext password NEVER appeared in the audit log.
    drop(server);
    let log = std::fs::read_to_string(&audit_path).expect("audit log should exist");
    for expected in [
        "disable user=read1 sessions_terminated=1",
        "enable user=read1",
        "role user=read1 role=admin",
        "role user=read1 role=contributor",
        "password user=read1 sessions_terminated=1",
        "unlock user=read1",
    ] {
        assert!(
            log.contains(expected),
            "expected audit entry `{}` in log:\n{}",
            expected,
            log
        );
    }
    assert!(
        !log.contains(new_password),
        "plaintext password MUST NEVER reach the audit log:\n{}",
        log
    );
}
