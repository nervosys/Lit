use crate::core::{find_repo_root, read_head, Object, ObjectHash};
use crate::errors::LitError;
use crate::response::CommitResponse;
use crate::storage::{Index, ObjectStore};

/// Uncommit the last commit, keeping its changes in the working tree (index
/// reset to the parent commit so changes remain unstaged on disk).
///
/// With `discard == true`, restores both the index and working tree to the
/// parent commit (removing files added exclusively by the uncommitted commit
/// and reverting modified/deleted tracked files, while leaving untracked files
/// untouched).
pub fn execute(discard: bool) -> Result<CommitResponse, LitError> {
    let repo_root = find_repo_root()?;

    // Refuse while a rebase or merge conflict session is active.
    let meta_dir = crate::core::layout::metadata_dir(&repo_root);
    if meta_dir.join("rebase").exists() {
        return Err(LitError::general("A rebase is already in progress"));
    }
    let merge_dir = meta_dir.join("merge");
    if merge_dir.join("conflicts.json").exists() || merge_dir.join("MERGE_HEAD").exists() {
        return Err(LitError::general(
            "a merge is already in progress and is waiting on conflicts",
        ));
    }

    let store = ObjectStore::new(&repo_root);

    let head_hash = read_head(&repo_root)?;
    let head_obj = store.read(&ObjectHash::from_hex(head_hash.clone()))?;

    let old_commit = match head_obj {
        Object::Commit(c) => c,
        _ => return Err("HEAD is not a commit".into()),
    };

    // Get and validate the parent commit before moving HEAD.
    let parent_obj = old_commit
        .parents
        .first()
        .ok_or_else(|| LitError::general("Cannot uncommit the initial commit"))?
        .clone();
    let parent_hash = parent_obj.to_string();

    let parent_commit = match store.read(&parent_obj)? {
        Object::Commit(c) => c,
        _ => return Err(format!("Parent '{}' is not a commit", parent_obj.short()).into()),
    };

    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked = if discard {
        crate::core::worktree::tracked_paths(&repo_root, "this uncommit --discard", &mut warnings)
    } else {
        Vec::new()
    };

    // Move whatever HEAD is on back to the parent. Detached, this used to
    // move `main` back instead -- rewinding a branch the caller was not on.
    crate::core::refs::advance_current_ref(&repo_root, &parent_hash)?;

    if discard {
        // Restore both index and working tree to the parent commit, removing
        // files introduced only by the uncommitted commit and preserving
        // untracked files.
        crate::core::worktree::restore_to_commit(&repo_root, &store, &parent_obj, &prev_tracked)?;
    } else {
        // Reset only the index to the parent commit's tree so every change
        // from the uncommitted commit remains in the working tree as unstaged
        // edits / new files.
        let parent_tree = match store.read(&parent_commit.tree)? {
            Object::Tree(t) => t,
            _ => return Err("Parent commit tree is not a tree object".into()),
        };
        let blobs = crate::core::diff::collect_tree_blobs(&parent_tree, &store, "")?;
        let mut index = Index::new();
        for (path, hash, mode) in blobs {
            index.add(path, hash.to_string(), mode);
        }
        index.save(&repo_root)?;
    }

    Ok(CommitResponse {
        warnings,
        hash: parent_hash.clone(),
        short_hash: parent_obj.short().to_string(),
        tree: parent_commit.tree.to_string(),
        parent: parent_commit.parents.first().map(|p| p.to_string()),
        author: old_commit.author.clone(),
        message: format!(
            "Uncommitted: {}{}",
            old_commit.message,
            if discard { " (discarded)" } else { "" }
        ),
        timestamp: old_commit.timestamp,
    })
}
