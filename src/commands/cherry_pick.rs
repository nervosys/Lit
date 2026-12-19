use crate::core::merge::{build_tree_from_file_entries, three_way_merge_blobs, BlobMergeOutcome};
use crate::core::{find_repo_root, read_head, Commit, Object, ObjectHash};
use crate::errors::{ErrorDetails, LitError};
use crate::response::CherryPickResponse;
use crate::storage::ObjectStore;
use std::collections::BTreeSet;

pub fn execute(target: String) -> Result<CherryPickResponse, LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    // Resolve target to commit
    let commit_hash = resolve_rev(&repo_root, &target)?;
    let hash_obj = ObjectHash::from_hex(commit_hash.clone());

    let commit = match store.read(&hash_obj)? {
        Object::Commit(c) => c,
        _ => return Err(format!("'{}' is not a commit", target).into()),
    };

    // Get parent tree of the commit being cherry-picked
    let parent_hash = commit
        .parents
        .first()
        .ok_or("Cannot cherry-pick a root commit")?;
    let parent_commit = match store.read(parent_hash)? {
        Object::Commit(c) => c,
        _ => return Err("Parent is not a commit".into()),
    };

    // Get current HEAD
    let head_hash_str = read_head(&repo_root)?;
    let head_hash = ObjectHash::from_hex(head_hash_str.clone());
    let head_commit = match store.read(&head_hash)? {
        Object::Commit(c) => c,
        _ => return Err("HEAD is not a commit".into()),
    };

    // Apply the diff (parent -> commit) onto HEAD via 3-way blob merge.
    let parent_files = load_tree_files(&store, &parent_commit.tree)?;
    let commit_files = load_tree_files(&store, &commit.tree)?;
    let head_files = load_tree_files(&store, &head_commit.tree)?;

    let mut all_paths: BTreeSet<&str> = BTreeSet::new();
    for p in parent_files
        .keys()
        .chain(head_files.keys())
        .chain(commit_files.keys())
    {
        all_paths.insert(p.as_str());
    }

    let short_pick = &commit_hash[..16.min(commit_hash.len())];
    let mut staged_entries: Vec<(String, ObjectHash, String)> = Vec::new();
    let mut changed_files: Vec<String> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();

    for path in all_paths {
        match (
            parent_files.get(path),
            head_files.get(path),
            commit_files.get(path),
        ) {
            (Some(bv), Some(ov), Some(tv)) => {
                if bv.0 == tv.0 || ov.0 == tv.0 {
                    staged_entries.push((
                        path.to_string(),
                        ObjectHash::from_hex(ov.0.clone()),
                        ov.1.clone(),
                    ));
                } else if ov.0 == bv.0 {
                    changed_files.push(path.to_string());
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
                        short_pick,
                    )? {
                        BlobMergeOutcome::Merged(merged_h) => {
                            changed_files.push(path.to_string());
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
                        short_pick,
                    )? {
                        BlobMergeOutcome::Merged(merged_h) => {
                            changed_files.push(path.to_string());
                            staged_entries.push((path.to_string(), merged_h, ov.1.clone()));
                        }
                        BlobMergeOutcome::Conflict { .. } => {
                            conflicts.push(path.to_string());
                        }
                    }
                }
            }
            (Some(bv), Some(ov), None) => {
                if ov.0 == bv.0 {
                    changed_files.push(path.to_string());
                } else {
                    conflicts.push(path.to_string());
                }
            }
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
            (None, None, Some(tv)) => {
                changed_files.push(path.to_string());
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
            "Cherry-pick conflict in {}: overlapping edits cannot be merged automatically. \
             HEAD and the working tree were left unchanged.",
            conflicts.join(", ")
        ))
        .with_details(ErrorDetails::paths(&repo_root, paths)));
    }

    // Read before anything replaces the index, so the restore below knows
    // which files to remove.
    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(&repo_root, "this cherry-pick", &mut warnings);

    let tree_hash = build_tree_from_file_entries(&store, &staged_entries)?;

    let author = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "Unknown".to_string());

    let new_commit = Commit::rewriting(
        &commit,
        tree_hash.clone(),
        vec![ObjectHash::from_hex(head_hash_str)],
        author,
        commit.message.clone(),
    );

    let new_hash = store.write(&Object::Commit(new_commit))?;

    // Move whatever HEAD is on. Detached, this used to write onto `main`.
    crate::core::refs::advance_current_ref(&repo_root, new_hash.as_str())?;

    // Put the result on disk.
    //
    // This command wrote a tree, a commit and a ref and then stopped, so the
    // working tree and the index still held the pre-cherry-pick content while
    // HEAD held the new commit. `status` reported every picked file as staged
    // in the opposite direction, and committing again would have undone the
    // pick. Meanwhile the response said `files_changed: N`, which named files
    // that had not changed anywhere a caller could see.
    //
    // `test_cherry_pick_commit` has always asserted the picked file exists on
    // disk afterwards, and it passed only because `checkout` used to leave the
    // other branch's files behind -- so the file it found was one the
    // earlier checkout failed to remove, not one this command wrote. Fixing
    // `checkout` is what made this visible.
    crate::core::worktree::restore_to_tree(&repo_root, &store, &tree_hash, &prev_tracked)?;

    Ok(CherryPickResponse {
        warnings,
        source_commit: short_pick.to_string(),
        new_commit: new_hash.short(),
        files_changed: changed_files.len(),
        message: format!("Cherry-picked {} as {}", short_pick, new_hash.short()),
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

/// Resolve a revision to a commit hash.
///
/// Was a byte-identical private copy of `reset::execute_resolve`, which was
/// public the whole time. Both carried the same parser defects; see
/// `core::revision`.
fn resolve_rev(
    repo_root: &std::path::Path,
    target: &str,
) -> Result<String, crate::errors::LitError> {
    crate::core::revision::resolve(repo_root, target)
}
