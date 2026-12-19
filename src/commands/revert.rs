use crate::core::merge::{build_tree_from_file_entries, three_way_merge_blobs, BlobMergeOutcome};
use crate::core::{find_repo_root, read_head, Commit, Object, ObjectHash};
use crate::errors::{ErrorDetails, LitError};
use crate::response::RevertResponse;
use crate::storage::ObjectStore;
use std::collections::BTreeSet;

pub fn execute(target: String) -> Result<RevertResponse, LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    // Resolve target to commit
    let commit_hash = crate::commands::reset::execute_resolve(&repo_root, &target)?;
    let hash_obj = ObjectHash::from_hex(commit_hash.clone());

    let commit = match store.read(&hash_obj)? {
        Object::Commit(c) => c,
        _ => return Err(format!("'{}' is not a commit", target).into()),
    };

    // Get the parent of the commit to revert
    let parent_hash = commit
        .parents
        .first()
        .ok_or("Cannot revert a root commit")?;

    let parent_commit = match store.read(parent_hash)? {
        Object::Commit(c) => c,
        _ => return Err("Parent is not a commit".into()),
    };

    // Get current HEAD tree
    let head_hash = read_head(&repo_root)?;
    let head_obj = ObjectHash::from_hex(head_hash.clone());
    let head_commit = match store.read(&head_obj)? {
        Object::Commit(c) => c,
        _ => return Err("HEAD is not a commit".into()),
    };

    // Apply the inverse diff (commit -> parent) onto HEAD via 3-way blob merge:
    // base = commit, ours = HEAD, theirs = parent.
    let commit_tree = load_tree_files(&store, &commit.tree)?;
    let parent_tree = load_tree_files(&store, &parent_commit.tree)?;
    let head_tree = load_tree_files(&store, &head_commit.tree)?;

    let mut all_paths: BTreeSet<&str> = BTreeSet::new();
    for p in commit_tree
        .keys()
        .chain(head_tree.keys())
        .chain(parent_tree.keys())
    {
        all_paths.insert(p.as_str());
    }

    let short_revert = &commit_hash[..16.min(commit_hash.len())];
    let theirs_label = format!("parent of {}", short_revert);
    let mut staged_entries: Vec<(String, ObjectHash, String)> = Vec::new();
    let mut reverted_files: Vec<String> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();

    for path in all_paths {
        match (
            commit_tree.get(path),
            head_tree.get(path),
            parent_tree.get(path),
        ) {
            (Some(bv), Some(ov), Some(tv)) => {
                if bv.0 == tv.0 || ov.0 == tv.0 {
                    staged_entries.push((
                        path.to_string(),
                        ObjectHash::from_hex(ov.0.clone()),
                        ov.1.clone(),
                    ));
                } else if ov.0 == bv.0 {
                    reverted_files.push(path.to_string());
                    staged_entries.push((
                        path.to_string(),
                        ObjectHash::from_hex(tv.0.clone()),
                        tv.1.clone(),
                    ));
                } else {
                    let base_h = ObjectHash::from_hex(bv.0.clone());
                    let ours_h = ObjectHash::from_hex(ov.0.clone());
                    let theirs_h = ObjectHash::from_hex(tv.0.clone());
                    match three_way_merge_blobs(
                        &store,
                        Some(&base_h),
                        Some(&ours_h),
                        Some(&theirs_h),
                        "HEAD",
                        &theirs_label,
                    )? {
                        BlobMergeOutcome::Merged(merged_h) => {
                            reverted_files.push(path.to_string());
                            staged_entries.push((path.to_string(), merged_h, ov.1.clone()));
                        }
                        BlobMergeOutcome::Conflict { .. } => {
                            conflicts.push(path.to_string());
                        }
                    }
                }
            }
            (None, Some(ov), Some(tv)) => {
                if ov.0 == tv.0 {
                    staged_entries.push((
                        path.to_string(),
                        ObjectHash::from_hex(ov.0.clone()),
                        ov.1.clone(),
                    ));
                } else {
                    let ours_h = ObjectHash::from_hex(ov.0.clone());
                    let theirs_h = ObjectHash::from_hex(tv.0.clone());
                    match three_way_merge_blobs(
                        &store,
                        None,
                        Some(&ours_h),
                        Some(&theirs_h),
                        "HEAD",
                        &theirs_label,
                    )? {
                        BlobMergeOutcome::Merged(merged_h) => {
                            reverted_files.push(path.to_string());
                            staged_entries.push((path.to_string(), merged_h, ov.1.clone()));
                        }
                        BlobMergeOutcome::Conflict { .. } => {
                            conflicts.push(path.to_string());
                        }
                    }
                }
            }
            // File was added by `commit` (not in parent); revert deletes it if HEAD kept it unchanged.
            (Some(bv), Some(ov), None) => {
                if ov.0 == bv.0 {
                    reverted_files.push(path.to_string());
                } else {
                    conflicts.push(path.to_string());
                }
            }
            // File was deleted after `commit` (absent in HEAD), still existed in both commit & parent.
            (Some(bv), None, Some(tv)) => {
                if tv.0 != bv.0 {
                    conflicts.push(path.to_string());
                }
            }
            (Some(_), None, None) | (None, None, None) => {}
            (None, Some(ov), None) => {
                staged_entries.push((
                    path.to_string(),
                    ObjectHash::from_hex(ov.0.clone()),
                    ov.1.clone(),
                ));
            }
            // File was deleted in `commit` (present in parent, absent in commit and HEAD) -> restore.
            (None, None, Some(tv)) => {
                reverted_files.push(path.to_string());
                staged_entries.push((
                    path.to_string(),
                    ObjectHash::from_hex(tv.0.clone()),
                    tv.1.clone(),
                ));
            }
        }
    }

    if !conflicts.is_empty() {
        let paths: Vec<std::path::PathBuf> = conflicts.iter().map(|p| repo_root.join(p)).collect();
        return Err(LitError::general(format!(
            "Revert conflict in {}: subsequent changes overlap with the commit being reverted. \
             HEAD and the working tree were left unchanged.",
            conflicts.join(", ")
        ))
        .with_details(ErrorDetails::paths(&repo_root, paths)));
    }

    // Read before anything replaces the index, so the restore below knows
    // which files to remove.
    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(&repo_root, "this revert", &mut warnings);

    let tree_hash = build_tree_from_file_entries(&store, &staged_entries)?;

    let author = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "Unknown".to_string());

    let revert_commit = Commit::new(
        tree_hash.clone(),
        vec![ObjectHash::from_hex(head_hash)],
        author,
        format!("Revert \"{}\"", commit.message),
        crate::config::active().agent.default_metadata.clone(),
    );

    let revert_hash = store.write(&Object::Commit(revert_commit))?;

    // Move whatever HEAD is on. Detached, this used to write onto `main`.
    crate::core::refs::advance_current_ref(&repo_root, revert_hash.as_str())?;

    // Put the result on disk. See the note in `cherry_pick`: this wrote a
    // tree, a commit and a ref and then stopped, so the files the revert
    // undid still held the reverted content and `status` showed every one of
    // them as staged in the opposite direction.
    crate::core::worktree::restore_to_tree(&repo_root, &store, &tree_hash, &prev_tracked)?;

    Ok(RevertResponse {
        warnings,
        reverted_commit: short_revert.to_string(),
        new_commit: revert_hash.short(),
        files_changed: reverted_files.len(),
        message: format!(
            "Reverted commit {} in {}",
            short_revert,
            revert_hash.short()
        ),
    })
}

/// The blobs of a tree, keyed by full path.
///
/// This was a non-recursive walk keyed on `entry.name`, so every file in a
/// subdirectory was missing from the map and therefore from the tree this
/// command wrote. It now delegates to the single recursion in
/// `core::diff::collect_tree_blobs`; see the note there.
fn load_tree_files(
    store: &ObjectStore,
    tree_hash: &ObjectHash,
) -> Result<std::collections::HashMap<String, (String, String)>, String> {
    crate::core::diff::tree_files_by_path(store, tree_hash)
}
