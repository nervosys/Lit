//! Long-lived, revocable, role-scoped machine credentials for `ironvcs server`.
//!
//! Interactive sessions expire on inactivity (900 s) and absolute lifetime
//! (8 h), which is right for humans and awkward for automated cloners, CI
//! runners, and autonomous agents. Machine tokens provide a dedicated
//! non-interactive credential without storing a user password on disk:
//!
//! - **Hash-only persistence (`03.05.07`)**: bearer tokens carry 256 bits of
//!   CSPRNG entropy with the recognizable `ivcs_tok_` prefix. Only the SHA-512
//!   digest is stored in `tokens.json`; the plaintext secret is returned once
//!   at creation and never written to disk.
//! - **Least privilege (`03.01.05`)**: tokens default to [`Role::Reader`], may
//!   never hold [`Role::Admin`], cannot exceed their owner account's role, and
//!   are capped at `min(token.role, owner_live_role)` on every request.
//! - **Immediate revocation (`03.01.01`)**: revoking a token (or disabling /
//!   removing its owner account) takes effect on the next request via
//!   `stat`-based reload, without restarting the server.
//! - **Attribution (`03.03.02`)**: every token belongs to a named account and
//!   carries a distinct token ID (`tok-...`) recorded in the audit trail.

use crate::crypto::encryption::{allow_replacement, restrict_to_owner};
use crate::server::auth::{AdminError, Role};
use ic_core::traits::Digest;
use ic_hash::Sha512;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Recognizable prefix for IronVCS machine bearer tokens.
pub const TOKEN_PREFIX: &str = "ivcs_tok_";

/// Random secret bytes per token (256 bits).
const TOKEN_SECRET_BYTES: usize = 32;

/// Random bytes for the non-secret public token identifier (`tok-<16 hex>`).
const TOKEN_ID_BYTES: usize = 8;

/// Maximum token label length.
pub const MAX_LABEL_LEN: usize = 64;

/// Maximum optional expiry horizon in days (10 years), avoiding timestamp overflow.
pub const MAX_EXPIRES_DAYS: u64 = 3650;

/// Stored metadata for one machine token. Never carries the plaintext secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineTokenRecord {
    pub id: String,
    pub label: String,
    pub owner: String,
    pub role: Role,
    /// Hex-encoded SHA-512 digest of the full bearer token (`ivcs_tok_...`).
    pub token_hash: String,
    pub created: String,
    /// Optional Unix epoch seconds at which the token expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<String>,
}

/// Safe public summary of a machine token (no hash, no secret).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenSummary {
    pub id: String,
    pub label: String,
    pub owner: String,
    pub role: Role,
    pub created: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub revoked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
}

/// Result of creating a new machine token: metadata plus the one-time secret.
#[derive(Debug, Clone, Serialize)]
pub struct CreatedToken {
    pub summary: TokenSummary,
    /// Plaintext bearer secret (`ivcs_tok_...`), returned once and never stored.
    pub token: String,
}

/// Result of validating a presented machine token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedToken {
    pub id: String,
    pub label: String,
    pub owner: String,
    pub role: Role,
}

/// Why a candidate machine token was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// Not a machine token or digest not found.
    Unknown,
    /// Token was explicitly revoked.
    Revoked { id: String, owner: String },
    /// Token passed its configured expiration time.
    Expired { id: String, owner: String },
}

impl TokenError {
    pub fn as_str(&self) -> &'static str {
        match self {
            TokenError::Unknown => "unknown_token",
            TokenError::Revoked { .. } => "token_revoked",
            TokenError::Expired { .. } => "token_expired",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct TokenStoreFile {
    tokens: Vec<MachineTokenRecord>,
}

/// Last-observed modification stamp of `tokens.json` (`(mtime, byte_len)`).
fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn digest_token(token: &str) -> Result<String, String> {
    let mut hasher = Sha512::new();
    hasher.update(token.as_bytes());
    hasher
        .finalize()
        .map(hex::encode)
        .map_err(|e| format!("Failed to hash machine token: {}", e))
}

fn validate_label(label: &str) -> Result<(), AdminError> {
    if label.is_empty() || label.len() > MAX_LABEL_LEN {
        return Err(AdminError::request(format!(
            "Token label must be 1 to {} characters",
            MAX_LABEL_LEN
        )));
    }
    if !label
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '/'))
    {
        return Err(AdminError::request(
            "Token label may contain only ASCII letters, digits, and - _ . @ /",
        ));
    }
    Ok(())
}

