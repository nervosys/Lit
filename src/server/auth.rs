//! Server accounts, roles and account lockout.
//!
//! `lit serve` historically accepted a single shared bearer token, which cannot
//! identify *who* acted. Attribution is the foundation every other control here
//! rests on: an audit record naming "the token" satisfies nothing. This module
//! gives the server real accounts.
//!
//! NIST SP 800-171r3 requirements implemented here:
//!
//! - `03.01.01` account management — create, enable, disable, remove accounts
//! - `03.01.02` access enforcement — role-gated authorization decisions
//! - `03.01.05` least privilege — four roles, lowest sufficient by default
//! - `03.05.01` user identification and authentication — unique named accounts
//! - `03.05.07` password management — length policy, salted PBKDF2 storage
//! - `03.05.08` unsuccessful logon attempts — windowed lockout
//!
//! Passwords are stored as PBKDF2-HMAC-SHA512 (NIST SP 800-132) at the same
//! 600,000 iterations the repository key derivation uses. The store never holds
//! a plaintext password, and comparison is constant-time.

use crate::crypto::encryption::{allow_replacement, restrict_to_owner};
use ic_mac::HmacSha512;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use zeroize::Zeroizing;

/// PBKDF2 iterations, matching `crypto::encryption` (NIST SP 800-132).
const PBKDF2_ITERATIONS: u32 = 600_000;

/// Salt size in bytes (128 bits).
const SALT_SIZE: usize = 16;

/// Derived password verifier size in bytes (512 bits).
const VERIFIER_SIZE: usize = 64;

/// Minimum password length. 800-171r3 leaves the value to the organization;
/// this is SP 800-63B's memorized-secret guidance for a human-chosen password.
pub const MIN_PASSWORD_LEN: usize = 15;

/// Upper bound, so that a pathological input cannot turn PBKDF2 into a DoS.
pub const MAX_PASSWORD_LEN: usize = 256;

/// What a caller is trying to do, independent of which route expresses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Read repository state: status, log, diff, show, search.
    Read,
    /// Mutate repository state: add, commit, merge, branch, checkout.
    Write,
    /// Administer the server itself: accounts, sessions, audit.
    Administer,
}

/// Server roles, ordered least to most privileged.
///
/// Least privilege (`03.01.05`) is expressed by giving each account the lowest
/// role that lets it do its job; `Reader` is the default for new accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// May read repository state. Cannot mutate anything.
    Reader,
    /// May read and commit.
    Contributor,
    /// May read, commit, and perform history-altering operations.
    Maintainer,
    /// Full control, including account and session administration.
    Admin,
}

impl Role {
    /// Whether this role carries `permission`.
    pub fn grants(&self, permission: Permission) -> bool {
        match permission {
            Permission::Read => true,
            Permission::Write => *self >= Role::Contributor,
            Permission::Administer => *self == Role::Admin,
        }
    }

    /// Parse a role name, for CLI and config surfaces.
    pub fn parse(s: &str) -> Result<Role, String> {
        match s.to_ascii_lowercase().as_str() {
            "reader" => Ok(Role::Reader),
            "contributor" => Ok(Role::Contributor),
            "maintainer" => Ok(Role::Maintainer),
            "admin" => Ok(Role::Admin),
            other => Err(format!(
                "Unknown role '{}' (expected reader, contributor, maintainer, or admin)",
                other
            )),
        }
    }

    /// The wire/CLI name of this role.
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Contributor => "contributor",
            Role::Maintainer => "maintainer",
            Role::Admin => "admin",
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Lockout policy for consecutive failed authentications (`03.05.08`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LockoutPolicy {
    /// Consecutive failures tolerated before the account locks.
    pub max_attempts: u32,
    /// Window, in seconds, over which failures are counted as consecutive.
    pub window_secs: i64,
    /// How long, in seconds, the account stays locked. Zero means until an
    /// administrator unlocks it, which is the stricter reading of the control.
    pub lockout_secs: i64,
}

impl Default for LockoutPolicy {
    fn default() -> Self {
        LockoutPolicy {
            max_attempts: 5,
            window_secs: 900,
            lockout_secs: 900,
        }
    }
}

/// A stored account. The password verifier and its salt are hex-encoded so the
/// file stays readable to an administrator auditing it by eye.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub username: String,
    pub role: Role,
    /// Hex-encoded PBKDF2 salt.
    salt: String,
    /// Hex-encoded PBKDF2-HMAC-SHA512 output.
    verifier: String,
    iterations: u32,
    #[serde(default)]
    pub disabled: bool,
    pub created: String,
    #[serde(default)]
    pub last_login: Option<String>,
    #[serde(default)]
    failed_attempts: u32,
    /// RFC 3339 instant of the first failure in the current window.
    #[serde(default)]
    first_failure: Option<String>,
    /// RFC 3339 instant until which authentication is refused.
    #[serde(default)]
    locked_until: Option<String>,
}

impl User {
    /// Whether the account is locked as of `now`.
    fn is_locked(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        let until = self.locked_until.as_ref()?;
        let parsed = chrono::DateTime::parse_from_rfc3339(until).ok()?;
        let until_utc = parsed.with_timezone(&chrono::Utc);
        // A zero-duration policy stores a sentinel far in the future, so this
        // comparison covers "locked until an administrator intervenes" too.
        if until_utc > now {
            Some(until_utc)
        } else {
            None
        }
    }
}

/// The outcome of an authentication attempt. Callers audit every variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthOutcome {
    /// Credentials verified; the account carries this role.
    Success { username: String, role: Role },
    /// No such account, or the wrong password. Deliberately indistinguishable.
    InvalidCredentials,
    /// Account locked by the lockout policy.
    Locked { until: String },
    /// Account exists but has been disabled by an administrator.
    Disabled,
}

/// A view of an account with no secret material, for listing over the API.
#[derive(Debug, Clone, Serialize)]
pub struct UserSummary {
    pub username: String,
    pub role: Role,
    pub disabled: bool,
    pub created: String,
    pub last_login: Option<String>,
    pub locked: bool,
}

