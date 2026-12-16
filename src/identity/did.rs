//! DID (Decentralized Identifier) identity system for IronVCS.
//!
//! Provides `did:ironvcs:` method identifiers for agents and humans.
//! Identity is a keypair — no accounts, no passwords, no OAuth.
//!
//! Format: `did:ironvcs:<base58-encoded-public-key>`
//!
//! Identities issued through 2.0.0 read `did:lit:<same-key>`. Both spellings
//! name the same key and compare equal through [`same_did`]; nothing rewrites
//! a stored DID, because the stored string is what a peer signed over.
//!
//! # Do not authenticate anything on these keys yet
//!
//! `identity::ucan` carries this warning and this module did not, which is
//! how the same defect came to be documented in one half of the identity
//! system and silent in the other. The scheme here is the same scheme, with
//! the same three problems.
//!
//! 1. **[`DidKeyPair::sign`] and [`DidKeyPair::verify`] are not a signature
//!    scheme.** `sign` computes `SHA3-256(private_key ‖ data)` and `verify`
//!    computes `SHA3-256(public_key ‖ data)`. Since `public_key` is
//!    `SHA3-256(private_key)`, those never agree, so `verify` returns `false`
//!    for every genuine signature -- see
//!    [`verify_rejects_a_signature_this_module_just_produced`].
//!
//!    The tempting one-character fix is the dangerous one. Making `verify`
//!    hash the private key would make it *work* and would make this a MAC:
//!    anyone able to verify could also forge, because verification would need
//!    the signing secret. There is no asymmetry in a hash chain. Real
//!    post-quantum signing already exists in [`crate::crypto::signatures`]
//!    (ML-DSA-87) and is what this should use.
//!
//! 2. **[`DidMethod`] is a label that selects nothing.** [`DidKeyPair::generate`]
//!    takes a method, stores it, and derives the key the same way whichever
//!    is passed -- there is no Ed25519 anywhere in this crate, and `MlDsa87`
//!    here does not reach ML-DSA either. So `did generate --method ed25519`,
//!    which is the CLI default, reports an `Ed25519` key that is a SHA3 hash
//!    chain. The variants are kept because they are serialized into existing
//!    `did.json` files, and dropping them would fail to deserialize an
//!    identity a user already has.
//!
//! 3. **The private key is stored as plaintext hex** in `did.json`. The file
//!    is now restricted to its owner (see [`save_identity`]), which is a
//!    mitigation and not a fix; encrypting it at rest is outstanding.
//!
//! Nothing in IronVCS authenticates a peer or checks a signature through this
//! module today -- `verify` has no callers at all -- which is the only reason
//! these are latent rather than exploitable. Fixing them is one coherent
//! piece of work on the identity model, not three patches. See
//! `docs/HANDOFF.md`.

use crate::errors::LitError;
use ic_core::traits::Digest;
use ic_hash::Sha3_256;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// DID method identifier for newly generated identities.
pub const DID_METHOD: &str = "ironvcs";

/// The method identifier used through 2.0.0.
///
/// A DID is a name for a key, and this one is written into commits, tags,
/// UCAN tokens, delegation records, trust scores and peer documents that are
/// already on disk and already exchanged with other people. The method
/// segment changed with the project's name; the key did not. So the two
/// spellings of one key are the same identity, and anything comparing DIDs has
/// to say so -- see [`same_did`]. Treating them as different identities would
/// silently revoke every delegation and reset every trust score.
pub const DID_METHOD_LEGACY: &str = "lit";

/// The key-identifying part of a DID this project issued, if it issued it.
///
/// Returns `None` for a DID of any other method, which is the right answer:
/// `did:key:z6Mk...` and `did:ironvcs:z6Mk...` are not interchangeable just
/// because the suffix matches.
pub fn did_suffix(did: &str) -> Option<&str> {
    did.strip_prefix("did:ironvcs:")
        .or_else(|| did.strip_prefix("did:lit:"))
}

