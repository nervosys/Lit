use crate::core::find_repo_root;
use crate::errors::LitError;
use crate::response::CommandResponse;
use serde::{Deserialize, Serialize};

/// Operation log entry for undo timeline
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpLogEntry {
    pub id: u64,
    pub timestamp: i64,
    pub operation: String,
    pub description: String,
    /// Snapshot hash before the operation (for reverting)
    pub before_snapshot: String,
    /// Snapshot hash after the operation
    pub after_snapshot: String,
    /// The branch this operation moved.
    ///
    /// Without it, `undo` matched on the commit hash alone, and a hash is not
    /// unique to a branch: a fast-forward leaves two branches at the same
    /// commit, so an entry recorded on one could be replayed against the
    /// other and move it to a commit it had never pointed at. Found by doing
    /// exactly that -- the hash guard passed and the wrong branch was moved.
    ///
    /// Defaulted for entries written before this field existed; `undo`
    /// refuses on an entry whose branch is unknown rather than guess.
    #[serde(default)]
    pub branch: String,
    /// Whether this entry has been undone
    pub undone: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OpLogResponse {
    pub action: String,
    pub message: String,
    pub entries: Option<Vec<OpLogEntry>>,
    pub undone_entry: Option<OpLogEntry>,
}

impl CommandResponse for OpLogResponse {
    fn command_name(&self) -> &'static str {
        "undo"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref entries) = self.entries {
            for entry in entries {
                let status = if entry.undone { " (undone)" } else { "" };
                let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(entry.timestamp, 0)
                    .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                out.push_str(&format!(
                    "  {:>4}  {}  {}{}\n",
                    entry.id, dt, entry.description, status
                ));
            }
        }
        if let Some(ref entry) = self.undone_entry {
            out.push_str(&format!("  Reverted: {}\n", entry.description));
        }
        out
    }
}

/// Path to the operation log file
fn oplog_path(repo_root: &std::path::Path) -> std::path::PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("oplog.json")
}

