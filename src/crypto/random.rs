//! The process's random bit generator.
//!
//! Everything in IronVCS that needs unpredictable bytes — AES-GCM nonces, PBKDF2
//! salts, session tokens — draws them from here.
//!
//! ## Why a DRBG and not the OS directly
//!
//! This used to call the operating system's CSPRNG for every byte, through
//! `aes_gcm::aead::OsRng`, while `crypto::fips` claimed "DRBG (NIST SP 800-90A
//! Rev. 1)" in its header. That claim was not true of the code: an OS CSPRNG
//! is a fine entropy source but it is not an SP 800-90A construction, and
//! nothing in IronVCS was running the health tests that specification asks for.
//!
//! [`ic_drbg::Rng`] is the construction: an HMAC_DRBG over SHA-256, seeded
//! with 48 bytes of OS entropy plus a 16-byte nonce, reseeding from the OS
//! well before its interval is reached. It also refuses a seed whose bytes
//! repeat — a source that has stopped — and puts the whole IronCrypto module
//! into its error state when that happens, so a dead entropy source fails
//! loudly here rather than quietly producing predictable nonces.
//!
//! ## One generator, locked
//!
//! Instantiating a DRBG costs two OS draws and a handful of HMAC blocks, which
//! is not something to pay per nonce. So there is one per process behind a
//! mutex. The lock is held only for the `generate` call.
//!
//! A poisoned mutex is treated as an error rather than ignored: a panic while
//! the generator was borrowed says something went wrong inside the module, and
//! handing out bytes from a state reached that way is exactly what SP 800-90A's
//! error state exists to prevent.

use ic_drbg::Rng;
use std::sync::{Mutex, OnceLock};

static RNG: OnceLock<Mutex<Rng>> = OnceLock::new();

/// Fill `out` with random bytes.
///
/// Fails only if the entropy source is unavailable or has stopped, or if the
/// IronCrypto module is in its error state. None of those is retryable, and
/// none should be papered over with a weaker source.
pub fn fill(out: &mut [u8]) -> Result<(), String> {
    let cell = match RNG.get() {
        Some(cell) => cell,
        None => {
            // Two threads can race here; whichever loses throws its generator
            // away. That is cheaper than holding a lock across the OS draws,
            // and a discarded DRBG state is harmless.
            let rng = Rng::from_os()
                .map_err(|e| format!("Failed to seed the random bit generator: {}", e))?;
            RNG.get_or_init(|| Mutex::new(rng))
        }
    };

    let mut rng = cell
        .lock()
        .map_err(|_| "The random bit generator is poisoned; restart required".to_string())?;
    rng.fill(out)
        .map_err(|e| format!("Random generation failed: {}", e))
}

/// Fill a fixed-size array.
pub fn array<const N: usize>() -> Result<[u8; N], String> {
    let mut out = [0u8; N];
    fill(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two draws must differ. This is the continuous test of FIPS 140-3 IG 9.8
    /// applied at the point of use.
    #[test]
    fn consecutive_draws_differ() {
        let a: [u8; 32] = array().unwrap();
        let b: [u8; 32] = array().unwrap();
        assert_ne!(a, b);
    }

    /// A stuck source shows up as a constant block.
    #[test]
    fn output_is_not_constant() {
        let a: [u8; 32] = array().unwrap();
        assert!(!a.iter().all(|&b| b == a[0]), "output stuck at one value");
    }

    /// Lengths other than a multiple of the DRBG's block must still be filled.
    #[test]
    fn odd_lengths_are_filled() {
        for len in [1usize, 7, 12, 31, 48, 100] {
            let mut buf = vec![0u8; len];
            fill(&mut buf).unwrap();
            assert!(
                !buf.iter().all(|&b| b == 0),
                "{} bytes came back all zero",
                len
            );
        }
    }

    /// An empty request is not an error.
    #[test]
    fn empty_request_succeeds() {
        assert!(fill(&mut []).is_ok());
    }
}
