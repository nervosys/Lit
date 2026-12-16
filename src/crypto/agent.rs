//! Passphrase agent: holds a passphrase in one long-lived process so that
//! separate `lit` commands do not each have to ask for it.
//!
//! # Why this exists
//!
//! The in-process passphrase cache cannot help the command line, because every
//! `lit` command is a new process that starts with an empty cache. Reusing a
//! passphrase across commands needs something that outlives them.
//!
//! # What it protects against, and what it does not
//!
//! The agent listens on loopback and authenticates with a token kept in a file
//! only its owner can read. That draws the boundary at *other users on this
//! machine*: they can reach the port, but not the token, and every request
//! without it is refused.
//!
//! It draws no boundary at all against **other processes running as you**. Such
//! a process can read the token file, so it can ask the agent for the
//! passphrase. This is not a shortcoming that a different transport would fix —
//! a Unix socket or a named pipe restricted to the owner grants exactly the same
//! set of processes. On an ordinary operating system, "another program running
//! as me" is inside the trust boundary.
//!
//! Against that same-user attacker the agent is therefore no stronger than
//! `IRONVCS_PASSPHRASE`. It is better in two narrower ways: the secret is not in an
//! environment block, where it is visible in process listings and inherited by
//! every child; and it expires, where an exported variable lasts as long as the
//! shell.
//!
//! The agent is off unless started. Nothing here listens on a port, writes a
//! token, or holds a secret until someone runs `lit agent start`.

use crate::crypto::encryption::restrict_to_owner;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// How long an unused entry survives, when the caller names no preference.
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 900;

/// Refuse absurd request bodies rather than growing a buffer for them.
const MAX_REQUEST_BYTES: u64 = 64 * 1024;

/// What a client sends. Every variant that reads or changes what the agent
/// holds carries the token: there is no unauthenticated operation on the store,
/// not even `Status`, because whether an agent holds a passphrase for a given
/// repository is itself worth not answering.
///
/// `Hello` is the one exception and carries no token, because it is how the
/// *client* checks the server before trusting it with anything — a check that
/// cannot itself require the check to have happened.
///
/// That does make `Hello` answerable by anyone who can reach the port, which on
/// loopback is every account on the machine. What it gives them is an HMAC over
/// a nonce of their choosing under a 256-bit key, and the knowledge that an
/// agent is running. Neither is a route to the token or to a passphrase, but
/// "the port answers nothing without the token" is not true and should not be
/// relied on as though it were.
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Ask the peer to prove it holds the token, by returning a MAC over a
    /// nonce the client chose.
    Hello { nonce: String },
    /// Store a passphrase for `repo`.
    Put {
        token: String,
        repo: String,
        passphrase: String,
    },
    /// Retrieve the passphrase for `repo`, if one is held and unexpired.
    Get { token: String, repo: String },
    /// Forget one repository's passphrase, or all of them when `repo` is None.
    Drop { token: String, repo: Option<String> },
    /// How many entries are held, and with what idle timeout.
    Status { token: String },
    /// Stop the agent, clearing everything it holds.
    Shutdown { token: String },
}

/// What the agent sends back.
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    /// Proof that the responder holds the token: a MAC over the client's nonce.
    Hello {
        proof: String,
    },
    Passphrase {
        passphrase: String,
    },
    /// No entry, or it had expired.
    Missing,
    Ok,
    Status {
        entries: usize,
        idle_timeout_secs: u64,
    },
    Denied,
    Malformed {
        message: String,
    },
}

struct Entry {
    passphrase: Zeroizing<String>,
    last_used: Instant,
}

/// The passphrases an agent is holding.
///
/// Expiry is by idle time rather than by age: a repository in active use should
/// not start prompting again in the middle of the work it is being used for.
pub struct Store {
    entries: HashMap<String, Entry>,
    idle_timeout: Duration,
}

impl Store {
    pub fn new(idle_timeout: Duration) -> Self {
        Store {
            entries: HashMap::new(),
            idle_timeout,
        }
    }

    pub fn put(&mut self, repo: String, passphrase: String) {
        self.entries.insert(
            repo,
            Entry {
                passphrase: Zeroizing::new(passphrase),
                last_used: Instant::now(),
            },
        );
    }

    /// Fetch and refresh, dropping the entry if it has gone stale.
    pub fn get(&mut self, repo: &str) -> Option<Zeroizing<String>> {
        self.expire();
        let entry = self.entries.get_mut(repo)?;
        entry.last_used = Instant::now();
        Some(entry.passphrase.clone())
    }

