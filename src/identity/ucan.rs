//! UCAN (User Controlled Authorization Networks) capability delegation
//!
//! Enables agents to delegate a subset of their permissions to other agents.
//! Example: "You can push to branch 'feature' for 1 hour."
//!
//! Based on UCAN spec: https://ucan.xyz
//!
//! # Security posture
//!
//! - [`UcanToken::sign`] and [`UcanToken::verify`] use asymmetric post-quantum
//!   **ML-DSA-87 (FIPS 204)** signatures via [`crate::crypto::signatures`] with
//!   domain-separation context `"ironvcs-ucan-v1"`. For IronVCS DIDs
//!   (`did:ironvcs:` / `did:lit:`), [`UcanToken::verify`] also binds the
//!   supplied public key to `self.issuer`.
//! - [`UcanToken::has_capability`] and [`resource_matches`] enforce delimited
//!   resource boundaries (`*`, exact match, or `:`/`/`-delimited `*` suffix)
//!   and reject `..` path traversal segments.
//! - [`UcanToken::delegate`] requires a valid, cryptographically verified
//!   parent token, verifies that the delegator matches `parent.audience`,
//!   enforces capability and caveat attenuation, caps expiration at the
//!   parent's expiration, and signs the child token with the delegator's
//!   ML-DSA-87 secret key. [`UcanToken::verify_with_proofs`] verifies complete
//!   delegation chains from leaf to root.
//! - **Not yet wired into command enforcement:** `ironvcs ucan` issues, lists,
//!   and revokes tokens, but repository commands do not yet consult UCAN tokens
//!   for access-control decisions.

use crate::errors::LitError;
use crate::identity::did::{did_suffix, same_did, DidKeyPair, DidMethod};
use ic_core::traits::Digest;
use ic_hash::Sha3_256;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use zeroize::Zeroizing;

/// FIPS 204 domain-separation context for UCAN signatures.
///
/// Distinct from `ironvcs-did-v1` and empty-context commit/tag signatures so a
/// signature created for one purpose cannot be replayed as a UCAN signature
/// under the same ML-DSA-87 keypair.
const UCAN_SIGN_CONTEXT: &[u8] = b"ironvcs-ucan-v1";

/// Maximum proof-chain depth accepted during delegation verification.
const MAX_PROOF_CHAIN_DEPTH: usize = 32;

static FALLBACK_NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// A capability that can be delegated via UCAN
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Capability {
    /// Resource the capability applies to (e.g., "repo:*", "branch:main", "file:src/*")
    pub resource: String,
    /// Allowed action (e.g., "push", "commit", "merge", "read", "admin")
    pub action: String,
    /// Optional constraints (e.g., max commits, read-only paths)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caveats: Option<serde_json::Value>,
}

impl std::fmt::Display for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.resource, self.action)
    }
}

fn has_traversal_segment(resource: &str) -> bool {
    let check_segments = |s: &str| s.split(['/', '\\']).any(|seg| seg == "..");
    if check_segments(resource) {
        return true;
    }
    if let Some((_, rest)) = resource.split_once(':') {
        if check_segments(rest) {
            return true;
        }
    }
    false
}

/// Bounded UCAN resource matching.
///
/// Matching rules:
/// - Empty strings and `..` traversal segments never match.
/// - `"*"` matches any non-empty, traversal-free resource.
/// - Exact equality matches (`"repo/a"` matches `"repo/a"` and NOT `"repo/anything"`).
/// - A trailing `"*"` acts as a wildcard **only** when immediately preceded by a
///   hierarchy delimiter (`':'` or `'/'`), e.g. `"branch:*"` matches
///   `"branch:main"` and `"file:src/*"` matches `"file:src/lib.rs"` (and
///   narrower wildcards like `"file:src/sub/*"`), while `"repo/a*"` matches
///   only the literal string `"repo/a*"`.
pub fn resource_matches(granted: &str, requested: &str) -> bool {
    if granted.is_empty()
        || requested.is_empty()
        || has_traversal_segment(granted)
        || has_traversal_segment(requested)
    {
        return false;
    }

    if granted == "*" || granted == requested {
        return true;
    }

    if let Some(prefix) = granted.strip_suffix('*') {
        if prefix.ends_with(':') || prefix.ends_with('/') {
            if let Some(rest) = requested.strip_prefix(prefix) {
                return !rest.is_empty();
            }
        }
    }

    false
}

/// Bounded UCAN action matching.
pub fn action_matches(granted: &str, requested: &str) -> bool {
    !granted.is_empty() && !requested.is_empty() && (granted == "*" || granted == requested)
}

/// Whether `parent` capability covers `child` capability without privilege
/// escalation (resource, action, and caveat preservation).
pub fn capability_covers(parent: &Capability, child: &Capability) -> bool {
    resource_matches(&parent.resource, &child.resource)
        && action_matches(&parent.action, &child.action)
        && (parent.caveats.is_none() || parent.caveats == child.caveats)
}

