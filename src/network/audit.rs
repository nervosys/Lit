/// Audit Log with HMAC Integrity Protection
/// Provides tamper-evident logging for security events
use crate::crypto::encryption::restrict_to_owner;
use ic_core::traits::Mac;
use ic_mac::{HmacSha256, HmacSha512};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use zeroize::Zeroizing;

/// Audit log manager with HMAC signing
pub struct AuditLog {
    log_path: PathBuf,
    signing_key: Zeroizing<Vec<u8>>,
}

impl AuditLog {
    /// Create or load an audit log with HMAC signing
    pub fn new(log_path: Option<&str>) -> Result<Self, String> {
        let log_path = if let Some(path) = log_path {
            PathBuf::from(shellexpand::tilde(path).as_ref())
        } else {
            Self::default_log_path()?
        };

        // Create log directory if needed
        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create log directory: {}", e))?;
        }

        // Load or generate signing key
        let signing_key = Self::get_or_create_signing_key()?;

        // Owner-only on both platforms: 0600 on Unix, an explicit DACL on
        // Windows. This used to be Unix-only, leaving the log readable by any
        // local account there.
        if log_path.exists() {
            restrict_to_owner(&log_path)?;
        }

        Ok(AuditLog {
            log_path,
            signing_key,
        })
    }

    /// Append a signed entry to the audit log
    pub fn log(&self, event_type: &str, message: &str) -> Result<(), String> {
        let timestamp = chrono::Utc::now().to_rfc3339();
        let log_message = format!("{} | {} | {}", timestamp, event_type, message);

        // Create HMAC signature
        let signature = self.sign_message(&log_message)?;

        // Format: timestamp | event_type | message | signature
        let signed_entry = format!("{} | {}\n", log_message, hex::encode(signature));

        // Append to log file
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
            .map_err(|e| format!("Failed to open log file: {}", e))?;

        file.write_all(signed_entry.as_bytes())
            .map_err(|e| format!("Failed to write to log: {}", e))?;

        Ok(())
    }

    /// Verify the integrity of all log entries
    pub fn verify(&self) -> Result<VerificationResult, String> {
        if !self.log_path.exists() {
            return Ok(VerificationResult {
                total_entries: 0,
                valid_entries: 0,
                invalid_entries: vec![],
            });
        }

        let content = fs::read_to_string(&self.log_path)
            .map_err(|e| format!("Failed to read log file: {}", e))?;

        let mut total = 0;
        let mut valid = 0;
        let mut invalid = vec![];

        for (line_num, line) in content.lines().enumerate() {
            total += 1;

            // Parse line: timestamp | event_type | message | signature
            let parts: Vec<&str> = line.rsplitn(2, " | ").collect();
            if parts.len() != 2 {
                invalid.push((line_num + 1, "Invalid format".to_string()));
                continue;
            }

            let signature_hex = parts[0];
            let message = parts[1];

            // Decode signature
            let stored_signature = match hex::decode(signature_hex) {
                Ok(sig) => sig,
                Err(_) => {
                    invalid.push((line_num + 1, "Invalid signature encoding".to_string()));
                    continue;
                }
            };

            // Verify signature
            match self.verify_signature(message, &stored_signature) {
                Ok(true) => valid += 1,
                Ok(false) => invalid.push((line_num + 1, "Invalid signature".to_string())),
                Err(e) => invalid.push((line_num + 1, format!("Verification error: {}", e))),
            }
        }

        Ok(VerificationResult {
            total_entries: total,
            valid_entries: valid,
            invalid_entries: invalid,
        })
    }

    /// Sign a message with HMAC-SHA512
    fn sign_message(&self, message: &str) -> Result<Vec<u8>, String> {
        let mut mac = HmacSha512::new(&self.signing_key)
            .map_err(|e| format!("HMAC initialization failed: {}", e))?;

        mac.update(message.as_bytes());
        Ok(mac.finalize().map_err(|e| e.to_string())?.to_vec())
    }

    /// Verify a message signature
    fn verify_signature(&self, message: &str, signature: &[u8]) -> Result<bool, String> {
        let expected = match signature.len() {
            64 => self.sign_message(message)?,
            // Historical audit records have a full SHA-256 tag. Never compare a prefix.
            32 => {
                let mut mac = HmacSha256::new(&self.signing_key).map_err(|e| e.to_string())?;
                mac.update(message.as_bytes());
                mac.finalize().map_err(|e| e.to_string())?.to_vec()
            }
            _ => return Ok(false),
        };
        Ok(ic_core::ct::verify(&expected, signature))
    }

    /// Get or create the HMAC signing key
    fn get_or_create_signing_key() -> Result<Zeroizing<Vec<u8>>, String> {
        let key_path = Self::signing_key_path()?;

        if key_path.exists() {
            // Re-apply the restriction on load, not only at creation. A key
            // written by an older version is still sitting there with whatever
            // permissions it was given — on this machine, 0644 from 2025 — and
            // would otherwise keep them for the life of the installation.
            restrict_to_owner(&key_path)?;

            // Load existing key
            let key_data =
                fs::read(&key_path).map_err(|e| format!("Failed to read signing key: {}", e))?;
            Ok(Zeroizing::new(key_data))
        } else {
            // Generate new key
            let mut key = vec![0u8; 32]; // 256-bit key
            crate::crypto::random::fill(&mut key)?;

            // Save key with restrictive permissions
            fs::write(&key_path, &key)
                .map_err(|e| format!("Failed to write signing key: {}", e))?;

            // The HMAC key is what makes the audit log tamper-evident, so
            // anyone who can read it can forge entries. Owner-only on both
            // platforms now: 0600 on Unix, an explicit DACL on Windows. The
            // read-only attribute that stood here stopped writes and left the
            // key readable by any local account — finding I-1.
            restrict_to_owner(&key_path)?;

            Ok(Zeroizing::new(key))
        }
    }

    /// Get default log path
    fn default_log_path() -> Result<PathBuf, String> {
        Ok(crate::core::layout::user_dir()?.join("audit.log"))
    }

    /// Get signing key path
    fn signing_key_path() -> Result<PathBuf, String> {
        Ok(crate::core::layout::user_dir()?.join("audit.key"))
    }
}

