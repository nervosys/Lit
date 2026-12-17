use crate::core::find_repo_root;
use crate::errors::LitError;
use crate::response::TransactionResponse;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TransactionState {
    tx_id: String,
    started_at: i64,
    /// Write-ahead log entries capturing the first pre-transaction state of each path.
    wal: Vec<WalEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WalEntry {
    op: String,
    path: String,
    /// Base64-encoded original content for rollback (None for creates)
    original: Option<String>,
}

const TX_BEGIN_MESSAGE: &str = "Transaction started. Write-ahead log active: repository metadata \
    (index, refs, HEAD, oplog, stash, merge state) and working-tree files modified by IronVCS \
    commands will be restored on 'tx rollback'.";

const WAL_EMPTY_ROLLBACK: &str = "Transaction marker cleared. No changes were recorded under \
    it, so nothing was restored and the working tree is unchanged.";

fn tx_state_path(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("transaction.json")
}

fn tx_state_tmp_path(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("transaction.json.tmp")
}

fn lock_path(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("transaction.lock")
}

/// Returns true when a transaction lock is currently held for `repo_root`.
pub fn is_active(repo_root: &Path) -> bool {
    lock_path(repo_root).exists()
}

fn encrypt_wal(repo_root: &Path, data: &[u8]) -> Result<Vec<u8>, LitError> {
    let config = crate::crypto::encryption::EncryptionConfig::load(repo_root)
        .map_err(|e| LitError::general(format!("Failed to read encryption config: {}", e)))?;
    let manager = crate::crypto::encryption::EncryptionManager::new_auto(config, repo_root);
    manager
        .encrypt(data)
        .map_err(|e| LitError::general(format!("Failed to encrypt transaction state: {}", e)))
}

fn decrypt_wal(repo_root: &Path, data: &[u8]) -> Result<Vec<u8>, LitError> {
    let config = crate::crypto::encryption::EncryptionConfig::load(repo_root)
        .map_err(|e| LitError::general(format!("Failed to read encryption config: {}", e)))?;
    let manager = crate::crypto::encryption::EncryptionManager::new_auto(config, repo_root);
    manager
        .decrypt(data)
        .map_err(|e| LitError::general(format!("Failed to decrypt transaction state: {}", e)))
}

fn read_state(repo_root: &Path) -> Result<TransactionState, LitError> {
    let state_path = tx_state_path(repo_root);
    let raw = fs::read(&state_path)
        .map_err(|e| LitError::io(format!("Failed to read transaction state: {}", e)))?;
    let plain = decrypt_wal(repo_root, &raw)?;
    serde_json::from_slice(&plain)
        .map_err(|e| LitError::general(format!("Corrupt transaction state: {}", e)))
}

fn write_state(repo_root: &Path, state: &TransactionState) -> Result<(), LitError> {
    let state_path = tx_state_path(repo_root);
    let tmp_path = tx_state_tmp_path(repo_root);
    let json = serde_json::to_vec_pretty(state)
        .map_err(|e| LitError::general(format!("Failed to serialize transaction state: {}", e)))?;
    let encoded = encrypt_wal(repo_root, &json)?;
    fs::write(&tmp_path, &encoded)
        .map_err(|e| LitError::io(format!("Failed to write transaction state: {}", e)))?;
    if let Err(rename_err) = fs::rename(&tmp_path, &state_path) {
        // Windows rename onto an existing target can fail; replace cleanly.
        let write_res = fs::write(&state_path, &encoded);
        let _ = fs::remove_file(&tmp_path);
        write_res.map_err(|e| {
            LitError::io(format!(
                "Failed to replace transaction state ({}; fallback failed: {})",
                rename_err, e
            ))
        })?;
    }
    Ok(())
}

/// Normalize a path for WAL storage and deduplication.
///
/// Paths inside `repo_root` are stored as forward-slash relative paths so the
/// WAL is portable, avoids leaking host paths, and deduplicates consistently
/// whether a caller passed an absolute or relative path.
fn normalize_wal_path(repo_root: &Path, raw: &Path) -> (String, PathBuf) {
    let abs = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        repo_root.join(raw)
    };

    if let Ok(rel) = abs.strip_prefix(repo_root) {
        let key = rel.to_string_lossy().replace('\\', "/");
        return (key, abs);
    }

    if let (Ok(canon_root), Ok(canon_abs)) = (fs::canonicalize(repo_root), fs::canonicalize(&abs)) {
        if let Ok(rel) = canon_abs.strip_prefix(&canon_root) {
            let key = rel.to_string_lossy().replace('\\', "/");
            return (key, abs);
        }
    }

    (abs.to_string_lossy().replace('\\', "/"), abs)
}

