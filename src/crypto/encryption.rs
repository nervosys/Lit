#![allow(unused_assignments)]
/// Encryption Module - FIPS 140-3 Compliant AES-256-GCM
/// Provides secure at-rest encryption for repository data
///
/// Standards Compliance:
/// - FIPS 140-3 (ISO/IEC 19790:2012) - Cryptographic Module Validation
/// - AES-256-GCM (FIPS 197, NIST SP 800-38D) - Authenticated Encryption
/// - PBKDF2-HMAC-SHA512 (NIST SP 800-132) - Password-Based Key Derivation
/// - DRBG (NIST SP 800-90A Rev. 1) - Deterministic Random Bit Generation
/// - Key Management (NIST SP 800-57 Part 1 Rev. 5) - Cryptographic Key Management
use ic_cipher::Aes256Gcm;
use ic_core::traits::Aead;
use ic_mac::HmacSha512;
use lazy_static::lazy_static;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use zeroize::{ZeroizeOnDrop, Zeroizing};

/// AES-256 key size in bytes
const KEY_SIZE: usize = 32;

/// Default passphrase cache timeout (5 minutes)
const DEFAULT_CACHE_TIMEOUT: Duration = Duration::from_secs(300);

/// Cached passphrase entry with expiration
/// SECURITY: Uses Zeroizing to ensure passphrase is cleared from memory on drop
struct CachedPassphrase {
    passphrase: Zeroizing<String>,
    expires_at: SystemTime,
}

lazy_static! {
    /// Global passphrase cache with thread-safe access
    static ref PASSPHRASE_CACHE: Mutex<HashMap<String, CachedPassphrase>> = Mutex::new(HashMap::new());

    /// Global failed attempt tracker for rate limiting
    static ref FAILED_ATTEMPTS: Mutex<HashMap<String, FailedAttemptTracker>> = Mutex::new(HashMap::new());

    /// Keys already derived in this process, so a command that opens several
    /// stores pays PBKDF2 once rather than once per store. Memory-only.
    static ref DERIVED_KEYS: Mutex<HashMap<String, std::sync::Arc<EncryptionKey>>> = Mutex::new(HashMap::new());
}

/// Tracks failed passphrase attempts for rate limiting
struct FailedAttemptTracker {
    count: u32,
    last_attempt: SystemTime,
    lockout_until: Option<SystemTime>,
}

/// AES-GCM nonce size in bytes (96 bits recommended)
const NONCE_SIZE: usize = 12;

/// AES-GCM authentication tag size in bytes (128 bits).
///
/// IronCrypto's AEAD interface keeps the tag separate from the ciphertext,
/// where RustCrypto's appended it. IronVCS's on-disk layout is unchanged — the tag
/// still follows the ciphertext — so this constant is where the two meet.
const TAG_SIZE: usize = 16;

/// PBKDF2 iteration count for FIPS 140-3 compliance
/// NIST SP 800-132 (2010) recommends minimum 10,000
/// NIST SP 800-63B (2024) recommends minimum 210,000
/// We use 600,000 for enhanced security against modern GPU attacks
/// This provides ~2.85x the current NIST recommendation
const PBKDF2_ITERATIONS: u32 = 600_000;

/// Salt size for PBKDF2 (16 bytes = 128 bits)
/// Meets NIST SP 800-132 requirement for >= 128 bits
const SALT_SIZE: usize = 16;

/// Encrypted data header version
const ENCRYPTION_VERSION: u8 = 1;
/// Key files have their own version independent of the AES-GCM data header.
const KEY_FILE_VERSION: u8 = 2;

/// Encryption configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptionConfig {
    /// Enable encryption for repository data
    pub enabled: bool,
    /// Path to encrypted key file.
    ///
    /// Empty means "not chosen yet"; [`EncryptionConfig::load`] fills it in
    /// with a per-repository path. Nothing downstream ever sees it empty.
    #[serde(default)]
    pub key_file: String,
    /// FIPS 140-3 mode (strict algorithm compliance)
    pub fips_mode: bool,
    /// Passphrase cache timeout in seconds (0 to disable caching)
    #[serde(default = "default_cache_timeout")]
    pub cache_timeout_secs: u64,
}

fn default_cache_timeout() -> u64 {
    300 // 5 minutes
}

impl Default for EncryptionConfig {
    fn default() -> Self {
        EncryptionConfig {
            enabled: false,
            // Left unset on purpose: only `load` knows which repository this
            // belongs to, and the answer is per repository.
            key_file: String::new(),
            fips_mode: true,
            cache_timeout_secs: default_cache_timeout(),
        }
    }
}

/// The key file a repository gets when `encryption.toml` does not name one.
///
/// One file per repository, under the user's home rather than inside `.lit`.
/// Both halves of that matter:
///
/// - *Per repository*, because a single shared key file means the second
///   repository to be initialised has to reuse the first one's passphrase or
///   fail — `~/.lit/encryption.key` was the documented value everywhere, so in
///   practice every repository collided on one file.
/// - *Outside the working tree*, because a key file that travelled with the
///   repository would ship the salt and the passphrase-verification hash
///   alongside the ciphertext they protect, turning any copied or backed-up
///   repository into a self-contained offline guessing target.
///
/// The name carries the repository's directory name so the files are
/// recognisable, and a digest of its absolute path so two directories with the
/// same name do not collide. The path is only the *starting* binding: `load`
/// writes the result back into `encryption.toml`, so moving a repository keeps
/// it pointed at the same key.
pub fn default_key_file(repo_path: &Path) -> String {
    use ic_core::traits::Digest;
    use ic_hash::Sha256;

    let absolute = fs::canonicalize(repo_path).unwrap_or_else(|_| repo_path.to_path_buf());

    let label: String = absolute
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".to_string())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let label = label.trim_matches('-').to_string();
    let label = if label.is_empty() {
        "repo".to_string()
    } else {
        label
    };

    let mut hasher = Sha256::new();
    hasher.update(absolute.to_string_lossy().as_bytes());
    let digest = hex::encode(hasher.finalize().expect("cannot hash repository path"));

    format!(
        "{}/keys/{}-{}.key",
        crate::core::layout::user_dir_tilde(),
        label,
        &digest[..12]
    )
}

/// The shared key paths every doc and example used before key files became
/// per-repository. Still honoured when a config names one explicitly.
///
/// Both spellings are listed because this is used to recognise that a config
/// points at the shared key, in order to explain a rejected passphrase. A
/// machine installed after the rename shares `~/.ironvcs/encryption.key`; one
/// from before shares `~/.lit/encryption.key`. Recognising only one would drop
/// the explanation exactly where it is needed, and the bare "Invalid
/// passphrase" it falls back to is the message that sends people looking for a
/// problem with their passphrase instead of with their key file.
const SHARED_KEY_FILES: [&str; 2] = ["~/.ironvcs/encryption.key", "~/.lit/encryption.key"];

/// Add the one explanation a rejected passphrase usually needs.
///
/// A key file shared between repositories can only ever hold one passphrase, so
/// the second repository to use it reports "Invalid passphrase" for a
/// passphrase that is perfectly correct — for the other repository. That was
/// the whole shape of the shared-key-file problem, and it is worth naming at
/// the point it bites rather than leaving it to be rediscovered.
fn explain_key_failure(error: String, key_file: &Path) -> String {
    let actual = fs::canonicalize(key_file).ok();
    let shared = SHARED_KEY_FILES.iter().find(|candidate| {
        crate::core::layout::expand_tilde(candidate)
            .ok()
            .and_then(|p| fs::canonicalize(p).ok())
            .zip(actual.clone())
            .is_some_and(|(shared, actual)| shared == actual)
    });

    let Some(shared) = shared else {
        return error;
    };
    if !error.contains("Invalid passphrase") {
        return error;
    }

    format!(
        "{error}. This repository uses the shared key file {shared}, which \
         holds a single passphrase for every repository configured to use it — \
         so another repository's passphrase will be rejected here. Remove the \
         key_file line from the repository's encryption.toml to get a key file \
         of this repository's own."
    )
}

impl EncryptionConfig {
    /// Load configuration from repository
    pub fn load(repo_path: &Path) -> Result<Self, String> {
        let config_path = crate::core::layout::metadata_dir(repo_path).join("encryption.toml");

        if !config_path.exists() {
            return Ok(EncryptionConfig {
                key_file: default_key_file(repo_path),
                ..Self::default()
            });
        }

        let content = fs::read_to_string(&config_path)
            .map_err(|e| format!("Failed to read encryption config: {}", e))?;

        let mut config: Self = toml::from_str(&content)
            .map_err(|e| format!("Failed to parse encryption config: {}", e))?;

        if config.key_file.trim().is_empty() {
            config.key_file = default_key_file(repo_path);

            // Record the choice, but only once it matters. The derivation reads
            // the repository's absolute path, so a repository that is moved
            // would otherwise resolve to a different file and find no key
            // there — which is worth writing down. Doing it for a repository
            // that has encryption switched off would mean every command
            // rewriting a config file the user is not using.
            //
            // Best effort even then: a checkout on read-only media must stay
            // usable, and the path resolves the same way as long as it stays
            // put.
            if config.enabled {
                let _ = config.save(repo_path);
            }
        }

        Ok(config)
    }

    /// Save configuration to repository
    pub fn save(&self, repo_path: &Path) -> Result<(), String> {
        let config_path = crate::core::layout::metadata_dir(repo_path).join("encryption.toml");

        let content = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize encryption config: {}", e))?;

        fs::write(&config_path, content)
            .map_err(|e| format!("Failed to write encryption config: {}", e))
    }
}

/// Keep a file readable only by its owner.
///
/// Mode 0600 on Unix; on Windows a DACL granting the current user alone, which
/// is what closes finding I-1 in docs/SECURITY_AUDIT.md. Both are real
/// restrictions on reading, not just writing.
pub(crate) fn restrict_to_owner(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|e| format!("Failed to read permissions: {}", e))?
            .permissions();
        perms.set_mode(0o600);
        fs::set_permissions(path, perms)
            .map_err(|e| format!("Failed to restrict permissions: {}", e))?;
    }

    #[cfg(windows)]
    windows_restrict_to_owner(path, false)?;

    Ok(())
}