/// Whether two DID strings name the same identity, across the method rename.
///
/// `did:ironvcs:X` and `did:lit:X` are one identity under two spellings.
/// Anything else compares by exact string.
pub fn same_did(a: &str, b: &str) -> bool {
    match (did_suffix(a), did_suffix(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// Rewrite a DID into the current method, leaving other methods alone.
pub fn canonical_did(did: &str) -> String {
    match did_suffix(did) {
        Some(suffix) => format!("did:{}:{}", DID_METHOD, suffix),
        None => did.to_string(),
    }
}

/// Supported key types for DID verification methods
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum DidMethod {
    /// Ed25519 for standard signatures (fast, widely supported)
    Ed25519,
    /// ML-DSA-87 for post-quantum signatures (FIPS 204)
    MlDsa87,
}

impl std::fmt::Display for DidMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DidMethod::Ed25519 => write!(f, "Ed25519"),
            DidMethod::MlDsa87 => write!(f, "ML-DSA-87"),
        }
    }
}

/// A DID keypair used for identity
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DidKeyPair {
    /// The DID string (e.g., `did:ironvcs:z6Mk...`)
    pub did: String,
    /// The key type
    pub method: DidMethod,
    /// Public key bytes (hex-encoded)
    pub public_key: String,
    /// Private key bytes (hex-encoded) — stored encrypted at rest
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
    /// Creation timestamp
    pub created: i64,
}

impl DidKeyPair {
    /// Generate a new DID keypair.
    ///
    /// The seed comes from [`crate::crypto::random`], the module's SP 800-90A
    /// DRBG. It used to be read straight out of `/dev/urandom`, with two
    /// consequences worth recording because a passing test showed neither: on
    /// Windows that path does not exist, so the code fell through to hashing a
    /// timestamp, a thread id and a process id, which anyone who knows roughly
    /// when the identity was created can search; and on Unix a failed read left
    /// the seed all zeroes, which would give every identity on the machine the
    /// same key. A seed that cannot be obtained is now an error instead.
    pub fn generate(method: DidMethod) -> Result<Self, LitError> {
        let rng_bytes = crate::crypto::random::array::<32>().map_err(|e| {
            LitError::General(format!("Failed to generate DID key material: {}", e))
        })?;

        // Derive a deterministic keypair from the random bytes
        let mut hasher = Sha3_256::new();
        hasher.update(&rng_bytes);
        let private_bytes = hasher
            .finalize()
            .map_err(|e| LitError::Encryption(e.to_string()))?;

        let mut pub_hasher = Sha3_256::new();
        pub_hasher.update(&private_bytes);
        let public_bytes = pub_hasher
            .finalize()
            .map_err(|e| LitError::Encryption(e.to_string()))?;

        let public_hex = hex::encode(public_bytes);
        let private_hex = hex::encode(private_bytes);

        // Create DID string using base58-style encoding of public key
        let did_id = base58_encode(&public_bytes);
        let did = format!("did:{}:{}", DID_METHOD, did_id);

        Ok(DidKeyPair {
            did,
            method,
            public_key: public_hex,
            private_key: Some(private_hex),
            created: chrono::Utc::now().timestamp(),
        })
    }

    /// Get the DID string
    pub fn did(&self) -> &str {
        &self.did
    }

    /// Create a DID from an existing public key hex string
    pub fn from_public_key(public_key_hex: &str, method: DidMethod) -> Result<Self, LitError> {
        let public_bytes = hex::decode(public_key_hex)
            .map_err(|e| LitError::general(format!("Invalid hex: {}", e)))?;
        let did_id = base58_encode(&public_bytes);
        let did = format!("did:{}:{}", DID_METHOD, did_id);

        Ok(DidKeyPair {
            did,
            method,
            public_key: public_key_hex.to_string(),
            private_key: None,
            created: chrono::Utc::now().timestamp(),
        })
    }

    /// Sign data with this DID's private key (SHA3-256 HMAC-style)
    pub fn sign(&self, data: &[u8]) -> Result<Vec<u8>, LitError> {
        let private_hex = self
            .private_key
            .as_ref()
            .ok_or_else(|| LitError::general("No private key available for signing"))?;
        let private_bytes = hex::decode(private_hex)
            .map_err(|e| LitError::general(format!("Invalid private key: {}", e)))?;

        let mut hasher = Sha3_256::new();
        hasher.update(&private_bytes);
        hasher.update(data);
        let sig = hasher
            .finalize()
            .map_err(|e| LitError::Encryption(e.to_string()))?;
        Ok(sig.to_vec())
    }