/// A UCAN token for capability delegation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UcanToken {
    /// Token version
    pub version: String,
    /// Issuer DID (the delegator)
    pub issuer: String,
    /// Audience DID (the delegatee)
    pub audience: String,
    /// Capabilities being delegated
    pub capabilities: Vec<Capability>,
    /// Expiration timestamp (Unix epoch seconds)
    pub expiration: i64,
    /// Not-before timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_before: Option<i64>,
    /// Nonce for uniqueness
    pub nonce: String,
    /// Proof chain — parent UCAN CIDs that authorize this delegation (nearest parent first)
    #[serde(default)]
    pub proof: Vec<String>,
    /// ML-DSA-87 signature (hex-encoded) of the token payload by the issuer
    pub signature: String,
}

impl UcanToken {
    /// Create a new UCAN token (unsigned; call [`UcanToken::sign`] before use).
    pub fn new(
        issuer: String,
        audience: String,
        capabilities: Vec<Capability>,
        duration_secs: i64,
    ) -> Self {
        let now = chrono::Utc::now().timestamp();
        let nonce = match crate::crypto::random::array::<16>() {
            Ok(bytes) => hex::encode(bytes),
            Err(_) => {
                let seq = FALLBACK_NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
                format!("{:016x}{:016x}", now ^ (std::process::id() as i64), seq)
            }
        };

        UcanToken {
            version: "0.10.0".to_string(),
            issuer,
            audience,
            capabilities,
            expiration: now.saturating_add(duration_secs),
            not_before: Some(now),
            nonce,
            proof: Vec::new(),
            signature: String::new(),
        }
    }

    /// Sign the token with the issuer's ML-DSA-87 secret key (hex-encoded, 4896 bytes).
    pub fn sign(&mut self, private_key_hex: &str) -> Result<(), LitError> {
        let payload = self.payload_bytes()?;
        let private_bytes = Zeroizing::new(
            hex::decode(private_key_hex)
                .map_err(|e| LitError::invalid_input(format!("Invalid private key hex: {}", e)))?,
        );
        if private_bytes.len() != ic_mldsa::sign87::SECRET_KEY_LEN {
            return Err(LitError::encryption(format!(
                "Invalid ML-DSA-87 secret key length for UCAN signing: expected {} bytes, got {} bytes \
                 (regenerate identity with `{} did generate --method ml-dsa-87`)",
                ic_mldsa::sign87::SECRET_KEY_LEN,
                private_bytes.len(),
                crate::progname::get()
            )));
        }

        let sig = crate::crypto::signatures::sign_mldsa87_with_context(
            &private_bytes,
            &payload,
            UCAN_SIGN_CONTEXT,
        )
        .map_err(LitError::encryption)?;
        self.signature = hex::encode(sig);
        Ok(())
    }

    /// Verify the token's ML-DSA-87 signature against `issuer_public_key_hex`.
    ///
    /// For IronVCS DIDs (`did:ironvcs:` / `did:lit:`), this also verifies that
    /// `issuer_public_key_hex` derives `self.issuer`, preventing key-substitution
    /// attacks. Returns `Ok(false)` for unsigned tokens, mismatched issuer keys,
    /// wrong-length signatures, or invalid signatures; returns `Err` for
    /// malformed public-key or signature hex.
    pub fn verify(&self, issuer_public_key_hex: &str) -> Result<bool, LitError> {
        let public_bytes = hex::decode(issuer_public_key_hex)
            .map_err(|e| LitError::invalid_input(format!("Invalid public key hex: {}", e)))?;
        if public_bytes.len() != ic_mldsa::sign87::PUBLIC_KEY_LEN {
            return Err(LitError::invalid_input(format!(
                "Invalid ML-DSA-87 public key length: expected {} bytes, got {} bytes",
                ic_mldsa::sign87::PUBLIC_KEY_LEN,
                public_bytes.len()
            )));
        }

        // Bind IronVCS issuer DIDs to the supplied public key so an attacker
        // cannot pass their own public key alongside a spoofed `issuer` DID.
        if did_suffix(&self.issuer).is_some() {
            let derived = DidKeyPair::from_public_key(issuer_public_key_hex, DidMethod::MlDsa87)?;
            if !same_did(&derived.did, &self.issuer) {
                return Ok(false);
            }
        }

        if self.signature.is_empty() {
            return Ok(false);
        }

        let sig_bytes = hex::decode(&self.signature)
            .map_err(|e| LitError::invalid_input(format!("Invalid signature hex: {}", e)))?;
        let payload = self.payload_bytes()?;

        crate::crypto::signatures::verify_mldsa87_with_context(
            &public_bytes,
            &payload,
            UCAN_SIGN_CONTEXT,
            &sig_bytes,
        )
        .map_err(LitError::invalid_input)
    }