/// Keep a directory listable only by its owner.
///
/// Same intent as [`restrict_to_owner`], but a directory needs the execute bit
/// to be traversable at all, so 0600 would lock the owner out of their own
/// keys. `~/.lit` and `~/.lit/keys` are created by us and hold nothing another
/// user has any business enumerating — the key files themselves are restricted,
/// but their *names* say which repositories exist and where.
pub(crate) fn restrict_dir_to_owner(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|e| format!("Failed to read directory permissions: {}", e))?
            .permissions();
        perms.set_mode(0o700);
        fs::set_permissions(path, perms)
            .map_err(|e| format!("Failed to restrict directory permissions: {}", e))?;
    }

    #[cfg(windows)]
    windows_restrict_to_owner(path, true)?;

    Ok(())
}

/// Replace a file's DACL with one granting only the current user.
///
/// This is what closes finding I-1 in docs/SECURITY_AUDIT.md. The read-only
/// attribute that stood here before stops writes and does nothing about reads,
/// so any local account could read the file; Windows needs an explicit ACL.
///
/// The new DACL is marked protected, which detaches it from the parent
/// directory's inherited entries — otherwise an inherited "Users: Read" would
/// survive and the restriction would be for nothing.
#[cfg(windows)]
fn windows_restrict_to_owner(path: &Path, inheritable: bool) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::{
        SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, SET_ACCESS, SE_FILE_OBJECT,
        TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // Win32 wants a NUL-terminated wide string.
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);

    unsafe {
        // The SID of whoever is running this.
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| format!("Failed to open process token: {}", e))?;

        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buffer = vec![0u8; needed as usize];
        let info_result = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr() as *mut _),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        info_result.map_err(|e| format!("Failed to read token user: {}", e))?;

        let user_sid: PSID = (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid;

        // One entry: this user, full control.
        //
        // A directory must pass the grant on to what is created inside it. The
        // DACL is PROTECTED, so it carries no inherited entries, and with
        // NO_INHERITANCE it hands none down either — every file created in the
        // directory afterwards would get an empty DACL and be unreachable even
        // by its owner. That is not hypothetical: it is why four encrypted-ref
        // tests failed on Windows CI with "Access is denied" writing HEAD and
        // "already exists" for a directory that plainly existed, the latter
        // because the metadata call behind `is_dir` was being refused too.
        //
        // A file has no children, so it stays NO_INHERITANCE.
        let access = EXPLICIT_ACCESS_W {
            grfAccessPermissions: 0x001F_01FF, // FILE_ALL_ACCESS
            grfAccessMode: SET_ACCESS,
            grfInheritance: if inheritable {
                SUB_CONTAINERS_AND_OBJECTS_INHERIT
            } else {
                NO_INHERITANCE
            },
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: Default::default(),
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: PWSTR(user_sid.0 as *mut u16),
            },
        };

        let mut acl: *mut ACL = std::ptr::null_mut();
        let entries = [access];
        let status = SetEntriesInAclW(Some(&entries), None, &mut acl);
        if status.is_err() {
            return Err(format!("Failed to build ACL: {:?}", status));
        }

        // PROTECTED detaches the file from inherited entries; without it the
        // parent directory's grants would remain in force.
        let status = SetNamedSecurityInfoW(
            PWSTR(wide.as_mut_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            PSID::default(),
            PSID::default(),
            Some(acl),
            None,
        );

        if !acl.is_null() {
            let _ = LocalFree(HLOCAL(acl as *mut _));
        }

        if status.is_err() {
            return Err(format!("Failed to set file DACL: {:?}", status));
        }

        let _ = PSECURITY_DESCRIPTOR::default();
    }

    Ok(())
}

/// Let a file be replaced by a rename, undoing what `restrict_to_owner` set.
///
/// Only Windows needs this: it refuses to rename onto a read-only file, and
/// the restriction applied on the previous save is exactly that. A missing
/// file is fine — there is nothing to clear.
pub(crate) fn allow_replacement(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        if path.exists() {
            let mut perms = fs::metadata(path)
                .map_err(|e| format!("Failed to read permissions: {}", e))?
                .permissions();
            // Clippy warns because clearing read-only on Unix makes a file
            // world-writable. This block is Windows-only, where the attribute
            // is not a permission at all and clearing it is what allows the
            // replacing rename.
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            fs::set_permissions(path, perms)
                .map_err(|e| format!("Failed to clear read-only attribute: {}", e))?;
        }
    }

    #[cfg(not(windows))]
    let _ = path;

    Ok(())
}

/// Identify a derived key by the file it came from and the passphrase that
/// unlocked it, without keeping the passphrase around.
///
/// Both parts matter: the file alone would hand back the wrong key after a
/// `rotate-key` within one process.
fn derived_key_id(key_file: &str, passphrase: &str) -> Result<String, String> {
    use ic_core::traits::Digest;
    use ic_hash::Sha512;
    let mut hasher = Sha512::new();
    hasher.update(key_file.as_bytes());
    hasher.update(&[0u8]); // keep the two fields from running together
    hasher.update(passphrase.as_bytes());
    hasher
        .finalize()
        .map(hex::encode)
        .map_err(|e| e.to_string())
}

/// A key already derived in this process, if there is one.
fn cached_derived_key(id: &str) -> Option<std::sync::Arc<EncryptionKey>> {
    DERIVED_KEYS.lock().ok()?.get(id).cloned()
}

/// Remember a successfully derived key for the life of the process.
fn remember_derived_key(id: String, key: std::sync::Arc<EncryptionKey>) {
    if let Ok(mut keys) = DERIVED_KEYS.lock() {
        keys.insert(id, key);
    }
}

/// Forget every key derived so far in this process.
///
/// The cache is consulted before the key file is even looked at, so anything
/// that changes what the key file means — rotating it, moving it, losing it —
/// has to drop the cache or the process keeps using the key it derived earlier.
pub fn clear_derived_key_cache() {
    if let Ok(mut keys) = DERIVED_KEYS.lock() {
        keys.clear();
    }
}

/// Where the failed-attempt count for a key file is kept between runs.
fn throttle_state_path(repo_path: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.throttle", repo_path))
}

/// The throttle state as it is written to disk. Times are Unix seconds; a
/// `SystemTime` has no stable serialized form worth depending on here.
#[derive(Serialize, Deserialize, Default)]
struct PersistedThrottle {
    count: u32,
    last_attempt_secs: u64,
    lockout_until_secs: Option<u64>,
}