fn format_unix_rfc3339(ts: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| ts.to_string())
}

/// Persistent store of SHA-512 hashed machine tokens.
pub struct TokenStore {
    path: PathBuf,
    /// Keyed by `token_hash` (SHA-512 hex) for O(1) authentication lookups.
    by_hash: HashMap<String, MachineTokenRecord>,
    /// In-memory last-used timestamps keyed by token ID (avoids disk writes on reads).
    last_used: HashMap<String, String>,
    stamp: Option<(SystemTime, u64)>,
}

impl TokenStore {
    /// Open the token store at `path`, starting empty if the file does not exist yet.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create server directory: {}", e))?;
        }

        let _guard = crate::server::lock::StoreLock::shared(path)?;
        let by_hash = if path.exists() {
            restrict_to_owner(path)?;
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("Failed to read token store: {}", e))?;
            let parsed: TokenStoreFile = serde_json::from_str(&raw)
                .map_err(|e| format!("Token store is not valid JSON: {}", e))?;
            parsed
                .tokens
                .into_iter()
                .map(|r| (r.token_hash.clone(), r))
                .collect()
        } else {
            HashMap::new()
        };

        Ok(Self {
            path: path.to_path_buf(),
            by_hash,
            last_used: HashMap::new(),
            stamp: stamp_of(path),
        })
    }

    /// Re-read `tokens.json` if modified externally (e.g. CLI `revoke` while server runs).
    pub fn refresh(&mut self) -> Result<(), String> {
        let _guard = crate::server::lock::StoreLock::shared(&self.path)?;
        self.refresh_unlocked(false)
    }

    /// Re-read `tokens.json` while the caller already holds a shared or
    /// exclusive [`crate::server::lock::StoreLock`]. When `force` is true,
    /// bypasses the `(mtime, len)` cache check before mutating and saving.
    fn refresh_unlocked(&mut self, force: bool) -> Result<(), String> {
        let current = stamp_of(&self.path);
        if !force && current == self.stamp {
            return Ok(());
        }
        if current.is_none() {
            return Ok(());
        }
        let raw = fs::read_to_string(&self.path)
            .map_err(|e| format!("Failed to re-read token store: {}", e))?;
        let parsed: TokenStoreFile = serde_json::from_str(&raw)
            .map_err(|e| format!("Token store is not valid JSON: {}", e))?;
        self.by_hash = parsed
            .tokens
            .into_iter()
            .map(|r| (r.token_hash.clone(), r))
            .collect();
        self.stamp = current;
        Ok(())
    }

    /// Persist atomically with owner-only permissions before rename while the
    /// caller already holds an exclusive [`crate::server::lock::StoreLock`].
    fn save_unlocked(&mut self) -> Result<(), String> {
        let mut tokens: Vec<MachineTokenRecord> = self.by_hash.values().cloned().collect();
        tokens.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
        let file = TokenStoreFile { tokens };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| format!("Failed to serialize token store: {}", e))?;

        let tmp = crate::server::lock::temp_path_for(&self.path);
        fs::write(&tmp, json.as_bytes())
            .map_err(|e| format!("Failed to write token store: {}", e))?;
        restrict_to_owner(&tmp)?;

        allow_replacement(&self.path)?;
        if let Err(e) = fs::rename(&tmp, &self.path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("Failed to replace token store: {}", e));
        }
        restrict_to_owner(&self.path)?;
        self.stamp = stamp_of(&self.path);
        Ok(())
    }

    /// Mint a new role-scoped machine token bound to `owner`.
    ///
    /// Enforces:
    /// - `role != Role::Admin` (machine tokens cannot administer accounts)
    /// - `role <= owner_role` (cannot escalate beyond the owner's role)
    /// - `expires_days` is either `None` or in `1..=MAX_EXPIRES_DAYS`
    pub fn create(
        &mut self,
        owner: &str,
        owner_role: Role,
        label: &str,
        role: Role,
        expires_days: Option<u64>,
    ) -> Result<CreatedToken, AdminError> {
        validate_label(label)?;

        if role == Role::Admin {
            return Err(AdminError::request(
                "Machine tokens cannot hold the admin role; use reader, contributor, or maintainer",
            ));
        }
        if role > owner_role {
            return Err(AdminError::request(format!(
                "Cannot mint a '{}' machine token for '{}' whose role is '{}'",
                role, owner, owner_role
            )));
        }

        let now = chrono::Utc::now();
        let expires_at = match expires_days {
            None => None,
            Some(0) => {
                return Err(AdminError::request(
                    "Token expiration must be at least 1 day",
                ))
            }
            Some(d) if d > MAX_EXPIRES_DAYS => {
                return Err(AdminError::request(format!(
                    "Token expiration must be at most {} days",
                    MAX_EXPIRES_DAYS
                )))
            }
            Some(d) => Some(now.timestamp() + (d as i64) * 86_400),
        };

        let secret_bytes =
            crate::crypto::random::array::<TOKEN_SECRET_BYTES>().map_err(AdminError::Store)?;
        let plaintext = format!("{}{}", TOKEN_PREFIX, hex::encode(secret_bytes));
        let token_hash = digest_token(&plaintext).map_err(AdminError::Store)?;

        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;

        let id = loop {
            let id_bytes =
                crate::crypto::random::array::<TOKEN_ID_BYTES>().map_err(AdminError::Store)?;
            let candidate = format!("tok-{}", hex::encode(id_bytes));
            if !self.by_hash.values().any(|r| r.id == candidate) {
                break candidate;
            }
        };

        let record = MachineTokenRecord {
            id: id.clone(),
            label: label.to_string(),
            owner: owner.to_string(),
            role,
            token_hash: token_hash.clone(),
            created: now.to_rfc3339(),
            expires_at,
            revoked: false,
            revoked_at: None,
        };
        let summary = self.summarize(&record);
        self.by_hash.insert(token_hash, record);
        if let Err(e) = self.save_unlocked() {
            // Roll back in-memory insertion if disk persistence fails.
            self.by_hash.retain(|_, r| r.id != id);
            return Err(AdminError::Store(e));
        }

        Ok(CreatedToken {
            summary,
            token: plaintext,
        })
    }

    /// Validate a bearer token presented on an HTTP request.
    ///
    /// Returns `TokenError::Unknown` immediately if the string does not carry
    /// [`TOKEN_PREFIX`] or is not present in the store. Refreshes from disk
    /// before checking so external CLI revocations take effect immediately.
    pub fn validate(&mut self, bearer: &str) -> Result<ValidatedToken, TokenError> {
        if !bearer.starts_with(TOKEN_PREFIX) {
            return Err(TokenError::Unknown);
        }
        let _ = self.refresh();
        let digest = digest_token(bearer).map_err(|_| TokenError::Unknown)?;
        let Some(rec) = self.by_hash.get(&digest) else {
            return Err(TokenError::Unknown);
        };
        if rec.revoked {
            return Err(TokenError::Revoked {
                id: rec.id.clone(),
                owner: rec.owner.clone(),
            });
        }
        if let Some(exp) = rec.expires_at {
            if chrono::Utc::now().timestamp() >= exp {
                return Err(TokenError::Expired {
                    id: rec.id.clone(),
                    owner: rec.owner.clone(),
                });
            }
        }
        let validated = ValidatedToken {
            id: rec.id.clone(),
            label: rec.label.clone(),
            owner: rec.owner.clone(),
            role: rec.role,
        };
        self.last_used
            .insert(validated.id.clone(), chrono::Utc::now().to_rfc3339());
        Ok(validated)
    }

    /// Revoke a token by its public ID (`tok-...`).
    pub fn revoke(&mut self, id: &str) -> Result<TokenSummary, AdminError> {
        let _guard =
            crate::server::lock::StoreLock::exclusive(&self.path).map_err(AdminError::Store)?;
        self.refresh_unlocked(true).map_err(AdminError::Store)?;
        let key = self
            .by_hash
            .iter()
            .find(|(_, r)| r.id == id)
            .map(|(k, _)| k.clone())
            .ok_or_else(|| AdminError::request(format!("Unknown machine token '{}'", id)))?;

        let prev = self.by_hash.get(&key).cloned().unwrap();
        if let Some(rec) = self.by_hash.get_mut(&key) {
            if !rec.revoked {
                rec.revoked = true;
                rec.revoked_at = Some(chrono::Utc::now().to_rfc3339());
            }
        }
        if let Err(e) = self.save_unlocked() {
            self.by_hash.insert(key, prev);
            return Err(AdminError::Store(e));
        }
        Ok(self.summarize(&self.by_hash[&key]))
    }

    /// Revoke every active token belonging to `owner` (used when an account is
    /// removed so orphaned tokens cannot linger).
    pub fn revoke_owner(&mut self, owner: &str) -> Result<usize, String> {
        let _guard = crate::server::lock::StoreLock::exclusive(&self.path)?;
        self.refresh_unlocked(true)?;
        let now = chrono::Utc::now().to_rfc3339();
        let mut changed = 0usize;
        for rec in self.by_hash.values_mut() {
            if rec.owner.eq_ignore_ascii_case(owner) && !rec.revoked {
                rec.revoked = true;
                rec.revoked_at = Some(now.clone());
                changed += 1;
            }
        }
        if changed > 0 {
            self.save_unlocked()?;
        }
        Ok(changed)
    }

    /// List token summaries, optionally filtered by owner username.
    pub fn list(&mut self, owner_filter: Option<&str>) -> Vec<TokenSummary> {
        let _ = self.refresh();
        let mut out: Vec<TokenSummary> = self
            .by_hash
            .values()
            .filter(|r| match owner_filter {
                Some(u) => r.owner.eq_ignore_ascii_case(u),
                None => true,
            })
            .map(|r| self.summarize(r))
            .collect();
        out.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
        out
    }

    fn summarize(&self, rec: &MachineTokenRecord) -> TokenSummary {
        TokenSummary {
            id: rec.id.clone(),
            label: rec.label.clone(),
            owner: rec.owner.clone(),
            role: rec.role,
            created: rec.created.clone(),
            expires_at: rec.expires_at.map(format_unix_rfc3339),
            revoked: rec.revoked,
            revoked_at: rec.revoked_at.clone(),
            last_used: self.last_used.get(&rec.id).cloned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn plaintext_token_never_reaches_disk_and_validates_after_reopen() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("tokens.json");

        let mut store = TokenStore::open(&path).unwrap();
        let created = store
            .create("ci-bot", Role::Contributor, "ci-cloner", Role::Reader, None)
            .unwrap();
        assert!(created.token.starts_with(TOKEN_PREFIX));
        assert!(created.summary.id.starts_with("tok-"));
        assert_eq!(created.summary.role, Role::Reader);

        let raw = fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains(&created.token),
            "plaintext machine token must never appear on disk"
        );

        let mut reopened = TokenStore::open(&path).unwrap();
        let valid = reopened.validate(&created.token).unwrap();
        assert_eq!(valid.id, created.summary.id);
        assert_eq!(valid.owner, "ci-bot");
        assert_eq!(valid.role, Role::Reader);
    }

    #[test]
    fn refuses_admin_role_escalation_and_zero_expiry() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("tokens.json");
        let mut store = TokenStore::open(&path).unwrap();

        assert!(store
            .create("admin1", Role::Admin, "bad", Role::Admin, None)
            .is_err());
        assert!(store
            .create("read1", Role::Reader, "escalate", Role::Contributor, None)
            .is_err());
        assert!(store
            .create("read1", Role::Reader, "zero-exp", Role::Reader, Some(0))
            .is_err());
    }

    #[test]
    fn external_cli_revocation_is_visible_on_next_validate() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("tokens.json");

        let mut server_store = TokenStore::open(&path).unwrap();
        let created = server_store
            .create("read1", Role::Reader, "runner", Role::Reader, None)
            .unwrap();
        assert!(server_store.validate(&created.token).is_ok());

        // Separate process / store revokes the token on disk
        let mut cli_store = TokenStore::open(&path).unwrap();
        let revoked = cli_store.revoke(&created.summary.id).unwrap();
        assert!(revoked.revoked);

        // Running server sees revocation immediately without restart
        assert!(matches!(
            server_store.validate(&created.token),
            Err(TokenError::Revoked { .. })
        ));
    }

    #[test]
    fn expired_token_is_refused() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("tokens.json");

        let mut store = TokenStore::open(&path).unwrap();
        let created = store
            .create("read1", Role::Reader, "temp", Role::Reader, Some(1))
            .unwrap();

        // Backdate expires_at in the store to simulate expiration
        for rec in store.by_hash.values_mut() {
            rec.expires_at = Some(chrono::Utc::now().timestamp() - 5);
        }
        assert!(matches!(
            store.validate(&created.token),
            Err(TokenError::Expired { .. })
        ));
    }

    #[test]
    fn concurrent_token_creates_and_revocations_never_lose_updates() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("tokens.json");

        // 6 independent stores concurrently mint 2 tokens each (12 total).
        let barrier = Arc::new(Barrier::new(6));
        let mut handles = Vec::new();
        for t in 0..6 {
            let p = path.clone();
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let mut store = TokenStore::open(&p).unwrap();
                b.wait();
                let c1 = store
                    .create(
                        "ci-bot",
                        Role::Contributor,
                        &format!("runner-{t}-a"),
                        Role::Reader,
                        None,
                    )
                    .unwrap();
                let c2 = store
                    .create(
                        "ci-bot",
                        Role::Contributor,
                        &format!("runner-{t}-b"),
                        Role::Contributor,
                        None,
                    )
                    .unwrap();
                (c1, c2)
            }));
        }

        let mut all_created = Vec::new();
        for h in handles {
            let (c1, c2) = h.join().unwrap();
            all_created.push(c1);
            all_created.push(c2);
        }

        let mut check = TokenStore::open(&path).unwrap();
        assert_eq!(
            check.list(None).len(),
            12,
            "every concurrently minted token must persist"
        );
        for c in &all_created {
            assert!(check.validate(&c.token).is_ok());
        }

        // Concurrently revoke the first 6 tokens from 6 separate store handles.
        let rev_barrier = Arc::new(Barrier::new(6));
        let mut rev_handles = Vec::new();
        for c in all_created.iter().take(6) {
            let p = path.clone();
            let b = Arc::clone(&rev_barrier);
            let id = c.summary.id.clone();
            rev_handles.push(thread::spawn(move || {
                let mut store = TokenStore::open(&p).unwrap();
                b.wait();
                store.revoke(&id).unwrap();
            }));
        }
        for h in rev_handles {
            h.join().unwrap();
        }

        let mut after = TokenStore::open(&path).unwrap();
        for c in all_created.iter().take(6) {
            assert!(
                matches!(after.validate(&c.token), Err(TokenError::Revoked { .. })),
                "token {} should remain revoked",
                c.summary.id
            );
        }
        for c in all_created.iter().skip(6) {
            assert!(
                after.validate(&c.token).is_ok(),
                "unrevoked token {} should remain valid",
                c.summary.id
            );
        }
    }
}