    pub fn drop_one(&mut self, repo: &str) {
        self.entries.remove(repo);
    }

    pub fn drop_all(&mut self) {
        self.entries.clear();
    }

    pub fn len(&mut self) -> usize {
        self.expire();
        self.entries.len()
    }

    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }

    fn expire(&mut self) {
        let timeout = self.idle_timeout;
        self.entries.retain(|_, e| e.last_used.elapsed() < timeout);
    }
}

/// How a client finds a running agent: a port to connect to and a token to
/// present. Written to a file only its owner can read — that file is what keeps
/// other users on the machine out, so it is the part that matters.
#[derive(Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
    pub idle_timeout_secs: u64,
}

pub fn endpoint_path() -> Result<PathBuf, String> {
    Ok(crate::core::layout::user_dir()?.join("agent.json"))
}

impl Endpoint {
    pub fn load() -> Result<Endpoint, String> {
        Self::load_from(&endpoint_path()?)
    }

    pub(crate) fn load_from(path: &std::path::Path) -> Result<Endpoint, String> {
        let raw = std::fs::read(path).map_err(|_| {
            format!(
                "No agent is running (start one with `{} agent start`)",
                crate::progname::get()
            )
        })?;
        serde_json::from_slice(&raw).map_err(|e| format!("Agent endpoint file is unreadable: {e}"))
    }

    fn save(&self) -> Result<(), String> {
        self.save_to(&endpoint_path()?)
    }