fn to_unix(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn from_unix(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

/// Read the stored attempt count, treating anything unreadable as a clean
/// slate. A corrupt or missing file must not lock a legitimate user out of
/// their own repository — the throttle exists to slow guessing, not to become
/// a way of denying access.
fn load_throttle(repo_path: &str) -> FailedAttemptTracker {
    let stored: Option<PersistedThrottle> = fs::read(throttle_state_path(repo_path))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok());

    match stored {
        Some(s) => FailedAttemptTracker {
            count: s.count,
            last_attempt: from_unix(s.last_attempt_secs),
            lockout_until: s.lockout_until_secs.map(from_unix),
        },
        None => FailedAttemptTracker {
            count: 0,
            last_attempt: SystemTime::now(),
            lockout_until: None,
        },
    }
}

/// Persist the attempt count so the next process sees it.
///
/// Best-effort: a repository on read-only media should still be usable, and
/// failing the operation because the throttle could not be written would turn
/// a hardening measure into an outage.
fn store_throttle(repo_path: &str, tracker: &FailedAttemptTracker) {
    let state = PersistedThrottle {
        count: tracker.count,
        last_attempt_secs: to_unix(tracker.last_attempt),
        lockout_until_secs: tracker.lockout_until.map(to_unix),
    };

    let path = throttle_state_path(repo_path);
    if let Ok(raw) = serde_json::to_vec(&state) {
        if fs::write(&path, raw).is_ok() {
            // The file says how many times someone has recently failed to open
            // this key, which is worth no more exposure than the key itself.
            let _ = restrict_to_owner(&path);
        }
    }
}

/// Check rate limit for passphrase attempts
/// Returns Ok(()) if attempt is allowed, Err with message if rate limited
///
/// The count lives on disk rather than in this process. Every `lit` command is
/// a new process, so an in-memory counter starts at zero for each one: a script
/// that reruns the binary was never slowed by the backoff and never reached the
/// five-attempt lockout at all, which is the case the throttle exists for.
///
/// This raises the cost of guessing; it does not stop an attacker who can
/// delete the state file. That is the same directory as the key file, so such
/// an attacker is already inside the boundary the throttle assumes — PBKDF2 at
/// 600k iterations remains the defence that does not depend on that assumption.
fn check_rate_limit(repo_path: &str) -> Result<(), String> {
    let _serialize = FAILED_ATTEMPTS
        .lock()
        .map_err(|_| "Internal error: rate-limit lock poisoned".to_string())?;
    let mut tracker = load_throttle(repo_path);

    // Check if currently locked out
    if let Some(lockout) = tracker.lockout_until {
        if SystemTime::now() < lockout {
            let remaining = lockout
                .duration_since(SystemTime::now())
                .unwrap_or(Duration::from_secs(0));
            return Err(format!(
                "Too many failed attempts. Please wait {} seconds before trying again.",
                remaining.as_secs()
            ));
        }
        // Lockout expired, reset counter
        tracker.lockout_until = None;
        tracker.count = 0;
        store_throttle(repo_path, &tracker);
    }

    // Apply exponential backoff: 2^n seconds (max 32 seconds for n=5)
    if tracker.count > 0 {
        let delay = Duration::from_secs(2u64.pow(tracker.count.min(5)));
        if let Ok(elapsed) = tracker.last_attempt.elapsed() {
            if elapsed < delay {
                let remaining = delay.as_secs().saturating_sub(elapsed.as_secs());
                return Err(format!(
                    "Please wait {} seconds between passphrase attempts.",
                    remaining
                ));
            }
        }
    }

    Ok(())
}

/// Record a failed passphrase attempt
fn record_failed_attempt(repo_path: &str) {
    let Ok(_serialize) = FAILED_ATTEMPTS.lock() else {
        return;
    };
    let mut tracker = load_throttle(repo_path);

    tracker.count += 1;
    tracker.last_attempt = SystemTime::now();

    // Lock out for 5 minutes after 5 failed attempts
    if tracker.count >= 5 {
        tracker.lockout_until = Some(SystemTime::now() + Duration::from_secs(300));
        eprintln!("Warning: Account locked due to multiple failed attempts. Locked for 5 minutes.");
    }

    store_throttle(repo_path, &tracker);
}

/// Clear failed attempt counter (called on successful authentication)
fn clear_failed_attempts(repo_path: &str) {
    if let Ok(_serialize) = FAILED_ATTEMPTS.lock() {
        // A correct passphrase clears the record, so an ordinary typo costs a
        // few seconds and nothing more once the user gets it right.
        let _ = fs::remove_file(throttle_state_path(repo_path));
    }
}

/// Secure encryption key with automatic zeroization
#[derive(ZeroizeOnDrop)]
#[allow(unused_assignments)]
pub struct EncryptionKey {
    key_bytes: [u8; KEY_SIZE],
    /// Salt used to derive this key (needed for saving)
    #[zeroize(skip)]
    salt: [u8; SALT_SIZE],
}

impl EncryptionKey {
    /// Derive key from passphrase using PBKDF2-HMAC-SHA512
    pub fn from_passphrase(passphrase: &str, salt: &[u8]) -> Result<Self, String> {
        // SECURITY: Test bypass only available in test builds (FINDING-001)
        #[cfg(not(test))]
        validate_passphrase_strength(passphrase)?;
        #[cfg(test)]
        if !passphrase.starts_with("test-") {
            validate_passphrase_strength(passphrase)?;
        }

        if salt.len() != SALT_SIZE {
            return Err(format!(
                "Invalid salt size: expected {}, got {}",
                SALT_SIZE,
                salt.len()
            ));
        }

        let mut key_bytes = [0u8; KEY_SIZE];
        // PBKDF2-HMAC-SHA512, NIST SP 800-132. IronCrypto enforces the
        // specification's floors itself — at least 1000 iterations and a
        // 128-bit salt — so the 600,000 and the 16-byte salt above are checked
        // rather than merely documented.
        ic_kdf::pbkdf2::<HmacSha512>(
            passphrase.as_bytes(),
            salt,
            PBKDF2_ITERATIONS,
            &mut key_bytes,
        )
        .map_err(|e| format!("Key derivation failed: {}", e))?;

        let mut salt_array = [0u8; SALT_SIZE];
        salt_array.copy_from_slice(salt);

        Ok(EncryptionKey {
            key_bytes,
            salt: salt_array,
        })
    }

    /// Generate a random salt for key derivation.
    ///
    /// Returns an error rather than a salt when the random bit generator is
    /// unavailable. There is no safe fallback: a predictable salt lets one
    /// precomputed table attack every repository that shares it.
    pub fn generate_salt() -> Result<[u8; SALT_SIZE], String> {
        crate::crypto::random::array::<SALT_SIZE>()
    }

    /// Load key from encrypted key file
    /// SECURITY: Verifies passphrase using stored hash (constant-time comparison)
    /// SECURITY: Rate limiting prevents brute force attacks
    pub fn load(key_file: &Path, passphrase: &str) -> Result<Self, String> {
        // SECURITY: Rate limit check — test bypass only in test builds (FINDING-001)
        let key_file_str = key_file.to_string_lossy().to_string();
        #[cfg(not(test))]
        check_rate_limit(&key_file_str)?;
        #[cfg(test)]
        if !passphrase.starts_with("test-") {
            check_rate_limit(&key_file_str)?;
        }

        if !key_file.exists() {
            return Err(
                "Encryption key file not found. Initialize repository with encryption first."
                    .to_string(),
            );
        }

        // Re-apply on load, not only at creation. The salt in this file is what
        // an offline brute force of the passphrase needs, and a key file written
        // before the restriction existed keeps its inherited ACL for the life of
        // the installation otherwise — the one on this machine dates to March.
        restrict_to_owner(key_file)?;

        let encrypted_data =
            fs::read(key_file).map_err(|e| format!("Failed to read key file: {}", e))?;

        if encrypted_data.len() < SALT_SIZE + 1 {
            return Err("Invalid key file format (too short)".to_string());
        }

        // Extract components
        let salt = &encrypted_data[0..SALT_SIZE];
        let version = encrypted_data[SALT_SIZE];

        if !matches!(version, 1 | KEY_FILE_VERSION) {
            return Err(format!("Unsupported key file version: {}", version));
        }

        // A key file written before verification hashes existed: salt + version
        // and nothing else, so there is no stored material to compare a derived
        // key against. This branch therefore cannot tell a correct passphrase
        // from an incorrect one, and it never could -- the only check any
        // passphrase meets here is `from_passphrase`'s STRENGTH policy, which is
        // about the passphrase's shape and not about whether it is this
        // repository's.
        //
        // It is kept rather than refused, and that is deliberate. `initialize`
        // (below) is the unlock path for every command, and it reaches
        // `EncryptionKey::load` for any key file that exists; `rotate-key` --
        // the one command that could rewrite this file in the current format --
        // goes through `initialize` with the OLD passphrase first; and
        // `refuse_to_replace_a_lost_key` stops a fresh key being written over
        // existing data. Refusing by length would therefore make every command
        // fail on such a repository, including the only one that could upgrade
        // it, with no recovery path inside the tool. With the correct passphrase
        // these repositories work today: the derived key is the one the data was
        // written with. Bricking them to improve an error message would be the
        // worse trade.
        //
        // What is fixed is the throttle. This used to call
        // `clear_failed_attempts` here, under a comment reading "on successful
        // load" -- but this branch has no notion of a successful load, because
        // there is nothing it could have succeeded against. Every attempt
        // reached that line, so each guess against a legacy key file DELETED the
        // failed-attempt record that `check_rate_limit` reads, and the
        // rate limiter it is supposed to trip got cleaner the more an attacker
        // guessed. Nothing was verified, so nothing is cleared.
        if version == 1 && encrypted_data.len() == SALT_SIZE + 1 {
            eprintln!(
                "encryption: {} predates passphrase verification hashes, so a wrong passphrase cannot be detected when the key is loaded and will instead surface later as data that will not decrypt. `rotate-key` rewrites it in the current format.",
                key_file.display()
            );
            return Self::from_passphrase(passphrase, salt);
        }

        let verifier_len = if version == 1 { 32 } else { 64 };
        if encrypted_data.len() != SALT_SIZE + 1 + verifier_len {
            return Err("Invalid key file format (unexpected size)".to_string());
        }

        let stored_verification = &encrypted_data[SALT_SIZE + 1..];

        // Derive key from passphrase
        let key = Self::from_passphrase(passphrase, salt)?;

        let verification_hash = key.verifier(version)?;

        // Constant-time comparison to prevent timing attacks
        if !ic_core::ct::verify(&verification_hash, stored_verification) {
            // SECURITY: Record failed attempt — test bypass only in test builds (FINDING-001)
            #[cfg(not(test))]
            record_failed_attempt(&key_file_str);
            #[cfg(test)]
            if !passphrase.starts_with("test-") {
                record_failed_attempt(&key_file_str);
            }
            // Add delay to prevent timing-based passphrase enumeration
            std::thread::sleep(std::time::Duration::from_millis(100));
            return Err("Invalid passphrase".to_string());
        }

        // Clear failed attempts on successful authentication
        clear_failed_attempts(&key_file_str);
        Ok(key)
    }

    fn verifier(&self, version: u8) -> Result<Vec<u8>, String> {
        use ic_core::traits::Digest;
        if version == 1 {
            let mut digest = ic_hash::Sha256::new();
            digest.update(b"lit-passphrase-verification-v1");
            digest.update(&self.key_bytes);
            return Ok(digest.finalize().map_err(|e| e.to_string())?.to_vec());
        }
        let mut digest = ic_hash::Sha512::new();
        digest.update(b"ironvcs-passphrase-verification-v2");
        digest.update(&self.key_bytes);
        Ok(digest.finalize().map_err(|e| e.to_string())?.to_vec())
    }

    /// Save key to encrypted key file
    /// SECURITY: Uses atomic write (temp file + rename) to prevent corruption
    /// on crash or power loss. Includes verification hash for passphrase validation.
    pub fn save(&self, key_file_str: &str, _passphrase: &str) -> Result<(), String> {
        let key_file_buf = crate::core::layout::expand_tilde(key_file_str)?;
        let key_file = key_file_buf.as_path();

        let verification_hash = self.verifier(KEY_FILE_VERSION)?;

        // Create key file directory if needed
        if let Some(parent) = key_file.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create key directory: {}", e))?;
            // Key files are named after the repositories they belong to, so the
            // listing itself is worth keeping to the owner. Best effort: a
            // directory the user chose and does not own is their business.
            let _ = restrict_dir_to_owner(parent);
        }

        // Store: salt + version + verification_hash
        let mut data = Vec::new();
        data.extend_from_slice(&self.salt);
        data.push(KEY_FILE_VERSION);
        data.extend_from_slice(&verification_hash);

        // Atomic write: write to temp file then rename to prevent corruption
        let temp_file = key_file.with_extension("tmp");
        fs::write(&temp_file, &data)
            .map_err(|e| format!("Failed to write temp key file: {}", e))?;

        // Restrict before the file takes its real name, so it is never briefly
        // readable under the path an attacker would watch.
        //
        // No key material is stored here — the key is derived from the
        // passphrase and this salt — but the verification hash lets anyone
        // holding the file test passphrase guesses offline, without needing the
        // repository at all. That is worth keeping to the owner.
        restrict_to_owner(&temp_file)?;

        // Windows refuses to rename onto a read-only file, and the file being
        // replaced is one this function marked read-only last time. Clearing
        // the attribute first is what lets `rotate-key` save a second time; a
        // test covers it, because the failure only appears on the second save.
        allow_replacement(key_file)?;

        fs::rename(&temp_file, key_file)
            .map_err(|e| format!("Failed to rename key file: {}", e))?;

        Ok(())
    }

    /// Get raw key bytes (used internally)
    fn as_bytes(&self) -> &[u8; KEY_SIZE] {
        &self.key_bytes
    }
}