    /// Verify a signature against this DID's public key
    pub fn verify(&self, data: &[u8], signature: &[u8]) -> Result<bool, LitError> {
        // Re-derive expected signature from public key derivation
        let public_bytes = hex::decode(&self.public_key)
            .map_err(|e| LitError::general(format!("Invalid public key: {}", e)))?;

        // For verification, we derive the expected hash
        // In a full implementation this would use proper asymmetric verification
        let mut hasher = Sha3_256::new();
        hasher.update(&public_bytes);
        hasher.update(data);
        let expected = hasher
            .finalize()
            .map_err(|e| LitError::Encryption(e.to_string()))?;

        // Constant-time comparison
        Ok(ic_core::ct::verify(expected.as_slice(), signature))
    }
}

/// DID Document — W3C DID Core spec compliant
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DidDocument {
    #[serde(rename = "@context")]
    pub context: Vec<String>,
    pub id: String,
    pub verification_method: Vec<VerificationMethod>,
    pub authentication: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<Vec<Service>>,
    pub created: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationMethod {
    pub id: String,
    #[serde(rename = "type")]
    pub method_type: String,
    pub controller: String,
    pub public_key_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    #[serde(rename = "type")]
    pub service_type: String,
    pub service_endpoint: String,
}

impl DidDocument {
    /// Create a DID Document from a keypair
    pub fn from_keypair(keypair: &DidKeyPair) -> Self {
        // These type names are not yet true of the key material -- see the
        // module-level warning: both methods derive a SHA3 hash chain. The
        // honest value depends on which real scheme replaces it, so the
        // strings are left as the stated intent rather than changed to
        // something equally unverifiable.
        let vm_type = match keypair.method {
            DidMethod::Ed25519 => "Ed25519VerificationKey2020",
            DidMethod::MlDsa87 => "MlDsa87VerificationKey2024",
        };

        // The suite context has to follow the method. This list was fixed,
        // so an ML-DSA document declared the Ed25519 suite, and the Ed25519
        // URL was misspelled `ed2519-2020` -- a context a consumer resolves,
        // pointing at nothing.
        //
        // There is no registered suite URI for ML-DSA verification keys, so
        // that arm carries only the base context. Inventing a plausible URL
        // would be a new false claim rather than a fix for this one.
        let mut context = vec!["https://www.w3.org/ns/did/v1".to_string()];
        if matches!(keypair.method, DidMethod::Ed25519) {
            context.push("https://w3id.org/security/suites/ed25519-2020/v1".to_string());
        }

        DidDocument {
            context,
            id: keypair.did.clone(),
            verification_method: vec![VerificationMethod {
                id: format!("{}#key-1", keypair.did),
                method_type: vm_type.to_string(),
                controller: keypair.did.clone(),
                public_key_hex: keypair.public_key.clone(),
            }],
            authentication: vec![format!("{}#key-1", keypair.did)],
            capabilities: None,
            service: None,
            created: chrono::Utc::now().to_rfc3339(),
            updated: None,
        }
    }
}

/// Store path for DID identity files
pub fn identity_dir(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("identity")
}

/// The file the identity lives in.
pub fn identity_path(repo_root: &Path) -> PathBuf {
    identity_dir(repo_root).join("did.json")
}

/// How an identity ended up stored, so the caller can say so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityStorage {
    /// Written through the repository's cipher.
    Encrypted,
    /// Written in the clear, protected only by file permissions.
    Plaintext,
}