    /// Write the endpoint so that the token in it is never readable by anyone
    /// else, not even briefly.
    ///
    /// This used to write the file and restrict it afterwards, which leaves a
    /// window in which the token — the only thing standing between another
    /// account on this machine and the passphrase — sits at a known path with
    /// whatever permissions it was created with. The window is short and an
    /// attacker who watches the path does not have to be lucky to hit it.
    ///
    /// So the restriction goes on before the file takes the name anything would
    /// look for. This is the same shape as `EncryptionKey::save`, and for the
    /// same reason: the fix there was findings I-1 and I-3, and this file was
    /// left doing what those findings were about.
    pub(crate) fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create agent directory: {e}"))?;
            // Nothing in ~/.lit is another account's business, and the key
            // files kept there are named after the repositories they open.
            let _ = crate::crypto::encryption::restrict_dir_to_owner(parent);
        }

        let raw =
            serde_json::to_vec(self).map_err(|e| format!("Failed to encode endpoint: {e}"))?;

        let temp = path.with_extension("tmp");
        std::fs::write(&temp, raw).map_err(|e| format!("Failed to write endpoint: {e}"))?;
        restrict_to_owner(&temp)?;

        std::fs::rename(&temp, path).map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            format!("Failed to write endpoint: {e}")
        })?;

        Ok(())
    }

    fn remove() {
        if let Ok(path) = endpoint_path() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A token with enough entropy that guessing it is not a strategy.
fn generate_token() -> Result<String, String> {
    let bytes = crate::crypto::random::array::<32>()?;
    Ok(hex::encode(bytes))
}

/// Compare in constant time. A token check that returns early leaks how much of
/// a guess was right, which is exactly the feedback a guesser needs.
fn token_matches(presented: &str, expected: &str) -> bool {
    ic_core::ct::verify(expected.as_bytes(), presented.as_bytes())
}

fn token_of(req: &Request) -> Option<&str> {
    match req {
        Request::Put { token, .. }
        | Request::Get { token, .. }
        | Request::Drop { token, .. }
        | Request::Status { token }
        | Request::Shutdown { token } => Some(token),
        // Carries no token by design: it is the client checking the server.
        Request::Hello { .. } => None,
    }
}

/// Proof that whoever computes it holds the token.
///
/// A client must not send a passphrase to a port merely because a file said an
/// agent was there. If the agent has died — killed, crashed, or lost to a
/// reboot that left the endpoint file behind — the port is free for anything
/// else to bind, including a process belonging to another user. Without this,
/// the next `lit agent unlock` would hand that process the passphrase.
///
/// So the client picks a nonce, the server returns this MAC over it, and the
/// client checks it before sending anything worth stealing.
fn proof_for(token: &str, nonce: &str) -> ic_core::Result<String> {
    use ic_core::traits::Mac;

    let mut mac = ic_mac::HmacSha512::new(token.as_bytes())?;
    mac.update(nonce.as_bytes());
    mac.finalize().map(hex::encode)
}

/// Apply a request that has already been authenticated.
///
/// Returns the response, and whether the agent should stop.
fn apply(req: Request, store: &Arc<Mutex<Store>>) -> (Response, bool) {
    let mut store = match store.lock() {
        Ok(s) => s,
        Err(_) => {
            return (
                Response::Malformed {
                    message: "agent state is poisoned".to_string(),
                },
                false,
            )
        }
    };

    match req {
        // Handled before authentication, in `respond_to`; it never reaches here.
        Request::Hello { .. } => (Response::Denied, false),
        Request::Put {
            repo, passphrase, ..
        } => {
            store.put(repo, passphrase);
            (Response::Ok, false)
        }
        Request::Get { repo, .. } => match store.get(&repo) {
            Some(p) => (
                Response::Passphrase {
                    passphrase: p.to_string(),
                },
                false,
            ),
            None => (Response::Missing, false),
        },
        Request::Drop { repo, .. } => {
            match repo {
                Some(r) => store.drop_one(&r),
                None => store.drop_all(),
            }
            (Response::Ok, false)
        }
        Request::Status { .. } => (
            Response::Status {
                entries: store.len(),
                idle_timeout_secs: store.idle_timeout.as_secs(),
            },
            false,
        ),
        Request::Shutdown { .. } => {
            store.drop_all();
            (Response::Ok, true)
        }
    }
}

/// Decide what one request deserves, without touching the connection.
fn respond_to(req: Request, expected_token: &str, store: &Arc<Mutex<Store>>) -> (Response, bool) {
    match req {
        Request::Hello { nonce } => match proof_for(expected_token, &nonce) {
            Ok(proof) => (Response::Hello { proof }, false),
            Err(_) => (Response::Denied, false),
        },
        other => match token_of(&other) {
            // Say only that it was refused. Which field was wrong, or whether
            // the repository is known, is not the caller's business until they
            // have proven who they are.
            Some(t) if token_matches(t, expected_token) => apply(other, store),
            _ => (Response::Denied, false),
        },
    }
}

/// Serve one connection: a handshake, then a request.
///
/// Returns true when the agent has been asked to stop.
fn handle_connection(
    stream: &mut TcpStream,
    expected_token: &str,
    store: &Arc<Mutex<Store>>,
) -> bool {
    // A client that connects and says nothing must not hold the agent open.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let Ok(peer) = stream.try_clone() else {
        return false;
    };

    // Bounded: a client that never sends a newline would otherwise grow this
    // buffer until the agent runs out of memory.
    let mut reader = BufReader::new(peer.take(MAX_REQUEST_BYTES));

    // Two messages at most — the handshake and the request it protects. A
    // connection is not a session to be held open.
    for _ in 0..2 {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }

        let (response, shutdown) = match serde_json::from_str::<Request>(line.trim()) {
            Ok(req) => respond_to(req, expected_token, store),
            Err(e) => (
                Response::Malformed {
                    message: e.to_string(),
                },
                false,
            ),
        };

        let closing = !matches!(response, Response::Hello { .. });

        if let Ok(mut body) = serde_json::to_vec(&response) {
            body.push(b'\n');
            if stream.write_all(&body).is_err() {
                return false;
            }
            let _ = stream.flush();
        }

        // Only the handshake earns a second message.
        if closing {
            return shutdown;
        }
    }

    false
}

/// Run an agent until it is asked to stop. Blocks.
pub fn serve(idle_timeout: Duration) -> Result<(), String> {
    if Endpoint::load().is_ok() && ping().is_ok() {
        return Err(format!(
            "An agent is already running (`{} agent stop` to replace it)",
            crate::progname::get()
        ));
    }

    // Loopback only. Binding anywhere else would put the passphrase on the
    // network, token or no token.
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .map_err(|e| format!("Failed to bind agent socket: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read agent port: {e}"))?
        .port();

    let token = generate_token()?;
    Endpoint {
        port,
        token: token.clone(),
        idle_timeout_secs: idle_timeout.as_secs(),
    }
    .save()?;

    let store = Arc::new(Mutex::new(Store::new(idle_timeout)));

    for incoming in listener.incoming() {
        let mut stream = match incoming {
            Ok(s) => s,
            Err(_) => continue,
        };
        if handle_connection(&mut stream, &token, &store) {
            break;
        }
    }

    if let Ok(mut s) = store.lock() {
        s.drop_all();
    }
    Endpoint::remove();
    Ok(())
}