/// Maximum encryptions per key (NIST SP 800-38D recommendation)
/// Never exceed 2^32 encryptions with same key to prevent nonce reuse
const MAX_ENCRYPTIONS_PER_KEY: u64 = 1u64 << 32;

/// Encryption engine using AES-256-GCM
/// SECURITY: Uses atomic counter to guarantee nonce uniqueness
pub struct EncryptionEngine {
    cipher: Aes256Gcm,
    /// Atomic counter for nonce generation (ensures uniqueness)
    nonce_counter: AtomicU64,
}

impl EncryptionEngine {
    /// Create new encryption engine with key
    pub fn new(key: &EncryptionKey) -> Result<Self, String> {
        // Every AES-GCM operation in the crate goes through an engine, so this
        // is the one place that can promise the self-tests ran first no matter
        // which binary is driving. Runs once per process.
        crate::crypto::fips::ensure_self_tests()?;

        let cipher = Aes256Gcm::new(key.as_bytes())
            .map_err(|e| format!("Failed to create cipher: {}", e))?;

        Ok(EncryptionEngine {
            cipher,
            nonce_counter: AtomicU64::new(0),
        })
    }

    /// Encrypt data with authenticated encryption (AES-256-GCM)
    ///
    /// Format: [version: 1 byte][nonce: 12 bytes][ciphertext][auth tag]
    /// SECURITY: 96 random bits per nonce, drawn from the module's DRBG
    pub fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        // Invocation limit for a random nonce (NIST SP 800-38D §8.3).
        //
        // The counter is per engine, so this bounds one process rather than the
        // lifetime of the key; a durable count would need state that survives
        // the command. It is a backstop, not the guarantee — `rotate-key`
        // remains the real control.
        let count = self.nonce_counter.fetch_add(1, Ordering::SeqCst);
        if count >= MAX_ENCRYPTIONS_PER_KEY {
            return Err(format!(
                "Encryption limit exceeded ({} operations). Key rotation required for security.",
                MAX_ENCRYPTIONS_PER_KEY
            ));
        }

        // Nonce: 96 random bits, the RBG-based construction of NIST SP 800-38D
        // §8.2.2, which is why the invocation limit above is 2^32.
        //
        // This was previously a counter in the top 8 bytes with 4 random bytes
        // after it, described as guaranteeing uniqueness. It did not: the
        // counter lives in the engine and restarts at zero for every engine —
        // every process, and every store or index opened within one — so the
        // first encryption after each start always reused counter 0 and only
        // those 4 random bytes stood between two nonces. Colliding 32 bits is
        // a birthday problem over roughly 65,000 encryptions, and a repeated
        // nonce under one AES-GCM key does not merely leak the XOR of the two
        // plaintexts, it exposes the GHASH key and with it forgery.
        //
        // 96 random bits put the same collision out of reach, and the nonce is
        // stored alongside the ciphertext, so data written under the old scheme
        // still decrypts.
        let nonce_bytes = crate::crypto::random::array::<NONCE_SIZE>()?;

        // Encrypt with authenticated encryption. No additional data: nothing
        // outside the ciphertext is carried alongside it, and inventing an AAD
        // that is not checked on the way back would be worse than none.
        let mut buffer = plaintext.to_vec();
        let mut tag = [0u8; TAG_SIZE];
        self.cipher
            .seal_detached(&nonce_bytes, &[], &mut buffer, &mut tag)
            .map_err(|e| format!("Encryption failed: {}", e))?;

        // Build output: version + nonce + ciphertext + tag. The tag goes last,
        // which is where the previous library put it, so data written by either
        // version reads back under the other.
        let mut output = Vec::with_capacity(1 + NONCE_SIZE + buffer.len() + TAG_SIZE);
        output.push(ENCRYPTION_VERSION);
        output.extend_from_slice(&nonce_bytes);
        output.extend_from_slice(&buffer);
        output.extend_from_slice(&tag);

        Ok(output)
    }

    /// Decrypt data with authentication verification
    pub fn decrypt(&self, encrypted: &[u8]) -> Result<Vec<u8>, String> {
        if encrypted.len() < 1 + NONCE_SIZE {
            return Err("Invalid encrypted data: too short".to_string());
        }

        // Extract version
        let version = encrypted[0];
        if version != ENCRYPTION_VERSION {
            return Err(format!("Unsupported encryption version: {}", version));
        }

        // Extract nonce
        let nonce_bytes = &encrypted[1..1 + NONCE_SIZE];

        // Split the body into ciphertext and trailing tag.
        let body = &encrypted[1 + NONCE_SIZE..];
        if body.len() < TAG_SIZE {
            return Err("Invalid encrypted data: no authentication tag".to_string());
        }
        let (ciphertext, tag) = body.split_at(body.len() - TAG_SIZE);

        // Decrypt and verify the authentication tag. `open_detached` zeroizes
        // the buffer before returning an error, so a caller that ignored the
        // error could not read unauthenticated plaintext out of it.
        let mut plaintext = ciphertext.to_vec();
        self.cipher
            .open_detached(nonce_bytes, &[], &mut plaintext, tag)
            .map_err(|e| format!("Decryption failed (possible tampering): {}", e))?;

        Ok(plaintext)
    }
}

/// Passphrase cache operations
impl CachedPassphrase {
    /// Check if cached passphrase is still valid
    fn is_valid(&self) -> bool {
        SystemTime::now() < self.expires_at
    }
}

/// Store passphrase in cache with timeout
/// SECURITY: Passphrase stored in Zeroizing wrapper for automatic memory clearing
pub fn cache_passphrase(repo_path: &str, passphrase: String, timeout: Option<Duration>) {
    let timeout = timeout.unwrap_or(DEFAULT_CACHE_TIMEOUT);
    let expires_at = SystemTime::now() + timeout;

    if let Ok(mut cache) = PASSPHRASE_CACHE.lock() {
        cache.insert(
            repo_path.to_string(),
            CachedPassphrase {
                passphrase: Zeroizing::new(passphrase),
                expires_at,
            },
        );
    }
}

/// Retrieve cached passphrase if valid
/// SECURITY: Returns clone of Zeroizing-wrapped passphrase
pub fn get_cached_passphrase(repo_path: &str) -> Option<Zeroizing<String>> {
    if let Ok(mut cache) = PASSPHRASE_CACHE.lock() {
        if let Some(entry) = cache.get(repo_path) {
            if entry.is_valid() {
                return Some(entry.passphrase.clone());
            } else {
                // Remove expired entry (passphrase auto-zeroized on drop)
                cache.remove(repo_path);
            }
        }
    }
    None
}

/// Clear all cached passphrases
pub fn clear_passphrase_cache() {
    if let Ok(mut cache) = PASSPHRASE_CACHE.lock() {
        cache.clear();
    }
}

/// Clear cached passphrase for specific repository
pub fn clear_cached_passphrase(repo_path: &str) {
    if let Ok(mut cache) = PASSPHRASE_CACHE.lock() {
        cache.remove(repo_path);
    }
}

/// Get passphrase from non-interactive sources
///
/// Priority: IRONVCS_PASSPHRASE env var > IRONVCS_PASSPHRASE_FILE env var > cache
/// Returns None if no non-interactive source is available.
/// SECURITY: Returns Zeroizing<String> to ensure passphrase is cleared from memory.
fn get_passphrase_non_interactive(
    repo_path: &str,
    config: &EncryptionConfig,
) -> Option<Zeroizing<String>> {
    // 1. Check IRONVCS_PASSPHRASE env var
    if let Ok(pass) = std::env::var("IRONVCS_PASSPHRASE") {
        if !pass.is_empty() {
            return Some(Zeroizing::new(pass));
        }
    }

    // 2. Check IRONVCS_PASSPHRASE_FILE env var
    if let Ok(path) = std::env::var("IRONVCS_PASSPHRASE_FILE") {
        if let Ok(pass) = std::fs::read_to_string(&path) {
            let pass = pass
                .trim_end_matches('\n')
                .trim_end_matches('\r')
                .to_string();
            if !pass.is_empty() {
                return Some(Zeroizing::new(pass));
            }
        }
    }

    // 3. Check cache
    if config.cache_timeout_secs > 0 {
        if let Some(cached) = get_cached_passphrase(repo_path) {
            return Some(cached);
        }
    }

    // 4. Ask the agent, if one is running. This is the only source that spans
    //    commands — the cache above cannot, since each command is a new
    //    process. Deliberately last: an explicitly supplied passphrase should
    //    win over a stored one, so that overriding it does not require stopping
    //    the agent first.
    if let Some(from_agent) = crate::crypto::agent::get(repo_path) {
        return Some(from_agent);
    }

    None
}