/// The account database, persisted as JSON with owner-only permissions.
pub struct UserStore {
    path: PathBuf,
    users: HashMap<String, User>,
    policy: LockoutPolicy,
    /// The file's modification time and length as this instance last saw them.
    /// `None` when the file does not exist yet. See [`UserStore::refresh`].
    stamp: Option<(SystemTime, u64)>,
}

#[derive(Serialize, Deserialize, Default)]
struct StoreFile {
    #[serde(default)]
    users: Vec<User>,
}

/// The file's modification time and length, or `None` if it is absent.
///
/// Length is carried alongside the timestamp because filesystem timestamp
/// granularity is coarse enough — a second or worse on some filesystems — that
/// two edits within one tick would otherwise look identical.
fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Why an administrative change was refused.
///
/// These methods returned a bare `String`, and the two kinds of failure mixed
/// into it are precisely the two a server must answer differently. "Account
/// 'x' already exists" and "Password must be at least 15 characters" are the
/// caller's own mistake, and an operator cannot fix the request without being
/// told which rule it broke. "Failed to write account store" and "Account
/// store is not valid JSON" are the server's, and carry serde and io text that
/// every other caller-facing path in this codebase withholds.
///
/// The HTTP admin routes could not tell them apart, because by the time the
/// string arrived the distinction was gone. So they sent *both* as a 400 with
/// the text verbatim: an operator whose disk was full was told they had made a
/// bad request, and the account store's internal messages went out to the
/// network.
///
/// A variant rather than a predicate over the message text. The suggestions
/// table in `errors.rs` already classifies these exact strings once, by prefix,
/// and a second copy of that classification keyed on the same prefixes is the
/// shape of defect this release keeps finding: two pieces of code deriving one
/// contract separately, with nothing driving both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminError {
    /// The request is at fault. This message is safe to return to its sender.
    Request(String),
    /// The account store is at fault. This message is for the audit log only.
    Store(String),
}

impl AdminError {
    pub fn request(msg: impl Into<String>) -> Self {
        AdminError::Request(msg.into())
    }

    /// The text, whichever kind it is. Callers that are allowed to see it
    /// choose by matching the variant, not by calling this.
    pub fn message(&self) -> &str {
        match self {
            AdminError::Request(msg) | AdminError::Store(msg) => msg,
        }
    }
}

impl std::fmt::Display for AdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl From<AdminError> for crate::errors::LitError {
    /// Both kinds become `Config`, which is right for the CLI: it edits the
    /// store file directly, as the operator, and `LitError::Config` is where
    /// the suggestions for all of these strings already live. Only the HTTP
    /// boundary has an untrusted caller, and that is the one place that matches
    /// the variant instead.
    fn from(e: AdminError) -> Self {
        crate::errors::LitError::Config(e.message().to_string())
    }
}