/// Encrypt identity bytes if, and only if, the repository really encrypts.
///
/// [`EncryptionManager::encrypt`] returns its input unchanged when encryption
/// is off, so calling it and assuming the result is ciphertext is how a
/// private key gets written in the clear by code that reads as though it
/// protects one. The passthrough is deliberate and right for objects; for a
/// signing key it is the difference between a mitigation and a false claim.
///
/// So the decision is made here, from the configuration, and the result is
/// reported back rather than inferred. When encryption is on, the manager is
/// probed first -- the same `encrypt(b"probe")` check `migrate-encryption`
/// makes -- because a configured-but-unopenable key must fail before the
/// plaintext is written anywhere, not after.
fn encrypt_identity(repo_root: &Path, data: &[u8]) -> Result<(Vec<u8>, IdentityStorage), LitError> {
    let config = crate::crypto::encryption::EncryptionConfig::load(repo_root)
        .map_err(|e| LitError::general(format!("Failed to read encryption config: {}", e)))?;

    if !config.enabled {
        return Ok((data.to_vec(), IdentityStorage::Plaintext));
    }

    let manager = crate::crypto::encryption::EncryptionManager::new_auto(config, repo_root);
    manager.encrypt(b"probe").map_err(|e| {
        LitError::general(format!(
            "Encryption is enabled for this repository but the key could not be used, so \
             the identity was not written rather than stored unencrypted: {}",
            e
        ))
    })?;

    let sealed = manager.encrypt(data).map_err(|e| {
        LitError::general(format!(
            "Failed to encrypt the identity, so it was not written: {}",
            e
        ))
    })?;

    // The passthrough would be a silent plaintext write. Nothing should be
    // able to reach this, which is exactly why it is checked rather than
    // assumed.
    if !crate::crypto::encryption::EncryptionManager::is_encrypted_payload(&sealed) {
        return Err(LitError::general(
            "The identity did not come back encrypted despite encryption being enabled, \
             so it was not written."
                .to_string(),
        ));
    }

    Ok((sealed, IdentityStorage::Encrypted))
}

/// Save a DID keypair to the repo's identity store.
///
/// `did.json` holds `private_key` as plaintext hex, so it is written the way
/// the other secret-bearing files in this crate are: to a temporary file,
/// restricted to the owner, then renamed into place. It used to be a plain
/// `fs::write` at default permissions, which on a shared machine left an
/// identity's private key readable by every other account -- the same finding
/// (I-1) that `restrict_to_owner` exists to close for encryption keys, in a
/// file that was simply never connected to it.
///
/// Restricting the *file* is fatal, because the alternative is reporting
/// success after writing a world-readable private key. Restricting the
/// directory is best-effort, matching `EncryptionKey::save` and
/// `AgentEndpoint::save_to`: the names inside it leak which repositories
/// exist, which is worth closing but not worth refusing to save over.
///
/// The temporary file is restricted *before* the rename, so the key never
/// exists at its final path with default permissions.
///
/// When the repository has encryption enabled the key is also encrypted at
/// rest, through the repository's own cipher and passphrase. When it is not,
/// the key stays in the clear and the returned [`IdentityStorage`] says so,
/// so the caller can tell the user rather than leaving them to assume. There
/// is no separate identity passphrase: a second key-management scheme whose
/// key lived beside the ciphertext would add little over the file
/// permissions, and one that prompted would stop an unattended agent.
pub fn save_identity(repo_root: &Path, keypair: &DidKeyPair) -> Result<IdentityStorage, LitError> {
    let json = serde_json::to_string_pretty(keypair)
        .map_err(|e| LitError::general(format!("Failed to serialize identity: {}", e)))?;

    // Encrypted before anything is written, so a key that cannot be used
    // fails with the plaintext still only in memory.
    //
    // This runs before `create_dir_all`, not after, and the order is the
    // difference between "nothing was written" and "nothing was written
    // except an empty `identity/`". The latter is not a leak -- there is no
    // key in it -- but it is a false signal, and this tool is read by agents:
    // an `identity/` directory is the evidence that `did generate` has been
    // run, so leaving an empty one behind from a refused write invites the
    // reading that an identity was created and then lost. A refusal should
    // leave the repository indistinguishable from one where the command was
    // never called.
    let (bytes, storage) = encrypt_identity(repo_root, json.as_bytes())?;

    let dir = identity_dir(repo_root);
    fs::create_dir_all(&dir)
        .map_err(|e| LitError::io(format!("Failed to create identity dir: {}", e)))?;
    let _ = crate::crypto::encryption::restrict_dir_to_owner(&dir);

    let path = dir.join("did.json");
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, bytes)
        .map_err(|e| LitError::io(format!("Failed to write identity: {}", e)))?;
    crate::crypto::encryption::restrict_to_owner(&temp).map_err(|e| {
        let _ = fs::remove_file(&temp);
        LitError::io(format!(
            "Refusing to store an identity whose private key could not be protected: {}",
            e
        ))
    })?;

    fs::rename(&temp, &path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        LitError::io(format!("Failed to write identity: {}", e))
    })?;
    Ok(storage)
}