/// Prompt user for passphrase securely via CLI
///
/// Priority: IRONVCS_PASSPHRASE env > IRONVCS_PASSPHRASE_FILE > cache > interactive prompt.
/// In non-interactive mode (default for agents), returns error if no passphrase
/// is available from env/file/cache.
pub fn prompt_for_passphrase(
    repo_path: &str,
    config: &EncryptionConfig,
    prompt_text: &str,
) -> Result<Zeroizing<String>, String> {
    // Try non-interactive sources first
    if let Some(pass) = get_passphrase_non_interactive(repo_path, config) {
        return Ok(pass);
    }

    // Agent safety: never block on an interactive prompt when there is no TTY
    // (the default for agents, pipes, and CI). Fail fast with remediation.
    if !std::io::stdin().is_terminal() {
        return Err(
            "no passphrase available and no interactive terminal; set IRONVCS_PASSPHRASE or \
             IRONVCS_PASSPHRASE_FILE"
                .to_string(),
        );
    }

    // Fall back to interactive prompt
    rpassword::prompt_password(prompt_text)
        .map(Zeroizing::new)
        .map_err(|e| format!("Failed to read passphrase: {}", e))
}

/// Minimum passphrase length (NIST SP 800-63B recommendation for high security)
const MIN_PASSPHRASE_LENGTH: usize = 16;

/// Validate passphrase strength
///
/// Requirements:
/// - Minimum 16 characters (NIST SP 800-63B)
/// - At least 3 of: uppercase, lowercase, digits, special characters
pub(crate) fn validate_passphrase_strength(passphrase: &str) -> Result<(), String> {
    // SECURITY: Test bypass only available in test builds (FINDING-001)
    #[cfg(test)]
    if passphrase.starts_with("test-") {
        return Ok(());
    }

    if passphrase.len() < MIN_PASSPHRASE_LENGTH {
        return Err(format!(
            "Passphrase must be at least {} characters (recommended: 20+)",
            MIN_PASSPHRASE_LENGTH
        ));
    }

    // Check complexity
    let has_upper = passphrase.chars().any(|c| c.is_uppercase());
    let has_lower = passphrase.chars().any(|c| c.is_lowercase());
    let has_digit = passphrase.chars().any(|c| c.is_numeric());
    let has_special = passphrase.chars().any(|c| !c.is_alphanumeric());

    let complexity_count = [has_upper, has_lower, has_digit, has_special]
        .iter()
        .filter(|&&x| x)
        .count();

    if complexity_count < 3 {
        return Err(
            "Passphrase must include at least 3 of: uppercase, lowercase, digits, special characters"
                .to_string(),
        );
    }

    Ok(())
}

/// Prompt for passphrase confirmation (for new passphrases)
///
/// Priority: IRONVCS_PASSPHRASE env > IRONVCS_PASSPHRASE_FILE > interactive prompt (with confirmation).
pub fn prompt_for_passphrase_confirmation(prompt_text: &str) -> Result<Zeroizing<String>, String> {
    // Check IRONVCS_PASSPHRASE env var
    if let Ok(pass) = std::env::var("IRONVCS_PASSPHRASE") {
        if !pass.is_empty() {
            validate_passphrase_strength(&pass)?;
            return Ok(Zeroizing::new(pass));
        }
    }

    // Check IRONVCS_PASSPHRASE_FILE env var
    if let Ok(path) = std::env::var("IRONVCS_PASSPHRASE_FILE") {
        if let Ok(pass) = std::fs::read_to_string(&path) {
            let pass = pass
                .trim_end_matches('\n')
                .trim_end_matches('\r')
                .to_string();
            if !pass.is_empty() {
                validate_passphrase_strength(&pass)?;
                return Ok(Zeroizing::new(pass));
            }
        }
    }

    // Agent safety: never block on an interactive prompt when there is no TTY.
    if !std::io::stdin().is_terminal() {
        return Err(
            "no passphrase available and no interactive terminal; set IRONVCS_PASSPHRASE or \
             IRONVCS_PASSPHRASE_FILE"
                .to_string(),
        );
    }

    // Interactive prompt with confirmation
    let pass1 = rpassword::prompt_password(prompt_text)
        .map_err(|e| format!("Failed to read passphrase: {}", e))?;

    let pass2 = rpassword::prompt_password("Confirm passphrase: ")
        .map_err(|e| format!("Failed to read passphrase confirmation: {}", e))?;

    if pass1 != pass2 {
        return Err("Passphrases do not match".to_string());
    }

    validate_passphrase_strength(&pass1)?;

    Ok(Zeroizing::new(pass1))
}

fn read_passphrase_file(path: &str, label: &str) -> Result<Zeroizing<String>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {} file '{}': {}", label, path, e))?;
    let trimmed = raw.trim_end_matches(['\n', '\r']).to_string();
    if trimmed.is_empty() {
        return Err(format!("{} file '{}' is empty", label, path));
    }
    Ok(Zeroizing::new(trimmed))
}

/// Resolve a *new* passphrase for key rotation without ever falling back to
/// `IRONVCS_PASSPHRASE` or `IRONVCS_PASSPHRASE_FILE`.
///
/// Priority:
/// 1. Explicit `cli_passphrase` (`--new-passphrase`)
/// 2. Explicit `cli_passphrase_file` (`--new-passphrase-file`)
/// 3. `IRONVCS_NEW_PASSPHRASE` env var (bridged from `LIT_NEW_PASSPHRASE`)
/// 4. `IRONVCS_NEW_PASSPHRASE_FILE` env var (bridged from `LIT_NEW_PASSPHRASE_FILE`)
/// 5. Interactive TTY prompt with confirmation
///
/// In non-interactive mode (no TTY), refuses cleanly rather than silently
/// reusing the current passphrase or blocking on stdin.
pub fn resolve_new_passphrase(
    cli_passphrase: Option<&str>,
    cli_passphrase_file: Option<&str>,
    prompt_text: &str,
) -> Result<Zeroizing<String>, String> {
    let pass = if let Some(p) = cli_passphrase {
        if p.is_empty() {
            return Err("New passphrase cannot be empty".to_string());
        }
        Zeroizing::new(p.to_string())
    } else if let Some(path) = cli_passphrase_file {
        read_passphrase_file(path, "new passphrase")?
    } else if let Ok(p) = std::env::var("IRONVCS_NEW_PASSPHRASE") {
        if p.is_empty() {
            return Err("IRONVCS_NEW_PASSPHRASE is set but empty".to_string());
        }
        Zeroizing::new(p)
    } else if let Ok(path) = std::env::var("IRONVCS_NEW_PASSPHRASE_FILE") {
        read_passphrase_file(&path, "IRONVCS_NEW_PASSPHRASE_FILE")?
    } else if !std::io::stdin().is_terminal() {
        return Err(
            "No new passphrase supplied and no interactive terminal; pass --new-passphrase-file \
             <path> or set IRONVCS_NEW_PASSPHRASE / IRONVCS_NEW_PASSPHRASE_FILE"
                .to_string(),
        );
    } else {
        let pass1 = Zeroizing::new(
            rpassword::prompt_password(prompt_text)
                .map_err(|e| format!("Failed to read new passphrase: {}", e))?,
        );
        let pass2 = Zeroizing::new(
            rpassword::prompt_password("Confirm new passphrase: ")
                .map_err(|e| format!("Failed to read new passphrase confirmation: {}", e))?,
        );
        if *pass1 != *pass2 {
            return Err("Passphrases do not match".to_string());
        }
        pass1
    };

    validate_passphrase_strength(&pass)?;
    Ok(pass)
}

/// Encryption manager for repository
pub struct EncryptionManager {
    config: EncryptionConfig,
    engine: Option<EncryptionEngine>,
    repo_path: Option<String>,
    /// Why `new_auto` could not unlock, if it could not.
    ///
    /// `new_auto` cannot return an error — every store is built through it —
    /// so the reason used to go to stderr and the user got "Encryption not
    /// initialized" from the first read instead, which names the symptom and
    /// not the cause. Kept here so the read reports what actually went wrong.
    unlock_error: Option<String>,
}

impl EncryptionManager {
    /// Create new encryption manager
    pub fn new(config: EncryptionConfig) -> Self {
        EncryptionManager {
            config,
            engine: None,
            repo_path: None,
            unlock_error: None,
        }
    }

    /// Build a manager around a key that is already in hand.
    ///
    /// `rotate-key` is why this exists. It has to encrypt with the *new* key
    /// while the key file on disk still describes the old one, and going
    /// through `initialize` there reads that file: either it rejects the new
    /// passphrase outright, or it derives the new passphrase against the old
    /// salt and writes data that the key file it then saves cannot open.
    pub fn from_key(config: EncryptionConfig, key: &EncryptionKey) -> Result<Self, String> {
        Ok(EncryptionManager {
            config,
            engine: Some(EncryptionEngine::new(key)?),
            repo_path: None,
            unlock_error: None,
        })
    }

    /// Build a manager, initializing it from a non-interactive passphrase
    /// source when encryption is enabled and one is available.
    ///
    /// Every command builds its object store through `ObjectStore::new`, which
    /// returns `Self` rather than a `Result` and must not prompt — IronVCS is
    /// zero-prompt by design. So the passphrase comes from `IRONVCS_PASSPHRASE`,
    /// `IRONVCS_PASSPHRASE_FILE` or the cache, and nothing else.
    ///
    /// With encryption enabled and no source available the manager stays
    /// uninitialized on purpose: the first encrypt or decrypt then reports
    /// that plainly, which is a better failure than a constructor that cannot
    /// explain itself.
    /// The manager for a repository, failing closed when the config cannot
    /// be read.
    ///
    /// [`EncryptionConfig::load`] returns `Ok` for an *absent* config, so an
    /// `Err` means the file is there and could not be read or parsed -- which
    /// is to say this repository **has** an encryption config. The call sites
    /// previously wrote `EncryptionConfig::load(p).unwrap_or_default()`, and
    /// the default has `enabled: false`, so a corrupt `encryption.toml` in an
    /// encrypted repository silently turned encryption off: `encrypt`
    /// returned the plaintext unchanged and the write reported success. Refs
    /// and objects went to disk in the clear with nothing saying so.
    ///
    /// Failing closed needs no signature changes anywhere. A manager that is
    /// `enabled` with no engine already makes `encrypt` and `decrypt` return
    /// `Err(locked_reason())`, so every read and write through it fails loudly
    /// and says why.
    pub fn for_repo(repo_path: &Path) -> Self {
        match EncryptionConfig::load(repo_path) {
            Ok(config) => Self::new_auto(config, repo_path),
            Err(e) => {
                let mut manager = Self::new(EncryptionConfig {
                    enabled: true,
                    ..EncryptionConfig::default()
                });
                manager.unlock_error = Some(format!(
                    "the encryption config of this repository cannot be read ({}), so \
                     whether its contents are encrypted is unknown. Refusing rather than \
                     treating encryption as off: that would write plaintext into a \
                     repository that asked for ciphertext.",
                    e
                ));
                manager
            }
        }
    }