impl UserStore {
    /// Open the store at `path`, creating an empty one if absent.
    pub fn open(path: &Path, policy: LockoutPolicy) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create server directory: {}", e))?;
        }

        let _guard = crate::server::lock::StoreLock::shared(path)?;
        let users = if path.exists() {
            // Tighten permissions before reading: a store left world-readable by
            // an earlier version should not stay that way just because nobody
            // wrote to it since.
            restrict_to_owner(path)?;
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("Failed to read account store: {}", e))?;
            let parsed: StoreFile = serde_json::from_str(&raw)
                .map_err(|e| format!("Account store is not valid JSON: {}", e))?;
            parsed
                .users
                .into_iter()
                .map(|u| (u.username.to_ascii_lowercase(), u))
                .collect()
        } else {
            HashMap::new()
        };

        Ok(UserStore {
            path: path.to_path_buf(),
            users,
            policy,
            stamp: stamp_of(path),
        })
    }

    /// Re-read the store if the file changed underneath this instance.
    ///
    /// Acquires a shared advisory lock on `<path>.lock` so readers never observe
    /// a half-replaced file on Windows or race with an in-progress atomic rename.
    /// Mutating operations acquire an exclusive lock and unconditionally reload
    /// from disk (`refresh_unlocked(true)`) so two writes within the same
    /// filesystem timestamp tick with identical byte length can never lose an
    /// update.
    pub fn refresh(&mut self) -> Result<(), String> {
        let _guard = crate::server::lock::StoreLock::shared(&self.path)?;
        self.refresh_unlocked(false)
    }

    /// Re-read the store while the caller already holds a shared or exclusive
    /// [`crate::server::lock::StoreLock`]. When `force` is true, bypasses the
    /// `(mtime, len)` cache check so same-tick equal-length edits are always
    /// observed before a mutation writes back.
    fn refresh_unlocked(&mut self, force: bool) -> Result<(), String> {
        let current = stamp_of(&self.path);
        if !force && current == self.stamp {
            return Ok(());
        }
        // The file went away. Keep what is in memory rather than silently
        // dropping every account — losing the store should not become a way to
        // disable authentication wholesale.
        if current.is_none() {
            return Ok(());
        }

        let raw = fs::read_to_string(&self.path)
            .map_err(|e| format!("Failed to re-read account store: {}", e))?;
        let parsed: StoreFile = serde_json::from_str(&raw)
            .map_err(|e| format!("Account store is not valid JSON: {}", e))?;
        self.users = parsed
            .users
            .into_iter()
            .map(|u| (u.username.to_ascii_lowercase(), u))
            .collect();
        self.stamp = current;
        Ok(())
    }

    /// Number of accounts in the store.
    pub fn len(&self) -> usize {
        self.users.len()
    }

    /// Whether the store holds no accounts. A server with none cannot be used.
    pub fn is_empty(&self) -> bool {
        self.users.is_empty()
    }

    /// Whether any enabled account holds `Admin`. Used to refuse the last
    /// administrator being removed or demoted, which would strand the server.
    fn enabled_admin_count(&self) -> usize {
        self.users
            .values()
            .filter(|u| u.role == Role::Admin && !u.disabled)
            .count()
    }

    /// Persist the store under an exclusive lock, with owner-only permissions.
    #[cfg_attr(not(test), allow(dead_code))]
    fn save(&mut self) -> Result<(), String> {
        let _guard = crate::server::lock::StoreLock::exclusive(&self.path)?;
        self.save_unlocked()
    }

    /// Persist the store while the caller already holds an exclusive
    /// [`crate::server::lock::StoreLock`].
    fn save_unlocked(&mut self) -> Result<(), String> {
        let mut users: Vec<User> = self.users.values().cloned().collect();
        users.sort_by(|a, b| a.username.cmp(&b.username));
        let file = StoreFile { users };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| format!("Failed to serialize account store: {}", e))?;

        // Write to a temporary file in the same directory, restrict it, then
        // rename. Writing in place would leave a window in which the store is
        // truncated, and restricting after writing would leave one in which the
        // verifiers are readable — the pattern §3 of the handoff calls out.
        let tmp = crate::server::lock::temp_path_for(&self.path);
        fs::write(&tmp, json.as_bytes())
            .map_err(|e| format!("Failed to write account store: {}", e))?;
        restrict_to_owner(&tmp)?;

        // Windows refuses to rename onto a file it considers read-only, and the
        // restriction applied by the previous save is exactly that. Clearing it
        // first is what `EncryptionKey::save` does, for the same reason.
        allow_replacement(&self.path)?;
        if let Err(e) = fs::rename(&tmp, &self.path) {
            // Do not leave the temporary file behind holding every verifier.
            let _ = fs::remove_file(&tmp);
            return Err(format!("Failed to replace account store: {}", e));
        }
        restrict_to_owner(&self.path)?;
        // Record what we just wrote, so our own save is not mistaken for an
        // outside edit on the next refresh.
        self.stamp = stamp_of(&self.path);
        Ok(())
    }

    /// Check a candidate password against policy (`03.05.07`).
    pub fn check_password_policy(username: &str, password: &str) -> Result<(), String> {
        if password.len() < MIN_PASSWORD_LEN {
            return Err(format!(
                "Password must be at least {} characters",
                MIN_PASSWORD_LEN
            ));
        }
        if password.len() > MAX_PASSWORD_LEN {
            return Err(format!(
                "Password must be at most {} characters",
                MAX_PASSWORD_LEN
            ));
        }
        if password
            .to_ascii_lowercase()
            .contains(&username.to_ascii_lowercase())
        {
            return Err("Password must not contain the username".to_string());
        }
        if password
            .chars()
            .collect::<std::collections::HashSet<_>>()
            .len()
            < 5
        {
            return Err("Password must not be a short repeated sequence".to_string());
        }
        Ok(())
    }

    /// Derive a verifier from `password` and `salt`.
    ///
    /// Fallible, where the previous implementation was not: IronCrypto enforces
    /// SP 800-132's floors inside `pbkdf2` — at least 1000 iterations and a
    /// 128-bit salt — so a record whose `iterations` or `salt` has been edited
    /// below them is refused here instead of silently producing a weak
    /// verifier. Callers treat that as a failed authentication, which is the
    /// right reading: a credential stored under parameters the module will not
    /// accept cannot be checked.
    fn derive(password: &str, salt: &[u8], iterations: u32) -> Result<Zeroizing<Vec<u8>>, String> {
        let mut out = Zeroizing::new(vec![0u8; VERIFIER_SIZE]);
        ic_kdf::pbkdf2::<HmacSha512>(password.as_bytes(), salt, iterations, out.as_mut_slice())
            .map_err(|e| format!("Password derivation failed: {}", e))?;
        Ok(out)
    }

    /// Create an account. Fails if the username is taken.
    pub fn add_user(
        &mut self,
        username: &str,
        password: &str,
        role: Role,
    ) -> Result<(), AdminError> {
        let key = username.to_ascii_lowercase();
        if username.trim().is_empty() {
            return Err(AdminError::request("Username must not be empty"));
        }
        if !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '@')
        {
            return Err(AdminError::request(
                "Username may contain only letters, digits, and the characters -_.@",
            ));
        }
        Self::check_password_policy(username, password).map_err(AdminError::Request)?;

        // Derive PBKDF2 verifier before taking the exclusive lock so concurrent
        // readers/writers are not stalled behind key derivation.
        let salt = crate::crypto::random::array::<SALT_SIZE>().map_err(AdminError::Store)?;
        let verifier =
            Self::derive(password, &salt, PBKDF2_ITERATIONS).map_err(AdminError::Store)?;

        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;
        if self.users.contains_key(&key) {
            return Err(AdminError::request(format!(
                "Account '{}' already exists",
                username
            )));
        }

        self.users.insert(
            key.clone(),
            User {
                username: username.to_string(),
                role,
                salt: hex::encode(salt),
                verifier: hex::encode(verifier.as_slice()),
                iterations: PBKDF2_ITERATIONS,
                disabled: false,
                created: chrono::Utc::now().to_rfc3339(),
                last_login: None,
                failed_attempts: 0,
                first_failure: None,
                locked_until: None,
            },
        );
        if let Err(e) = self.save_unlocked() {
            self.users.remove(&key);
            return Err(AdminError::Store(e));
        }
        Ok(())
    }

    /// Replace an account's password.
    pub fn set_password(&mut self, username: &str, password: &str) -> Result<(), AdminError> {
        // Password policy matches the username case-insensitively, so policy
        // validation and slow PBKDF2 derivation can run before acquiring the
        // exclusive lock.
        Self::check_password_policy(username, password).map_err(AdminError::Request)?;
        let salt = crate::crypto::random::array::<SALT_SIZE>().map_err(AdminError::Store)?;
        let verifier =
            Self::derive(password, &salt, PBKDF2_ITERATIONS).map_err(AdminError::Store)?;

        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;
        let key = username.to_ascii_lowercase();
        let prev = self
            .users
            .get(&key)
            .cloned()
            .ok_or_else(|| AdminError::request(format!("No such account '{}'", username)))?;
        if let Some(user) = self.users.get_mut(&key) {
            user.salt = hex::encode(salt);
            user.verifier = hex::encode(verifier.as_slice());
            user.iterations = PBKDF2_ITERATIONS;
            // A password change clears a lockout: the credential it locked is gone.
            user.failed_attempts = 0;
            user.first_failure = None;
            user.locked_until = None;
        }
        if let Err(e) = self.save_unlocked() {
            self.users.insert(key, prev);
            return Err(AdminError::Store(e));
        }
        Ok(())
    }

    /// Change an account's role, refusing to strand the server without an admin.
    pub fn set_role(&mut self, username: &str, role: Role) -> Result<(), AdminError> {
        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;
        let key = username.to_ascii_lowercase();
        let current = self
            .users
            .get(&key)
            .cloned()
            .ok_or_else(|| AdminError::request(format!("No such account '{}'", username)))?;
        if current.role == Role::Admin
            && !current.disabled
            && role != Role::Admin
            && self.enabled_admin_count() <= 1
        {
            return Err(AdminError::request(
                "Refusing to demote the only enabled admin account",
            ));
        }
        if let Some(user) = self.users.get_mut(&key) {
            user.role = role;
        }
        if let Err(e) = self.save_unlocked() {
            self.users.insert(key, current);
            return Err(AdminError::Store(e));
        }
        Ok(())
    }

    /// Enable or disable an account (`03.01.01`).
    pub fn set_disabled(&mut self, username: &str, disabled: bool) -> Result<(), AdminError> {
        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;
        let key = username.to_ascii_lowercase();
        let current = self
            .users
            .get(&key)
            .cloned()
            .ok_or_else(|| AdminError::request(format!("No such account '{}'", username)))?;
        if disabled
            && current.role == Role::Admin
            && !current.disabled
            && self.enabled_admin_count() <= 1
        {
            return Err(AdminError::request(
                "Refusing to disable the only enabled admin account",
            ));
        }
        if let Some(user) = self.users.get_mut(&key) {
            user.disabled = disabled;
        }
        if let Err(e) = self.save_unlocked() {
            self.users.insert(key, current);
            return Err(AdminError::Store(e));
        }
        Ok(())
    }

    /// Remove an account.
    pub fn remove_user(&mut self, username: &str) -> Result<(), AdminError> {
        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;
        let key = username.to_ascii_lowercase();
        let current = self
            .users
            .get(&key)
            .cloned()
            .ok_or_else(|| AdminError::request(format!("No such account '{}'", username)))?;
        if current.role == Role::Admin && !current.disabled && self.enabled_admin_count() <= 1 {
            return Err(AdminError::request(
                "Refusing to remove the only enabled admin account",
            ));
        }
        self.users.remove(&key);
        if let Err(e) = self.save_unlocked() {
            self.users.insert(key, current);
            return Err(AdminError::Store(e));
        }
        Ok(())
    }

    /// Clear a lockout ahead of its expiry.
    pub fn unlock(&mut self, username: &str) -> Result<(), AdminError> {
        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;
        let key = username.to_ascii_lowercase();
        let prev = self
            .users
            .get(&key)
            .cloned()
            .ok_or_else(|| AdminError::request(format!("No such account '{}'", username)))?;
        if let Some(user) = self.users.get_mut(&key) {
            user.failed_attempts = 0;
            user.first_failure = None;
            user.locked_until = None;
        }
        if let Err(e) = self.save_unlocked() {
            self.users.insert(key, prev);
            return Err(AdminError::Store(e));
        }
        Ok(())
    }

    /// The account's current role and whether it is enabled, or `None` if the
    /// account no longer exists.
    ///
    /// This is what lets an established session be re-checked on every request.
    /// A session carries the role it was issued with; without consulting the
    /// store again, a revocation or a demotion took effect only when that
    /// session happened to expire — up to the absolute lifetime later.
    pub fn account_state(&mut self, username: &str) -> Option<(Role, bool)> {
        if let Err(e) = self.refresh() {
            eprintln!("WARNING: could not re-read the account store: {}", e);
        }
        self.users
            .get(&username.to_ascii_lowercase())
            .map(|u| (u.role, !u.disabled))
    }

    /// One account without secret material, or `None` if absent.
    pub fn get_summary(&mut self, username: &str) -> Option<UserSummary> {
        if let Err(e) = self.refresh() {
            eprintln!("WARNING: could not re-read the account store: {}", e);
        }
        let now = chrono::Utc::now();
        self.users
            .get(&username.to_ascii_lowercase())
            .map(|u| UserSummary {
                username: u.username.clone(),
                role: u.role,
                disabled: u.disabled,
                created: u.created.clone(),
                last_login: u.last_login.clone(),
                locked: u.is_locked(now).is_some(),
            })
    }

    /// All accounts, without secret material.
    ///
    /// Takes `&mut self` so it can pick up outside edits first — a listing that
    /// showed a stale account set would be actively misleading to the
    /// administrator deciding what to change.
    pub fn list(&mut self) -> Vec<UserSummary> {
        if let Err(e) = self.refresh() {
            eprintln!("WARNING: could not re-read the account store: {}", e);
        }
        let now = chrono::Utc::now();
        let mut out: Vec<UserSummary> = self
            .users
            .values()
            .map(|u| UserSummary {
                username: u.username.clone(),
                role: u.role,
                disabled: u.disabled,
                created: u.created.clone(),
                last_login: u.last_login.clone(),
                locked: u.is_locked(now).is_some(),
            })
            .collect();
        out.sort_by(|a, b| a.username.cmp(&b.username));
        out
    }

    /// Verify a credential, applying and updating the lockout policy.
    ///
    /// An unknown username still pays the full PBKDF2 cost, so that response
    /// time does not reveal which accounts exist.
    pub fn authenticate(&mut self, username: &str, password: &str) -> AuthOutcome {
        // Pick up any administrative change made since the last call. A failure
        // here means the file is unreadable or corrupt; carry on with the
        // in-memory copy rather than locking everyone out, but say so, because
        // it means administrative changes are silently not arriving.
        if let Err(e) = self.refresh() {
            eprintln!("WARNING: could not re-read the account store: {}", e);
        }

        let now = chrono::Utc::now();
        let key = username.to_ascii_lowercase();

        let Some(user) = self.users.get(&key).cloned() else {
            let decoy = [0u8; SALT_SIZE];
            let _ = Self::derive(password, &decoy, PBKDF2_ITERATIONS);
            return AuthOutcome::InvalidCredentials;
        };

        if let Some(until) = user.is_locked(now) {
            return AuthOutcome::Locked {
                until: until.to_rfc3339(),
            };
        }
        if user.disabled {
            return AuthOutcome::Disabled;
        }

        let Ok(salt) = hex::decode(&user.salt) else {
            return AuthOutcome::InvalidCredentials;
        };
        let Ok(expected) = hex::decode(&user.verifier) else {
            return AuthOutcome::InvalidCredentials;
        };
        // A stored record whose parameters the module refuses cannot be
        // checked, so it is not a match.
        let Ok(candidate) = Self::derive(password, &salt, user.iterations) else {
            return AuthOutcome::InvalidCredentials;
        };
        let matches = ic_core::ct::verify(expected.as_slice(), candidate.as_slice());

        // Phase 2: acquire the exclusive store lock and force-reload so any
        // concurrent administrative change (`disable`, `remove`, `set_role`,
        // `set_password`, or another failed login attempt) that occurred while
        // PBKDF2 was running is observed and never overwritten.
        let lock_guard = match crate::server::lock::StoreLock::exclusive(&self.path) {
            Ok(g) => {
                if let Err(e) = self.refresh_unlocked(true) {
                    eprintln!("WARNING: could not re-read the account store: {}", e);
                }
                Some(g)
            }
            Err(e) => {
                eprintln!("WARNING: could not lock the account store: {}", e);
                None
            }
        };

        let now = chrono::Utc::now();
        let Some(live) = self.users.get(&key).cloned() else {
            return AuthOutcome::InvalidCredentials;
        };
        if let Some(until) = live.is_locked(now) {
            return AuthOutcome::Locked {
                until: until.to_rfc3339(),
            };
        }
        if live.disabled {
            return AuthOutcome::Disabled;
        }

        // If an admin rotated the password during PBKDF2, the old verifier
        // comparison is stale and must not authenticate or overwrite the new
        // verifier.
        let still_matches = matches && live.salt == user.salt && live.verifier == user.verifier;

        if still_matches {
            if let Some(u) = self.users.get_mut(&key) {
                u.failed_attempts = 0;
                u.first_failure = None;
                u.locked_until = None;
                u.last_login = Some(now.to_rfc3339());
            }
            if lock_guard.is_some() {
                if let Err(e) = self.save_unlocked() {
                    eprintln!("WARNING: could not persist the account store: {}", e);
                }
            } else {
                eprintln!("WARNING: could not persist the account store (lock unavailable)");
            }
            AuthOutcome::Success {
                username: live.username,
                role: live.role,
            }
        } else {
            let outcome = self.record_failure(&key, now);
            // This save is what makes a lockout durable. Discarding its result
            // meant a store that could not be written lost the failure count
            // silently, so a restart handed an attacker a fresh allowance of
            // attempts with nothing anywhere saying so.
            if lock_guard.is_some() {
                if let Err(e) = self.save_unlocked() {
                    eprintln!(
                        "WARNING: could not persist the account store ({}), so this failed \
                         login attempt and any lockout it caused will not survive a restart",
                        e
                    );
                }
            } else {
                eprintln!(
                    "WARNING: could not persist the account store (lock unavailable), so this \
                     failed login attempt and any lockout it caused will not survive a restart"
                );
            }
            outcome
        }
    }

    /// Count a failure and lock the account if the policy threshold is crossed.
    fn record_failure(&mut self, key: &str, now: chrono::DateTime<chrono::Utc>) -> AuthOutcome {
        let policy = self.policy;
        let Some(user) = self.users.get_mut(key) else {
            return AuthOutcome::InvalidCredentials;
        };

        // Failures older than the window do not count toward the threshold.
        let within_window = user
            .first_failure
            .as_ref()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds() < policy.window_secs)
            .unwrap_or(false);

        if within_window {
            user.failed_attempts += 1;
        } else {
            user.failed_attempts = 1;
            user.first_failure = Some(now.to_rfc3339());
        }

        if user.failed_attempts >= policy.max_attempts {
            let until = if policy.lockout_secs > 0 {
                now + chrono::Duration::seconds(policy.lockout_secs)
            } else {
                // Locked until an administrator intervenes.
                now + chrono::Duration::days(3650)
            };
            user.locked_until = Some(until.to_rfc3339());
            return AuthOutcome::Locked {
                until: until.to_rfc3339(),
            };
        }

        AuthOutcome::InvalidCredentials
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn store(dir: &TempDir, policy: LockoutPolicy) -> UserStore {
        UserStore::open(&dir.path().join("users.json"), policy).unwrap()
    }

    #[test]
    fn roles_grant_increasing_permission() {
        assert!(Role::Reader.grants(Permission::Read));
        assert!(!Role::Reader.grants(Permission::Write));
        assert!(Role::Contributor.grants(Permission::Write));
        assert!(!Role::Contributor.grants(Permission::Administer));
        assert!(Role::Maintainer.grants(Permission::Write));
        assert!(!Role::Maintainer.grants(Permission::Administer));
        assert!(Role::Admin.grants(Permission::Administer));
    }

    #[test]
    fn a_created_account_authenticates_and_a_wrong_password_does_not() {
        let dir = TempDir::new().unwrap();
        let mut s = store(&dir, LockoutPolicy::default());
        s.add_user("alice", "correct horse battery staple", Role::Contributor)
            .unwrap();

        match s.authenticate("alice", "correct horse battery staple") {
            AuthOutcome::Success { username, role } => {
                assert_eq!(username, "alice");
                assert_eq!(role, Role::Contributor);
            }
            other => panic!("expected success, got {:?}", other),
        }
        assert_eq!(
            s.authenticate("alice", "incorrect horse battery staple"),
            AuthOutcome::InvalidCredentials
        );
    }

    #[test]
    fn an_unknown_account_is_indistinguishable_from_a_wrong_password() {
        let dir = TempDir::new().unwrap();
        let mut s = store(&dir, LockoutPolicy::default());
        s.add_user("alice", "correct horse battery staple", Role::Reader)
            .unwrap();
        assert_eq!(
            s.authenticate("nobody", "correct horse battery staple"),
            AuthOutcome::InvalidCredentials
        );
    }

    /// The two kinds of administrative failure, told apart.
    ///
    /// Both used to be a bare `String`, and the HTTP admin routes sent both as
    /// a 400 carrying the text verbatim -- so an operator whose disk was full
    /// was told they had made a bad request, and the account store's serde and
    /// io messages went out to the network. The split is only worth having if
    /// each kind really does land on its own side, which is what this asserts.
    #[test]
    fn a_bad_request_and_a_broken_store_are_different_refusals() {
        let dir = TempDir::new().unwrap();
        let mut s = store(&dir, LockoutPolicy::default());
        s.add_user("alice", "correct horse battery staple", Role::Reader)
            .unwrap();

        // The caller's own mistake. Safe to repeat back, and close to useless
        // unless it is: an operator cannot fix a rejected password without
        // being told which rule it broke.
        match s.add_user("alice", "correct horse battery staple", Role::Reader) {
            Err(AdminError::Request(msg)) => assert!(msg.contains("already exists"), "{msg}"),
            other => panic!("expected a Request refusal, got {other:?}"),
        }
        match s.add_user("bob", "short", Role::Reader) {
            Err(AdminError::Request(msg)) => {
                assert!(msg.contains("Password must be at least"), "{msg}")
            }
            other => panic!("expected a Request refusal, got {other:?}"),
        }

        // The store's own fault. The text is io and serde detail, and the
        // caller is not the one who can act on it.
        std::fs::remove_dir_all(dir.path()).unwrap();
        match s.add_user("carol", "correct horse battery staple", Role::Reader) {
            Err(AdminError::Store(_)) => {}
            other => panic!("expected a Store refusal, got {other:?}"),
        }
        match s.remove_user("alice") {
            Err(AdminError::Store(_)) => {}
            other => panic!("expected a Store refusal, got {other:?}"),
        }
    }

    /// A store that cannot be written still locks the account in the running
    /// process, and the failed save is reported rather than discarded.
    ///
    /// `authenticate` ended both branches with `let _ = self.save()`. The save
    /// on the failure branch is what makes a lockout durable, so a store that
    /// could not be written lost the failure count silently and a restart
    /// handed an attacker a fresh allowance of attempts with nothing anywhere
    /// saying so. It now warns. This test pins the two halves of that: the
    /// in-memory lockout still holds, and `save` does report the failure.
    #[test]
    fn an_unwritable_store_still_locks_in_memory_and_reports_the_failed_save() {
        let dir = TempDir::new().unwrap();
        let policy = LockoutPolicy {
            max_attempts: 3,
            window_secs: 900,
            lockout_secs: 900,
        };
        let mut s = store(&dir, policy);
        s.add_user("alice", "correct horse battery staple", Role::Reader)
            .unwrap();

        // Take the store's directory away, so every subsequent save fails.
        std::fs::remove_dir_all(dir.path()).unwrap();
        assert!(
            s.save().is_err(),
            "a store whose directory is gone must report that it cannot be saved"
        );

        for _ in 0..policy.max_attempts {
            s.authenticate("alice", "wrong");
        }
        match s.authenticate("alice", "correct horse battery staple") {
            AuthOutcome::Locked { .. } => {}
            other => panic!(
                "expected the account to be locked in memory, got {:?}",
                other
            ),
        }
    }

    #[test]
    fn consecutive_failures_lock_the_account() {
        let dir = TempDir::new().unwrap();
        let policy = LockoutPolicy {
            max_attempts: 3,
            window_secs: 900,
            lockout_secs: 900,
        };
        let mut s = store(&dir, policy);
        s.add_user("bob", "correct horse battery staple", Role::Reader)
            .unwrap();

        assert_eq!(
            s.authenticate("bob", "wrong"),
            AuthOutcome::InvalidCredentials
        );
        assert_eq!(
            s.authenticate("bob", "wrong"),
            AuthOutcome::InvalidCredentials
        );
        assert!(matches!(
            s.authenticate("bob", "wrong"),
            AuthOutcome::Locked { .. }
        ));
        // The correct password does not bypass the lock.
        assert!(matches!(
            s.authenticate("bob", "correct horse battery staple"),
            AuthOutcome::Locked { .. }
        ));

        s.unlock("bob").unwrap();
        assert!(matches!(
            s.authenticate("bob", "correct horse battery staple"),
            AuthOutcome::Success { .. }
        ));
    }

    #[test]
    fn the_store_round_trips_through_disk() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");
        {
            let mut s = UserStore::open(&path, LockoutPolicy::default()).unwrap();
            s.add_user("carol", "correct horse battery staple", Role::Admin)
                .unwrap();
        }
        let mut reopened = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        assert_eq!(reopened.len(), 1);
        assert!(matches!(
            reopened.authenticate("carol", "correct horse battery staple"),
            AuthOutcome::Success {
                role: Role::Admin,
                ..
            }
        ));
    }

    const PW: &str = "correct horse battery staple";

    /// The running server holds one `UserStore` for its lifetime while the CLI
    /// edits the same file from another process. These two tests are the ones
    /// that matter: before `refresh`, the server neither saw an administrative
    /// change nor left it on disk.
    #[test]
    fn an_account_disabled_from_outside_is_honoured_and_not_erased() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");

        // The "server": opened once, held across the whole test.
        let mut server = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        server.add_user("root", PW, Role::Admin).unwrap();
        server.add_user("bob", PW, Role::Reader).unwrap();
        assert!(matches!(
            server.authenticate("bob", PW),
            AuthOutcome::Success { .. }
        ));

        // The "CLI": a separate instance over the same file disables bob.
        {
            let mut cli = UserStore::open(&path, LockoutPolicy::default()).unwrap();
            cli.set_disabled("bob", true).unwrap();
        }

        // The server must honour it without being restarted...
        assert_eq!(server.authenticate("bob", PW), AuthOutcome::Disabled);

        // ...and must not have written its stale copy back over it.
        let mut fresh = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        assert_eq!(fresh.authenticate("bob", PW), AuthOutcome::Disabled);
    }

    #[test]
    fn an_account_created_outside_becomes_usable_without_a_restart() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");

        let mut server = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        server.add_user("root", PW, Role::Admin).unwrap();

        {
            let mut cli = UserStore::open(&path, LockoutPolicy::default()).unwrap();
            cli.add_user("carol", PW, Role::Contributor).unwrap();
        }

        assert!(matches!(
            server.authenticate("carol", PW),
            AuthOutcome::Success {
                role: Role::Contributor,
                ..
            }
        ));
    }

    #[test]
    fn account_state_tracks_outside_disables_demotions_and_removals() {
        // This is what the server calls on every request to decide whether an
        // already-established session is still entitled to anything.
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");

        let mut server = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        server.add_user("root", PW, Role::Admin).unwrap();
        server.add_user("bob", PW, Role::Maintainer).unwrap();
        assert_eq!(server.account_state("bob"), Some((Role::Maintainer, true)));

        {
            let mut cli = UserStore::open(&path, LockoutPolicy::default()).unwrap();
            cli.set_role("bob", Role::Reader).unwrap();
        }
        assert_eq!(
            server.account_state("bob"),
            Some((Role::Reader, true)),
            "a demotion made outside must be visible immediately"
        );

        {
            let mut cli = UserStore::open(&path, LockoutPolicy::default()).unwrap();
            cli.set_disabled("bob", true).unwrap();
        }
        assert_eq!(server.account_state("bob"), Some((Role::Reader, false)));

        {
            let mut cli = UserStore::open(&path, LockoutPolicy::default()).unwrap();
            cli.remove_user("bob").unwrap();
        }
        assert_eq!(server.account_state("bob"), None);
    }

    #[test]
    fn account_state_is_case_insensitive_like_authentication() {
        let dir = TempDir::new().unwrap();
        let mut s = store(&dir, LockoutPolicy::default());
        s.add_user("Alice", PW, Role::Contributor).unwrap();
        assert_eq!(s.account_state("alice"), Some((Role::Contributor, true)));
        assert_eq!(s.account_state("ALICE"), Some((Role::Contributor, true)));
        assert_eq!(s.account_state("nobody"), None);
    }

    #[test]
    fn a_deleted_store_does_not_wipe_the_accounts_in_memory() {
        // Losing the file should not become a way to turn authentication off.
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");
        let mut server = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        server.add_user("root", PW, Role::Admin).unwrap();

        std::fs::remove_file(&path).unwrap();

        assert!(matches!(
            server.authenticate("root", PW),
            AuthOutcome::Success { .. }
        ));
    }

    #[test]
    fn the_plaintext_password_never_reaches_disk() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");
        let mut s = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        s.add_user("dave", "correct horse battery staple", Role::Reader)
            .unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("correct horse battery staple"));
    }

    #[test]
    fn password_policy_rejects_weak_choices() {
        assert!(UserStore::check_password_policy("alice", "short").is_err());
        assert!(UserStore::check_password_policy("alice", "alice_alice_alice").is_err());
        assert!(UserStore::check_password_policy("alice", "aaaaaaaaaaaaaaaaaa").is_err());
        assert!(UserStore::check_password_policy("alice", "correct horse battery staple").is_ok());
    }

    #[test]
    fn the_last_admin_cannot_be_removed_demoted_or_disabled() {
        let dir = TempDir::new().unwrap();
        let mut s = store(&dir, LockoutPolicy::default());
        s.add_user("root", "correct horse battery staple", Role::Admin)
            .unwrap();
        assert!(s.remove_user("root").is_err());
        assert!(s.set_role("root", Role::Reader).is_err());
        assert!(s.set_disabled("root", true).is_err());

        // With a second admin present, the first may be removed.
        s.add_user("root2", "correct horse battery staple", Role::Admin)
            .unwrap();
        assert!(s.remove_user("root").is_ok());
    }

    /// The guard protects the last *enabled* admin, not every admin.
    ///
    /// It used to test only the target's role and the enabled count, so with
    /// one working admin and one disabled one, nothing could be done to the
    /// disabled account: removing it was refused as removing "the only enabled
    /// admin account", which named a state that was not true and blocked the
    /// operator from tidying up a account they had already turned off. The
    /// refusal has to be about the account being acted on.
    #[test]
    fn a_disabled_admin_is_not_the_last_admin() {
        let dir = TempDir::new().unwrap();
        let mut s = store(&dir, LockoutPolicy::default());
        s.add_user("root", "correct horse battery staple", Role::Admin)
            .unwrap();
        s.add_user("spare", "correct horse battery staple", Role::Admin)
            .unwrap();
        s.set_disabled("spare", true).unwrap();

        // One enabled admin now (`root`), so the count-based guard fires for
        // anything that looks like an admin -- but `spare` is already disabled
        // and acting on it strands no one.
        assert!(
            s.set_role("spare", Role::Reader).is_ok(),
            "demoting an already-disabled admin cannot leave the server without one"
        );
        assert!(s.remove_user("spare").is_ok());

        // And `root` is still protected, which is the point of the guard.
        assert!(s.remove_user("root").is_err());
        assert!(s.set_role("root", Role::Reader).is_err());
        assert!(s.set_disabled("root", true).is_err());
    }

    #[test]
    fn a_disabled_account_cannot_authenticate() {
        let dir = TempDir::new().unwrap();
        let mut s = store(&dir, LockoutPolicy::default());
        s.add_user("root", "correct horse battery staple", Role::Admin)
            .unwrap();
        s.add_user("eve", "correct horse battery staple", Role::Reader)
            .unwrap();
        s.set_disabled("eve", true).unwrap();
        assert_eq!(
            s.authenticate("eve", "correct horse battery staple"),
            AuthOutcome::Disabled
        );
    }

    #[test]
    fn changing_a_password_clears_a_lockout() {
        let dir = TempDir::new().unwrap();
        let policy = LockoutPolicy {
            max_attempts: 2,
            window_secs: 900,
            lockout_secs: 900,
        };
        let mut s = store(&dir, policy);
        s.add_user("frank", "correct horse battery staple", Role::Reader)
            .unwrap();
        let _ = s.authenticate("frank", "wrong");
        assert!(matches!(
            s.authenticate("frank", "wrong"),
            AuthOutcome::Locked { .. }
        ));
        s.set_password("frank", "a different long passphrase")
            .unwrap();
        assert!(matches!(
            s.authenticate("frank", "a different long passphrase"),
            AuthOutcome::Success { .. }
        ));
    }

    #[test]
    fn concurrent_writers_never_lose_updates_or_strand_the_last_admin() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");

        // Seed two enabled admins.
        {
            let mut seed = UserStore::open(&path, LockoutPolicy::default()).unwrap();
            seed.add_user("admin1", PW, Role::Admin).unwrap();
            seed.add_user("admin2", PW, Role::Admin).unwrap();
        }

        // 4 independent store handles add distinct users concurrently.
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for i in 0..4 {
            let p = path.clone();
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let mut s = UserStore::open(&p, LockoutPolicy::default()).unwrap();
                b.wait();
                s.add_user(&format!("worker-{i}"), PW, Role::Reader)
                    .unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let mut verify = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        let names: Vec<String> = verify.list().into_iter().map(|u| u.username).collect();
        for i in 0..4 {
            assert!(
                names.contains(&format!("worker-{i}")),
                "concurrent add_user lost worker-{i}: {:?}",
                names
            );
        }

        // 2 independent handles concurrently try to remove the two admins:
        // advisory locking + forced reload guarantees exactly one succeeds and
        // the second refuses rather than stranding the server with zero admins.
        let admin_barrier = Arc::new(Barrier::new(2));
        let p1 = path.clone();
        let b1 = Arc::clone(&admin_barrier);
        let t1 = thread::spawn(move || {
            let mut s = UserStore::open(&p1, LockoutPolicy::default()).unwrap();
            b1.wait();
            s.remove_user("admin1")
        });
        let p2 = path.clone();
        let b2 = Arc::clone(&admin_barrier);
        let t2 = thread::spawn(move || {
            let mut s = UserStore::open(&p2, LockoutPolicy::default()).unwrap();
            b2.wait();
            s.remove_user("admin2")
        });

        let r1 = t1.join().unwrap();
        let r2 = t2.join().unwrap();
        assert_eq!(
            usize::from(r1.is_ok()) + usize::from(r2.is_ok()),
            1,
            "exactly one concurrent admin removal must succeed; got r1={r1:?}, r2={r2:?}"
        );
        let err = r1.err().or_else(|| r2.err()).unwrap();
        assert!(
            err.message().contains("only enabled admin"),
            "unexpected refusal: {err}"
        );

        let mut final_store = UserStore::open(&path, LockoutPolicy::default()).unwrap();
        let enabled_admins = final_store
            .list()
            .into_iter()
            .filter(|u| u.role == Role::Admin && !u.disabled)
            .count();
        assert_eq!(enabled_admins, 1);
    }

    #[test]
    fn concurrent_same_tick_disables_and_lockout_counting_preserve_all_updates() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("users.json");
        let policy = LockoutPolicy {
            max_attempts: 2,
            window_secs: 900,
            lockout_secs: 900,
        };

        {
            let mut seed = UserStore::open(&path, policy).unwrap();
            seed.add_user("root", PW, Role::Admin).unwrap();
            seed.add_user("alice", PW, Role::Reader).unwrap();
            seed.add_user("bob", PW, Role::Reader).unwrap();
        }

        // Two separate stores concurrently disable different users (same tick).
        let barrier = Arc::new(Barrier::new(2));
        let p1 = path.clone();
        let b1 = Arc::clone(&barrier);
        let t1 = thread::spawn(move || {
            let mut s = UserStore::open(&p1, policy).unwrap();
            b1.wait();
            s.set_disabled("alice", true).unwrap();
        });
        let p2 = path.clone();
        let b2 = Arc::clone(&barrier);
        let t2 = thread::spawn(move || {
            let mut s = UserStore::open(&p2, policy).unwrap();
            b2.wait();
            s.set_disabled("bob", true).unwrap();
        });
        t1.join().unwrap();
        t2.join().unwrap();

        let mut check = UserStore::open(&path, policy).unwrap();
        assert_eq!(check.account_state("alice"), Some((Role::Reader, false)));
        assert_eq!(check.account_state("bob"), Some((Role::Reader, false)));

        // Re-enable alice and verify two concurrent wrong-password attempts
        // across separate store instances lock the account atomically.
        check.set_disabled("alice", false).unwrap();
        let auth_barrier = Arc::new(Barrier::new(2));
        let pa1 = path.clone();
        let ba1 = Arc::clone(&auth_barrier);
        let a1 = thread::spawn(move || {
            let mut s = UserStore::open(&pa1, policy).unwrap();
            ba1.wait();
            s.authenticate("alice", "wrong password attempt one")
        });
        let pa2 = path.clone();
        let ba2 = Arc::clone(&auth_barrier);
        let a2 = thread::spawn(move || {
            let mut s = UserStore::open(&pa2, policy).unwrap();
            ba2.wait();
            s.authenticate("alice", "wrong password attempt two")
        });
        let o1 = a1.join().unwrap();
        let o2 = a2.join().unwrap();
        assert!(
            matches!(o1, AuthOutcome::Locked { .. }) || matches!(o2, AuthOutcome::Locked { .. }),
            "two concurrent failed logins with max_attempts=2 must trigger lockout; got o1={o1:?}, o2={o2:?}"
        );
        let mut after_lock = UserStore::open(&path, policy).unwrap();
        assert!(matches!(
            after_lock.authenticate("alice", PW),
            AuthOutcome::Locked { .. }
        ));
    }
}