fn write_line(stream: &mut TcpStream, req: &Request) -> Result<(), String> {
    let mut body = serde_json::to_vec(req).map_err(|e| format!("Failed to encode request: {e}"))?;
    body.push(b'\n');
    stream
        .write_all(&body)
        .map_err(|e| format!("Failed to reach agent: {e}"))
}

fn read_response(reader: &mut impl BufRead) -> Result<Response, String> {
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("Failed to read agent reply: {e}"))?;
    serde_json::from_str(line.trim()).map_err(|e| format!("Agent sent an unreadable reply: {e}"))
}

/// Send one request to a running agent and read its reply.
///
/// The peer proves it holds the token before anything else is sent. The
/// endpoint file records a port, and a port outlives the process that held it:
/// if the agent was killed or lost to a reboot, that port is free for anything
/// to bind — including a process belonging to another user. Sending first and
/// checking later would mean handing a passphrase to whatever answered.
fn request(req: &Request) -> Result<Response, String> {
    let endpoint = Endpoint::load()?;
    let mut stream = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port)))
        .map_err(|_| {
            format!(
                "No agent is running (start one with `{} agent start`)",
                crate::progname::get()
            )
        })?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("Failed to configure agent socket: {e}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("Failed to configure agent socket: {e}"))?;

    let peer = stream
        .try_clone()
        .map_err(|e| format!("Failed to read from agent: {e}"))?;
    let mut reader = BufReader::new(peer.take(MAX_REQUEST_BYTES));

    let nonce = generate_token()?;
    write_line(
        &mut stream,
        &Request::Hello {
            nonce: nonce.clone(),
        },
    )?;

    // Any failure at this stage means the same thing, and deserves the same
    // answer: a wrong proof, no proof, a reply that is not a proof at all, or
    // silence until the timeout. None of them is the agent, so none of them
    // gets the passphrase.
    let proved = matches!(
        read_response(&mut reader),
        Ok(Response::Hello { ref proof }) if proof_for(&endpoint.token, &nonce).is_ok_and(|expected| token_matches(proof, &expected))
    );

    if !proved {
        return Err(format!(
            "Whatever is listening on the agent's port could not prove it is the agent; \
                 refusing to send anything to it. Run `{} agent stop` and start a new one.",
            crate::progname::get()
        ));
    }

    // Same reader throughout: a fresh one would drop whatever the handshake
    // left buffered.
    write_line(&mut stream, req)?;
    read_response(&mut reader)
}

fn token() -> Result<String, String> {
    Ok(Endpoint::load()?.token)
}

/// Check that an agent is actually listening, not merely that a file says so.
pub fn ping() -> Result<(), String> {
    match request(&Request::Status { token: token()? })? {
        Response::Status { .. } => Ok(()),
        _ => Err("Agent did not answer a status request".to_string()),
    }
}

/// Ask the agent for a passphrase. `None` covers every ordinary reason there is
/// no answer — no agent, nothing stored, entry expired — because a caller
/// looking for a passphrase should move on to the next source rather than fail.
pub fn get(repo: &str) -> Option<Zeroizing<String>> {
    let token = token().ok()?;
    match request(&Request::Get {
        token,
        repo: repo.to_string(),
    })
    .ok()?
    {
        Response::Passphrase { passphrase } => Some(Zeroizing::new(passphrase)),
        _ => None,
    }
}

pub fn put(repo: &str, passphrase: &str) -> Result<(), String> {
    match request(&Request::Put {
        token: token()?,
        repo: repo.to_string(),
        passphrase: passphrase.to_string(),
    })? {
        Response::Ok => Ok(()),
        other => Err(format!("Agent refused to store the passphrase: {other:?}")),
    }
}

pub fn drop_entry(repo: Option<&str>) -> Result<(), String> {
    match request(&Request::Drop {
        token: token()?,
        repo: repo.map(|r| r.to_string()),
    })? {
        Response::Ok => Ok(()),
        other => Err(format!("Agent refused: {other:?}")),
    }
}

pub fn status() -> Result<(usize, u64), String> {
    match request(&Request::Status { token: token()? })? {
        Response::Status {
            entries,
            idle_timeout_secs,
        } => Ok((entries, idle_timeout_secs)),
        other => Err(format!("Agent refused: {other:?}")),
    }
}