fn is_transaction_internal_file(repo_root: &Path, abs: &Path) -> bool {
    let meta = crate::core::layout::metadata_dir(repo_root);
    abs == meta.join("transaction.json")
        || abs == meta.join("transaction.json.tmp")
        || abs == meta.join("transaction.lock")
}

fn resolve_entry_path(repo_root: &Path, stored: &str) -> Result<PathBuf, String> {
    let p = Path::new(stored);
    if p.is_absolute() {
        return Ok(p.to_path_buf());
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir | Component::Prefix(_)) {
            return Err(format!("Refusing unsafe WAL path '{}'", stored));
        }
    }
    Ok(repo_root.join(p))
}

fn is_inside_metadata_dir(repo_root: &Path, path: &Path) -> bool {
    let meta = crate::core::layout::metadata_dir(repo_root);
    path.starts_with(&meta)
}

pub fn execute_begin() -> Result<TransactionResponse, LitError> {
    let repo_root = find_repo_root()?;
    begin_at(&repo_root)
}

pub(crate) fn begin_at(repo_root: &Path) -> Result<TransactionResponse, LitError> {
    let lock = lock_path(repo_root);
    let tx_id = uuid::Uuid::new_v4().to_string();

    // Acquire the lock atomically so two concurrent callers cannot race.
    let mut lock_file = match OpenOptions::new().write(true).create_new(true).open(&lock) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "Another transaction is in progress. Use '{} tx rollback' to abort it.",
                crate::progname::get()
            )
            .into());
        }
        Err(e) => return Err(format!("Failed to create transaction lock: {}", e).into()),
    };
    if let Err(e) = lock_file.write_all(tx_id.as_bytes()) {
        let _ = fs::remove_file(&lock);
        return Err(format!("Failed to write transaction lock: {}", e).into());
    }

    let state = TransactionState {
        tx_id: tx_id.clone(),
        started_at: chrono::Utc::now().timestamp(),
        wal: Vec::new(),
    };

    if let Err(e) = write_state(repo_root, &state) {
        let _ = fs::remove_file(&lock);
        return Err(e);
    }

    Ok(TransactionResponse {
        action: "begin".to_string(),
        tx_id: Some(tx_id),
        message: TX_BEGIN_MESSAGE.to_string(),
        restored: None,
    })
}

pub fn execute_commit_tx() -> Result<TransactionResponse, LitError> {
    let repo_root = find_repo_root()?;
    commit_at(&repo_root)
}

pub(crate) fn commit_at(repo_root: &Path) -> Result<TransactionResponse, LitError> {
    let lock = lock_path(repo_root);
    let state_path = tx_state_path(repo_root);

    if !lock.exists() {
        return Err("No transaction in progress".into());
    }

    // Commit keeps refusing an unreadable state, and should: committing
    // asserts that the transaction's work is accounted for, and a state file
    // that cannot be read is not evidence of that. `tx rollback` clears the
    // lock even when this file is unreadable.
    let state = match read_state(repo_root) {
        Ok(state) => state,
        Err(_) => {
            return Err(LitError::general(concat!(
                "the transaction state file is missing or cannot be parsed, ",
                "so this transaction cannot be committed"
            )))
        }
    };

    let recorded = state.wal.len();
    let _ = fs::remove_file(&state_path);
    let _ = fs::remove_file(tx_state_tmp_path(repo_root));
    let _ = fs::remove_file(&lock);

    Ok(TransactionResponse {
        action: "commit".to_string(),
        tx_id: Some(state.tx_id),
        message: format!(
            "Transaction committed ({} recorded path(s) finalized).",
            recorded
        ),
        restored: None,
    })
}

pub fn execute_rollback() -> Result<TransactionResponse, LitError> {
    let repo_root = find_repo_root()?;
    rollback_at(&repo_root)
}

