use crate::core::{find_repo_root, read_head, Object, ObjectHash};
use crate::response::StashResponse;
use crate::storage::{Index, ObjectStore};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StashEntry {
    /// Commit HEAD was pointing to when stash was created
    pub head_commit: String,
    /// Branch name (if on a branch)
    pub branch: Option<String>,
    /// Hash of the tree object representing index state
    pub index_tree: String,
    /// Hash of the tree object representing working tree state
    pub worktree_tree: String,
    /// Message describing the stash
    pub message: String,
    /// Timestamp
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StashList {
    entries: Vec<StashEntry>,
}

impl StashList {
    fn load(repo_root: &std::path::Path) -> Result<Self, crate::errors::LitError> {
        let path = crate::core::layout::metadata_dir(repo_root).join("stash");
        if !path.exists() {
            return Ok(StashList {
                entries: Vec::new(),
            });
        }
        let data = fs::read_to_string(&path).map_err(|e| format!("Failed to read stash: {}", e))?;
        serde_json::from_str(&data).map_err(|e| format!("Failed to parse stash: {}", e).into())
    }

    fn save(&self, repo_root: &std::path::Path) -> Result<(), crate::errors::LitError> {
        let path = crate::core::layout::metadata_dir(repo_root).join("stash");
        let data = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize stash: {}", e))?;
        fs::write(&path, data).map_err(|e| format!("Failed to write stash: {}", e).into())
    }
}

pub fn execute(
    command: Option<crate::StashCommands>,
) -> Result<StashResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;

    match command {
        None | Some(crate::StashCommands::Push { message: None }) => stash_push(&repo_root, None),
        Some(crate::StashCommands::Push { message }) => stash_push(&repo_root, message),
        Some(crate::StashCommands::Pop) => stash_pop(&repo_root),
        Some(crate::StashCommands::Apply { index }) => stash_apply(&repo_root, index),
        Some(crate::StashCommands::List) => stash_list(&repo_root),
        Some(crate::StashCommands::Drop { index }) => stash_drop(&repo_root, index),
    }
}

