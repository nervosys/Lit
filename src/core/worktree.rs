//! Making the working tree and the index match a tree object.
//!
//! Four commands need this and each had written its own: `checkout`, `reset`,
//! `stash`, and -- as of this change -- `cherry-pick` and `revert`, which had
//! never done it at all. The read half is already shared
//! (`core::diff::collect_tree_blobs`, the one recursion over a tree); this is
//! the write half.
//!
//! `checkout` and `reset` are not migrated onto this yet, deliberately. Both
//! work, both have tests, and their removal policies differ in a way that
//! matters: `reset --hard` decides what to delete from the *index* it is
//! replacing, while `checkout` decides from the *commit being left*, because a
//! branch switch has two commits in play and a reset has one. Collapsing those
//! into one function means picking an argument shape that serves both, and
//! doing that while the suite is red would be changing two tested destructive
//! commands to fix a third. It is recorded in `CHANGELOG.md` instead.

use crate::core::{Object, ObjectHash};
use crate::errors::LitError;
use crate::storage::{Index, ObjectStore};
use std::fs;
use std::path::Path;

/// Make the working tree and the index match `tree_hash`.
///
/// Writes every blob the tree holds at its full path, removes every path in
/// `previously_tracked` that the tree does not have, and rebuilds the index
/// from the tree.
///
/// Untracked files are never touched: `previously_tracked` is the caller's
/// record of what the repository was tracking, and a file absent from it was
/// in no commit and no index, so nothing else holds a copy.
///
/// Every blob is read before anything is written. A read that fails partway
/// through a write-as-you-go loop leaves a working tree that is half the
/// target and half what was there before, which is neither state a caller can
/// reason about. This does not make the write phase atomic -- a disk error
/// midway still leaves a partial restore -- but it removes the failure a
/// damaged or partially-fetched object store actually produces.
pub fn restore_to_tree(
    repo_root: &Path,
    store: &ObjectStore,
    tree_hash: &ObjectHash,
    previously_tracked: &[String],
) -> Result<(), LitError> {
    let tree = match store.read(tree_hash)? {
        Object::Tree(t) => t,
        _ => return Err("Not a tree".into()),
    };

    let blobs = crate::core::diff::collect_tree_blobs(&tree, store, "")?;

    let mut to_write: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    let mut in_tree: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (path, hash, _mode) in &blobs {
        let blob = match store.read(hash)? {
            Object::Blob(b) => b,
            _ => continue,
        };
        in_tree.insert(path.as_str());
        to_write.push((repo_root.join(path), blob.content));
    }

    for (full_path, content) in &to_write {
        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory: {}", e))?;
        }
        fs::write(full_path, content).map_err(|e| format!("Failed to write file: {}", e))?;
    }

    for path in previously_tracked {
        if in_tree.contains(path.as_str()) {
            continue;
        }
        let full_path = repo_root.join(path);
        if !full_path.is_file() {
            continue;
        }
        fs::remove_file(&full_path).map_err(|e| format!("Failed to remove {}: {}", path, e))?;
        prune_empty_parents(repo_root, &full_path);
    }

    let mut index = Index::new();
    for (path, hash, mode) in blobs {
        index.add(path, hash.to_string(), mode);
    }
    index.save(repo_root)?;

    Ok(())
}

/// The tree hash a commit names, without loading the tree itself.
///
/// Three commands wanted this and `merge` had grown a private copy
/// (`get_commit_tree_hash`) within a day of the first one needing it. Putting
/// it here is the cheap half of the recurring lesson in this release: the
/// duplicate is written beside the original because the original is private,
/// not because anyone decided two were needed.
pub fn commit_tree_hash(
    store: &ObjectStore,
    commit_hash: &ObjectHash,
) -> Result<ObjectHash, LitError> {
    match store.read(commit_hash)? {
        Object::Commit(c) => Ok(c.tree),
        _ => Err(format!("Expected a commit object for {}", commit_hash).into()),
    }
}

/// Make the working tree and the index match the tree a *commit* names.
///
/// The common case: every caller that moves HEAD onto a commit has to put that
/// commit's content on disk, and each one was writing the same two lines.
pub fn restore_to_commit(
    repo_root: &Path,
    store: &ObjectStore,
    commit_hash: &ObjectHash,
    previously_tracked: &[String],
) -> Result<(), LitError> {
    let tree_hash = commit_tree_hash(store, commit_hash)?;
    restore_to_tree(repo_root, store, &tree_hash, previously_tracked)
}

/// Delete directories left empty by a removal, up to but never including
/// `repo_root`.
///
/// Best-effort on purpose: a directory that cannot be removed, or that is not
/// empty because it still holds an untracked file, is left alone and is not an
/// error. Failing an operation because a now-empty directory could not be
/// deleted would turn a cosmetic problem into a refusal.
pub fn prune_empty_parents(repo_root: &Path, removed: &Path) {
    let mut dir = match removed.parent() {
        Some(d) => d.to_path_buf(),
        None => return,
    };
    while dir.starts_with(repo_root) && dir != repo_root {
        match fs::read_dir(&dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return;
                }
            }
            Err(_) => return,
        }
        if fs::remove_dir(&dir).is_err() {
            return;
        }
        dir = match dir.parent() {
            Some(d) => d.to_path_buf(),
            None => return,
        };
    }
}

/// Every path the index currently tracks.
///
/// The caller's record of what the repository was tracking, read before
/// anything replaces the index. An unreadable index yields an empty list and a
/// warning rather than an error: the consequence is that files absent from the
/// target are left on disk, which is what these commands did before removal
/// existed, so it degrades to the old behaviour instead of refusing to run.
///
/// The warning goes into `warnings`, which the caller puts in its response.
/// It used to go to stderr, where the agents that drive this tool never saw
/// it -- so the one fact a caller most needs after this degrades (that files
/// it expected to be gone are still on disk) was reported to nobody.
pub fn tracked_paths(repo_root: &Path, operation: &str, warnings: &mut Vec<String>) -> Vec<String> {
    match Index::load(repo_root) {
        Ok(index) => index.entries.keys().cloned().collect(),
        Err(e) => {
            warnings.push(format!(
                "The index could not be read, so {} cannot tell which files were tracked \
                 and did not remove files missing from its result; they are left on disk: {}",
                operation, e
            ));
            Vec::new()
        }
    }
}
