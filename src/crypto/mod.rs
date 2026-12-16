pub mod agent;
pub mod encryption;
pub mod fips;
pub mod random;
pub mod signatures;

use serde::{Deserialize, Serialize};

/// Algorithm preferences. These do not certify a module or configure TLS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CryptoConfig {
    /// Enable post-quantum signatures (ML-DSA/Dilithium)
    pub enable_pq_signatures: bool,
    /// Hash algorithm version
    pub hash_version: HashVersion,
    /// Request FIPS algorithms for new operations.
    pub fips_mode: bool,
    /// Enable power-on self-tests
    pub enable_self_tests: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum HashVersion {
    /// Legacy SHA3-512 + BLAKE3 IDs.
    CompositeV1,
    /// SHA-512 (FIPS 180-4).
    Sha512Fips,
}

impl Default for CryptoConfig {
    fn default() -> Self {
        Self::cnsa_2_0()
    }
}

impl CryptoConfig {
    pub fn load() -> Self {
        Self::default()
    }

    /// CNSA 2.0 algorithm choices for new hashes and signature primitives.
    pub fn cnsa_2_0() -> Self {
        Self {
            enable_pq_signatures: true,
            hash_version: HashVersion::Sha512Fips,
            fips_mode: true,
            enable_self_tests: true,
        }
    }

    /// Create FIPS 140-3 strict mode configuration
    pub fn fips_strict() -> Self {
        CryptoConfig {
            enable_pq_signatures: false,
            hash_version: HashVersion::Sha512Fips,
            fips_mode: true,
            enable_self_tests: true,
        }
    }
}

/// FIPS 140-2 operational state
#[derive(Debug, Clone, PartialEq)]
pub enum FipsState {
    /// Power-on state, self-tests not run
    PowerOn,
    /// Self-tests passed, ready for cryptographic operations
    Approved,
    /// Self-test failed, cryptographic operations disabled
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cnsa_defaults_enable_sha512_pq_and_self_tests() {
        for config in [CryptoConfig::default(), CryptoConfig::load()] {
            assert_eq!(config.hash_version, HashVersion::Sha512Fips);
            assert!(config.enable_pq_signatures && config.enable_self_tests && config.fips_mode);
        }
    }
}