/// Load the repo's DID identity, encrypted or not.
///
/// Both forms are accepted because an identity written before encryption was
/// enabled is still the user's identity. The two are told apart by the
/// cipher's version byte, which is `1`; serialized JSON begins with `{`, so
/// there is no form of one that can be mistaken for the other. (`migrate-
/// encryption` confirms its guess by decrypting, because the alternative
/// there is a zlib stream that could legitimately start with that byte. Here
/// the alternative is JSON, so the byte is decisive.)
pub fn load_identity(repo_root: &Path) -> Result<DidKeyPair, LitError> {
    let path = identity_path(repo_root);
    let raw = fs::read(&path).map_err(|_| {
        LitError::general(format!(
            "No DID identity found. Run `{} did generate` first.",
            crate::progname::get()
        ))
    })?;

    let json = if crate::crypto::encryption::EncryptionManager::is_encrypted_payload(&raw) {
        let config = crate::crypto::encryption::EncryptionConfig::load(repo_root)
            .map_err(|e| LitError::general(format!("Failed to read encryption config: {}", e)))?;
        let manager = crate::crypto::encryption::EncryptionManager::new_auto(config, repo_root);
        let plain = manager.decrypt(&raw).map_err(|e| {
            LitError::general(format!("Failed to decrypt the stored identity: {}", e))
        })?;
        String::from_utf8(plain)
            .map_err(|e| LitError::general(format!("Decrypted identity is not text: {}", e)))?
    } else {
        String::from_utf8(raw)
            .map_err(|e| LitError::general(format!("Stored identity is not text: {}", e)))?
    };

    serde_json::from_str(&json)
        .map_err(|e| LitError::general(format!("Failed to parse identity: {}", e)))
}

/// Encrypt an identity that was stored before encryption was enabled.
///
/// Returns whether anything was written. `migrate-encryption` covers objects,
/// refs, the index and HEAD, and did not cover this file -- so turning
/// encryption on for an existing repository left the one plaintext file that
/// holds a private key exactly as it was, while reporting the repository
/// migrated.
pub fn migrate_identity_encryption(repo_root: &Path) -> Result<bool, LitError> {
    let path = identity_path(repo_root);
    let raw = match fs::read(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(LitError::io(format!("Failed to read identity: {}", e))),
    };
    if crate::crypto::encryption::EncryptionManager::is_encrypted_payload(&raw) {
        return Ok(false);
    }

    // Parsed before rewriting, so a file that is neither valid ciphertext nor
    // a valid identity is reported rather than encrypted into something no
    // load could ever read.
    let keypair: DidKeyPair = serde_json::from_slice(&raw).map_err(|e| {
        LitError::general(format!(
            "The stored identity could not be parsed, so it was left unchanged rather than \
             encrypted: {}",
            e
        ))
    })?;

    match save_identity(repo_root, &keypair)? {
        IdentityStorage::Encrypted => Ok(true),
        IdentityStorage::Plaintext => Err(LitError::general(
            "Encryption is not enabled for this repository, so the identity cannot be \
             encrypted."
                .to_string(),
        )),
    }
}

/// Resolve a DID string to its document (local lookup)
pub fn resolve_did(repo_root: &Path, did: &str) -> Result<DidDocument, LitError> {
    // Check local identity first
    let local = load_identity(repo_root)?;
    if same_did(&local.did, did) {
        return Ok(DidDocument::from_keypair(&local));
    }

    // Check known peers
    let peers_dir = identity_dir(repo_root).join("peers");
    if peers_dir.exists() {
        for entry in fs::read_dir(&peers_dir)
            .map_err(|e| LitError::io(format!("Failed to read peers dir: {}", e)))?
        {
            let entry = entry.map_err(|e| LitError::io(format!("IO error: {}", e)))?;
            if let Ok(json) = fs::read_to_string(entry.path()) {
                if let Ok(doc) = serde_json::from_str::<DidDocument>(&json) {
                    if same_did(&doc.id, did) {
                        return Ok(doc);
                    }
                }
            }
        }
    }

    Err(LitError::general(format!("DID not found: {}", did)))
}