/// Load the operation log, decrypting it when the repository is encrypted.
///
/// The log holds branch names and commit hashes. In an encrypted repository
/// `write_ref` puts the refs into a single encrypted `refs.enc` precisely so
/// that branch names are not readable as filenames -- so writing them here in
/// the clear would hand back what that was protecting. This log was added in
/// this release and shipped plaintext; it goes through the same path as the
/// index now.
///
/// A failure to decrypt yields an empty log rather than an error: the log is
/// an aid, and a locked repository should still be able to commit.
fn load_oplog(repo_root: &std::path::Path) -> Vec<OpLogEntry> {
    let path = oplog_path(repo_root);
    if !path.exists() {
        return Vec::new();
    }
    let raw = match std::fs::read(&path) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    match decrypt_oplog(repo_root, &raw) {
        Ok(data) => serde_json::from_slice(&data).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// Save the operation log, encrypting it when the repository is encrypted.
fn save_oplog(repo_root: &std::path::Path, entries: &[OpLogEntry]) -> Result<(), LitError> {
    let path = oplog_path(repo_root);
    let data = serde_json::to_vec_pretty(entries)
        .map_err(|e| LitError::general(format!("Failed to serialize oplog: {}", e)))?;
    let final_data = encrypt_oplog(repo_root, &data)?;
    std::fs::write(path, final_data)
        .map_err(|e| LitError::io(format!("Failed to write oplog: {}", e)))?;
    Ok(())
}

/// `EncryptionManager::encrypt` returns the input unchanged when encryption is
/// off, so this is a no-op in an unencrypted repository.
fn encrypt_oplog(repo_root: &std::path::Path, data: &[u8]) -> Result<Vec<u8>, LitError> {
    let config = crate::crypto::encryption::EncryptionConfig::load(repo_root)
        .map_err(|e| LitError::general(format!("Failed to read encryption config: {}", e)))?;
    let manager = crate::crypto::encryption::EncryptionManager::new_auto(config, repo_root);
    manager
        .encrypt(data)
        .map_err(|e| LitError::general(format!("Failed to encrypt oplog: {}", e)))
}

fn decrypt_oplog(repo_root: &std::path::Path, data: &[u8]) -> Result<Vec<u8>, LitError> {
    let config = crate::crypto::encryption::EncryptionConfig::load(repo_root)
        .map_err(|e| LitError::general(format!("Failed to read encryption config: {}", e)))?;
    let manager = crate::crypto::encryption::EncryptionManager::new_auto(config, repo_root);
    manager
        .decrypt(data)
        .map_err(|e| LitError::general(format!("Failed to decrypt oplog: {}", e)))
}

/// Record an operation in the log (called by other commands)
pub fn record_operation(
    repo_root: &std::path::Path,
    operation: &str,
    description: &str,
    before_snapshot: &str,
    after_snapshot: &str,
) -> Result<(), LitError> {
    let mut entries = load_oplog(repo_root);
    let id = entries.last().map(|e| e.id + 1).unwrap_or(1);
    entries.push(OpLogEntry {
        id,
        timestamp: chrono::Utc::now().timestamp(),
        operation: operation.to_string(),
        description: description.to_string(),
        before_snapshot: before_snapshot.to_string(),
        after_snapshot: after_snapshot.to_string(),
        branch: crate::core::get_current_branch(repo_root).unwrap_or_default(),
        undone: false,
    });
    save_oplog(repo_root, &entries)?;
    Ok(())
}

/// List the operation log
pub fn execute_list(count: usize) -> Result<OpLogResponse, LitError> {
    let repo_root = find_repo_root()?;
    let entries = load_oplog(&repo_root);
    let shown: Vec<OpLogEntry> = entries.into_iter().rev().take(count).collect();

    Ok(OpLogResponse {
        action: "list".into(),
        message: format!("Showing {} operation(s)", shown.len()),
        entries: Some(shown),
        undone_entry: None,
    })
}

/// Undo the last operation (or a specific operation by ID)
///
/// What this does is move the current branch back to where it pointed before
/// the recorded operation. It does not restore the working tree or the index,
/// and the response says so -- a partial restore described as an undo is how
/// `tx rollback` came to report success for doing nothing.
pub fn execute_undo(target_id: Option<u64>) -> Result<OpLogResponse, LitError> {
    let repo_root = find_repo_root()?;
    let mut entries = load_oplog(&repo_root);

    if entries.is_empty() {
        return Err(LitError::general("No operations to undo"));
    }

    let target = if let Some(id) = target_id {
        entries
            .iter_mut()
            .find(|e| e.id == id && !e.undone)
            .ok_or_else(|| {
                LitError::general(format!("Operation {} not found or already undone", id))
            })?
    } else {
        entries
            .iter_mut()
            .rev()
            .find(|e| !e.undone)
            .ok_or_else(|| LitError::general("No operations to undo"))?
    };

    let before = target.before_snapshot.clone();
    let after = target.after_snapshot.clone();
    let description = target.description.clone();
    let recorded_branch = target.branch.clone();

    // The first commit on a branch has nothing before it. Moving the branch to
    // an empty hash is not a thing that can be done, and marking the entry
    // undone while leaving the branch alone would report an undo that did not
    // happen.
    if before.is_empty() {
        return Err(LitError::general(
            "that operation has no prior state to return to: it is the first commit on \
             this branch, so there is no commit for the branch to point at",
        ));
    }

    let branch = crate::core::get_current_branch(&repo_root).unwrap_or_else(|_| "main".to_string());

    // An entry belongs to the branch it moved. Checking the commit hash alone
    // is not enough, because a fast-forward puts two branches on the same
    // commit and the entry would then match a branch it knows nothing about.
    if recorded_branch.is_empty() {
        return Err(LitError::general(format!(
            "that entry does not record which branch it moved, so it cannot be replayed \
             safely against '{}'",
            branch
        )));
    }
    if recorded_branch != branch {
        return Err(LitError::general(format!(
            "that operation was on branch '{}', and the current branch is '{}'. Undoing it \
             here would move a branch it never touched",
            recorded_branch, branch
        )));
    }

    // Not every operation that moves a branch records an entry here. If HEAD is
    // not where this entry left it, something unrecorded has moved it since,
    // and replaying this entry would discard that work silently. Refusing is
    // the only safe answer: the log is allowed to be incomplete, but it is not
    // allowed to be wrong about the state it is undoing.
    let head_now = crate::core::read_head(&repo_root)
        .map_err(|e| LitError::general(format!("Failed to read HEAD: {}", e)))?;
    if head_now != after {
        return Err(LitError::general(format!(
            "HEAD has moved since that operation, so undoing it would discard whatever moved \
             it. The operation left HEAD at {}, and HEAD is now at {}",
            &after[..16.min(after.len())],
            &head_now[..16.min(head_now.len())]
        )));
    }

    target.undone = true;
    let undone_entry = target.clone();

    crate::core::write_ref(&repo_root, &format!("heads/{}", branch), &before)?;

    save_oplog(&repo_root, &entries)?;

    Ok(OpLogResponse {
        action: "undo".into(),
        message: format!(
            "Undone: {}. The branch now points at {}; the working tree and index were not \
             touched",
            description,
            &before[..16.min(before.len())]
        ),
        entries: None,
        undone_entry: Some(undone_entry),
    })
}

/// Redo a previously undone operation
pub fn execute_redo(target_id: Option<u64>) -> Result<OpLogResponse, LitError> {
    let repo_root = find_repo_root()?;
    let mut entries = load_oplog(&repo_root);

    let target = if let Some(id) = target_id {
        entries
            .iter_mut()
            .find(|e| e.id == id && e.undone)
            .ok_or_else(|| LitError::general(format!("Operation {} not found or not undone", id)))?
    } else {
        entries
            .iter_mut()
            .rev()
            .find(|e| e.undone)
            .ok_or_else(|| LitError::general("No undone operations to redo"))?
    };

    let after = target.after_snapshot.clone();
    let description = target.description.clone();
    target.undone = false;
    let redone_entry = target.clone();

    let branch = crate::core::get_current_branch(&repo_root).unwrap_or_else(|_| "main".to_string());
    if !after.is_empty() {
        crate::core::write_ref(&repo_root, &format!("heads/{}", branch), &after)?;
    }

    save_oplog(&repo_root, &entries)?;

    Ok(OpLogResponse {
        action: "redo".into(),
        message: format!("Redone: {}", description),
        entries: None,
        undone_entry: Some(redone_entry),
    })
}