    /// Check if the token is currently valid (not expired, not before)
    pub fn is_valid(&self) -> bool {
        let now = chrono::Utc::now().timestamp();
        if now > self.expiration {
            return false;
        }
        if let Some(nb) = self.not_before {
            if now < nb {
                return false;
            }
        }
        true
    }

    /// Check if this token grants a specific capability using bounded resource
    /// and action matching.
    pub fn has_capability(&self, resource: &str, action: &str) -> bool {
        self.capabilities.iter().any(|cap| {
            resource_matches(&cap.resource, resource) && action_matches(&cap.action, action)
        })
    }

    /// Check if this token covers a full [`Capability`] including caveat
    /// preservation.
    pub fn covers_capability(&self, requested: &Capability) -> bool {
        self.capabilities
            .iter()
            .any(|cap| capability_covers(cap, requested))
    }

    /// Get the content-addressable ID (hash) of this token
    pub fn cid(&self) -> Result<String, LitError> {
        let bytes = self.payload_bytes()?;
        let hash = Sha3_256::digest(&bytes).map_err(|e| LitError::Encryption(e.to_string()))?;
        Ok(hex::encode(hash))
    }

    /// Delegate a subset of capabilities to another agent (create a signed child UCAN).
    ///
    /// Enforces:
    /// 1. Parent token is currently valid (`is_valid()`).
    /// 2. Parent token verifies under `parent_issuer_public_key_hex` (including
    ///    issuer DID binding).
    /// 3. `delegator` is `self.audience` (matching across `did:ironvcs:` / `did:lit:`),
    ///    uses `DidMethod::MlDsa87`, and holds a matching private key.
    /// 4. Requested capabilities are non-empty and attenuated from `self`
    ///    (bounded resources, actions, and preserved caveats).
    /// 5. Child expiration is capped at `self.expiration` and `not_before` is
    ///    never earlier than `self.not_before`.
    /// 6. Child token is signed with `delegator`'s ML-DSA-87 secret key and
    ///    self-verified before returning.
    pub fn delegate(
        &self,
        parent_issuer_public_key_hex: &str,
        delegator: &DidKeyPair,
        new_audience: String,
        capabilities: Vec<Capability>,
        duration_secs: i64,
    ) -> Result<UcanToken, LitError> {
        if !self.is_valid() {
            return Err(LitError::general(
                "Cannot delegate from an expired or not-yet-valid parent UCAN token",
            ));
        }

        if !self.verify(parent_issuer_public_key_hex)? {
            return Err(LitError::encryption(
                "Cannot delegate from a parent UCAN token whose signature failed verification",
            ));
        }

        if !same_did(&delegator.did, &self.audience) {
            return Err(LitError::general(format!(
                "Delegator DID '{}' does not match parent token audience '{}'",
                delegator.did, self.audience
            )));
        }

        if delegator.method != DidMethod::MlDsa87 {
            return Err(LitError::not_implemented(format!(
                "Cannot delegate UCAN with {} identity; ML-DSA-87 is required",
                delegator.method
            )));
        }

        let delegator_sk = delegator.private_key.as_deref().ok_or_else(|| {
            LitError::invalid_input("Delegator keypair has no private key available for signing")
        })?;

        // Verify delegator.public_key matches delegator.did
        let derived_delegator =
            DidKeyPair::from_public_key(&delegator.public_key, DidMethod::MlDsa87)?;
        if !same_did(&derived_delegator.did, &delegator.did) {
            return Err(LitError::invalid_input(
                "Delegator public key does not match delegator DID",
            ));
        }

        if new_audience.trim().is_empty() {
            return Err(LitError::invalid_input(
                "Delegation audience DID must not be empty",
            ));
        }

        if duration_secs <= 0 {
            return Err(LitError::invalid_input(
                "Delegation duration must be positive",
            ));
        }

        if capabilities.is_empty() {
            return Err(LitError::invalid_input(
                "Delegation must specify at least one capability",
            ));
        }

        // Verify all delegated capabilities are a bounded subset of parent (preserving caveats)
        for cap in &capabilities {
            if !self.covers_capability(cap) {
                return Err(LitError::general(format!(
                    "Cannot delegate capability '{}:{}' — not held by parent token",
                    cap.resource, cap.action
                )));
            }
        }

        let now = chrono::Utc::now().timestamp();
        let parent_cid = self.cid()?;
        let mut child = UcanToken::new(
            delegator.did.clone(),
            new_audience,
            capabilities,
            duration_secs,
        );
        // Never extend lifetime past the parent token's validity window.
        child.expiration = now.saturating_add(duration_secs).min(self.expiration);
        child.not_before = Some(now.max(self.not_before.unwrap_or(now)));
        if let Some(nbf) = child.not_before {
            if nbf > child.expiration {
                return Err(LitError::general(
                    "Parent UCAN token validity window has elapsed",
                ));
            }
        }

        child.proof.push(parent_cid);
        for p in &self.proof {
            child.proof.push(p.clone());
        }

        child.sign(delegator_sk)?;
        if !child.verify(&delegator.public_key)? {
            return Err(LitError::encryption(
                "Delegator private key does not match delegator public key",
            ));
        }

        Ok(child)
    }

