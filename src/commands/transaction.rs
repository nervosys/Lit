use crate::core::find_repo_root;
use crate::response::TransactionResponse;
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TransactionState {
    tx_id: String,
    started_at: i64,
    /// Write-ahead log entries: (operation_type, path, original_content_base64)
    wal: Vec<WalEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WalEntry {
    op: String,
    path: String,
    /// Base64-encoded original content for rollback (None for creates)
    original: Option<String>,
}

/// What `tx begin` can honestly promise.
///
/// Nothing in the tool calls [`record_wal`], so a transaction records no undo
/// information and `tx rollback` has nothing to replay. Until that is fixed,
/// `begin` must not imply a guarantee it cannot keep: a caller that believes
/// its work is protected will take risks on the strength of it.
const WAL_CAVEAT_BEGIN: &str = "Transaction marker created. Note that commands do not yet \
     record undo information, so a rollback cannot restore anything -- the marker only \
     prevents a second concurrent transaction.";

/// What `tx rollback` can honestly report when the log is empty.
const WAL_CAVEAT_ROLLBACK: &str = "Transaction marker cleared. No changes were recorded under \
     it, so nothing was restored and the working tree is unchanged.";

fn tx_state_path(repo_root: &std::path::Path) -> std::path::PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("transaction.json")
}

fn lock_path(repo_root: &std::path::Path) -> std::path::PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("transaction.lock")
}

pub fn execute_begin() -> Result<TransactionResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let lock = lock_path(&repo_root);

    if lock.exists() {
        return Err(format!(
            "Another transaction is in progress. Use '{} tx rollback' to abort it.",
            crate::progname::get()
        )
        .into());
    }

    let tx_id = uuid::Uuid::new_v4().to_string();

    let state = TransactionState {
        tx_id: tx_id.clone(),
        started_at: chrono::Utc::now().timestamp(),
        wal: Vec::new(),
    };

    let data = serde_json::to_string_pretty(&state)
        .map_err(|e| format!("Failed to serialize transaction state: {}", e))?;
    fs::write(tx_state_path(&repo_root), &data)
        .map_err(|e| format!("Failed to write transaction state: {}", e))?;
    fs::write(&lock, &tx_id).map_err(|e| format!("Failed to create transaction lock: {}", e))?;

    Ok(TransactionResponse {
        action: "begin".to_string(),
        tx_id: Some(tx_id),
        message: WAL_CAVEAT_BEGIN.to_string(),
        restored: None,
    })
}

pub fn execute_commit_tx() -> Result<TransactionResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let lock = lock_path(&repo_root);
    let state_path = tx_state_path(&repo_root);

    if !lock.exists() {
        return Err("No transaction in progress".into());
    }

    // Commit keeps refusing an unreadable state, and should: committing
    // asserts that the transaction's work is accounted for, and a state file
    // that cannot be read is not evidence of that. What changed is that the
    // escape it names is now real -- `tx rollback` clears the lock even when
    // this file is unreadable, where before both commands failed here and
    // nothing could remove it.
    let state: TransactionState = match fs::read_to_string(&state_path)
        .ok()
        .and_then(|data| serde_json::from_str::<TransactionState>(&data).ok())
    {
        Some(state) => state,
        None => {
            return Err(crate::errors::LitError::general(concat!(
                "the transaction state file is missing or cannot be parsed, ",
                "so this transaction cannot be committed"
            )))
        }
    };

    // Commit is a no-op by construction: every command writes straight to the
    // repository, so by the time this runs the work is already durable. All
    // there is to do is drop the marker.
    let _ = fs::remove_file(&state_path);
    let _ = fs::remove_file(&lock);

    Ok(TransactionResponse {
        action: "commit".to_string(),
        tx_id: Some(state.tx_id),
        message: "Transaction marker cleared. Commands write to the repository as they run, \
                  so the work was already durable before this call."
            .to_string(),
        restored: None,
    })
}

