//! Post-quantum digital signatures: ML-DSA-87, NIST FIPS 204.
//!
//! The implementation is IronCrypto's [`ic_mldsa::sign87`], checked against
//! every ML-DSA-87 key-generation and pure-signature case in NIST's ACVP
//! vectors.
//!
//! ## This is wire-compatible with what IronVCS wrote before
//!
//! IronVCS previously used `pqcrypto-mldsa`, a binding to PQClean's C
//! implementation. Both are FIPS 204 with an empty context string, so the
//! encodings are the ones the standard tabulates — 2592-byte public keys,
//! 4896-byte secret keys, 4627-byte signatures — and a signature made by
//! either verifies under the other. That was measured in both directions
//! before the switch rather than inferred from the fact that both name the
//! same standard. Every signature already stored in a commit or a tag still
//! verifies.

use ic_mldsa::sign87;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Post-quantum signature using ML-DSA-87 (FIPS 204)
/// ML-DSA-87 provides NIST security level 5 (highest)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PQSignature {
    /// The signature bytes
    pub signature: Vec<u8>,
    /// Public key for verification
    pub public_key: Vec<u8>,
    /// Algorithm identifier
    pub algorithm: String,
}

/// Generate a raw FIPS 204 ML-DSA-87 keypair `(public_key, secret_key)`.
///
/// The secret key is returned inside [`Zeroizing`] so callers do not leak it on
/// drop. Fails closed if the DRBG is unavailable or the crypto module is in its
/// error state.
pub(crate) fn keygen_mldsa87_raw() -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), String> {
    let seed = Zeroizing::new(crate::crypto::random::array::<32>()?);
    let mut public_key = Box::new([0u8; sign87::PUBLIC_KEY_LEN]);
    let mut secret_key = Zeroizing::new(vec![0u8; sign87::SECRET_KEY_LEN]);

    let secret: &mut [u8; sign87::SECRET_KEY_LEN] = secret_key
        .as_mut_slice()
        .try_into()
        .expect("the buffer was allocated at SECRET_KEY_LEN");
    if !sign87::keygen(&seed, &mut public_key, secret) {
        return Err(
            "ML-DSA-87 key generation failed: the cryptographic module is in its error state"
                .to_string(),
        );
    }

    Ok((public_key.to_vec(), secret_key))
}

/// Sign `message` with a raw FIPS 204 ML-DSA-87 secret key and domain-separation
/// `context` (max 255 bytes per FIPS 204 §5.2).
///
/// Uses hedged signing (32 fresh random bytes from the SP 800-90A DRBG).
pub(crate) fn sign_mldsa87_with_context(
    secret_key: &[u8],
    message: &[u8],
    context: &[u8],
) -> Result<Vec<u8>, String> {
    if context.len() > 255 {
        return Err("ML-DSA-87 context exceeds 255-byte FIPS 204 limit".to_string());
    }
    let secret: &[u8; sign87::SECRET_KEY_LEN] = secret_key.try_into().map_err(|_| {
        format!(
            "Invalid ML-DSA-87 secret key length: expected {} bytes, got {}",
            sign87::SECRET_KEY_LEN,
            secret_key.len()
        )
    })?;
    let rnd = Zeroizing::new(crate::crypto::random::array::<32>()?);
    let mut signature = vec![0u8; sign87::SIGNATURE_LEN];
    let sig: &mut [u8; sign87::SIGNATURE_LEN] = signature
        .as_mut_slice()
        .try_into()
        .expect("the buffer was allocated at SIGNATURE_LEN");
    if !sign87::sign(secret, message, context, &rnd, sig) {
        return Err(
            "ML-DSA-87 signing failed: the cryptographic module is in its error state".to_string(),
        );
    }
    Ok(signature)
}