    /// Verify this token and its entire delegation proof chain up to the root token.
    ///
    /// `resolve_public_key` maps each issuer DID along the chain to its
    /// hex-encoded ML-DSA-87 public key.
    pub fn verify_with_proofs<F>(
        &self,
        proofs: &[UcanToken],
        resolve_public_key: F,
    ) -> Result<(), LitError>
    where
        F: Fn(&str) -> Result<String, LitError>,
    {
        let mut by_cid: HashMap<String, &UcanToken> = HashMap::with_capacity(proofs.len());
        for token in proofs {
            by_cid.insert(token.cid()?, token);
        }

        let mut visited: HashSet<String> = HashSet::new();
        let mut current: &UcanToken = self;

        for depth in 0..=MAX_PROOF_CHAIN_DEPTH {
            let current_cid = current.cid()?;
            if !visited.insert(current_cid.clone()) {
                return Err(LitError::general(
                    "Cycle detected in UCAN delegation proof chain",
                ));
            }

            if !current.is_valid() {
                return Err(LitError::general(format!(
                    "UCAN token {} is expired or not yet valid",
                    &current_cid[..16]
                )));
            }

            let issuer_pk = resolve_public_key(&current.issuer)?;
            if !current.verify(&issuer_pk)? {
                return Err(LitError::encryption(format!(
                    "UCAN token {} failed ML-DSA-87 signature verification for issuer {}",
                    &current_cid[..16],
                    current.issuer
                )));
            }

            if current.proof.is_empty() {
                return Ok(());
            }

            if depth == MAX_PROOF_CHAIN_DEPTH {
                return Err(LitError::general(format!(
                    "UCAN proof chain exceeds maximum depth of {}",
                    MAX_PROOF_CHAIN_DEPTH
                )));
            }

            let parent_cid = &current.proof[0];
            let parent = by_cid.get(parent_cid).ok_or_else(|| {
                LitError::general(format!(
                    "Missing parent UCAN proof token {} in delegation chain",
                    parent_cid
                ))
            })?;

            if current.proof[1..] != parent.proof[..] {
                return Err(LitError::general(format!(
                    "UCAN token {} proof ancestry does not match parent token {}",
                    &current_cid[..16],
                    parent_cid
                )));
            }

            if !same_did(&parent.audience, &current.issuer) {
                return Err(LitError::general(format!(
                    "Broken UCAN chain of custody: parent audience '{}' does not match child issuer '{}'",
                    parent.audience, current.issuer
                )));
            }

            if current.expiration > parent.expiration {
                return Err(LitError::general(format!(
                    "UCAN token {} expiration exceeds parent token expiration",
                    &current_cid[..16]
                )));
            }

            if let Some(parent_nbf) = parent.not_before {
                match current.not_before {
                    Some(child_nbf) if child_nbf >= parent_nbf => {}
                    _ => {
                        return Err(LitError::general(format!(
                            "UCAN token {} is valid before its parent token",
                            &current_cid[..16]
                        )));
                    }
                }
            }

            for cap in &current.capabilities {
                if !parent.covers_capability(cap) {
                    return Err(LitError::general(format!(
                        "UCAN token {} escalates capability '{}:{}' beyond parent token",
                        &current_cid[..16],
                        cap.resource,
                        cap.action
                    )));
                }
            }

            current = parent;
        }

        Err(LitError::general(
            "UCAN proof chain verification terminated unexpectedly",
        ))
    }

    fn payload_bytes(&self) -> Result<Vec<u8>, LitError> {
        // Serialize everything except signature for hashing/signing
        let payload = serde_json::json!({
            "version": self.version,
            "issuer": self.issuer,
            "audience": self.audience,
            "capabilities": self.capabilities,
            "expiration": self.expiration,
            "not_before": self.not_before,
            "nonce": self.nonce,
            "proof": self.proof,
        });
        serde_json::to_vec(&payload)
            .map_err(|e| LitError::general(format!("Failed to serialize UCAN: {}", e)))
    }
}

/// Store for managing UCAN tokens
pub fn ucan_dir(repo_root: &Path) -> std::path::PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("ucan")
}