fn build_tree_from_working_dir(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<ObjectHash, crate::errors::LitError> {
    use crate::core::Tree;

    let mut tree = Tree::new();
    collect_files_to_tree(repo_root, repo_root, &mut tree, store)?;

    let tree_obj = Object::Tree(tree);
    store.write(&tree_obj).map_err(Into::into)
}

fn collect_files_to_tree(
    repo_root: &std::path::Path,
    dir: &std::path::Path,
    tree: &mut crate::core::Tree,
    store: &ObjectStore,
) -> Result<(), crate::errors::LitError> {
    let entries = fs::read_dir(dir).map_err(|e| format!("Failed to read directory: {}", e))?;

    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read entry: {}", e))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        // Skip the repository's own metadata directory, either spelling.
        if crate::core::layout::is_metadata_dir_name(&name) {
            continue;
        }

        if path.is_dir() {
            // Without this, `stash push` captured only the top level of the
            // working tree while reporting "Saved working directory and index
            // state". Edits in any subdirectory were neither stashed nor
            // reverted, so the tree was not clean and the stash did not hold
            // them -- and anything that later overwrote those files took work
            // with it that `stash pop` could not bring back.
            //
            // The tree format already supports this: entries are keyed by the
            // full relative path built below, and `restore_to_commit` joins
            // that onto the repo root and creates the parent directories.
            collect_files_to_tree(repo_root, &path, tree, store)?;
        } else if path.is_file() {
            let content = fs::read(&path).map_err(|e| format!("Failed to read file: {}", e))?;
            let blob = crate::core::Blob::new(content);
            let blob_hash = store.write(&Object::Blob(blob))?;
            let rel_path = path
                .strip_prefix(repo_root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            tree.add_entry(
                "100644".to_string(),
                rel_path,
                blob_hash,
                "blob".to_string(),
            );
        }
    }
    Ok(())
}

fn build_tree_from_index(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<ObjectHash, crate::errors::LitError> {
    let index = Index::load(repo_root)?;
    let mut tree = crate::core::Tree::new();

    for entry in index.sorted_entries() {
        tree.add_entry(
            entry.mode.clone(),
            entry.path.clone(),
            ObjectHash::from_hex(entry.hash.clone()),
            "blob".to_string(),
        );
    }

    let tree_obj = Object::Tree(tree);
    store.write(&tree_obj).map_err(Into::into)
}

fn stash_push(
    repo_root: &std::path::Path,
    message: Option<String>,
) -> Result<StashResponse, crate::errors::LitError> {
    let store = ObjectStore::new(repo_root);
    let head_commit = read_head(repo_root)?;
    let branch = crate::core::get_current_branch(repo_root).ok();

    // Save the current index tree
    let index_tree_hash = build_tree_from_index(repo_root, &store)?;

    // Save the current working tree
    let worktree_tree_hash = build_tree_from_working_dir(repo_root, &store)?;

    let msg = message
        .unwrap_or_else(|| format!("WIP on {}", branch.as_deref().unwrap_or("detached HEAD")));

    let entry = StashEntry {
        head_commit: head_commit.clone(),
        branch: branch.clone(),
        index_tree: index_tree_hash.to_string(),
        worktree_tree: worktree_tree_hash.to_string(),
        message: msg.clone(),
        timestamp: chrono::Utc::now().timestamp(),
    };

    let mut stash_list = StashList::load(repo_root)?;
    stash_list.entries.push(entry);
    stash_list.save(repo_root)?;

    // Restore working tree to HEAD state
    restore_to_commit(repo_root, &head_commit)?;

    let index = stash_list.entries.len() - 1;
    Ok(StashResponse::Push {
        index,
        message: format!("Saved working directory and index state: {}", msg),
    })
}

fn stash_pop(repo_root: &std::path::Path) -> Result<StashResponse, crate::errors::LitError> {
    let mut stash_list = StashList::load(repo_root)?;

    if stash_list.entries.is_empty() {
        return Err("No stash entries".into());
    }

    // Apply first, then record the removal.
    //
    // The old order saved the list with the entry already gone and applied it
    // afterwards, so any failure inside `apply_stash_entry` -- an unreadable
    // tree, a missing blob, a write that fails partway -- left the entry
    // deleted and the working tree partially restored, with nothing to retry
    // from. The stashed trees stayed in the object store, but their hashes
    // were not in the response, so the content was unreachable in practice.
    //
    // `stash apply` never had this problem: it borrows the entry and does not
    // save the list, so a failed apply leaves the stash intact. Pop differs
    // from apply only in removing the entry, and that is now the last thing it
    // does.
    let entry = stash_list.entries.last().cloned().unwrap();
    let index = stash_list.entries.len() - 1;

    // Restore working tree from stash
    apply_stash_entry(repo_root, &entry)?;

    stash_list.entries.pop();
    stash_list.save(repo_root)?;

    Ok(StashResponse::Pop {
        index,
        message: format!("Restored stash@{{{}}}: {}", index, entry.message),
    })
}

fn stash_apply(
    repo_root: &std::path::Path,
    idx: Option<usize>,
) -> Result<StashResponse, crate::errors::LitError> {
    let stash_list = StashList::load(repo_root)?;

    if stash_list.entries.is_empty() {
        return Err("No stash entries".into());
    }

    let index = idx.unwrap_or(stash_list.entries.len() - 1);

    if index >= stash_list.entries.len() {
        return Err(format!("stash@{{{}}} does not exist", index).into());
    }

    let entry = &stash_list.entries[index];
    apply_stash_entry(repo_root, entry)?;

    Ok(StashResponse::Apply {
        index,
        message: format!("Applied stash@{{{}}}: {}", index, entry.message),
    })
}

fn stash_list(repo_root: &std::path::Path) -> Result<StashResponse, crate::errors::LitError> {
    let stash_list = StashList::load(repo_root)?;

    let entries: Vec<crate::response::StashEntryInfo> = stash_list
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| crate::response::StashEntryInfo {
            index: i,
            message: e.message.clone(),
            branch: e.branch.clone(),
            timestamp: e.timestamp,
        })
        .collect();

    Ok(StashResponse::List { entries })
}

fn stash_drop(
    repo_root: &std::path::Path,
    idx: Option<usize>,
) -> Result<StashResponse, crate::errors::LitError> {
    let mut stash_list = StashList::load(repo_root)?;

    if stash_list.entries.is_empty() {
        return Err("No stash entries".into());
    }

    let index = idx.unwrap_or(stash_list.entries.len() - 1);

    if index >= stash_list.entries.len() {
        return Err(format!("stash@{{{}}} does not exist", index).into());
    }

    stash_list.entries.remove(index);
    stash_list.save(repo_root)?;

    Ok(StashResponse::Drop {
        index,
        message: format!("Dropped stash@{{{}}}", index),
    })
}

fn apply_stash_entry(
    repo_root: &std::path::Path,
    entry: &StashEntry,
) -> Result<(), crate::errors::LitError> {
    let store = ObjectStore::new(repo_root);
    let worktree_hash = ObjectHash::from_hex(entry.worktree_tree.clone());

    let tree = match store.read(&worktree_hash)? {
        Object::Tree(t) => t,
        _ => return Err("Invalid stash: not a tree".into()),
    };

    // Read every blob before writing any of them.
    //
    // The loop used to read and write alternately, so a blob that could not be
    // read stopped the restore with the files before it already overwritten --
    // a working tree that is half the stash and half whatever was there
    // before, which is neither state the caller can reason about. Reading
    // first means a damaged stash is refused with the working tree untouched.
    //
    // This does not make the write phase atomic: a disk error partway through
    // still leaves a partial restore, and nothing short of writing to
    // temporary files and renaming them would fix that. It does remove the
    // failure that an unreadable object store actually produces, which is the
    // one a corrupt or partially-fetched repository hits.
    //
    // The walk was also one level deep -- `te.object_type == "blob"` with no
    // branch for a subtree -- so a stash of a modified file inside a
    // subdirectory restored nothing for that file. The recursion now comes from
    // `core::diff::collect_tree_blobs`, the one walk in the crate.
    let blobs = crate::core::diff::collect_tree_blobs(&tree, &store, "")?;
    let mut to_write: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    for (path, hash, _mode) in &blobs {
        let blob = match store.read(hash)? {
            Object::Blob(b) => b,
            _ => continue,
        };
        to_write.push((repo_root.join(path), blob.content));
    }

    for (full_path, content) in &to_write {
        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory: {}", e))?;
        }
        fs::write(full_path, content).map_err(|e| format!("Failed to write file: {}", e))?;
    }

    // Restore index from stashed index tree
    let index_hash = ObjectHash::from_hex(entry.index_tree.clone());
    let index_tree = match store.read(&index_hash)? {
        Object::Tree(t) => t,
        _ => return Err("Invalid stash: index not a tree".into()),
    };

    // Keyed by full path, for the reason given in `reset_index_to_tree`: an
    // index that records `sub` as a blob makes `status` call `fs::read` on a
    // directory. This is a different tree from the working-tree one above --
    // a stash stores the index and the working tree separately -- so it needs
    // its own walk, not the `blobs` from earlier in this function.
    let mut index = Index::new();
    for (path, hash, mode) in crate::core::diff::collect_tree_blobs(&index_tree, &store, "")? {
        index.add(path, hash.to_string(), mode);
    }
    index.save(repo_root)?;

    Ok(())
}