/// Verify a raw FIPS 204 ML-DSA-87 signature under `public_key` and
/// domain-separation `context`.
///
/// Returns `Err` if `public_key` is not a valid ML-DSA-87 public key length or
/// `context` exceeds 255 bytes. Returns `Ok(false)` if `signature` has the wrong
/// length or fails verification.
pub(crate) fn verify_mldsa87_with_context(
    public_key: &[u8],
    message: &[u8],
    context: &[u8],
    signature: &[u8],
) -> Result<bool, String> {
    if context.len() > 255 {
        return Err("ML-DSA-87 context exceeds 255-byte FIPS 204 limit".to_string());
    }
    let pk: &[u8; sign87::PUBLIC_KEY_LEN] = public_key.try_into().map_err(|_| {
        format!(
            "Invalid ML-DSA-87 public key length: expected {} bytes, got {}",
            sign87::PUBLIC_KEY_LEN,
            public_key.len()
        )
    })?;
    let Ok(sig): Result<&[u8; sign87::SIGNATURE_LEN], _> = signature.try_into() else {
        return Ok(false);
    };
    Ok(sign87::verify(pk, message, context, sig))
}

/// Post-quantum keypair.
///
/// The secret key is held in a [`Zeroizing`] buffer and is not reachable from
/// outside this module. It used to be a public field holding the binding
/// library's opaque key type; nothing in IronVCS read it, and a signing key that
/// anything can copy is one more place for it to be left behind in memory.
pub struct PQKeyPair {
    public_key: Box<[u8; sign87::PUBLIC_KEY_LEN]>,
    secret_key: Zeroizing<Vec<u8>>,
}

impl PQKeyPair {
    /// Generate a new quantum-resistant keypair.
    ///
    /// Fails when the random bit generator is unavailable. A keypair from a
    /// predictable seed is worse than no keypair: it would sign, and the
    /// signature would mean nothing.
    pub fn generate() -> Result<Self, String> {
        let seed = crate::crypto::random::array::<32>()?;
        let mut public_key = Box::new([0u8; sign87::PUBLIC_KEY_LEN]);
        let mut secret_key = Zeroizing::new(vec![0u8; sign87::SECRET_KEY_LEN]);

        // `keygen` returns false only when the module is in its error state —
        // a self-test has failed and nothing it computes can be vouched for.
        let secret: &mut [u8; sign87::SECRET_KEY_LEN] = secret_key
            .as_mut_slice()
            .try_into()
            .expect("the buffer was allocated at SECRET_KEY_LEN");
        if !sign87::keygen(&seed, &mut public_key, secret) {
            return Err(
                "ML-DSA-87 key generation failed: the cryptographic module is in its error state"
                    .to_string(),
            );
        }

        Ok(PQKeyPair {
            public_key,
            secret_key,
        })
    }

    /// The public key, as it appears in a [`PQSignature`].
    pub fn public_key(&self) -> &[u8] {
        self.public_key.as_slice()
    }

    /// Sign a message with post-quantum signature.
    pub fn sign(&self, message: &[u8]) -> Result<PQSignature, String> {
        // Hedged signing: FIPS 204 mixes 32 fresh random bytes into the
        // signature. Zeros would give the deterministic variant, which also
        // conforms, but hedged is what the standard recommends and what the
        // previous binding did.
        let rnd = crate::crypto::random::array::<32>()?;
        let secret: &[u8; sign87::SECRET_KEY_LEN] = self
            .secret_key
            .as_slice()
            .try_into()
            .map_err(|_| "Malformed ML-DSA-87 secret key".to_string())?;

        let mut signature = vec![0u8; sign87::SIGNATURE_LEN];
        let sig: &mut [u8; sign87::SIGNATURE_LEN] = signature
            .as_mut_slice()
            .try_into()
            .expect("the buffer was allocated at SIGNATURE_LEN");
        if !sign87::sign(secret, message, b"", &rnd, sig) {
            return Err(
                "ML-DSA-87 signing failed: the cryptographic module is in its error state"
                    .to_string(),
            );
        }

        Ok(PQSignature {
            signature,
            public_key: self.public_key.to_vec(),
            algorithm: "ML-DSA-87".to_string(),
        })
    }
}