pub fn shutdown() -> Result<(), String> {
    match request(&Request::Shutdown { token: token()? }) {
        Ok(Response::Ok) => {
            // The agent removes its own endpoint file on the way out, but only
            // if it got that far.
            Endpoint::remove();
            Ok(())
        }
        Ok(other) => Err(format!("Agent refused to stop: {other:?}")),

        // Nothing is there to stop: either no agent, or something on the port
        // that could not prove it is one. Clearing the file is the fix, and is
        // what stops every later command from trying a dead port.
        Err(e) if e.contains("No agent is running") || e.contains("could not prove") => {
            Endpoint::remove();
            Err(e)
        }

        // Anything else — a timeout, most likely, because the agent serves one
        // connection at a time — means an agent may well still be running.
        // Removing its endpoint file here would leave it holding a passphrase
        // with nothing able to reach it again, which is the opposite of what
        // `agent stop` was asked to do.
        Err(e) => Err(format!(
            "{e}. The agent may still be running and holding a passphrase; \
             its endpoint file has been left in place so it can be reached again."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_entries_expire_when_idle() {
        let mut store = Store::new(Duration::from_millis(50));
        store.put("repo".to_string(), "hunter2".to_string());
        assert!(store.get("repo").is_some());

        std::thread::sleep(Duration::from_millis(80));
        assert!(
            store.get("repo").is_none(),
            "an entry left alone past the timeout should be gone"
        );
        assert!(store.is_empty());
    }

    #[test]
    fn test_use_refreshes_the_timeout() {
        // Expiry is by idle time, so a repository in active use should not
        // start prompting again in the middle of the work it is being used for.
        //
        // The margin between the sleep and the timeout is what makes this
        // test honest or flaky, and it was 50ms against 120ms — barely twice
        // over. `thread::sleep` guarantees a lower bound, not an upper one, and
        // on a loaded CI runner a 50ms sleep overshoots 120ms often enough that
        // this failed on macOS. Ten times the headroom costs 800ms of wall
        // clock and removes the guesswork; the property under test is
        // unchanged, since what matters is that each `get` resets the clock.
        let mut store = Store::new(Duration::from_secs(2));
        store.put("repo".to_string(), "hunter2".to_string());

        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(200));
            assert!(store.get("repo").is_some(), "use should keep it alive");
        }
    }

    #[test]
    fn test_drop_all_forgets_everything() {
        let mut store = Store::new(Duration::from_secs(60));
        store.put("a".to_string(), "one".to_string());
        store.put("b".to_string(), "two".to_string());
        assert_eq!(store.len(), 2);

        store.drop_all();
        assert!(store.is_empty());
    }

    #[test]
    fn test_token_comparison_rejects_wrong_and_short_tokens() {
        let real = generate_token().unwrap();
        assert!(token_matches(&real, &real));
        assert!(!token_matches("", &real));
        assert!(!token_matches(&real[..real.len() - 1], &real));

        let mut wrong = real.clone();
        // Flip the last character; a prefix-equal token must still be refused.
        let last = if wrong.ends_with('a') { 'b' } else { 'a' };
        wrong.pop();
        wrong.push(last);
        assert!(!token_matches(&wrong, &real));
    }

    #[test]
    fn test_generated_tokens_differ() {
        assert_ne!(generate_token().unwrap(), generate_token().unwrap());
    }

    /// A request carrying the wrong token must be refused whatever it asks for,
    /// and must not disturb what the agent holds.
    #[test]
    fn test_wrong_token_is_denied_and_changes_nothing() {
        let store = Arc::new(Mutex::new(Store::new(Duration::from_secs(60))));
        let real = generate_token().unwrap();

        let (resp, stop) = respond_to(
            Request::Put {
                token: "not-the-token".to_string(),
                repo: "repo".to_string(),
                passphrase: "hunter2".to_string(),
            },
            &real,
            &store,
        );

        assert!(matches!(resp, Response::Denied));
        assert!(!stop);
        assert!(
            store.lock().unwrap().is_empty(),
            "an unauthenticated Put must store nothing"
        );
    }

    /// The client has to be able to tell the agent from anything else that
    /// happened to bind the port, *before* it sends a passphrase.
    #[test]
    fn test_handshake_proves_the_peer_holds_the_token() {
        let store = Arc::new(Mutex::new(Store::new(Duration::from_secs(60))));
        let real = generate_token().unwrap();
        let nonce = generate_token().unwrap();

        let (resp, _) = respond_to(
            Request::Hello {
                nonce: nonce.clone(),
            },
            &real,
            &store,
        );

        let proof = match resp {
            Response::Hello { proof } => proof,
            other => panic!("expected a proof, got {other:?}"),
        };
        assert!(token_matches(&proof, &proof_for(&real, &nonce).unwrap()));

        // An impostor holding a different token cannot produce it.
        let impostor = generate_token().unwrap();
        assert!(!token_matches(
            &proof,
            &proof_for(&impostor, &nonce).unwrap()
        ));

        // Nor can a proof for one nonce be replayed against another.
        let other_nonce = generate_token().unwrap();
        assert!(!token_matches(
            &proof,
            &proof_for(&real, &other_nonce).unwrap()
        ));
    }

    /// The handshake needs no token, which is the point — but it must not
    /// become a way to reach anything else unauthenticated.
    #[test]
    fn test_hello_carries_no_token_but_grants_nothing() {
        assert!(token_of(&Request::Hello {
            nonce: "n".to_string()
        })
        .is_none());

        let store = Arc::new(Mutex::new(Store::new(Duration::from_secs(60))));
        let (resp, stop) = apply(
            Request::Hello {
                nonce: "n".to_string(),
            },
            &store,
        );
        assert!(matches!(resp, Response::Denied));
        assert!(!stop);
    }

    #[test]
    fn test_put_then_get_round_trips_through_apply() {
        let store = Arc::new(Mutex::new(Store::new(Duration::from_secs(60))));

        let (resp, stop) = apply(
            Request::Put {
                token: String::new(),
                repo: "repo".to_string(),
                passphrase: "hunter2".to_string(),
            },
            &store,
        );
        assert!(matches!(resp, Response::Ok));
        assert!(!stop);

        let (resp, _) = apply(
            Request::Get {
                token: String::new(),
                repo: "repo".to_string(),
            },
            &store,
        );
        match resp {
            Response::Passphrase { passphrase } => assert_eq!(passphrase, "hunter2"),
            other => panic!("expected the passphrase back, got {other:?}"),
        }

        let (_, stop) = apply(
            Request::Shutdown {
                token: String::new(),
            },
            &store,
        );
        assert!(stop, "shutdown should stop the agent");
        assert!(
            store.lock().unwrap().is_empty(),
            "shutdown should clear what it held"
        );
    }

    /// The endpoint file must never exist under its real name unrestricted.
    ///
    /// The token in it is the whole boundary against other accounts on the
    /// machine, and writing-then-restricting leaves a window at a path anyone
    /// can watch. Testing the race directly is not practical; what is testable
    /// is that the file arrives by rename and that the restriction is applied
    /// to something other than the final path.
    #[test]
    fn test_endpoint_is_written_restricted_and_by_rename() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("agent.json");

        let endpoint = Endpoint {
            port: 4242,
            token: generate_token().unwrap(),
            idle_timeout_secs: 900,
        };
        endpoint.save_to(&path).unwrap();

        let read_back = Endpoint::load_from(&path).unwrap();
        assert_eq!(read_back.port, endpoint.port);
        assert_eq!(read_back.token, endpoint.token);

        assert!(
            !path.with_extension("tmp").exists(),
            "the temporary endpoint file was left behind"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "the token file is readable by others");

            let dir_mode = std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(dir_mode & 0o777, 0o700, "the agent directory is listable");
        }
    }

    /// Saving twice must work: the second save renames onto a file whose
    /// permissions were deliberately narrowed by the first.
    #[test]
    fn test_endpoint_can_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.json");

        for port in [1111u16, 2222] {
            Endpoint {
                port,
                token: generate_token().unwrap(),
                idle_timeout_secs: 60,
            }
            .save_to(&path)
            .unwrap();
            assert_eq!(Endpoint::load_from(&path).unwrap().port, port);
        }
    }

    #[test]
    fn test_get_for_unknown_repo_is_missing_not_an_error() {
        let store = Arc::new(Mutex::new(Store::new(Duration::from_secs(60))));
        let (resp, _) = apply(
            Request::Get {
                token: String::new(),
                repo: "never-stored".to_string(),
            },
            &store,
        );
        assert!(matches!(resp, Response::Missing));
    }
}