/// Save a signed UCAN token
pub fn save_token(repo_root: &Path, token: &UcanToken) -> Result<String, LitError> {
    if token.signature.is_empty() {
        return Err(LitError::invalid_input(
            "Refusing to store an unsigned UCAN token",
        ));
    }

    let dir = ucan_dir(repo_root);
    fs::create_dir_all(&dir)
        .map_err(|e| LitError::io(format!("Failed to create UCAN dir: {}", e)))?;

    let cid = token.cid()?;
    let path = dir.join(format!("{}.json", &cid[..16]));
    let json = serde_json::to_string_pretty(token)
        .map_err(|e| LitError::general(format!("Failed to serialize token: {}", e)))?;
    fs::write(&path, json).map_err(|e| LitError::io(format!("Failed to write token: {}", e)))?;
    Ok(cid)
}

/// Load valid UCAN tokens for a given audience (or all valid tokens when
/// `audience_did` is empty).
pub fn load_tokens_for(repo_root: &Path, audience_did: &str) -> Result<Vec<UcanToken>, LitError> {
    let dir = ucan_dir(repo_root);
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut tokens = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| LitError::io(format!("IO error: {}", e)))? {
        let entry = entry.map_err(|e| LitError::io(format!("IO error: {}", e)))?;
        if entry.path().extension().is_some_and(|e| e == "json") {
            if let Ok(json) = fs::read_to_string(entry.path()) {
                if let Ok(token) = serde_json::from_str::<UcanToken>(&json) {
                    let audience_ok =
                        audience_did.is_empty() || same_did(&token.audience, audience_did);
                    if audience_ok && token.is_valid() {
                        tokens.push(token);
                    }
                }
            }
        }
    }
    Ok(tokens)
}