fn restore_to_commit(
    repo_root: &std::path::Path,
    commit_hash: &str,
) -> Result<(), crate::errors::LitError> {
    let store = ObjectStore::new(repo_root);
    let hash = ObjectHash::from_hex(commit_hash.to_string());

    let commit = match store.read(&hash)? {
        Object::Commit(c) => c,
        _ => return Err("Not a commit".into()),
    };

    let tree = match store.read(&commit.tree)? {
        Object::Tree(t) => t,
        _ => return Err("Not a tree".into()),
    };

    // Put the working tree back to this commit.
    //
    // This walked one level deep, so `stash push` left a modified file inside a
    // subdirectory exactly as it was while reporting "Saved working directory
    // and index state". It is the half of the round trip that made
    // `a_nested_file_is_stashed_and_restored` pass: the file looked correctly
    // restored after a pop because the push had never reverted it. Two defects
    // cancelling, and the test asserted the right thing throughout -- see
    // `docs/HANDOFF.md`.
    let blobs = crate::core::diff::collect_tree_blobs(&tree, &store, "")?;

    let mut to_write: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    for (path, hash, _mode) in &blobs {
        let blob = match store.read(hash)? {
            Object::Blob(b) => b,
            _ => continue,
        };
        to_write.push((repo_root.join(path), blob.content));
    }

    for (full_path, content) in &to_write {
        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory: {}", e))?;
        }
        fs::write(full_path, content).map_err(|e| format!("Failed to write file: {}", e))?;
    }

    // Reset index, keyed by full path.
    let mut index = Index::new();
    for (path, hash, mode) in blobs {
        index.add(path, hash.to_string(), mode);
    }
    index.save(repo_root)?;

    Ok(())
}