pub fn execute_rollback() -> Result<TransactionResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let lock = lock_path(&repo_root);
    let state_path = tx_state_path(&repo_root);

    if !lock.exists() {
        return Err("No transaction in progress".into());
    }

    // Read the state best-effort. **Rollback must never fail on the state
    // file**, because clearing the lock is the whole point of it.
    //
    // This used to be two `?`s, and the result was an unrecoverable
    // repository. `begin` refuses while the lock exists and tells the caller
    // to run `tx rollback`; `commit` returned early on an unreadable state and
    // so did `rollback`; and both returned before the two `remove_file` calls
    // at the end of this function. So a `transaction.json` that went missing
    // or became corrupt -- a crash between `begin`'s two writes is enough --
    // left a lock that no command could clear, with the refusal pointing at
    // the command that could not help either. Driven before the fix: `begin`,
    // `commit` and `rollback` all failed in turn and the lock survived all
    // three.
    //
    // An unreadable state means the write-ahead log is unknown, not empty, so
    // the message says that rather than claiming a rollback happened. The lock
    // comes off regardless: a caller who can neither proceed nor abort has
    // nothing left to try.
    let state = match fs::read_to_string(&state_path)
        .ok()
        .and_then(|data| serde_json::from_str::<TransactionState>(&data).ok())
    {
        Some(state) => state,
        None => {
            let _ = fs::remove_file(&state_path);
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

    // Replay the log in reverse to undo changes.
    //
    // The replay below is correct and, today, never does anything: no command
    // calls `record_wal`, so `state.wal` is always empty and the loop runs zero
    // times. That is the defect, and until it is fixed the response has to say
    // so rather than report a rollback that did not happen.
    let recorded = state.wal.len();
    let mut restored = 0usize;
    let mut rollback_errors = Vec::new();
    for entry in state.wal.iter().rev() {
        match entry.op.as_str() {
            "write" => {
                // Restore original content
                if let Some(original_b64) = &entry.original {
                    match base64_decode(original_b64) {
                        Ok(bytes) => match fs::write(&entry.path, &bytes) {
                            Ok(()) => restored += 1,
                            Err(e) => rollback_errors
                                .push(format!("Failed to restore {}: {}", entry.path, e)),
                        },
                        Err(e) => {
                            rollback_errors
                                .push(format!("Failed to decode WAL for {}: {}", entry.path, e));
                        }
                    }
                }
            }
            "create" => {
                // Remove created file. Already gone counts as undone.
                match fs::remove_file(&entry.path) {
                    Ok(()) => restored += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => restored += 1,
                    Err(e) => {
                        rollback_errors.push(format!("Failed to remove {}: {}", entry.path, e))
                    }
                }
            }
            "delete" => {
                // Restore deleted file
                if let Some(original_b64) = &entry.original {
                    match base64_decode(original_b64) {
                        Ok(bytes) => match fs::write(&entry.path, &bytes) {
                            Ok(()) => restored += 1,
                            Err(e) => rollback_errors
                                .push(format!("Failed to restore {}: {}", entry.path, e)),
                        },
                        Err(e) => rollback_errors
                            .push(format!("Failed to decode WAL for {}: {}", entry.path, e)),
                    }
                }
            }
            _ => {}
        }
    }

    let _ = fs::remove_file(&state_path);
    let _ = fs::remove_file(&lock);

    let message = if recorded == 0 {
        // The case that happens every time. Saying "rolled back" here tells a
        // caller its working tree is back to a known state when nothing was
        // touched, which is the one thing it must not be told.
        WAL_CAVEAT_ROLLBACK.to_string()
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

/// Record a WAL entry for the current transaction (called from other commands)
pub fn record_wal(
    repo_root: &std::path::Path,
    op: &str,
    path: &str,
) -> Result<(), crate::errors::LitError> {
    let state_path = tx_state_path(repo_root);
    if !state_path.exists() {
        return Ok(()); // No active transaction
    }

    let data = fs::read_to_string(&state_path)
        .map_err(|e| format!("Failed to read transaction state: {}", e))?;
    let mut state: TransactionState =
        serde_json::from_str(&data).map_err(|e| format!("Corrupt transaction state: {}", e))?;

    let original = if op == "write" || op == "delete" {
        fs::read(path).ok().map(|bytes| base64_encode(&bytes))
    } else {
        None
    };

    state.wal.push(WalEntry {
        op: op.to_string(),
        path: path.to_string(),
        original,
    });

    let data = serde_json::to_string_pretty(&state)
        .map_err(|e| format!("Failed to serialize transaction state: {}", e))?;
    fs::write(&state_path, &data)
        .map_err(|e| format!("Failed to write transaction state: {}", e))?;

    Ok(())
}

fn base64_encode(data: &[u8]) -> String {
    // Simple base64 without pulling in another crate
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        result.push(CHARS[((n >> 18) & 0x3F) as usize] as char);
        result.push(CHARS[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            result.push(CHARS[((n >> 6) & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(CHARS[(n & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

fn base64_decode(s: &str) -> Result<Vec<u8>, crate::errors::LitError> {
    let mut result = Vec::new();
    let chars: Vec<u8> = s.bytes().filter(|b| *b != b'\n' && *b != b'\r').collect();
    for chunk in chars.chunks(4) {
        if chunk.len() < 4 {
            break;
        }
        let vals: Vec<u32> = chunk
            .iter()
            .map(|&c| {
                match c {
                    b'A'..=b'Z' => (c - b'A') as u32,
                    b'a'..=b'z' => (c - b'a' + 26) as u32,
                    b'0'..=b'9' => (c - b'0' + 52) as u32,
                    b'+' => 62,
                    b'/' => 63,
                    _ => 0, // padding
                }
            })
            .collect();
        let n = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        result.push(((n >> 16) & 0xFF) as u8);
        if chunk[2] != b'=' {
            result.push(((n >> 8) & 0xFF) as u8);
        }
        if chunk[3] != b'=' {
            result.push((n & 0xFF) as u8);
        }
    }
    Ok(result)
}
