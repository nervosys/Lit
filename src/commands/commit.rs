use crate::core::{find_repo_root, read_head, Commit, Object, ObjectHash, Tree};
use crate::response::CommitResponse;
use crate::storage::{Index, ObjectStore};
use std::collections::HashMap;

pub fn execute(
    message: String,
    author: Option<String>,
) -> Result<CommitResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, message, author)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    message: String,
    author: Option<String>,
) -> Result<CommitResponse, crate::errors::LitError> {
    execute_at_with_metadata(
        repo_root,
        message,
        author,
        crate::config::active().agent.default_metadata.clone(),
    )
}

/// Like [`execute_at`], but told what metadata to stamp rather than reading it.
///
/// The configuration is a process-global set once in `main`, so a test that
/// filled it would stamp every other commit built in the same test binary --
/// including the ones asserting that a commit carries nothing. Taking the
/// value as an argument keeps the rule testable and leaves exactly one place
/// that reads the global.
pub fn execute_at_with_metadata(
    repo_root: std::path::PathBuf,
    message: String,
    author: Option<String>,
    metadata: Option<serde_json::Value>,
) -> Result<CommitResponse, crate::errors::LitError> {
    let branch_res = crate::identity::ucan::current_branch_resource(&repo_root);
    crate::identity::ucan::authorize_action(&repo_root, &branch_res, "commit")?;

    let store = ObjectStore::new(&repo_root);
    let index = Index::load(&repo_root)?;

    if index.entries.is_empty() {
        return Err("Nothing to commit (staging area is empty)".into());
    }

    // Get author
    let author_name = if let Some(a) = author {
        a
    } else {
        std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "Unknown".to_string())
    };

    // Build tree from index
    let tree_hash = build_tree_from_index(&index, &store)?;

    // Get parent commit(s)
    let parents = match read_head(&repo_root) {
        Ok(parent_hash) => vec![ObjectHash::from_hex(parent_hash)],
        Err(_) => vec![], // First commit
    };

    let parent_str = parents.first().map(|p| p.to_string());

    // Create commit object
    let commit = Commit::new(
        tree_hash.clone(),
        parents,
        author_name.clone(),
        message.clone(),
        metadata,
    );
    let timestamp = commit.timestamp;
    let commit_object = Object::Commit(commit);
    let commit_hash = store.write(&commit_object)?;

    // Move whatever HEAD is on: the branch, or HEAD itself when detached.
    //
    // This defaulted to the literal branch `main`, so committing on a detached
    // HEAD wrote the new commit onto `main` -- moving a branch the caller was
    // not on, leaving `main`'s previous tip unreachable from any ref, and
    // leaving HEAD behind so the new commit was not reachable from HEAD either.
    // The most-used command in the tool, losing a branch tip, reporting
    // success.
    crate::core::refs::advance_current_ref(&repo_root, commit_hash.as_str())?;

    // Record where the branch was, so `undo` has something to undo. Until
    // this call existed, `undo::record_operation` had no caller at all and
    // `undo list` was empty in every repository however much work was in it.
    //
    // A failure to record must not fail the commit: the commit is already
    // durable, and reporting an error for it would be worse than a missing
    // oplog entry. `undo` refuses when HEAD does not match what it recorded,
    // so a gap here makes `undo` decline rather than act on stale state.
    // Still not fatal, for the reason above -- but no longer silent. The
    // failure that matters is a log that is present and unreadable, which now
    // refuses rather than being overwritten with a single entry, and a caller
    // that is told nothing cannot know its undo history has stopped advancing.
    let mut warnings: Vec<String> = Vec::new();

    if let Err(e) = crate::commands::undo::record_operation(
        &repo_root,
        "commit",
        &format!("commit: {}", message.lines().next().unwrap_or("")),
        parent_str.as_deref().unwrap_or(""),
        commit_hash.as_str(),
    ) {
        warnings.push(format!(
            "This commit was not recorded in the operation log, so `undo` will not \
             offer it: {}",
            e.internal_message()
        ));
    }

    Ok(CommitResponse {
        warnings,
        hash: commit_hash.to_string(),
        short_hash: commit_hash.short().to_string(),
        tree: tree_hash.to_string(),
        parent: parent_str,
        author: author_name,
        message,
        timestamp,
    })
}

fn build_tree_from_index(
    index: &Index,
    store: &ObjectStore,
) -> Result<ObjectHash, crate::errors::LitError> {
    // Group files by directory
    let mut tree_map: HashMap<String, Vec<(String, String, String)>> = HashMap::new();

    for entry in index.sorted_entries() {
        let parts: Vec<&str> = entry.path.split('/').collect();

        if parts.len() == 1 {
            // Root level file
            tree_map.entry("".to_string()).or_default().push((
                parts[0].to_string(),
                entry.hash.clone(),
                entry.mode.clone(),
            ));
        } else {
            // Nested file
            let dir = parts[0].to_string();
            tree_map.entry(dir).or_default().push((
                parts[1..].join("/"),
                entry.hash.clone(),
                entry.mode.clone(),
            ));
        }
    }

    // Build root tree
    let mut root_tree = Tree::new();

    if let Some(root_files) = tree_map.get("") {
        for (name, hash, mode) in root_files {
            root_tree.add_entry(
                mode.clone(),
                name.clone(),
                ObjectHash::from_hex(hash.clone()),
                "blob".to_string(),
            );
        }
    }

    // Add subdirectories
    for dir in tree_map.keys() {
        if !dir.is_empty() {
            // Create subtree (simplified - doesn't handle deep nesting)
            let mut subtree = Tree::new();

            if let Some(files) = tree_map.get(dir) {
                for (name, hash, mode) in files {
                    subtree.add_entry(
                        mode.clone(),
                        name.clone(),
                        ObjectHash::from_hex(hash.clone()),
                        "blob".to_string(),
                    );
                }
            }

            let subtree_object = Object::Tree(subtree);
            let subtree_hash = store.write(&subtree_object)?;

            root_tree.add_entry(
                "040000".to_string(),
                dir.clone(),
                subtree_hash,
                "tree".to_string(),
            );
        }
    }

    // Write root tree
    let tree_object = Object::Tree(root_tree);
    store.write(&tree_object).map_err(Into::into)
}
