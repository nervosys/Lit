use crate::core::merge::{
    build_tree_from_file_entries, FileMergeResult, FileMergeStatus, MergeStrategy,
};
use crate::core::{find_repo_root, Commit, Object, ObjectHash};
use crate::response::ResolveResponse;
use crate::storage::{Index, ObjectStore};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::str::FromStr;

/// Resolve merge or rebase conflicts programmatically.
///
/// Modes:
///   - `ironvcs resolve <file> --strategy=ours` — take our version (HEAD / new base in rebase)
///   - `ironvcs resolve <file> --strategy=theirs` — take their version (merged branch / replayed commit)
///   - `ironvcs resolve --all --strategy=ours` — resolve all with strategy
///   - `ironvcs resolve --continue` — finalize the merge or resume the paused rebase once no conflict remains
pub fn execute(
    file: Option<String>,
    strategy: Option<String>,
    all: bool,
    finish: bool,
) -> Result<ResolveResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    let merge_dir = crate::core::layout::metadata_dir(&repo_root).join("merge");
    if merge_dir.exists() {
        return resolve_merge(&repo_root, &store, &merge_dir, file, strategy, all, finish);
    }

    if crate::commands::rebase::has_paused_conflict(&repo_root) {
        return resolve_rebase(&repo_root, &store, file, strategy, all, finish);
    }

    Err("No merge in progress (and no paused rebase). Nothing to resolve.".into())
}

fn resolve_merge(
    repo_root: &Path,
    store: &ObjectStore,
    merge_dir: &Path,
    file: Option<String>,
    strategy: Option<String>,
    all: bool,
    finish: bool,
) -> Result<ResolveResponse, crate::errors::LitError> {
    if finish {
        return finalize_merge(repo_root, store);
    }

    let strategy = match &strategy {
        Some(s) => MergeStrategy::from_str(s)?,
        None => return Err("--strategy is required for resolve (ours or theirs)".into()),
    };

    // Read conflict state
    let conflicts_path = merge_dir.join("conflicts.json");
    let conflicts_data = fs::read_to_string(&conflicts_path)
        .map_err(|e| format!("Failed to read conflict state: {}", e))?;
    let file_results: Vec<FileMergeResult> = serde_json::from_str(&conflicts_data)
        .map_err(|e| format!("Failed to parse conflict state: {}", e))?;

    let merge_head_str = fs::read_to_string(merge_dir.join("MERGE_HEAD"))
        .map_err(|e| format!("Failed to read MERGE_HEAD: {}", e))?
        .trim()
        .to_string();
    let merge_head = ObjectHash::from_hex(merge_head_str);

    let head_hash_str = crate::core::read_head(repo_root)?;
    let head_hash = ObjectHash::from_hex(head_hash_str);

    let ours_map = commit_files_with_modes(store, &head_hash)?;
    let theirs_map = commit_files_with_modes(store, &merge_head)?;

    let mut index = Index::load(repo_root)?;
    let resolved_files = apply_resolution_strategy(
        repo_root,
        store,
        &mut index,
        &file_results,
        &ours_map,
        &theirs_map,
        file.as_deref(),
        strategy,
        all,
    )?;

    if resolved_files.is_empty() {
        return Err(if let Some(f) = &file {
            format!("No conflict found for file '{}'", f).into()
        } else {
            "No conflicts to resolve".into()
        });
    }

    index.save(repo_root)?;

    let remaining: Vec<&FileMergeResult> = file_results
        .iter()
        .filter(|r| r.status == FileMergeStatus::Conflict && !resolved_files.contains(&r.path))
        .collect();

    if remaining.is_empty() {
        crate::commands::transaction::record_path_before_delete(repo_root, &conflicts_path)?;
        let _ = fs::remove_file(&conflicts_path);
        Ok(ResolveResponse {
            warnings: Vec::new(),
            resolved_files,
            remaining_conflicts: 0,
            merge_complete: false,
            message: format!(
                "All conflicts resolved. Run '{} resolve --continue' to finalize the merge.",
                crate::progname::get()
            ),
        })
    } else {
        let updated_data = serde_json::to_string_pretty(&remaining)
            .map_err(|e| format!("Failed to serialize: {}", e))?;
        crate::commands::transaction::record_path_before_write(repo_root, &conflicts_path)?;
        fs::write(&conflicts_path, updated_data)
            .map_err(|e| format!("Failed to update conflict state: {}", e))?;

        Ok(ResolveResponse {
            warnings: Vec::new(),
            resolved_files,
            remaining_conflicts: remaining.len(),
            merge_complete: false,
            message: format!("{} conflict(s) remaining", remaining.len()),
        })
    }
}