/// Revoke a UCAN token by full CID or hex prefix.
///
/// Rejects non-hex input so a crafted CID cannot traverse outside `.ironvcs/ucan/`.
pub fn revoke_token(repo_root: &Path, cid_prefix: &str) -> Result<(), LitError> {
    if cid_prefix.is_empty() || !cid_prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(LitError::invalid_input(
            "Invalid UCAN token CID: expected a non-empty hexadecimal CID or prefix",
        ));
    }
    let normalized = cid_prefix.to_ascii_lowercase();
    let dir = ucan_dir(repo_root);
    if !dir.exists() {
        return Err(LitError::general(format!(
            "Token not found: {}",
            cid_prefix
        )));
    }

    // Direct lookup when at least the 16-char filename prefix was provided
    if normalized.len() >= 16 {
        let path = dir.join(format!("{}.json", &normalized[..16]));
        if path.exists() {
            if normalized.len() > 16 {
                let json = fs::read_to_string(&path)
                    .map_err(|e| LitError::io(format!("Failed to read token: {}", e)))?;
                let token: UcanToken = serde_json::from_str(&json)
                    .map_err(|e| LitError::general(format!("Failed to parse token: {}", e)))?;
                if !token.cid()?.starts_with(&normalized) {
                    return Err(LitError::general(format!(
                        "Token not found: {}",
                        cid_prefix
                    )));
                }
            }
            fs::remove_file(&path)
                .map_err(|e| LitError::io(format!("Failed to revoke token: {}", e)))?;
            return Ok(());
        }
        return Err(LitError::general(format!(
            "Token not found: {}",
            cid_prefix
        )));
    }

    // Short prefix lookup (< 16 hex chars): match uniquely
    let mut matches = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| LitError::io(format!("IO error: {}", e)))? {
        let entry = entry.map_err(|e| LitError::io(format!("IO error: {}", e)))?;
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if stem.starts_with(&normalized) {
                    matches.push(path);
                }
            }
        }
    }

    match matches.len() {
        0 => Err(LitError::general(format!(
            "Token not found: {}",
            cid_prefix
        ))),
        1 => fs::remove_file(&matches[0])
            .map_err(|e| LitError::io(format!("Failed to revoke token: {}", e))),
        n => Err(LitError::invalid_input(format!(
            "Ambiguous token CID prefix '{}' matches {} tokens; provide a longer prefix",
            cid_prefix, n
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::ErrorCode;

    fn ml_dsa_identity() -> DidKeyPair {
        DidKeyPair::generate(DidMethod::MlDsa87).unwrap()
    }

    fn issue_signed(
        issuer: &DidKeyPair,
        audience: &str,
        capabilities: Vec<Capability>,
        duration_secs: i64,
    ) -> UcanToken {
        let mut token = UcanToken::new(
            issuer.did.clone(),
            audience.to_string(),
            capabilities,
            duration_secs,
        );
        token.sign(issuer.private_key.as_deref().unwrap()).unwrap();
        token
    }

    #[test]
    fn test_ucan_creation_and_mldsa87_sign_verify_roundtrip() {
        let root = ml_dsa_identity();
        let agent = ml_dsa_identity();

        let token = issue_signed(
            &root,
            &agent.did,
            vec![Capability {
                resource: "branch:main".to_string(),
                action: "push".to_string(),
                caveats: None,
            }],
            3600,
        );

        assert!(token.is_valid());
        assert!(token.has_capability("branch:main", "push"));
        assert!(!token.has_capability("branch:main", "delete"));
        assert_eq!(
            hex::decode(&token.signature).unwrap().len(),
            ic_mldsa::sign87::SIGNATURE_LEN
        );

        // Genuine signature verifies under issuer's public key
        assert!(token.verify(&root.public_key).unwrap());

        // Independent key rejects the token
        assert!(!token.verify(&agent.public_key).unwrap());

        // Unsigned token does NOT verify
        let unsigned = UcanToken::new(root.did.clone(), agent.did.clone(), vec![], 3600);
        assert!(!unsigned.verify(&root.public_key).unwrap());

        // Tampering with capabilities invalidates the signature
        let mut tampered = token.clone();
        tampered.capabilities[0].action = "*".to_string();
        assert!(!tampered.verify(&root.public_key).unwrap());

        // Tampering with expiration invalidates the signature
        let mut extended = token.clone();
        extended.expiration += 1000;
        assert!(!extended.verify(&root.public_key).unwrap());

        // Key-substitution forgery (attacker signs token claiming victim as issuer) fails
        let mut spoofed = UcanToken::new(
            root.did.clone(),
            agent.did.clone(),
            vec![Capability {
                resource: "*".to_string(),
                action: "*".to_string(),
                caveats: None,
            }],
            3600,
        );
        spoofed.sign(agent.private_key.as_deref().unwrap()).unwrap();
        assert!(!spoofed.verify(&root.public_key).unwrap());
        assert!(!spoofed.verify(&agent.public_key).unwrap());
    }

    #[test]
    fn did_signature_cannot_be_replayed_as_ucan_signature() {
        let issuer = ml_dsa_identity();
        let audience = ml_dsa_identity();

        let mut token = UcanToken::new(
            issuer.did.clone(),
            audience.did.clone(),
            vec![Capability {
                resource: "branch:main".to_string(),
                action: "push".to_string(),
                caveats: None,
            }],
            3600,
        );
        let payload = token.payload_bytes().unwrap();
        // Sign the exact UCAN payload with DidKeyPair::sign (context "ironvcs-did-v1")
        let did_sig = issuer.sign(&payload).unwrap();
        token.signature = hex::encode(did_sig);

        // Domain separation ("ironvcs-ucan-v1" vs "ironvcs-did-v1") rejects replay
        assert!(!token.verify(&issuer.public_key).unwrap());
    }

    #[test]
    fn resource_matching_enforces_boundaries_and_rejects_traversal() {
        // Defect 2 regression tests: exact resources never match unrelated prefixes
        assert!(resource_matches("repo/a", "repo/a"));
        assert!(!resource_matches("repo/a", "repo/anything"));
        assert!(!resource_matches("repo/a", "repo/a/sub"));
        assert!(!resource_matches("branch:main", "branch:main-prod"));
        assert!(!resource_matches("branch:main", "branch:maintenance"));
        assert!(!resource_matches("", "branch:main"));
        assert!(!resource_matches("branch:main", ""));

        // Mid-segment wildcard without delimiter does NOT act as prefix wildcard
        assert!(!resource_matches("repo/a*", "repo/anything"));
        assert!(resource_matches("repo/a*", "repo/a*"));

        // Delimited wildcards work cleanly
        assert!(resource_matches("branch:*", "branch:main"));
        assert!(resource_matches("branch:*", "branch:feature/x"));
        assert!(!resource_matches("branch:*", "branch:"));
        assert!(!resource_matches("branch:*", "branches:main"));

        assert!(resource_matches("file:src/*", "file:src/lib.rs"));
        assert!(resource_matches("file:src/*", "file:src/identity/ucan.rs"));
        assert!(resource_matches("file:src/*", "file:src/sub/*"));
        assert!(!resource_matches("file:src/*", "file:src2/lib.rs"));
        assert!(!resource_matches("file:src/sub/*", "file:src/*"));

        // Path traversal is blocked even under wildcards
        assert!(!resource_matches(
            "file:src/*",
            "file:src/../.ironvcs/identity/did.json"
        ));
        assert!(!resource_matches("*", "file:src/../secret"));
        assert!(!resource_matches("repo/a/*", "repo/a/../b"));

        // Global wildcard
        assert!(resource_matches("*", "branch:main"));
        assert!(!resource_matches("branch:main", "*"));
    }

    #[test]
    fn test_ucan_expiration() {
        let mut token = UcanToken::new(
            "did:ironvcs:a".to_string(),
            "did:ironvcs:b".to_string(),
            vec![],
            -1, // Already expired
        );
        token.not_before = None;
        assert!(!token.is_valid());
    }

    #[test]
    fn test_ucan_delegation_is_verified_attenuated_and_signed() {
        let root = ml_dsa_identity();
        let agent1 = ml_dsa_identity();
        let agent2 = ml_dsa_identity();

        let parent = issue_signed(
            &root,
            &agent1.did,
            vec![Capability {
                resource: "branch:*".to_string(),
                action: "*".to_string(),
                caveats: None,
            }],
            3600,
        );

        let child = parent
            .delegate(
                &root.public_key,
                &agent1,
                agent2.did.clone(),
                vec![Capability {
                    resource: "branch:feature".to_string(),
                    action: "push".to_string(),
                    caveats: None,
                }],
                1800,
            )
            .unwrap();

        assert_eq!(child.issuer, agent1.did);
        assert_eq!(child.audience, agent2.did);
        assert_eq!(child.proof, vec![parent.cid().unwrap()]);
        assert!(!child.signature.is_empty());
        assert!(child.verify(&agent1.public_key).unwrap());
        assert!(child.expiration <= parent.expiration);

        // Full chain verification succeeds
        let resolver = |did: &str| -> Result<String, LitError> {
            if same_did(did, &root.did) {
                Ok(root.public_key.clone())
            } else if same_did(did, &agent1.did) {
                Ok(agent1.public_key.clone())
            } else {
                Err(LitError::general("unknown did"))
            }
        };
        child.verify_with_proofs(&[parent], resolver).unwrap();
    }

    #[test]
    fn delegate_rejects_expired_unsigned_forged_and_escalating_parents() {
        let root = ml_dsa_identity();
        let agent1 = ml_dsa_identity();
        let agent2 = ml_dsa_identity();
        let bystander = ml_dsa_identity();

        // 1. Expired parent cannot delegate
        let mut expired = UcanToken::new(
            root.did.clone(),
            agent1.did.clone(),
            vec![Capability {
                resource: "branch:*".to_string(),
                action: "push".to_string(),
                caveats: None,
            }],
            -10,
        );
        expired.not_before = None;
        expired.sign(root.private_key.as_deref().unwrap()).unwrap();
        assert!(expired
            .delegate(
                &root.public_key,
                &agent1,
                agent2.did.clone(),
                vec![Capability {
                    resource: "branch:dev".to_string(),
                    action: "push".to_string(),
                    caveats: None,
                }],
                600,
            )
            .is_err());

        // 2. Unsigned parent cannot delegate
        let unsigned = UcanToken::new(
            root.did.clone(),
            agent1.did.clone(),
            vec![Capability {
                resource: "branch:*".to_string(),
                action: "push".to_string(),
                caveats: None,
            }],
            3600,
        );
        assert!(unsigned
            .delegate(
                &root.public_key,
                &agent1,
                agent2.did.clone(),
                vec![Capability {
                    resource: "branch:dev".to_string(),
                    action: "push".to_string(),
                    caveats: None,
                }],
                600,
            )
            .is_err());

        // 3. Narrow resource cannot delegate broader prefix (repo/a -> repo/anything)
        let narrow = issue_signed(
            &root,
            &agent1.did,
            vec![Capability {
                resource: "repo/a".to_string(),
                action: "push".to_string(),
                caveats: None,
            }],
            3600,
        );
        assert!(narrow
            .delegate(
                &root.public_key,
                &agent1,
                agent2.did.clone(),
                vec![Capability {
                    resource: "repo/anything".to_string(),
                    action: "push".to_string(),
                    caveats: None,
                }],
                600,
            )
            .is_err());

        // 4. Bystander (not parent.audience) cannot delegate
        assert!(narrow
            .delegate(
                &root.public_key,
                &bystander,
                agent2.did.clone(),
                vec![Capability {
                    resource: "repo/a".to_string(),
                    action: "push".to_string(),
                    caveats: None,
                }],
                600,
            )
            .is_err());

        // 5. Stripping caveats during delegation is refused
        let caveated = issue_signed(
            &root,
            &agent1.did,
            vec![Capability {
                resource: "branch:feature".to_string(),
                action: "push".to_string(),
                caveats: Some(serde_json::json!({ "max_commits": 3 })),
            }],
            3600,
        );
        assert!(caveated
            .delegate(
                &root.public_key,
                &agent1,
                agent2.did.clone(),
                vec![Capability {
                    resource: "branch:feature".to_string(),
                    action: "push".to_string(),
                    caveats: None,
                }],
                600,
            )
            .is_err());

        // 6. Delegation clamps expiration to parent.expiration (never extends lifetime)
        let short_parent = issue_signed(
            &root,
            &agent1.did,
            vec![Capability {
                resource: "repo/a".to_string(),
                action: "push".to_string(),
                caveats: None,
            }],
            120,
        );
        let child = short_parent
            .delegate(
                &root.public_key,
                &agent1,
                agent2.did.clone(),
                vec![Capability {
                    resource: "repo/a".to_string(),
                    action: "push".to_string(),
                    caveats: None,
                }],
                999_999,
            )
            .unwrap();
        assert!(child.expiration <= short_parent.expiration);
    }

    #[test]
    fn verify_with_proofs_rejects_tampered_multi_hop_chains() {
        let root = ml_dsa_identity();
        let agent1 = ml_dsa_identity();
        let agent2 = ml_dsa_identity();
        let agent3 = ml_dsa_identity();

        let p0 = issue_signed(
            &root,
            &agent1.did,
            vec![Capability {
                resource: "file:src/*".to_string(),
                action: "*".to_string(),
                caveats: None,
            }],
            3600,
        );
        let p1 = p0
            .delegate(
                &root.public_key,
                &agent1,
                agent2.did.clone(),
                vec![Capability {
                    resource: "file:src/identity/*".to_string(),
                    action: "commit".to_string(),
                    caveats: None,
                }],
                1800,
            )
            .unwrap();
        let p2 = p1
            .delegate(
                &agent1.public_key,
                &agent2,
                agent3.did.clone(),
                vec![Capability {
                    resource: "file:src/identity/ucan.rs".to_string(),
                    action: "commit".to_string(),
                    caveats: None,
                }],
                900,
            )
            .unwrap();

        let resolver = |did: &str| -> Result<String, LitError> {
            for kp in [&root, &agent1, &agent2, &agent3] {
                if same_did(did, &kp.did) {
                    return Ok(kp.public_key.clone());
                }
            }
            Err(LitError::general("unknown did"))
        };

        // Valid 3-hop chain passes
        p2.verify_with_proofs(&[p0.clone(), p1.clone()], resolver)
            .unwrap();

        // Missing root proof fails
        assert!(p2
            .verify_with_proofs(std::slice::from_ref(&p1), resolver)
            .is_err());

        // Manually crafted child that escalates expiration past parent fails chain check
        let mut forged_exp = UcanToken::new(
            agent2.did.clone(),
            agent3.did.clone(),
            vec![Capability {
                resource: "file:src/identity/ucan.rs".to_string(),
                action: "commit".to_string(),
                caveats: None,
            }],
            999_999,
        );
        forged_exp.proof = vec![p1.cid().unwrap(), p0.cid().unwrap()];
        forged_exp
            .sign(agent2.private_key.as_deref().unwrap())
            .unwrap();
        assert!(forged_exp
            .verify_with_proofs(&[p0.clone(), p1.clone()], resolver)
            .is_err());

        // Manually crafted child that escalates resource past parent fails chain check
        let mut forged_cap = UcanToken::new(
            agent2.did.clone(),
            agent3.did.clone(),
            vec![Capability {
                resource: "file:src/main.rs".to_string(),
                action: "commit".to_string(),
                caveats: None,
            }],
            600,
        );
        forged_cap.expiration = p1.expiration;
        forged_cap.proof = vec![p1.cid().unwrap(), p0.cid().unwrap()];
        forged_cap
            .sign(agent2.private_key.as_deref().unwrap())
            .unwrap();
        assert!(forged_cap.verify_with_proofs(&[p0, p1], resolver).is_err());
    }

    #[test]
    fn store_roundtrip_full_cid_revocation_and_path_traversal_rejection() {
        let temp = tempfile::tempdir().unwrap();
        let root = ml_dsa_identity();
        let agent = ml_dsa_identity();

        // Unsigned token cannot be stored
        let unsigned = UcanToken::new(root.did.clone(), agent.did.clone(), vec![], 3600);
        assert_eq!(
            save_token(temp.path(), &unsigned).unwrap_err().code(),
            ErrorCode::InvalidInput
        );

        let token = issue_signed(
            &root,
            &agent.did,
            vec![Capability {
                resource: "branch:main".to_string(),
                action: "push".to_string(),
                caveats: None,
            }],
            3600,
        );
        let cid = save_token(temp.path(), &token).unwrap();

        // List with empty audience returns all valid tokens; legacy did:lit: alias matches too
        assert_eq!(load_tokens_for(temp.path(), "").unwrap().len(), 1);
        let legacy_aud = format!("did:lit:{}", did_suffix(&agent.did).unwrap());
        assert_eq!(load_tokens_for(temp.path(), &legacy_aud).unwrap().len(), 1);

        // Path traversal CID is rejected
        assert_eq!(
            revoke_token(temp.path(), "../../config")
                .unwrap_err()
                .code(),
            ErrorCode::InvalidInput
        );

        // Full 64-char CID revokes cleanly (previously only 16-char prefix worked)
        revoke_token(temp.path(), &cid).unwrap();
        assert!(load_tokens_for(temp.path(), "").unwrap().is_empty());
    }
}
