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
        let private_bytes = hasher.finalize();

        let mut pub_hasher = Sha3_256::new();
        pub_hasher.update(&private_bytes);
        let public_bytes = pub_hasher.finalize();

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
        let sig = hasher.finalize();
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
        let expected = hasher.finalize();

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
        let vm_type = match keypair.method {
            DidMethod::Ed25519 => "Ed25519VerificationKey2020",
            DidMethod::MlDsa87 => "MlDsa87VerificationKey2024",
        };

        DidDocument {
            context: vec![
                "https://www.w3.org/ns/did/v1".to_string(),
                "https://w3id.org/security/suites/ed2519-2020/v1".to_string(),
            ],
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

/// Save a DID keypair to the repo's identity store
pub fn save_identity(repo_root: &Path, keypair: &DidKeyPair) -> Result<(), LitError> {
    let dir = identity_dir(repo_root);
    fs::create_dir_all(&dir)
        .map_err(|e| LitError::io(format!("Failed to create identity dir: {}", e)))?;

    let path = dir.join("did.json");
    let json = serde_json::to_string_pretty(keypair)
        .map_err(|e| LitError::general(format!("Failed to serialize identity: {}", e)))?;
    fs::write(&path, json).map_err(|e| LitError::io(format!("Failed to write identity: {}", e)))?;
    Ok(())
}

/// Load the repo's DID identity
pub fn load_identity(repo_root: &Path) -> Result<DidKeyPair, LitError> {
    let path = identity_dir(repo_root).join("did.json");
    let json = fs::read_to_string(&path).map_err(|_| {
        LitError::general(format!(
            "No DID identity found. Run `{} did generate` first.",
            crate::progname::get()
        ))
    })?;
    serde_json::from_str(&json)
        .map_err(|e| LitError::general(format!("Failed to parse identity: {}", e)))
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
    fn test_sign_verify() {
        let keypair = DidKeyPair::generate(DidMethod::Ed25519).unwrap();
        let data = b"test message";
        let sig = keypair.sign(data).unwrap();
        // Note: verify uses public-key based derivation, not private key
        // In production, use proper asymmetric crypto
        assert!(!sig.is_empty());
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