fn resolve_rebase(
    repo_root: &Path,
    store: &ObjectStore,
    file: Option<String>,
    strategy: Option<String>,
    all: bool,
    finish: bool,
) -> Result<ResolveResponse, crate::errors::LitError> {
    if finish {
        let resp = crate::commands::rebase::continue_from_resolve(repo_root)?;
        return Ok(ResolveResponse {
            warnings: resp.warnings,
            resolved_files: Vec::new(),
            remaining_conflicts: resp.conflicts.len(),
            merge_complete: !resp.has_conflicts,
            message: resp.message,
        });
    }

    let strategy = match &strategy {
        Some(s) => MergeStrategy::from_str(s)?,
        None => return Err("--strategy is required for resolve (ours or theirs)".into()),
    };

    let mut progress = crate::commands::rebase::load_progress(repo_root)?
        .ok_or_else(|| crate::errors::LitError::general("No rebase in progress"))?;
    let paused = progress
        .paused_conflict
        .as_mut()
        .ok_or_else(|| crate::errors::LitError::general("No conflicts to resolve"))?;

    // During rebase:
    //   `ours`   = `onto_parent` (the new base / current replayed tip)
    //   `theirs` = `commit_hash` (the branch commit being replayed)
    let ours_hash = ObjectHash::from_hex(paused.onto_parent.clone());
    let theirs_hash = ObjectHash::from_hex(paused.commit_hash.clone());
    let ours_map = commit_files_with_modes(store, &ours_hash)?;
    let theirs_map = commit_files_with_modes(store, &theirs_hash)?;

    let mut index = Index::load(repo_root)?;
    let resolved_files = apply_resolution_strategy(
        repo_root,
        store,
        &mut index,
        &paused.conflicts,
        &ours_map,
        &theirs_map,
        file.as_deref(),
        strategy,
        all,
    )?;

    if resolved_files.is_empty() {
        return Err(if let Some(f) = &file {
            format!("No conflict found for file '{}'", f).into()
        } else {
            "No conflicts to resolve".into()
        });
    }

    index.save(repo_root)?;

    paused
        .conflicts
        .retain(|r| !(r.status == FileMergeStatus::Conflict && resolved_files.contains(&r.path)));
    paused.marked_paths.retain(|p| !resolved_files.contains(p));
    for p in &resolved_files {
        paused.placeholder_hashes.remove(p);
    }

    let remaining = paused
        .conflicts
        .iter()
        .filter(|r| r.status == FileMergeStatus::Conflict)
        .count();

    crate::commands::rebase::save_progress(repo_root, &progress)?;

    if remaining == 0 {
        let prog = crate::progname::get();
        Ok(ResolveResponse {
            warnings: Vec::new(),
            resolved_files,
            remaining_conflicts: 0,
            merge_complete: false,
            message: format!(
                "All rebase conflicts resolved. Run '{} rebase --continue' (or '{} resolve --continue') to resume the rebase.",
                prog, prog
            ),
        })
    } else {
        Ok(ResolveResponse {
            warnings: Vec::new(),
            resolved_files,
            remaining_conflicts: remaining,
            merge_complete: false,
            message: format!("{} conflict(s) remaining", remaining),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_resolution_strategy(
    repo_root: &Path,
    store: &ObjectStore,
    index: &mut Index,
    file_results: &[FileMergeResult],
    ours_map: &HashMap<String, (String, String)>,
    theirs_map: &HashMap<String, (String, String)>,
    file: Option<&str>,
    strategy: MergeStrategy,
    all: bool,
) -> Result<Vec<String>, crate::errors::LitError> {
    if strategy == MergeStrategy::Recursive {
        return Err("Cannot use 'recursive' strategy for resolve. Use 'ours' or 'theirs'.".into());
    }

    let mut resolved_files = Vec::new();

    for conflict in file_results
        .iter()
        .filter(|r| r.status == FileMergeStatus::Conflict)
    {
        let should_resolve = all || file == Some(conflict.path.as_str());
        if !should_resolve {
            continue;
        }

        let chosen = match strategy {
            MergeStrategy::Ours => ours_map.get(&conflict.path),
            MergeStrategy::Theirs => theirs_map.get(&conflict.path),
            MergeStrategy::Recursive => unreachable!(),
        };

        let file_path = repo_root.join(&conflict.path);
        match chosen {
            Some((hash_hex, mode)) => {
                let entry = crate::storage::index::IndexEntry {
                    path: conflict.path.clone(),
                    hash: hash_hex.clone(),
                    mode: mode.clone(),
                };
                index.entries.insert(conflict.path.clone(), entry);

                if let Some(parent) = file_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed to create directory: {}", e))?;
                }
                crate::commands::transaction::record_path_before_write(repo_root, &file_path)?;
                let hash = ObjectHash::from_hex(hash_hex.clone());
                store.prepare_file(&hash, &file_path)?.persist(&file_path)?;
                resolved_files.push(conflict.path.clone());
            }
            None => {
                // Modify/delete conflict where the chosen side deleted the file.
                index.entries.remove(&conflict.path);
                if file_path.exists() {
                    crate::commands::transaction::record_path_before_delete(repo_root, &file_path)?;
                    fs::remove_file(&file_path)
                        .map_err(|e| format!("Failed to remove deleted conflict file: {}", e))?;
                }
                resolved_files.push(conflict.path.clone());
            }
        }
    }

    Ok(resolved_files)
}

/// Finalize a merge after all conflicts are resolved
fn finalize_merge(
    repo_root: &Path,
    store: &ObjectStore,
) -> Result<ResolveResponse, crate::errors::LitError> {
    let merge_dir = crate::core::layout::metadata_dir(repo_root).join("merge");

    // Check no remaining conflicts
    let conflicts_path = merge_dir.join("conflicts.json");
    if conflicts_path.exists() {
        let data = fs::read_to_string(&conflicts_path)
            .map_err(|e| format!("Failed to read conflicts: {}", e))?;
        let remaining: Vec<FileMergeResult> = serde_json::from_str(&data).map_err(|e| {
            format!(
                "The merge conflict list at {} cannot be parsed ({}), so whether any \
                 conflicts remain is unknown. Refusing rather than finalizing: \
                 finalizing would commit the merge as resolved without checking.",
                conflicts_path.display(),
                e
            )
        })?;
        let conflict_count = remaining
            .iter()
            .filter(|r| r.status == FileMergeStatus::Conflict)
            .count();
        if conflict_count > 0 {
            return Err(format!(
                "{} unresolved conflict(s) remain. Resolve them first.",
                conflict_count
            )
            .into());
        }
    }

    // Read MERGE_HEAD
    let merge_head_str = fs::read_to_string(merge_dir.join("MERGE_HEAD"))
        .map_err(|e| format!("Failed to read MERGE_HEAD: {}", e))?
        .trim()
        .to_string();
    let merge_head = ObjectHash::from_hex(merge_head_str);

    let head_hash_str = crate::core::read_head(repo_root)?;
    let head_hash = ObjectHash::from_hex(head_hash_str);

    // Build nested tree recursively from current index
    let index = Index::load(repo_root)?;
    let entries: Vec<(String, ObjectHash, String)> = index
        .sorted_entries()
        .into_iter()
        .map(|e| {
            (
                e.path.clone(),
                ObjectHash::from_hex(e.hash.clone()),
                e.mode.clone(),
            )
        })
        .collect();
    let tree_hash = build_tree_from_file_entries(store, &entries)?;

    // Create merge commit
    let author = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "Unknown".to_string());

    let commit = Commit::new(
        tree_hash.clone(),
        vec![head_hash, merge_head],
        author,
        "Merge commit (conflicts resolved)".to_string(),
        crate::config::active().agent.default_metadata.clone(),
    );

    let commit_obj = Object::Commit(commit);
    let commit_hash = store.write(&commit_obj)?;

    // Read before the ref moves, so the restore knows what to remove.
    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(repo_root, "finishing this merge", &mut warnings);

    // Move whatever HEAD is on. Detached, this used to write onto `main`.
    crate::core::refs::advance_current_ref(repo_root, commit_hash.as_str())?;

    // And put the committed tree on disk.
    crate::core::worktree::restore_to_tree(repo_root, store, &tree_hash, &prev_tracked)?;

    // Clean up merge state
    let _ = crate::commands::transaction::record_path_before_delete(
        repo_root,
        &merge_dir.join("conflicts.json"),
    );
    let _ = crate::commands::transaction::record_path_before_delete(
        repo_root,
        &merge_dir.join("MERGE_HEAD"),
    );
    let _ = fs::remove_dir_all(&merge_dir);

    Ok(ResolveResponse {
        warnings,
        resolved_files: vec![],
        remaining_conflicts: 0,
        merge_complete: true,
        message: format!("Merge complete: {}", commit_hash.short()),
    })
}

fn commit_files_with_modes(
    store: &ObjectStore,
    commit_hash: &ObjectHash,
) -> Result<HashMap<String, (String, String)>, crate::errors::LitError> {
    let commit = match store.read(commit_hash)? {
        Object::Commit(c) => c,
        _ => return Err(format!("Expected commit object for {}", commit_hash).into()),
    };
    Ok(crate::core::diff::tree_files_by_path(store, &commit.tree)?)
}