pub(crate) fn rollback_at(repo_root: &Path) -> Result<TransactionResponse, LitError> {
    let lock = lock_path(repo_root);
    let state_path = tx_state_path(repo_root);

    if !lock.exists() {
        return Err("No transaction in progress".into());
    }

    // Read the state best-effort. **Rollback must never fail on the state
    // file**, because clearing the lock is the escape `tx begin` names.
    let state = match read_state(repo_root) {
        Ok(state) => state,
        Err(_) => {
            let _ = fs::remove_file(&state_path);
            let _ = fs::remove_file(tx_state_tmp_path(repo_root));
            let _ = fs::remove_file(&lock);
            return Ok(TransactionResponse {
                action: "rollback".to_string(),
                tx_id: None,
                message: concat!(
                    "The transaction state file was missing or could not be ",
                    "parsed, so there was no write-ahead log to replay and ",
                    "nothing was restored. The transaction lock has been ",
                    "cleared, so a new transaction can be started."
                )
                .to_string(),
                restored: Some(0),
            });
        }
    };

    // Replay the log in reverse to undo recorded changes.
    let recorded = state.wal.len();
    let mut restored = 0usize;
    let mut rollback_errors = Vec::new();
    for entry in state.wal.iter().rev() {
        let target = match resolve_entry_path(repo_root, &entry.path) {
            Ok(p) => p,
            Err(e) => {
                rollback_errors.push(e);
                continue;
            }
        };

        match entry.op.as_str() {
            "write" | "delete" => {
                if let Some(original_b64) = &entry.original {
                    match crate::base64::decode(original_b64) {
                        Ok(bytes) => {
                            if let Some(parent) = target.parent() {
                                if let Err(e) = fs::create_dir_all(parent) {
                                    rollback_errors.push(format!(
                                        "Failed to recreate directory for {}: {}",
                                        entry.path, e
                                    ));
                                    continue;
                                }
                            }
                            match fs::write(&target, &bytes) {
                                Ok(()) => restored += 1,
                                Err(e) => rollback_errors
                                    .push(format!("Failed to restore {}: {}", entry.path, e)),
                            }
                        }
                        Err(e) => {
                            rollback_errors
                                .push(format!("Failed to decode WAL for {}: {}", entry.path, e));
                        }
                    }
                }
            }
            "create" => {
                // Remove created file. Already gone counts as undone.
                match fs::remove_file(&target) {
                    Ok(()) => {
                        if !is_inside_metadata_dir(repo_root, &target) {
                            crate::core::worktree::prune_empty_parents(repo_root, &target);
                        }
                        restored += 1;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => restored += 1,
                    Err(e) => {
                        rollback_errors.push(format!("Failed to remove {}: {}", entry.path, e))
                    }
                }
            }
            _ => {}
        }
    }

    let _ = fs::remove_file(&state_path);
    let _ = fs::remove_file(tx_state_tmp_path(repo_root));
    let _ = fs::remove_file(&lock);

    let message = if recorded == 0 {
        WAL_EMPTY_ROLLBACK.to_string()
    } else if rollback_errors.is_empty() {
        format!("Transaction rolled back, restoring {} path(s)", restored)
    } else {
        format!(
            "Transaction rolled back, restoring {} of {} path(s); {} failed: {}",
            restored,
            recorded,
            rollback_errors.len(),
            rollback_errors.join("; ")
        )
    };

    Ok(TransactionResponse {
        action: "rollback".to_string(),
        tx_id: Some(state.tx_id),
        message,
        restored: Some(restored),
    })
}

/// Record a WAL entry for the current transaction (called from other commands).
///
/// Only the first entry for a given path within a transaction is recorded,
/// because it captures the true pre-transaction state regardless of how many
/// times the path is later modified.
pub fn record_wal(repo_root: &Path, op: &str, path: &str) -> Result<(), LitError> {
    if !is_active(repo_root) {
        return Ok(());
    }
    let state_path = tx_state_path(repo_root);
    if !state_path.exists() {
        return Ok(());
    }

    let (key, abs) = normalize_wal_path(repo_root, Path::new(path));
    if is_transaction_internal_file(repo_root, &abs) {
        return Ok(());
    }

    let mut state = read_state(repo_root)?;

    // First-touch wins: once we have recorded the pre-transaction state of this
    // path, subsequent mutations inside the same transaction must not overwrite
    // or append an intermediate snapshot.
    if state.wal.iter().any(|e| e.path == key) {
        return Ok(());
    }

    let original = if op == "write" || op == "delete" {
        fs::read(&abs)
            .ok()
            .map(|bytes| crate::base64::encode(&bytes))
    } else {
        None
    };

    state.wal.push(WalEntry {
        op: op.to_string(),
        path: key,
        original,
    });

    write_state(repo_root, &state)
}

/// Record the pre-transaction state of `path` immediately before writing or creating it.
///
/// No-op when no transaction is active.
pub fn record_path_before_write(repo_root: &Path, path: &Path) -> Result<(), LitError> {
    if !is_active(repo_root) {
        return Ok(());
    }
    let op = if path.exists() { "write" } else { "create" };
    record_wal(repo_root, op, &path.to_string_lossy())
}

/// Record the pre-transaction state of `path` immediately before deleting it.
///
/// No-op when no transaction is active or when `path` does not exist.
pub fn record_path_before_delete(repo_root: &Path, path: &Path) -> Result<(), LitError> {
    if !is_active(repo_root) || !path.exists() {
        return Ok(());
    }
    record_wal(repo_root, "delete", &path.to_string_lossy())
}