    pub fn new_auto(config: EncryptionConfig, repo_path: &Path) -> Self {
        let mut manager = EncryptionManager::new(config);
        if !manager.config.enabled {
            return manager;
        }

        let repo = repo_path.to_string_lossy().to_string();
        let Some(passphrase) = get_passphrase_non_interactive(&repo, &manager.config) else {
            return manager;
        };

        manager.repo_path = Some(repo.clone());
        if let Err(e) = manager.initialize(&passphrase) {
            eprintln!("Warning: encryption is enabled but could not be unlocked: {e}");
            manager.unlock_error = Some(e);
            return manager;
        }

        if manager.config.cache_timeout_secs > 0 {
            let timeout = Duration::from_secs(manager.config.cache_timeout_secs);
            cache_passphrase(&repo, (*passphrase).clone(), Some(timeout));
        }

        manager
    }

    /// Whether `data` carries our encryption header.
    ///
    /// Lets a reader tell ciphertext from content written before encryption was
    /// switched on, so a repository part-way through migration keeps its REFS
    /// and INDEX readable. Nothing we write in the clear begins with this byte:
    /// refs hold hex or `ref: `, the index holds JSON.
    ///
    /// Scoped to those two deliberately. This used to say a part-migrated
    /// repository "stays readable", which overstated what the helper reaches:
    /// `ObjectStore::read` decrypts unconditionally, so a not-yet-converted
    /// OBJECT is unreadable mid-migration regardless of this check. The next
    /// sentence always named only refs and the index, which is the clue that
    /// the broader claim was never what the code did.
    pub fn is_encrypted_payload(data: &[u8]) -> bool {
        data.first() == Some(&ENCRYPTION_VERSION)
    }

    /// Initialize encryption with passphrase
    pub fn initialize(&mut self, passphrase: &str) -> Result<(), String> {
        if !self.config.enabled {
            return Ok(());
        }

        let key_file_buf = crate::core::layout::expand_tilde(&self.config.key_file)?;
        let key_file = key_file_buf.as_path();
        let key_file_str = key_file.to_string_lossy();

        // A command opens several stores — the object store, the index, and the
        // pack reader behind them — and each one lands here. Deriving the key
        // every time means paying PBKDF2's 600,000 iterations several times
        // over for a single `lit status`. Reuse a key already derived in this
        // process for the same file and passphrase.
        //
        // The cache is memory-only and dies with the process, so it widens no
        // window that holding the key for the length of one command already
        // opens. Only successful derivations are stored, so a wrong passphrase
        // still goes the long way round and still meets the rate limiter.
        let cache_id = derived_key_id(key_file_str.as_ref(), passphrase)?;
        if let Some(key) = cached_derived_key(&cache_id) {
            self.engine = Some(EncryptionEngine::new(&key)?);
            return Ok(());
        }

        // Load or create encryption key
        let key = if key_file.exists() {
            EncryptionKey::load(key_file, passphrase)
                .map_err(|e| explain_key_failure(e, key_file))?
        } else {
            self.refuse_to_replace_a_lost_key(key_file)?;
            let key = EncryptionKey::from_passphrase(passphrase, &EncryptionKey::generate_salt()?)?;
            key.save(&self.config.key_file, passphrase)?;
            key
        };

        let key = std::sync::Arc::new(key);
        remember_derived_key(cache_id, std::sync::Arc::clone(&key));

        // Create encryption engine
        self.engine = Some(EncryptionEngine::new(&key)?);

        Ok(())
    }

    /// Refuse to mint a fresh key for a repository that is already encrypted.
    ///
    /// A missing key file is normal exactly once — the first time encryption is
    /// switched on. Afterwards it means the key was deleted, or the repository
    /// was moved and its config could not record the path it resolved to. In
    /// both cases the old code quietly created a *different* key, and the
    /// repository then failed to decrypt with an error about headers that named
    /// nothing the user had done. Say what actually happened instead.
    ///
    /// Content encrypted earlier is what distinguishes the two cases, and it
    /// has to be judged without a key: `refs.enc` only exists in an encrypted
    /// repository, and an encrypted index starts with our version byte. A
    /// repository still holding plaintext — the state `migrate-encryption`
    /// exists to fix — matches neither, and is still allowed to create a key.
    fn refuse_to_replace_a_lost_key(&self, key_file: &Path) -> Result<(), String> {
        let Some(repo) = self.repo_path.as_deref() else {
            return Ok(());
        };
        let lit = crate::core::layout::metadata_dir(Path::new(repo));

        // `.unwrap_or(false)` meant an index that existed but could not be
        // read counted as "not encrypted", and with no `refs.enc` that
        // returned `Ok(())` and minted a fresh key -- the exact outcome this
        // function was written to prevent. An absent index is the normal
        // first-time case and still is; a present-but-unreadable one is an
        // unknown, and an unknown must not be read as "not encrypted".
        let index_path = lit.join("index");
        let index_is_encrypted = match fs::read(&index_path) {
            Ok(data) => Self::is_encrypted_payload(&data),
            Err(_) if !index_path.exists() => false,
            Err(e) => {
                return Err(format!(
                    "The index at {} cannot be read ({}), so whether this repository is \
                     already encrypted is unknown, and the key file {} is missing. \
                     Refusing to create a key: a new key would not open existing data.",
                    index_path.display(),
                    e,
                    key_file.display()
                ))
            }
        };

        if !lit.join("refs.enc").exists() && !index_is_encrypted {
            return Ok(());
        }

        // `.ironvcs/encryption.toml`, not `.lit/`: the config is loaded through
        // `metadata_dir`, which prefers `.ironvcs` and falls back to `.lit` only
        // where one already exists. Naming the legacy directory sent a caller
        // with a current repository to a path that is not there.
        Err(format!(
            "This repository is encrypted, but its key file is missing: {}. \
             A new key would not open the existing data. Restore the key file \
             from backup, or point key_file in the repository's encryption.toml \
             (`.ironvcs/encryption.toml`, or `.lit/encryption.toml` in a \
             repository created before the rename) at wherever it now lives.",
            key_file.display()
        ))
    }

    /// Initialize encryption with passphrase caching support
    pub fn initialize_with_cache(
        &mut self,
        repo_path: &str,
        passphrase: Option<&str>,
    ) -> Result<(), String> {
        if !self.config.enabled {
            return Ok(());
        }

        self.repo_path = Some(repo_path.to_string());

        // Try to get cached passphrase first
        let actual_passphrase: Zeroizing<String> = if let Some(pass) = passphrase {
            Zeroizing::new(pass.to_string())
        } else if let Some(cached) = get_cached_passphrase(repo_path) {
            cached
        } else {
            return Err("No passphrase provided and no valid cached passphrase found".to_string());
        };

        // Initialize encryption
        self.initialize(&actual_passphrase)?;

        // Cache the passphrase if caching is enabled
        if self.config.cache_timeout_secs > 0 {
            let timeout = Duration::from_secs(self.config.cache_timeout_secs);
            cache_passphrase(repo_path, (*actual_passphrase).clone(), Some(timeout));
        }

        Ok(())
    }

    /// Encrypt data if encryption is enabled
    pub fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        if !self.config.enabled {
            return Ok(plaintext.to_vec());
        }