impl PQSignature {
    /// Verify a post-quantum signature.
    pub fn verify(&self, message: &[u8]) -> Result<(), String> {
        if self.algorithm != "ML-DSA-87" {
            return Err("Expected an ML-DSA-87 signature".into());
        }
        let pk: &[u8; sign87::PUBLIC_KEY_LEN] = self
            .public_key
            .as_slice()
            .try_into()
            .map_err(|_| "Invalid public key".to_string())?;
        let sig: &[u8; sign87::SIGNATURE_LEN] = self
            .signature
            .as_slice()
            .try_into()
            .map_err(|_| "Invalid signature".to_string())?;

        if sign87::verify(pk, message, b"", sig) {
            Ok(())
        } else {
            Err("Signature verification failed".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pq_signature() {
        let keypair = PQKeyPair::generate().unwrap();
        let message = b"Test commit message";

        let signature = keypair.sign(message).unwrap();
        assert!(signature.verify(message).is_ok());

        // Verify wrong message fails
        let wrong_message = b"Wrong message";
        assert!(signature.verify(wrong_message).is_err());
        let mut mislabeled = signature;
        mislabeled.algorithm = "ML-DSA-44".into();
        assert!(mislabeled.verify(message).is_err());
    }

    /// The encodings FIPS 204 tabulates for ML-DSA-87. A key or signature of
    /// any other length would not be readable by what IronVCS wrote before, so the
    /// sizes are pinned here rather than taken from whatever the library
    /// happens to produce.
    #[test]
    fn the_encodings_are_the_standard_sizes() {
        assert_eq!(sign87::PUBLIC_KEY_LEN, 2592);
        assert_eq!(sign87::SECRET_KEY_LEN, 4896);
        assert_eq!(sign87::SIGNATURE_LEN, 4627);

        let keypair = PQKeyPair::generate().unwrap();
        let signature = keypair.sign(b"size probe").unwrap();
        assert_eq!(keypair.public_key().len(), 2592);
        assert_eq!(signature.public_key.len(), 2592);
        assert_eq!(signature.signature.len(), 4627);
        assert_eq!(signature.algorithm, "ML-DSA-87");
    }

    /// A tampered signature must not verify, and a truncated one must be
    /// refused as malformed rather than panicking on the length conversion.
    #[test]
    fn tampering_and_truncation_are_both_refused() {
        let keypair = PQKeyPair::generate().unwrap();
        let mut signature = keypair.sign(b"tamper probe").unwrap();

        signature.signature[7] ^= 1;
        assert!(signature.verify(b"tamper probe").is_err());

        signature.signature.truncate(100);
        assert_eq!(
            signature.verify(b"tamper probe"),
            Err("Invalid signature".to_string())
        );

        let mut signature = keypair.sign(b"tamper probe").unwrap();
        signature.public_key.pop();
        assert_eq!(
            signature.verify(b"tamper probe"),
            Err("Invalid public key".to_string())
        );
    }

    /// Two keypairs are independent: one's signature must not verify under the
    /// other's key. This is what catches a seed that is not actually random.
    #[test]
    fn two_keypairs_are_distinct() {
        let a = PQKeyPair::generate().unwrap();
        let b = PQKeyPair::generate().unwrap();
        assert_ne!(a.public_key(), b.public_key());

        let mut forged = a.sign(b"crossed").unwrap();
        forged.public_key = b.public_key().to_vec();
        assert!(forged.verify(b"crossed").is_err());
    }

    #[test]
    fn context_separation_prevents_cross_protocol_replay() {
        let (pk, sk) = keygen_mldsa87_raw().unwrap();
        let msg = b"shared payload";
        let sig = sign_mldsa87_with_context(&sk, msg, b"ironvcs-ucan-v1").unwrap();

        assert!(verify_mldsa87_with_context(&pk, msg, b"ironvcs-ucan-v1", &sig).unwrap());
        assert!(!verify_mldsa87_with_context(&pk, msg, b"ironvcs-did-v1", &sig).unwrap());
        assert!(!verify_mldsa87_with_context(&pk, msg, b"", &sig).unwrap());
        assert!(!verify_mldsa87_with_context(&pk, msg, b"ironvcs-ucan-v1", &sig[..100]).unwrap());
    }
}