/// Result of audit log verification
#[derive(Debug)]
pub struct VerificationResult {
    pub total_entries: usize,
    pub valid_entries: usize,
    pub invalid_entries: Vec<(usize, String)>, // (line_number, error)
}

impl VerificationResult {
    /// Check if all entries are valid
    pub fn is_valid(&self) -> bool {
        self.invalid_entries.is_empty()
    }

    /// Get verification summary
    pub fn summary(&self) -> String {
        if self.is_valid() {
            format!(
                "✓ All {} audit log entries verified successfully",
                self.total_entries
            )
        } else {
            format!(
                "✗ Verification failed: {}/{} entries invalid",
                self.invalid_entries.len(),
                self.total_entries
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn new_tags_use_sha512_and_legacy_tags_still_verify() {
        let audit = AuditLog {
            log_path: PathBuf::new(),
            signing_key: Zeroizing::new(vec![7; 32]),
        };
        let tag = audit.sign_message("event").unwrap();
        assert_eq!(tag.len(), 64);
        assert!(!audit.verify_signature("event", &tag[..32]).unwrap());
        let mut old = HmacSha256::new(&audit.signing_key).unwrap();
        old.update(b"event");
        let old = old.finalize().unwrap();
        assert!(audit.verify_signature("event", &old).unwrap());
        assert!(!audit.verify_signature("changed", &old).unwrap());
    }

    #[test]
    fn test_audit_log_signing() {
        let temp_log = NamedTempFile::new().unwrap();
        let log_path = temp_log.path().to_str().unwrap();

        let audit = AuditLog::new(Some(log_path)).unwrap();

        // Log some events
        audit.log("TEST", "First test event").unwrap();
        audit.log("TEST", "Second test event").unwrap();

        // Verify
        let result = audit.verify().unwrap();
        assert_eq!(result.total_entries, 2);
        assert_eq!(result.valid_entries, 2);
        assert!(result.is_valid());
    }

    #[test]
    fn test_tamper_detection() {
        let temp_log = NamedTempFile::new().unwrap();
        let log_path = temp_log.path().to_str().unwrap();

        let audit = AuditLog::new(Some(log_path)).unwrap();

        // Log an event
        audit.log("TEST", "Original message").unwrap();

        // Tamper with the log file
        let mut content = fs::read_to_string(&temp_log).unwrap();
        content = content.replace("Original message", "Tampered message");
        fs::write(&temp_log, content).unwrap();

        // Verify should fail
        let result = audit.verify().unwrap();
        assert!(!result.is_valid());
        assert_eq!(result.invalid_entries.len(), 1);
    }

    #[test]
    fn test_signing_key_persistence() {
        let temp_dir = tempfile::tempdir().unwrap();
        let log_path = temp_dir.path().join("test.log");

        // Create first instance
        let audit1 = AuditLog::new(Some(log_path.to_str().unwrap())).unwrap();
        audit1.log("TEST", "Test event").unwrap();

        // Create second instance (should load same key)
        let audit2 = AuditLog::new(Some(log_path.to_str().unwrap())).unwrap();
        let result = audit2.verify().unwrap();

        assert!(result.is_valid());
    }
}