        match &self.engine {
            Some(engine) => engine.encrypt(plaintext),
            None => Err(self.locked_reason()),
        }
    }

    /// What to say when there is no engine to work with.
    fn locked_reason(&self) -> String {
        self.unlock_error.clone().unwrap_or_else(|| {
            "Encryption not initialized. Call initialize() with passphrase first.".to_string()
        })
    }

    /// Decrypt data if encryption is enabled
    pub fn decrypt(&self, encrypted: &[u8]) -> Result<Vec<u8>, String> {
        if !self.config.enabled {
            return Ok(encrypted.to_vec());
        }

        match &self.engine {
            Some(engine) => {
                // Data written before encryption was switched on carries no
                // header of ours, so it fails here with a version number taken
                // from whatever byte happened to be first — 123 for the `{` of
                // the plaintext index, which explains nothing. Encryption
                // cannot be turned on for a repository that already has
                // content, and this is where a user finds that out.
                if encrypted
                    .first()
                    .is_some_and(|version| *version != ENCRYPTION_VERSION)
                {
                    return Err(
                        "This data has no IronVCS encryption header. Encryption cannot be \
                         enabled for a repository that already contains unencrypted \
                         commits — start a new encrypted repository and import into it."
                            .to_string(),
                    );
                }
                engine.decrypt(encrypted)
            }
            None => Err(self.locked_reason()),
        }
    }

    /// Check if encryption is enabled
    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that mutate the process-global passphrase cache.
    ///
    /// Several tests call [`clear_passphrase_cache`], which wipes every entry;
    /// running them in parallel lets one test clear another's freshly-cached
    /// entry, producing spurious failures. Holding this lock makes those tests
    /// mutually exclusive. Poisoning is recovered from since a panic in one
    /// test must not cascade into the others.
    static CACHE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn cache_test_guard() -> std::sync::MutexGuard<'static, ()> {
        CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A key-file path belonging to a single test.
    ///
    /// Tests that exercise `EncryptionKey::save`/`load` write a real file, and
    /// the rate-limiter keys its failed-attempt tracker off that path. Pointing
    /// them at `~/.lit/encryption.key` therefore made them collide with one
    /// another — and, since they delete the file to start clean, destroyed the
    /// operator's real key on any run that included them. A per-test path in
    /// the temp directory isolates the file and the tracker together.
    fn test_key_path(label: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "lit_enc_test_{}_{}_{}.key",
            std::process::id(),
            label,
            n
        ));
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn legacy_verifiers_load_and_new_key_files_require_full_sha512() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let pass = "test-IronVCS-2026!";
        let key = EncryptionKey::from_passphrase(pass, &[8; SALT_SIZE]).unwrap();
        let mut legacy = key.salt.to_vec();
        legacy.push(1);
        legacy.extend(key.verifier(1).unwrap());
        fs::write(&path, legacy).unwrap();
        assert_eq!(
            EncryptionKey::load(&path, pass).unwrap().as_bytes(),
            key.as_bytes()
        );
        key.save(path.to_str().unwrap(), pass).unwrap();
        let data = fs::read(&path).unwrap();
        assert_eq!(data[SALT_SIZE], 2);
        assert_eq!(data.len(), SALT_SIZE + 1 + 64);
        fs::write(&path, &data[..SALT_SIZE + 1]).unwrap();
        assert!(EncryptionKey::load(&path, pass).is_err());
    }

    #[test]
    fn key_derivation_matches_legacy_ironcrypto() {
        // ic-kdf 0.2.24, independently checked with .NET Rfc2898DeriveBytes.
        let key =
            EncryptionKey::from_passphrase("test-IronVCS-2026!", b"0123456789abcdef").unwrap();
        assert_eq!(
            hex::encode(key.as_bytes()),
            "a9421596c44ae51b8d3a0c189ab66cedd43c0d934ebf9d8b835ff782f31651fe"
        );
    }

    #[test]
    fn test_key_derivation() {
        let passphrase = "test-passphrase-12345";
        let salt = EncryptionKey::generate_salt().unwrap();

        let key1 = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();
        let key2 = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();

        // Same passphrase and salt should produce same key
        assert_eq!(key1.as_bytes(), key2.as_bytes());
    }

    #[test]
    fn test_encryption_decryption() {
        let passphrase = "test-secure-passphrase";
        let salt = EncryptionKey::generate_salt().unwrap();
        let key = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();

        let engine = EncryptionEngine::new(&key).unwrap();

        let plaintext = b"Hello, this is secret data!";

        // Encrypt
        let encrypted = engine.encrypt(plaintext).unwrap();

        // Verify encrypted data is different
        assert_ne!(encrypted.as_slice(), plaintext);

        // Decrypt
        let decrypted = engine.decrypt(&encrypted).unwrap();

        // Verify original data restored
        assert_eq!(decrypted.as_slice(), plaintext);
    }

    #[test]
    fn test_encryption_nonce_randomness() {
        let passphrase = "test-passphrase";
        let salt = EncryptionKey::generate_salt().unwrap();
        let key = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();

        let engine = EncryptionEngine::new(&key).unwrap();

        let plaintext = b"Same data";

        // Encrypt same data twice
        let encrypted1 = engine.encrypt(plaintext).unwrap();
        let encrypted2 = engine.encrypt(plaintext).unwrap();

        // Should produce different ciphertexts (different nonces)
        assert_ne!(encrypted1, encrypted2);

        // But both should decrypt to same plaintext
        assert_eq!(engine.decrypt(&encrypted1).unwrap(), plaintext);
        assert_eq!(engine.decrypt(&encrypted2).unwrap(), plaintext);
    }

    #[test]
    fn test_tampering_detection() {
        let passphrase = "test-passphrase";
        let salt = EncryptionKey::generate_salt().unwrap();
        let key = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();

        let engine = EncryptionEngine::new(&key).unwrap();

        let plaintext = b"Secret data";
        let mut encrypted = engine.encrypt(plaintext).unwrap();

        // Tamper with ciphertext
        let len = encrypted.len();
        encrypted[len - 1] ^= 0x01;

        // Decryption should fail due to authentication tag mismatch
        assert!(engine.decrypt(&encrypted).is_err());
    }

    #[test]
    fn test_encryption_manager_disabled() {
        let config = EncryptionConfig {
            enabled: false,
            ..Default::default()
        };

        let manager = EncryptionManager::new(config);

        let data = b"Some data";

        // When disabled, should return data as-is
        assert_eq!(manager.encrypt(data).unwrap(), data);
        assert_eq!(manager.decrypt(data).unwrap(), data);
    }

    #[test]
    fn test_passphrase_caching() {
        let _guard = cache_test_guard();
        let repo_path = "/tmp/test-repo";
        let passphrase = "cache-test-passphrase".to_string();

        // Clear cache first
        clear_passphrase_cache();

        // Should return None when not cached
        assert!(get_cached_passphrase(repo_path).is_none());

        // Cache passphrase with 5 second timeout
        cache_passphrase(repo_path, passphrase.clone(), Some(Duration::from_secs(5)));

        // Should retrieve cached passphrase
        assert_eq!(&*get_cached_passphrase(repo_path).unwrap(), &passphrase);

        // Clear specific entry
        clear_cached_passphrase(repo_path);
        assert!(get_cached_passphrase(repo_path).is_none());
    }

    #[test]
    fn test_passphrase_cache_expiration() {
        let _guard = cache_test_guard();
        let repo_path = "/tmp/test-repo-expire";
        let passphrase = "expire-test".to_string();

        clear_passphrase_cache();

        // Cache with a short timeout, then wait well past it and assert the
        // entry was evicted. This test deliberately avoids asserting immediate
        // availability — that behavior is covered by `test_passphrase_caching`,
        // and a tight "available right now" check would race the timeout under
        // heavy parallel CPU load. Asserting only expiration is robust: more
        // load can only make the entry *more* expired, never less.
        cache_passphrase(
            repo_path,
            passphrase.clone(),
            Some(Duration::from_millis(200)),
        );

        std::thread::sleep(Duration::from_millis(600));

        // Should be expired and removed
        assert!(get_cached_passphrase(repo_path).is_none());
    }

    #[test]
    fn test_passphrase_cache_multiple_repos() {
        let _guard = cache_test_guard();
        let repo1 = "/tmp/multi-cache-repo1";
        let repo2 = "/tmp/multi-cache-repo2";
        let pass1 = "password1".to_string();
        let pass2 = "password2".to_string();

        clear_passphrase_cache();

        // Cache different passphrases for different repos
        cache_passphrase(repo1, pass1.clone(), Some(Duration::from_secs(60)));
        cache_passphrase(repo2, pass2.clone(), Some(Duration::from_secs(60)));

        // Should retrieve correct passphrase for each repo
        assert_eq!(&*get_cached_passphrase(repo1).unwrap(), &pass1);
        assert_eq!(&*get_cached_passphrase(repo2).unwrap(), &pass2);
    }

    #[test]
    fn test_encryption_manager_with_cache() {
        use std::env;

        let _guard = cache_test_guard();

        let key_file = test_key_path("manager_cache");

        let temp_dir = env::temp_dir();
        let repo_path = temp_dir.join("test-cache-manager");
        let repo_str = repo_path.to_str().unwrap();

        clear_passphrase_cache();

        let config = EncryptionConfig {
            enabled: true,
            key_file: key_file.to_string_lossy().into_owned(),
            cache_timeout_secs: 300, // 5 minutes
            ..Default::default()
        };

        let mut manager = EncryptionManager::new(config);
        let passphrase = "test-cache-manager-pass";

        // Initialize with cache
        manager
            .initialize_with_cache(repo_str, Some(passphrase))
            .unwrap();

        // Passphrase should be cached
        assert_eq!(&*get_cached_passphrase(repo_str).unwrap(), passphrase);

        // Should be able to initialize again without providing passphrase
        let mut manager2 = EncryptionManager::new(manager.config.clone());
        manager2.initialize_with_cache(repo_str, None).unwrap();

        // Clear cache for cleanup
        clear_passphrase_cache();
        let _ = fs::remove_file(&key_file);
    }

    /// The throttle has to outlive the process that recorded the attempts.
    ///
    /// Every `lit` command is a new process. While the counter lived in a
    /// `static`, each one started at zero: the exponential backoff never grew
    /// past its first step and the five-attempt lockout could not be reached at
    /// all by a script that reran the binary, which is the case it exists for.
    /// Reading the state back from disk is what a second process does, so that
    /// is what this asserts.
    #[test]
    fn test_throttle_state_outlives_the_process() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("outlives.key");
        let key = key_path.to_string_lossy().into_owned();

        for _ in 0..5 {
            record_failed_attempt(&key);
        }

        // What a freshly started process would see.
        let seen = load_throttle(&key);
        assert_eq!(seen.count, 5, "the count should have survived on disk");
        assert!(
            seen.lockout_until.is_some(),
            "five failures should have produced a lockout a new process can see"
        );

        // And it should actually refuse, rather than merely recording a number.
        assert!(
            check_rate_limit(&key).is_err(),
            "a locked-out key should be refused"
        );

        // A correct passphrase clears it, so an ordinary typo is not sticky.
        clear_failed_attempts(&key);
        assert_eq!(load_throttle(&key).count, 0);
        assert!(check_rate_limit(&key).is_ok());
    }

    /// A legacy key file must not reset the guessing counter.
    ///
    /// The 17-byte format (salt + version, no verification hash) cannot compare
    /// a derived key against anything, so it cannot tell a correct passphrase
    /// from an incorrect one. It nonetheless called `clear_failed_attempts`,
    /// under a comment reading "on successful load" -- and since every attempt
    /// reaches that line, every guess DELETED the record `check_rate_limit`
    /// reads. The throttle was not merely absent on this path, it was reversed:
    /// an attacker's record got cleaner the more they guessed.
    ///
    /// The passphrase here must not start with `test-`. That prefix skips the
    /// strength check AND the rate limiter in test builds, so a `test-`
    /// passphrase would make this test pass without exercising anything.
    #[test]
    fn a_legacy_key_file_does_not_clear_the_failed_attempt_record() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("legacy.key");
        let key = key_path.to_string_lossy().into_owned();

        // Salt + version and nothing else: exactly what a pre-verification-hash
        // key file held. Built by hand because no current writer produces one --
        // `EncryptionKey::save` writes 81 bytes.
        let mut legacy = Vec::new();
        legacy.extend_from_slice(&[7u8; SALT_SIZE]);
        legacy.push(ENCRYPTION_VERSION);
        assert_eq!(legacy.len(), SALT_SIZE + 1, "this fixture must be 17 bytes");
        fs::write(&key_path, &legacy).unwrap();

        // Three failures already on record against this key file, with the last
        // of them far enough in the past that the backoff has elapsed.
        //
        // Backdating is the point of doing this by hand rather than calling
        // `record_failed_attempt` three times: that sets `last_attempt` to now,
        // and `check_rate_limit` applies 2^count seconds of backoff since the
        // last attempt -- so the load below would be refused with "Please wait 8
        // seconds", by the throttle working correctly, and the test would never
        // reach the branch it is about. A test that cannot fail for the reason
        // it names is worse than no test.
        store_throttle(
            &key,
            &FailedAttemptTracker {
                count: 3,
                last_attempt: SystemTime::now() - Duration::from_secs(600),
                lockout_until: None,
            },
        );
        assert_eq!(load_throttle(&key).count, 3, "fixture setup");
        assert!(
            check_rate_limit(&key).is_ok(),
            "the fixture must not itself be throttled, or the load below proves nothing"
        );

        // A legacy file still opens -- refusing it would strand the repository,
        // since `initialize` is the unlock path for every command and
        // `rotate-key` goes through it with the old passphrase.
        let loaded = EncryptionKey::load(&key_path, "correct-passphrase-1234567890");
        assert!(
            loaded.is_ok(),
            "a legacy key file must still load, or there is no way to rotate away from one: {:?}",
            loaded.err()
        );

        // The point of the test.
        assert_eq!(
            load_throttle(&key).count,
            3,
            "loading a legacy key file cleared the failed-attempt record, so each guess resets the throttle that is supposed to slow it"
        );
    }

    /// The same file loads under a DIFFERENT passphrase, which is the defect
    /// this format cannot fix and the reason the throttle has to survive.
    ///
    /// Both passphrases pass the strength policy, and strength is the only
    /// thing checked here -- there is no stored material to compare against. So
    /// this is not a bug to fix in this branch; it is the property that makes
    /// the branch dangerous, and it is asserted so that nobody later reads the
    /// successful load above as evidence that the passphrase was verified.
    #[test]
    fn a_legacy_key_file_cannot_tell_two_passphrases_apart() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("indistinguishable.key");

        let mut legacy = Vec::new();
        legacy.extend_from_slice(&[9u8; SALT_SIZE]);
        legacy.push(ENCRYPTION_VERSION);
        fs::write(&key_path, &legacy).unwrap();

        let first = EncryptionKey::load(&key_path, "correct-passphrase-1234567890")
            .expect("legacy load with one passphrase");
        let second = EncryptionKey::load(&key_path, "a-completely-different-one-99")
            .expect("legacy load with another passphrase");

        // Both "succeed", and they derive different keys -- so the second would
        // produce unreadable data rather than an "Invalid passphrase" error.
        // That asymmetry is what the log line at the branch warns about.
        assert_ne!(
            first.key_bytes, second.key_bytes,
            "two different passphrases derived the same key, which would mean the salt was not used"
        );
    }

    /// Corrupt or unreadable state must not lock the owner out of their own
    /// repository — the throttle slows guessing, it is not an access control.
    #[test]
    fn test_unreadable_throttle_state_is_treated_as_a_clean_slate() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("corrupt.key");
        let key = key_path.to_string_lossy().into_owned();

        fs::write(throttle_state_path(&key), b"this is not json").unwrap();

        assert_eq!(load_throttle(&key).count, 0);
        assert!(check_rate_limit(&key).is_ok());
    }

    /// Exercises the brute-force throttle on `EncryptionKey::load`.
    ///
    /// Ignored for runtime, not correctness: each attempt that gets as far as
    /// verification runs PBKDF2 at 600k iterations, which costs seconds in an
    /// unoptimized build. Run it with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn test_rate_limiting() {
        let key_file = test_key_path("rate_limiting");
        let key_file_str = key_file.to_string_lossy().into_owned();

        // A passphrase that does NOT start with "test-", so the test-only
        // bypass in `load` leaves the rate-limit check in play.
        let passphrase = "correct-passphrase-1234567890";
        let salt = EncryptionKey::generate_salt().unwrap();
        let key = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();
        key.save(&key_file_str, passphrase).unwrap();

        // A wrong passphrase is rejected on its merits, and counted.
        assert!(EncryptionKey::load(&key_file, "wrong-password-111111111111").is_err());

        // The next attempt falls inside the backoff window, so the throttle
        // turns it away before any verification happens. The throttle refuses
        // rather than sleeping, so the caller is told how long to wait instead
        // of having a thread parked on its behalf.
        // `unwrap_err` is avoided throughout: it would require `EncryptionKey`
        // to be `Debug`, and that type holds live key material.
        let start = std::time::Instant::now();
        let throttled = EncryptionKey::load(&key_file, "wrong-password-222222222222")
            .err()
            .expect("an attempt inside the backoff window must be refused");
        assert!(
            throttled.contains("wait"),
            "expected a rate-limit refusal, got: {}",
            throttled
        );
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "the throttle should refuse immediately rather than block the caller"
        );

        // Once the 2^1-second window passes, attempts are evaluated again — the
        // failure that comes back is about the passphrase, not the throttle.
        std::thread::sleep(Duration::from_millis(2_100));
        let correct = EncryptionKey::load(&key_file, passphrase);
        assert!(
            correct.is_ok(),
            "the correct passphrase should be accepted once the window passes: {:?}",
            correct.as_ref().err()
        );

        // Success clears the counter, so the next wrong attempt is judged on
        // its merits rather than being thrown out by the throttle.
        let after_reset = EncryptionKey::load(&key_file, "wrong-again-444444444444")
            .err()
            .expect("a wrong passphrase must still fail");
        assert!(
            !after_reset.contains("wait"),
            "a successful load should reset the counter, got: {}",
            after_reset
        );

        let _ = fs::remove_file(&key_file);
    }

    /// Nonces must not repeat across freshly created engines.
    ///
    /// The old construction put an engine-local counter in the top 8 bytes of
    /// the nonce, so every new engine — every process, every store opened —
    /// started again at zero and the first encryption always carried the same
    /// 8 leading bytes. Only 4 random bytes separated two such nonces, and a
    /// repeated nonce under one AES-GCM key is catastrophic. Simulate a run of
    /// separate processes and require the nonces to be distinct.
    #[test]
    fn test_nonces_do_not_repeat_across_engines() {
        let key = EncryptionKey::from_passphrase("NonceProbe!12345", &[7u8; SALT_SIZE]).unwrap();

        let mut nonces = std::collections::HashSet::new();
        let mut leading_zero_runs = 0;

        for _ in 0..64 {
            // A fresh engine each time, as a new process would build.
            let engine = EncryptionEngine::new(&key).unwrap();
            let blob = engine.encrypt(b"same plaintext every time").unwrap();
            let nonce = blob[1..1 + NONCE_SIZE].to_vec();

            if nonce[..8] == [0u8; 8] {
                leading_zero_runs += 1;
            }
            assert!(
                nonces.insert(nonce),
                "a nonce repeated across engines, which breaks AES-GCM"
            );
        }

        // Under the old scheme every one of these would have started 0x00 * 8.
        assert!(
            leading_zero_runs <= 1,
            "{} of 64 nonces began with eight zero bytes, which means the \
             counter is resetting rather than the nonce being random",
            leading_zero_runs
        );
    }
}