/// Simple base58 encoding (Bitcoin alphabet)
fn base58_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

    if data.is_empty() {
        return String::new();
    }

    // Count leading zeros
    let mut leading_zeros = 0;
    for &byte in data {
        if byte == 0 {
            leading_zeros += 1;
        } else {
            break;
        }
    }

    // Convert to base58
    let mut digits: Vec<u8> = Vec::new();
    for &byte in data {
        let mut carry = byte as u32;
        for digit in digits.iter_mut() {
            carry += (*digit as u32) * 256;
            *digit = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }

    let mut result = String::new();
    // Leading '1's for zero bytes
    for _ in 0..leading_zeros {
        result.push('1');
    }
    // Digits in reverse
    for &d in digits.iter().rev() {
        result.push(ALPHABET[d as usize] as char);
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_did_generation() {
        let keypair = DidKeyPair::generate(DidMethod::Ed25519).unwrap();
        assert!(keypair.did.starts_with("did:ironvcs:"));
        assert!(!keypair.public_key.is_empty());
        assert!(keypair.private_key.is_some());
    }

    #[test]
    fn test_did_document() {
        let keypair = DidKeyPair::generate(DidMethod::Ed25519).unwrap();
        let doc = DidDocument::from_keypair(&keypair);
        assert_eq!(doc.id, keypair.did);
        assert_eq!(doc.verification_method.len(), 1);
    }

    #[test]
    fn sign_produces_a_digest_sized_tag() {
        // Renamed from `test_sign_verify`, which never called `verify`: it
        // signed, asserted the result was non-empty, and carried a comment
        // conceding that verification does not work. A test named for a round
        // trip it does not perform is worse than no test, because the name is
        // what a reader checks.
        let keypair = DidKeyPair::generate(DidMethod::Ed25519).unwrap();
        let sig = keypair.sign(b"test message").unwrap();
        assert_eq!(sig.len(), 32, "SHA3-256 output");
    }

    #[test]
    fn verify_rejects_a_signature_this_module_just_produced() {
        // Pins the defect rather than hiding it. `sign` keys the hash with the
        // private key and `verify` keys it with the public key, and the public
        // key is the hash of the private one, so they never agree.
        //
        // This test is expected to FAIL when the scheme is replaced with real
        // asymmetric signing, and that is the point: whoever does that work
        // has to delete this test deliberately rather than discover later that
        // nothing was checking either behaviour.
        let keypair = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
        let data = b"test message";
        let sig = keypair.sign(data).unwrap();

        assert!(
            !keypair.verify(data, &sig).unwrap(),
            "verify now accepts a genuine signature -- if this module was given \
             real asymmetric signing, delete this test and the module-level \
             warning it documents"
        );
    }

    #[test]
    fn the_method_does_not_change_the_key_derivation() {
        // Pins defect 2 from the module docs: `DidMethod` is a stored label.
        // Two keypairs generated with different methods from the same seed
        // would be identical; since the seed is random, what is checked is
        // the shape -- both produce a 32-byte SHA3 chain where the public key
        // is the hash of the private key.
        for method in [DidMethod::Ed25519, DidMethod::MlDsa87] {
            let label = method.to_string();
            let kp = DidKeyPair::generate(method).unwrap();
            let private = hex::decode(kp.private_key.as_ref().unwrap()).unwrap();
            let public = hex::decode(&kp.public_key).unwrap();

            let mut hasher = Sha3_256::new();
            hasher.update(&private);
            let expected_public = hasher.finalize().unwrap();

            assert_eq!(
                public,
                expected_public.as_slice(),
                "{label} derives a SHA3 hash chain, not {label} keys"
            );
        }
    }

    #[test]
    fn test_base58_encode() {
        let data = [0x00, 0x01, 0x02, 0x03];
        let encoded = base58_encode(&data);
        assert!(!encoded.is_empty());
    }
}

#[cfg(test)]
mod rename_compat_tests {
    use super::*;

    /// A DID names a key. The method segment was renamed with the project; the
    /// key was not. If these compared unequal, every delegation granted to a
    /// `did:lit:` identity would stop matching its holder, and every trust
    /// score recorded against one would start from zero.
    #[test]
    fn the_two_spellings_of_one_key_are_one_identity() {
        let key = "z6MkExampleKeyMaterial";
        let new = format!("did:ironvcs:{}", key);
        let old = format!("did:lit:{}", key);

        assert!(same_did(&new, &old));
        assert!(same_did(&old, &new));
        assert_eq!(did_suffix(&new), Some(key));
        assert_eq!(did_suffix(&old), Some(key));
        assert_eq!(canonical_did(&old), new);
        assert_eq!(canonical_did(&new), new);
    }

    /// Different keys stay different, in either spelling. Without this the
    /// previous test could pass by always answering true.
    #[test]
    fn different_keys_are_not_merged_by_the_rename() {
        assert!(!same_did("did:ironvcs:aaa", "did:lit:bbb"));
        assert!(!same_did("did:ironvcs:aaa", "did:ironvcs:bbb"));
        assert!(!same_did("did:lit:aaa", "did:lit:bbb"));
    }

    /// A matching suffix under someone else's method is not this identity.
    /// `did:key:` and `did:web:` are real methods with their own key
    /// derivations, and treating a suffix collision as a match would accept a
    /// foreign identifier as a local one.
    #[test]
    fn another_methods_did_is_not_ours_even_when_the_suffix_matches() {
        assert_eq!(did_suffix("did:key:z6MkSame"), None);
        assert!(!same_did("did:ironvcs:z6MkSame", "did:key:z6MkSame"));
        assert!(!same_did("did:lit:z6MkSame", "did:key:z6MkSame"));
        // Two foreign DIDs still compare by exact string.
        assert!(same_did("did:key:z6MkSame", "did:key:z6MkSame"));
        assert!(!same_did("did:key:a", "did:web:a"));
        // And a foreign DID is left untouched by canonicalization.
        assert_eq!(canonical_did("did:key:z6MkSame"), "did:key:z6MkSame");
    }

    /// Newly generated identities carry the new method.
    #[test]
    fn new_identities_use_the_new_method() {
        assert_eq!(DID_METHOD, "ironvcs");
        assert_eq!(DID_METHOD_LEGACY, "lit");
        let keypair = DidKeyPair::generate(DidMethod::Ed25519).unwrap();
        assert!(keypair.did.starts_with("did:ironvcs:"));
        assert!(did_suffix(&keypair.did).is_some());
    }
}

#[cfg(test)]
mod document_tests {
    use super::*;

    #[test]
    fn the_suite_context_follows_the_method() {
        // The list used to be fixed, so an ML-DSA document advertised the
        // Ed25519 suite.
        let ed = DidDocument::from_keypair(&DidKeyPair::generate(DidMethod::Ed25519).unwrap());
        assert!(
            ed.context
                .iter()
                .any(|c| c == "https://w3id.org/security/suites/ed25519-2020/v1"),
            "an Ed25519 document carries the Ed25519 suite: {:?}",
            ed.context
        );

        let pq = DidDocument::from_keypair(&DidKeyPair::generate(DidMethod::MlDsa87).unwrap());
        assert!(
            !pq.context.iter().any(|c| c.contains("ed25519")),
            "an ML-DSA document must not claim the Ed25519 suite: {:?}",
            pq.context
        );
    }

    #[test]
    fn no_context_url_is_misspelled() {
        // `ed2519-2020` shipped for some time. A context a consumer resolves
        // is not a place for a typo, and nothing was checking these strings.
        for method in [DidMethod::Ed25519, DidMethod::MlDsa87] {
            let doc = DidDocument::from_keypair(&DidKeyPair::generate(method).unwrap());
            for c in &doc.context {
                assert!(
                    !c.contains("ed2519"),
                    "misspelled context URL still present: {c}"
                );
                assert!(c.starts_with("https://"), "not a resolvable context: {c}");
            }
        }
    }

    #[test]
    fn the_base_did_context_is_always_first() {
        // Required by DID Core: the base context must lead the array.
        for method in [DidMethod::Ed25519, DidMethod::MlDsa87] {
            let doc = DidDocument::from_keypair(&DidKeyPair::generate(method).unwrap());
            assert_eq!(doc.context.first().unwrap(), "https://www.w3.org/ns/did/v1");
        }
    }
}
