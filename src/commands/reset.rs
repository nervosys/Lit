use crate::core::{
    find_repo_root, get_current_branch, read_head, set_head_detached, write_ref, Object, ObjectHash,
};
use crate::response::ResetResponse;
use crate::storage::{Index, ObjectStore};
use std::fs;

pub fn execute(
    target: String,
    soft: bool,
    hard: bool,
) -> Result<ResetResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    // Resolve target to a commit hash
    let commit_hash = execute_resolve(&repo_root, &target)?;

    // Verify it's a commit
    let hash_obj = ObjectHash::from_hex(commit_hash.clone());
    let commit = match store.read(&hash_obj)? {
        Object::Commit(c) => c,
        _ => return Err(format!("'{}' is not a commit", target).into()),
    };

    let mode = if soft {
        "soft"
    } else if hard {
        "hard"
    } else {
        "mixed"
    };

    // Where the branch was, read before anything moves it.
    let head_before = read_head(&repo_root).unwrap_or_default();

    // Soft: move HEAD only
    move_head(&repo_root, &commit_hash)?;

    // See the note in commit.rs: recording must not be able to fail the
    // operation, and `undo` refuses rather than act on a stale entry.
    //
    // For `--hard` this records only the branch movement. Undoing it returns
    // the branch and leaves the working tree as the reset left it, which the
    // undo response states outright rather than calling it a restore.
    // Still not fatal, for the reason above -- but no longer silent. The
    // failure that matters is a log that is present and unreadable, which now
    // refuses rather than being overwritten with a single entry, and a caller
    // that is told nothing cannot know its undo history has stopped advancing.
    if let Err(e) = crate::commands::undo::record_operation(
        &repo_root,
        "reset",
        &format!(
            "reset --{} to {}",
            mode,
            &commit_hash[..16.min(commit_hash.len())]
        ),
        &head_before,
        &commit_hash,
    ) {
        eprintln!(
            "WARNING: this reset was not recorded in the operation log, so `undo` \
             will not offer it: {}",
            e.internal_message()
        );
    }

    // What the index tracked before this reset, read before the rebuild
    // overwrites it. It is the only record of which files this repository was
    // tracking, and `reset --hard` needs it to know what to remove.
    //
    // A failure to read it is not fatal and must not be: the index being
    // unreadable is one of the states `reset --hard` exists to get out of. The
    // consequence of an empty list is that files the target commit lacks are
    // left on disk rather than removed, which is the behaviour this command had
    // in every version until now -- so it degrades to the old behaviour instead
    // of refusing, and says so.
    let prev_tracked: Vec<String> = if mode == "hard" {
        match Index::load(&repo_root) {
            Ok(index) => index.entries.keys().cloned().collect(),
            Err(e) => {
                eprintln!(
                    "WARNING: the index could not be read, so this reset cannot tell which \
                     files were tracked and will not remove files missing from the target \
                     commit; they are left on disk: {}",
                    e
                );
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    if mode != "soft" {
        // Mixed + Hard: reset index to match commit's tree
        reset_index_to_tree(&repo_root, &store, &commit.tree)?;
    }

    if mode == "hard" {
        // Hard: also reset working tree
        reset_working_tree(&repo_root, &store, &commit.tree, &prev_tracked)?;
    }

    Ok(ResetResponse {
        target: commit_hash[..16.min(commit_hash.len())].to_string(),
        mode: mode.to_string(),
        message: format!(
            "HEAD is now at {} {}",
            &commit_hash[..16.min(commit_hash.len())],
            commit.message
        ),
    })
}

pub fn execute_resolve(
    repo_root: &std::path::Path,
    target: &str,
) -> Result<String, crate::errors::LitError> {
    // Try HEAD~N syntax
    if target.starts_with("HEAD~") || target.starts_with("HEAD^") {
        let count: usize = target[5..].parse().unwrap_or(1);
        let mut current = read_head(repo_root)?;
        let store = ObjectStore::new(repo_root);

        for _ in 0..count {
            let hash = ObjectHash::from_hex(current);
            let commit = match store.read(&hash)? {
                Object::Commit(c) => c,
                _ => return Err("Not a commit in history".into()),
            };
            current = commit
                .parents
                .first()
                .ok_or("No parent commit")?
                .to_string();
        }
        return Ok(current);
    }

    // Try HEAD
    if target == "HEAD" {
        return Ok(read_head(repo_root)?);
    }

    // Try as branch ref
    if let Ok(hash) = crate::core::read_ref(repo_root, &format!("heads/{}", target)) {
        return Ok(hash);
    }

    // Try as tag ref
    if let Ok(hash) = crate::core::read_ref(repo_root, &format!("tags/{}", target)) {
        return Ok(hash);
    }

    // Treat as raw hash
    if target.len() >= 16 && target.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(target.to_string());
    }

    Err(format!("Cannot resolve '{}' to a commit", target).into())
}

fn move_head(
    repo_root: &std::path::Path,
    commit_hash: &str,
) -> Result<(), crate::errors::LitError> {
    match get_current_branch(repo_root) {
        Ok(branch) => Ok(write_ref(
            repo_root,
            &format!("heads/{}", branch),
            commit_hash,
        )?),
        Err(_) => Ok(set_head_detached(repo_root, commit_hash)?),
    }
}

fn reset_index_to_tree(
    repo_root: &std::path::Path,
    store: &ObjectStore,
    tree_hash: &ObjectHash,
) -> Result<(), crate::errors::LitError> {
    let tree = match store.read(tree_hash)? {
        Object::Tree(t) => t,
        _ => return Err("Not a tree".into()),
    };

    // Rebuild the index from every blob the tree holds, keyed by full path.
    //
    // This walked `tree.entries` once and keyed on `entry.name`, which is a
    // single path component. A subdirectory was therefore recorded as though it
    // were a file -- `sub` carrying the subtree's hash -- and no blob beneath
    // it got an entry at all. `status` then called `fs::read` on a directory
    // and failed outright, so a plain `reset HEAD~1` in any repository with a
    // subdirectory left `status` permanently broken while reporting success.
    //
    // `checkout_commit` carries a comment describing this exact mechanism as
    // something already fixed in `checkout`. It was fixed there and left here.
    // The recursion now comes from `core::diff::collect_tree_blobs`, which is
    // the one walk in the crate; see the note on it.
    let mut index = Index::new();
    for (path, hash, mode) in crate::core::diff::collect_tree_blobs(&tree, store, "")? {
        index.add(path, hash.to_string(), mode);
    }
    index.save(repo_root).map_err(Into::into)
}

/// Make the working tree match `tree_hash`: every blob written at its full
/// path, and every path the previous index tracked that the tree does not have
/// removed.
///
/// Two defects here, and the comment was the clue to both. It read "Remove
/// tracked files that aren't in the tree" above code that removed nothing --
/// a sentence describing the intended contract, left in place over an
/// implementation that did not honour it, which reads to the next person as
/// handled. And the loop walked `tree.entries` once with a
/// `object_type == "blob"` filter and no recursion, so `reset --hard` restored
/// only top-level files and left every nested file at its modified content,
/// while reporting that HEAD was now at the target.
///
/// Removal is right for this command specifically. `reset --hard` is
/// documented as "Discard all changes" and takes no `--force`, so unlike
/// `checkout` it has no guard to add and nothing to escape: making the working
/// tree match the target commit *is* the contract. Untracked files are left
/// alone, because they were never part of any commit and the previous index is
/// the only record of what this repository was tracking.
///
/// `prev_tracked` is read by the caller before the index is rebuilt, because
/// `reset` rebuilds the index first and the old entries are the only thing that
/// says which files used to be tracked.
fn reset_working_tree(
    repo_root: &std::path::Path,
    store: &ObjectStore,
    tree_hash: &ObjectHash,
    prev_tracked: &[String],
) -> Result<(), crate::errors::LitError> {
    let tree = match store.read(tree_hash)? {
        Object::Tree(t) => t,
        _ => return Err("Not a tree".into()),
    };

    let blobs = crate::core::diff::collect_tree_blobs(&tree, store, "")?;

    // Read every blob before writing any, for the reason given in
    // `stash::apply_stash_entry`: a read that fails partway through a
    // write-as-you-go loop leaves a working tree that is half the target and
    // half what was there before.
    let mut to_write: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    let mut in_tree: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (path, hash, _mode) in &blobs {
        let blob = match store.read(hash)? {
            Object::Blob(b) => b,
            _ => continue,
        };
        in_tree.insert(path.clone());
        to_write.push((repo_root.join(path), blob.content));
    }

    for (full_path, content) in &to_write {
        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory: {}", e))?;
        }
        fs::write(full_path, content).map_err(|e| format!("Failed to write file: {}", e))?;
    }

    // Remove what the target commit does not have.
    for path in prev_tracked {
        if in_tree.contains(path) {
            continue;
        }
        let full_path = repo_root.join(path);
        if !full_path.is_file() {
            continue;
        }
        fs::remove_file(&full_path).map_err(|e| format!("Failed to remove {}: {}", path, e))?;
        prune_empty_parents(repo_root, &full_path);
    }

    Ok(())
}

/// Delete directories left empty by a removal, up to but never including
/// `repo_root`.
///
/// Best-effort on purpose: a directory that cannot be removed, or that is not
/// empty because it holds an untracked file, is left alone and is not an error.
/// Failing a `reset --hard` because a now-empty directory could not be deleted
/// would turn a cosmetic problem into a refusal of the command that is meant to
/// get the repository back to a known state.
fn prune_empty_parents(repo_root: &std::path::Path, removed: &std::path::Path) {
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