#[cfg(test)]
mod key_file_permission_tests {
    use super::*;

    /// Saving over an existing key file must keep working.
    ///
    /// The key file is restricted to its owner before being renamed into
    /// place. On Windows that restriction is the read-only attribute, and
    /// `fs::rename` onto a read-only destination is exactly what `rotate-key`
    /// does — so if it failed, rotation would break on the second save.
    #[test]
    fn test_key_file_can_be_saved_over() {
        let path = std::env::temp_dir().join(format!("lit_keyperm_{}.key", std::process::id()));
        let _ = fs::remove_file(&path);
        let path_str = path.to_string_lossy().to_string();

        let first =
            EncryptionKey::from_passphrase("FirstPassphrase!123", &[1u8; SALT_SIZE]).unwrap();
        first
            .save(&path_str, "FirstPassphrase!123")
            .expect("first save should succeed");

        let second =
            EncryptionKey::from_passphrase("SecondPassphrase!234", &[2u8; SALT_SIZE]).unwrap();
        second
            .save(&path_str, "SecondPassphrase!234")
            .expect("saving over an existing key file should succeed, as rotate-key does");

        // The second key's salt should be what is on disk now.
        let stored = fs::read(&path).unwrap();
        assert_eq!(
            &stored[..SALT_SIZE],
            &[2u8; SALT_SIZE],
            "the rewrite should have taken effect"
        );

        let _ = fs::remove_file(&path);
    }

    /// The restriction has to tighten a file that already exists, not only one
    /// this version created. Keys written before the restriction existed sit on
    /// disk with whatever the umask gave them, and only a call on the load path
    /// ever corrects them.
    #[test]
    fn test_restrict_to_owner_tightens_an_existing_permissive_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preexisting.key");
        fs::write(&path, b"secret").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o644);
            fs::set_permissions(&path, perms).unwrap();

            restrict_to_owner(&path).unwrap();

            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "group and other should have lost all access");
        }

        #[cfg(windows)]
        restrict_to_owner(&path).unwrap();

        // Whatever the platform, the owner must still be able to read it back —
        // a restriction that locks out the process that applied it is a bug.
        assert_eq!(fs::read(&path).unwrap(), b"secret");
    }
}
