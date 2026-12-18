use crate::core::merge::{
    build_tree_from_file_entries, has_conflict_markers, three_way_merge_blobs, BlobMergeOutcome,
    ConflictRegion, FileMergeResult, FileMergeStatus,
};
use crate::core::{
    find_repo_root, get_current_branch, read_head, write_ref, Commit, Object, ObjectHash,
};
use crate::errors::{ErrorDetails, LitError};
use crate::response::{FileMergeInfo, RebaseResponse};
use crate::storage::{Index, ObjectStore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Rebase todo entry for interactive and conflict-resumable rebase.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebaseTodoEntry {
    pub action: String,
    pub hash: String,
    pub short_hash: String,
    pub message: String,
}

/// Persistent execution state for an in-progress or paused rebase.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebaseProgress {
    /// Current tip commit hash onto which the next todo entry is replayed.
    pub current_head: String,
    /// Index into `todo.json` of the next entry to replay (or the entry
    /// currently paused on a conflict if `paused_conflict` is `Some`).
    pub next_index: usize,
    /// Number of commits already replayed in this rebase session.
    pub replayed: usize,
    /// Present only when paused waiting for conflict resolution on `todo[next_index]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_conflict: Option<RebaseConflictState>,
}

/// Persistent conflict context while a rebase is paused on a single commit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebaseConflictState {
    /// Original commit hash being replayed (`theirs`).
    pub commit_hash: String,
    /// Commit message to record when finalizing this replayed commit
    /// (preserves `reword` edits from interactive `todo.json`).
    pub message: String,
    /// Action from `todo.json` (`pick` or `reword`).
    pub action: String,
    /// New parent commit hash being replayed onto (`ours`).
    pub onto_parent: String,
    /// Original parent commit hash of `commit_hash` (`base`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_parent: Option<String>,
    /// Per-file merge results (unresolved conflicts carry `FileMergeStatus::Conflict`).
    pub conflicts: Vec<FileMergeResult>,
    /// Paths where UTF-8 conflict markers (`<<<<<<<` / `=======` / `>>>>>>>`)
    /// were written to the working tree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marked_paths: Vec<String>,
    /// Placeholder blob hashes staged in the index for non-marked conflicts
    /// (binary/model/delete-modify) so `add .` never clears an untouched conflict.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub placeholder_hashes: HashMap<String, String>,
}

pub fn execute(
    base: Option<String>,
    interactive: bool,
    onto: Option<String>,
    abort: bool,
    cont: bool,
) -> Result<RebaseResponse, LitError> {
    let repo_root = find_repo_root()?;

    if abort {
        return rebase_abort(&repo_root);
    }

    if cont {
        return rebase_continue(&repo_root);
    }

    // Everything past this point needs a base; --abort and --continue above
    // do not, which is why it is optional.
    let base = base.ok_or_else(|| {
        LitError::general("rebase needs a base: the branch or commit to rebase onto")
    })?;

    // Guard against clobbering an active rebase or merge conflict session.
    if rebase_dir(&repo_root).exists() {
        return Err(LitError::general("A rebase is already in progress"));
    }
    let merge_dir = crate::core::layout::metadata_dir(&repo_root).join("merge");
    if merge_dir.join("conflicts.json").exists() || merge_dir.join("MERGE_HEAD").exists() {
        return Err(LitError::general(
            "a merge is already in progress and is waiting on conflicts",
        ));
    }

    if interactive {
        return rebase_interactive(&repo_root, &base);
    }

    rebase_noninteractive(&repo_root, &base, onto)
}

/// Whether `repo_root` currently has a rebase paused on unresolved (or freshly
/// resolved, awaiting `--continue`) conflicts.
pub fn has_paused_conflict(repo_root: &Path) -> bool {
    load_progress(repo_root)
        .ok()
        .flatten()
        .is_some_and(|p| p.paused_conflict.is_some())
}

/// Load `<metadata_dir>/rebase/state.json` if present.
pub fn load_progress(repo_root: &Path) -> Result<Option<RebaseProgress>, LitError> {
    let path = rebase_dir(repo_root).join("state.json");
    if !path.exists() {
        return Ok(None);
    }
    let raw =
        fs::read_to_string(&path).map_err(|e| format!("Failed to read rebase state: {}", e))?;
    let progress: RebaseProgress =
        serde_json::from_str(&raw).map_err(|e| format!("Failed to read rebase state: {}", e))?;
    Ok(Some(progress))
}

/// Persist `<metadata_dir>/rebase/state.json`.
pub fn save_progress(repo_root: &Path, progress: &RebaseProgress) -> Result<(), LitError> {
    let path = rebase_dir(repo_root).join("state.json");
    let json = serde_json::to_string_pretty(progress)
        .map_err(|e| format!("Failed to save rebase state: {}", e))?;
    crate::commands::transaction::record_path_before_write(repo_root, &path)?;
    fs::write(&path, json).map_err(|e| format!("Failed to save rebase state: {}", e))?;
    Ok(())
}

/// Called by `ironvcs resolve --continue` when a paused rebase (rather than a
/// merge) is active.
pub fn continue_from_resolve(repo_root: &Path) -> Result<RebaseResponse, LitError> {
    rebase_continue(repo_root)
}

/// Called by `ironvcs add` after staging files.
///
/// If a rebase is paused on conflicts, clears any conflicted path whose staged
/// working-tree content has been manually resolved:
/// - For text conflicts where conflict markers were written, clears the path
///   only once all `<<<<<<<` / `=======` / `>>>>>>>` markers have been removed.
/// - For non-marked conflicts (binary/model/delete-modify), clears the path
///   only when explicitly named or when its newly staged blob hash differs from
///   the initial placeholder (preventing `add .` from clearing untouched files).
pub fn mark_paths_resolved_by_add(
    repo_root: &Path,
    staged: &[(String, String, bool)],
) -> Result<(), LitError> {
    let Some(mut progress) = load_progress(repo_root)? else {
        return Ok(());
    };
    let Some(ref mut paused) = progress.paused_conflict else {
        return Ok(());
    };

    let mut changed = false;
    for (rel_path, new_hash, explicit) in staged {
        let Some(pos) = paused
            .conflicts
            .iter()
            .position(|c| c.status == FileMergeStatus::Conflict && c.path == *rel_path)
        else {
            continue;
        };

        let is_marked = paused.marked_paths.iter().any(|p| p == rel_path);
        let cleared = if is_marked {
            match fs::read(repo_root.join(rel_path)) {
                Ok(bytes) => !has_conflict_markers(&bytes),
                Err(_) => false,
            }
        } else {
            let differs_from_placeholder = paused
                .placeholder_hashes
                .get(rel_path)
                .map(|old| old != new_hash)
                .unwrap_or(true);
            *explicit || differs_from_placeholder
        };

        if cleared {
            paused.conflicts.remove(pos);
            paused.marked_paths.retain(|p| p != rel_path);
            paused.placeholder_hashes.remove(rel_path);
            changed = true;
        }
    }

    if changed {
        save_progress(repo_root, &progress)?;
    }
    Ok(())
}

fn rebase_noninteractive(
    repo_root: &Path,
    base: &str,
    onto: Option<String>,
) -> Result<RebaseResponse, LitError> {
    let store = ObjectStore::new(repo_root);

    let base_hash = resolve_rev(repo_root, base)?;
    let head_hash = read_head(repo_root)?;
    let current_branch = get_current_branch(repo_root)?;

    let onto_hash = match &onto {
        Some(o) => resolve_rev(repo_root, o)?,
        None => base_hash.clone(),
    };

    // Replay only what is unique to this branch. Walking back to the
    // upstream tip instead duplicated the entire shared history; see
    // `collect_commits_since`.
    let stop = fork_point(&store, &head_hash, &base_hash)?;
    let commits_to_replay = collect_commits_since(&store, &head_hash, &stop)?;

    if commits_to_replay.is_empty() {
        return Ok(RebaseResponse {
            warnings: Vec::new(),
            rebased_commits: 0,
            onto: short_hash(&onto_hash),
            branch: current_branch,
            message: "Already up to date, nothing to rebase".to_string(),
            todo: None,
            has_conflicts: false,
            conflicts: Vec::new(),
            paused_commit: None,
        });
    }

    let todo: Vec<RebaseTodoEntry> = commits_to_replay
        .iter()
        .rev()
        .map(|(hash, commit)| RebaseTodoEntry {
            action: "pick".to_string(),
            hash: hash.clone(),
            short_hash: short_hash(hash),
            message: commit.message.clone(),
        })
        .collect();

    save_rebase_state(repo_root, &current_branch, &head_hash, &onto_hash)?;
    write_todo(repo_root, &todo)?;
    let progress = RebaseProgress {
        current_head: onto_hash.clone(),
        next_index: 0,
        replayed: 0,
        paused_conflict: None,
    };
    save_progress(repo_root, &progress)?;

    replay_todo_from(
        repo_root,
        &store,
        current_branch,
        onto_hash,
        &todo,
        progress,
    )
}

fn rebase_interactive(repo_root: &Path, base: &str) -> Result<RebaseResponse, LitError> {
    let store = ObjectStore::new(repo_root);

    let base_hash = resolve_rev(repo_root, base)?;
    let head_hash = read_head(repo_root)?;
    let current_branch = get_current_branch(repo_root)?;

    let stop = fork_point(&store, &head_hash, &base_hash)?;
    let commits = collect_commits_since(&store, &head_hash, &stop)?;

    if commits.is_empty() {
        return Ok(RebaseResponse {
            warnings: Vec::new(),
            rebased_commits: 0,
            onto: short_hash(&base_hash),
            branch: current_branch,
            message: "Nothing to rebase".to_string(),
            todo: None,
            has_conflicts: false,
            conflicts: Vec::new(),
            paused_commit: None,
        });
    }

    // Build interactive todo list (reversed so oldest first)
    let todo: Vec<RebaseTodoEntry> = commits
        .iter()
        .rev()
        .map(|(hash, commit)| RebaseTodoEntry {
            action: "pick".to_string(),
            hash: hash.clone(),
            short_hash: short_hash(hash),
            message: commit.message.clone(),
        })
        .collect();

    // Save the todo to disk for the agent to modify and then `--continue`
    save_rebase_state(repo_root, &current_branch, &head_hash, &base_hash)?;
    write_todo(repo_root, &todo)?;
    let progress = RebaseProgress {
        current_head: base_hash.clone(),
        next_index: 0,
        replayed: 0,
        paused_conflict: None,
    };
    save_progress(repo_root, &progress)?;

    Ok(RebaseResponse {
        warnings: Vec::new(),
        rebased_commits: 0,
        onto: short_hash(&base_hash),
        branch: current_branch,
        message: format!(
            "Interactive rebase started with {} commit(s). Edit <metadata dir>/rebase/todo.json \
             and run `{} rebase --continue`",
            todo.len(),
            crate::progname::get()
        ),
        todo: Some(serde_json::to_value(&todo).unwrap_or_default()),
        has_conflicts: false,
        conflicts: Vec::new(),
        paused_commit: None,
    })
}

fn rebase_continue(repo_root: &Path) -> Result<RebaseResponse, LitError> {
    let dir = rebase_dir(repo_root);
    if !dir.exists() {
        return Err("No rebase in progress".into());
    }

    let store = ObjectStore::new(repo_root);

    let branch = fs::read_to_string(dir.join("branch"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let onto_hash = fs::read_to_string(dir.join("onto"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let todo_path = dir.join("todo.json");
    let todo_json =
        fs::read_to_string(&todo_path).map_err(|e| format!("Failed to read rebase todo: {}", e))?;
    let todo: Vec<RebaseTodoEntry> = serde_json::from_str(&todo_json)
        .map_err(|e| format!("Failed to parse rebase todo: {}", e))?;

    let mut progress = match load_progress(repo_root)? {
        Some(p) => p,
        None => RebaseProgress {
            current_head: onto_hash.clone(),
            next_index: 0,
            replayed: 0,
            paused_conflict: None,
        },
    };

    // If paused on conflicts, finalize the resolved commit from the index before
    // resuming the rest of `todo`.
    if let Some(paused) = progress.paused_conflict.clone() {
        let unresolved: Vec<String> = paused
            .conflicts
            .iter()
            .filter(|c| c.status == FileMergeStatus::Conflict)
            .map(|c| c.path.clone())
            .collect();

        if !unresolved.is_empty() {
            let paths: Vec<PathBuf> = unresolved.iter().map(|p| repo_root.join(p)).collect();
            return Err(LitError::general(format!(
                "rebase conflict on {}: {} unresolved conflict(s) remain. Resolve them before \
                 running `rebase --continue`.",
                unresolved.join(", "),
                unresolved.len()
            ))
            .with_details(ErrorDetails::paths(repo_root, paths)));
        }

        let orig_hash = ObjectHash::from_hex(paused.commit_hash.clone());
        let orig_commit = match store.read(&orig_hash)? {
            Object::Commit(c) => c,
            _ => return Err(format!("'{}' is not a commit", paused.commit_hash).into()),
        };

        // Build the resolved commit tree recursively from the current index.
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
        let resolved_tree = build_tree_from_file_entries(&store, &entries)?;

        let parent_obj = ObjectHash::from_hex(paused.onto_parent.clone());
        let new_commit = Commit::rewriting(
            &orig_commit,
            resolved_tree,
            vec![parent_obj],
            orig_commit.author.clone(),
            paused.message,
        );
        let new_hash = store.write(&Object::Commit(new_commit))?;

        progress.current_head = new_hash.to_string();
        progress.replayed += 1;
        progress.next_index += 1;
        progress.paused_conflict = None;
        save_progress(repo_root, &progress)?;
    }

    replay_todo_from(repo_root, &store, branch, onto_hash, &todo, progress)
}

/// Shared replay loop for both non-interactive and interactive rebases.
///
/// Replays `todo[progress.next_index..]` one commit at a time onto
/// `progress.current_head`. If any commit conflicts, stages the partial merge,
/// writes conflict markers for UTF-8 text conflicts, persists `state.json`, and
/// returns `Ok(RebaseResponse { has_conflicts: true, ... })` without moving the
/// branch ref. Once all entries finish, updates `heads/<branch>`, restores the
/// working tree and index, and removes `<metadata_dir>/rebase/`.
fn replay_todo_from(
    repo_root: &Path,
    store: &ObjectStore,
    branch: String,
    onto_hash: String,
    todo: &[RebaseTodoEntry],
    mut progress: RebaseProgress,
) -> Result<RebaseResponse, LitError> {
    // Validate remaining todo actions before doing any replay work.
    for entry in todo.iter().skip(progress.next_index) {
        match entry.action.as_str() {
            "pick" | "p" | "drop" | "d" | "reword" | "r" => {}
            other => return Err(format!("Unknown rebase action: '{}'", other).into()),
        }
    }

    while progress.next_index < todo.len() {
        let entry = &todo[progress.next_index];
        match entry.action.as_str() {
            "drop" | "d" => {
                progress.next_index += 1;
                continue;
            }
            "pick" | "p" | "reword" | "r" => {
                let hash = ObjectHash::from_hex(entry.hash.clone());
                let commit = match store.read(&hash)? {
                    Object::Commit(c) => c,
                    _ => return Err(format!("'{}' is not a commit", entry.hash).into()),
                };

                let parent_obj = ObjectHash::from_hex(progress.current_head.clone());
                let message = match entry.action.as_str() {
                    "reword" | "r" => entry.message.clone(),
                    _ => commit.message.clone(),
                };

                match apply_commit_onto(store, &commit, &entry.short_hash, &parent_obj)? {
                    ApplyCommitOutcome::Clean(new_tree) => {
                        let new_commit = Commit::rewriting(
                            &commit,
                            new_tree,
                            vec![parent_obj],
                            commit.author.clone(),
                            message,
                        );
                        let new_hash = store.write(&Object::Commit(new_commit))?;
                        progress.current_head = new_hash.to_string();
                        progress.replayed += 1;
                        progress.next_index += 1;
                    }
                    ApplyCommitOutcome::Conflict {
                        staged_tree,
                        file_results,
                        marked_files,
                        placeholder_hashes,
                    } => {
                        let mut warnings: Vec<String> = Vec::new();
                        let prev_tracked = crate::core::worktree::tracked_paths(
                            repo_root,
                            "this rebase",
                            &mut warnings,
                        );
                        crate::core::worktree::restore_to_tree(
                            repo_root,
                            store,
                            &staged_tree,
                            &prev_tracked,
                        )?;

                        let mut marked_paths = Vec::new();
                        for (rel_path, marked_text) in &marked_files {
                            let full = repo_root.join(rel_path);
                            if let Some(parent) = full.parent() {
                                fs::create_dir_all(parent).map_err(|e| {
                                    format!(
                                        "Failed to create directory {}: {}",
                                        parent.display(),
                                        e
                                    )
                                })?;
                            }
                            crate::commands::transaction::record_path_before_write(
                                repo_root, &full,
                            )?;
                            fs::write(&full, marked_text.as_bytes()).map_err(|e| {
                                format!("Failed to write conflict markers to {}: {}", rel_path, e)
                            })?;
                            marked_paths.push(rel_path.clone());
                        }

                        let conflict_infos: Vec<FileMergeInfo> = file_results
                            .iter()
                            .filter(|r| r.status == FileMergeStatus::Conflict)
                            .map(|r| FileMergeInfo {
                                path: r.path.clone(),
                                status: format!("{:?}", r.status).to_lowercase(),
                                conflict_count: r.conflicts.len(),
                            })
                            .collect();
                        let conflict_count = conflict_infos.len();

                        progress.paused_conflict = Some(RebaseConflictState {
                            commit_hash: entry.hash.clone(),
                            message: message.clone(),
                            action: entry.action.clone(),
                            onto_parent: progress.current_head.clone(),
                            orig_parent: commit.parents.first().map(|p| p.to_string()),
                            conflicts: file_results,
                            marked_paths,
                            placeholder_hashes,
                        });
                        save_progress(repo_root, &progress)?;

                        let subject: String = message
                            .lines()
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(60)
                            .collect();
                        let prog = crate::progname::get();
                        return Ok(RebaseResponse {
                            warnings,
                            rebased_commits: progress.replayed,
                            onto: short_hash(&onto_hash),
                            branch,
                            message: format!(
                                "CONFLICT: Rebase paused at {} ({}) with {} conflicting file(s). \
                                 Resolve with `{} resolve <file> --strategy=ours|theirs` (or edit \
                                 and `{} add <file>`), then run `{} rebase --continue` or \
                                 `{} rebase --abort`.",
                                entry.short_hash, subject, conflict_count, prog, prog, prog, prog
                            ),
                            todo: None,
                            has_conflicts: true,
                            conflicts: conflict_infos,
                            paused_commit: Some(entry.short_hash.clone()),
                        });
                    }
                }
            }
            other => return Err(format!("Unknown rebase action: '{}'", other).into()),
        }
    }

    // All entries finished cleanly — move the branch ref and restore the worktree.
    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(repo_root, "this rebase", &mut warnings);

    write_ref(
        repo_root,
        &format!("heads/{}", branch),
        &progress.current_head,
    )?;

    let final_commit = ObjectHash::from_hex(progress.current_head.clone());
    crate::core::worktree::restore_to_commit(repo_root, store, &final_commit, &prev_tracked)?;

    cleanup_rebase_state(repo_root)?;

    let onto_short = short_hash(&onto_hash);
    Ok(RebaseResponse {
        warnings,
        rebased_commits: progress.replayed,
        onto: onto_short.clone(),
        branch,
        message: format!(
            "Successfully rebased {} commit(s) onto {}",
            progress.replayed, onto_short
        ),
        todo: None,
        has_conflicts: false,
        conflicts: Vec::new(),
        paused_commit: None,
    })
}

fn rebase_abort(repo_root: &Path) -> Result<RebaseResponse, LitError> {
    let dir = rebase_dir(repo_root);
    if !dir.exists() {
        return Err("No rebase in progress".into());
    }

    let branch = fs::read_to_string(dir.join("branch"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let orig_head = fs::read_to_string(dir.join("orig_head"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(repo_root, "this rebase abort", &mut warnings);

    // Restore original HEAD
    write_ref(repo_root, &format!("heads/{}", branch), &orig_head)?;

    // Restore working tree and index to original commit, removing any files
    // staged by partially replayed commits.
    let store = ObjectStore::new(repo_root);
    let orig = ObjectHash::from_hex(orig_head.clone());
    crate::core::worktree::restore_to_commit(repo_root, &store, &orig, &prev_tracked)?;

    cleanup_rebase_state(repo_root)?;

    Ok(RebaseResponse {
        warnings,
        rebased_commits: 0,
        onto: String::new(),
        branch,
        message: "Rebase aborted, HEAD restored to original position".to_string(),
        todo: None,
        has_conflicts: false,
        conflicts: Vec::new(),
        paused_commit: None,
    })
}

/// The commits unique to `head`, walking back to but not including `stop`.
///
/// `stop` must be an ancestor of `head` -- in practice the merge base, which
/// [`fork_point`] computes. Reaching the root without finding `stop` is an
/// error rather than replaying the whole history.
fn collect_commits_since(
    store: &ObjectStore,
    head: &str,
    stop: &str,
) -> Result<Vec<(String, Commit)>, String> {
    let mut commits = Vec::new();
    let mut current = head.to_string();

    loop {
        if current == stop {
            return Ok(commits);
        }

        let hash = ObjectHash::from_hex(current.clone());
        let commit = match store.read(&hash)? {
            Object::Commit(c) => c,
            _ => return Err("Not a commit in history".into()),
        };

        let parent = commit.parents.first().map(|p| p.to_string());
        commits.push((current, commit));

        match parent {
            Some(p) => current = p,
            None => {
                return Err(format!(
                    "The rebase stop commit {} is not an ancestor of {}, so the commits to \
                     replay cannot be determined. Refusing rather than replaying the whole \
                     history, which would duplicate every shared commit.",
                    short_hash(stop),
                    short_hash(head)
                ))
            }
        }
    }
}

/// Where `head` and `upstream` diverged.
fn fork_point(store: &ObjectStore, head: &str, upstream: &str) -> Result<String, LitError> {
    let head_hash = ObjectHash::from_hex(head.to_string());
    let upstream_hash = ObjectHash::from_hex(upstream.to_string());
    match crate::core::merge::find_merge_base(store, &head_hash, &upstream_hash)? {
        Some(base) => Ok(base.to_string()),
        None => Err(LitError::general(format!(
            "{} and {} share no common commit, so there is no point to rebase from",
            short_hash(head),
            short_hash(upstream)
        ))),
    }
}

enum ApplyCommitOutcome {
    Clean(ObjectHash),
    Conflict {
        staged_tree: ObjectHash,
        file_results: Vec<FileMergeResult>,
        marked_files: Vec<(String, String)>,
        placeholder_hashes: HashMap<String, String>,
    },
}

/// Apply `commit`'s diff (`orig_parent -> commit`) onto `new_parent` using full
/// 3-way file merging.
///
/// - Non-conflicting paths and cleanly auto-merged non-overlapping UTF-8 text
///   edits are combined directly into the resulting nested tree.
/// - Conflicting paths (overlapping text edits, binary/model divergence,
///   add/add with differing content, modify/delete, delete/modify) return
///   `ApplyCommitOutcome::Conflict` carrying the partial `staged_tree`,
///   structured `FileMergeResult`s, and standard conflict-marked text for UTF-8
///   conflicts so the rebase can pause for `resolve` / `add` + `--continue`.
fn apply_commit_onto(
    store: &ObjectStore,
    commit: &Commit,
    commit_short: &str,
    new_parent: &ObjectHash,
) -> Result<ApplyCommitOutcome, LitError> {
    let parent_commit = match store.read(new_parent)? {
        Object::Commit(c) => c,
        _ => return Err("Parent is not a commit".into()),
    };

    let orig_parent_tree = if let Some(orig_parent) = commit.parents.first() {
        match store.read(orig_parent)? {
            Object::Commit(c) => load_tree_files(store, &c.tree)?,
            _ => HashMap::new(),
        }
    } else {
        HashMap::new()
    };

    let commit_tree_files = load_tree_files(store, &commit.tree)?;
    let new_base_files = load_tree_files(store, &parent_commit.tree)?;

    let mut all_paths: Vec<String> = new_base_files
        .keys()
        .chain(commit_tree_files.keys())
        .chain(orig_parent_tree.keys())
        .cloned()
        .collect();
    all_paths.sort();
    all_paths.dedup();

    let subject: String = commit
        .message
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(48)
        .collect();
    let ours_label = "HEAD (new base)";
    let theirs_label = format!("{} {}", commit_short, subject);

    let mut staged_entries: Vec<(String, ObjectHash, String)> = Vec::new();
    let mut file_results: Vec<FileMergeResult> = Vec::new();
    let mut marked_files: Vec<(String, String)> = Vec::new();
    let mut placeholder_hashes: HashMap<String, String> = HashMap::new();
    let mut has_conflicts = false;

    for path in &all_paths {
        let in_orig = orig_parent_tree.get(path);
        let in_base = new_base_files.get(path); // ours
        let in_commit = commit_tree_files.get(path); // theirs

        match (in_orig, in_base, in_commit) {
            // Present in all three trees.
            (Some(ov), Some(bv), Some(cv)) => {
                if bv.0 == cv.0 || cv.0 == ov.0 {
                    // Identical or untouched by commit -> keep new base version.
                    staged_entries.push((
                        path.clone(),
                        ObjectHash::from_hex(bv.0.clone()),
                        bv.1.clone(),
                    ));
                    file_results.push(FileMergeResult {
                        path: path.clone(),
                        status: FileMergeStatus::Clean,
                        conflicts: Vec::new(),
                    });
                } else if bv.0 == ov.0 {
                    // Untouched by new base -> apply commit's change cleanly.
                    staged_entries.push((
                        path.clone(),
                        ObjectHash::from_hex(cv.0.clone()),
                        cv.1.clone(),
                    ));
                    file_results.push(FileMergeResult {
                        path: path.clone(),
                        status: FileMergeStatus::Clean,
                        conflicts: Vec::new(),
                    });
                } else {
                    // Both modified differently -> 3-way content merge.
                    let base_h = ObjectHash::from_hex(ov.0.clone());
                    let ours_h = ObjectHash::from_hex(bv.0.clone());
                    let theirs_h = ObjectHash::from_hex(cv.0.clone());
                    match three_way_merge_blobs(
                        store,
                        Some(&base_h),
                        Some(&ours_h),
                        Some(&theirs_h),
                        ours_label,
                        &theirs_label,
                    )? {
                        BlobMergeOutcome::Merged(merged_hash) => {
                            staged_entries.push((path.clone(), merged_hash, bv.1.clone()));
                            file_results.push(FileMergeResult {
                                path: path.clone(),
                                status: FileMergeStatus::AutoResolved,
                                conflicts: Vec::new(),
                            });
                        }
                        BlobMergeOutcome::Conflict {
                            conflicts,
                            marked_text,
                        } => {
                            has_conflicts = true;
                            staged_entries.push((path.clone(), ours_h, bv.1.clone()));
                            if let Some(marked) = marked_text {
                                marked_files.push((path.clone(), marked));
                            } else {
                                placeholder_hashes.insert(path.clone(), bv.0.clone());
                            }
                            file_results.push(FileMergeResult {
                                path: path.clone(),
                                status: FileMergeStatus::Conflict,
                                conflicts,
                            });
                        }
                    }
                }
            }

            // Added by both new base and commit.
            (None, Some(bv), Some(cv)) => {
                if bv.0 == cv.0 {
                    staged_entries.push((
                        path.clone(),
                        ObjectHash::from_hex(bv.0.clone()),
                        bv.1.clone(),
                    ));
                    file_results.push(FileMergeResult {
                        path: path.clone(),
                        status: FileMergeStatus::Clean,
                        conflicts: Vec::new(),
                    });
                } else {
                    let ours_h = ObjectHash::from_hex(bv.0.clone());
                    let theirs_h = ObjectHash::from_hex(cv.0.clone());
                    match three_way_merge_blobs(
                        store,
                        None,
                        Some(&ours_h),
                        Some(&theirs_h),
                        ours_label,
                        &theirs_label,
                    )? {
                        BlobMergeOutcome::Merged(merged_hash) => {
                            staged_entries.push((path.clone(), merged_hash, bv.1.clone()));
                            file_results.push(FileMergeResult {
                                path: path.clone(),
                                status: FileMergeStatus::AutoResolved,
                                conflicts: Vec::new(),
                            });
                        }
                        BlobMergeOutcome::Conflict {
                            conflicts,
                            marked_text,
                        } => {
                            has_conflicts = true;
                            staged_entries.push((path.clone(), ours_h, bv.1.clone()));
                            if let Some(marked) = marked_text {
                                marked_files.push((path.clone(), marked));
                            } else {
                                placeholder_hashes.insert(path.clone(), bv.0.clone());
                            }
                            file_results.push(FileMergeResult {
                                path: path.clone(),
                                status: FileMergeStatus::Conflict,
                                conflicts,
                            });
                        }
                    }
                }
            }

            // Deleted in commit, still present in new base.
            (Some(ov), Some(bv), None) => {
                if bv.0 == ov.0 {
                    // New base didn't change it -> accept commit's deletion.
                    file_results.push(FileMergeResult {
                        path: path.clone(),
                        status: FileMergeStatus::Deleted,
                        conflicts: Vec::new(),
                    });
                } else {
                    // New base modified it while commit deleted it -> conflict.
                    has_conflicts = true;
                    staged_entries.push((
                        path.clone(),
                        ObjectHash::from_hex(bv.0.clone()),
                        bv.1.clone(),
                    ));
                    placeholder_hashes.insert(path.clone(), bv.0.clone());
                    file_results.push(FileMergeResult {
                        path: path.clone(),
                        status: FileMergeStatus::Conflict,
                        conflicts: vec![ConflictRegion {
                            start_line: 1,
                            ours: vec!["(file modified)".to_string()],
                            theirs: vec!["(file deleted)".to_string()],
                            base: vec!["(file existed)".to_string()],
                        }],
                    });
                }
            }

            // Deleted in new base, still present in commit.
            (Some(ov), None, Some(cv)) => {
                if cv.0 == ov.0 {
                    // Commit didn't change it -> keep new base's deletion.
                    file_results.push(FileMergeResult {
                        path: path.clone(),
                        status: FileMergeStatus::Deleted,
                        conflicts: Vec::new(),
                    });
                } else {
                    // New base deleted it while commit modified it -> conflict.
                    has_conflicts = true;
                    staged_entries.push((
                        path.clone(),
                        ObjectHash::from_hex(cv.0.clone()),
                        cv.1.clone(),
                    ));
                    placeholder_hashes.insert(path.clone(), cv.0.clone());
                    file_results.push(FileMergeResult {
                        path: path.clone(),
                        status: FileMergeStatus::Conflict,
                        conflicts: vec![ConflictRegion {
                            start_line: 1,
                            ours: vec!["(file deleted)".to_string()],
                            theirs: vec!["(file modified)".to_string()],
                            base: vec!["(file existed)".to_string()],
                        }],
                    });
                }
            }

            // Deleted on both sides.
            (Some(_), None, None) => {
                file_results.push(FileMergeResult {
                    path: path.clone(),
                    status: FileMergeStatus::Deleted,
                    conflicts: Vec::new(),
                });
            }

            // Only in new base.
            (None, Some(bv), None) => {
                staged_entries.push((
                    path.clone(),
                    ObjectHash::from_hex(bv.0.clone()),
                    bv.1.clone(),
                ));
                file_results.push(FileMergeResult {
                    path: path.clone(),
                    status: FileMergeStatus::Added,
                    conflicts: Vec::new(),
                });
            }

            // Only added by commit.
            (None, None, Some(cv)) => {
                staged_entries.push((
                    path.clone(),
                    ObjectHash::from_hex(cv.0.clone()),
                    cv.1.clone(),
                ));
                file_results.push(FileMergeResult {
                    path: path.clone(),
                    status: FileMergeStatus::Added,
                    conflicts: Vec::new(),
                });
            }

            (None, None, None) => {}
        }
    }

    let tree_hash = build_tree_from_file_entries(store, &staged_entries)?;
    if has_conflicts {
        Ok(ApplyCommitOutcome::Conflict {
            staged_tree: tree_hash,
            file_results,
            marked_files,
            placeholder_hashes,
        })
    } else {
        Ok(ApplyCommitOutcome::Clean(tree_hash))
    }
}

/// The blobs of a tree, keyed by full path.
fn load_tree_files(
    store: &ObjectStore,
    tree_hash: &ObjectHash,
) -> Result<HashMap<String, (String, String)>, LitError> {
    Ok(crate::core::diff::tree_files_by_path(store, tree_hash)?)
}

fn rebase_dir(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("rebase")
}

fn short_hash(hash: &str) -> String {
    hash[..16.min(hash.len())].to_string()
}

fn write_todo(repo_root: &Path, todo: &[RebaseTodoEntry]) -> Result<(), LitError> {
    let todo_path = rebase_dir(repo_root).join("todo.json");
    let todo_json = serde_json::to_string_pretty(todo)
        .map_err(|e| format!("Failed to serialize rebase todo: {}", e))?;
    crate::commands::transaction::record_path_before_write(repo_root, &todo_path)?;
    fs::write(&todo_path, &todo_json).map_err(|e| format!("Failed to write rebase todo: {}", e))?;
    Ok(())
}

fn save_rebase_state(
    repo_root: &Path,
    branch: &str,
    orig_head: &str,
    onto: &str,
) -> Result<(), LitError> {
    let dir = rebase_dir(repo_root);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create rebase directory: {}", e))?;
    fs::write(dir.join("branch"), branch)
        .map_err(|e| format!("Failed to save rebase state: {}", e))?;
    fs::write(dir.join("orig_head"), orig_head)
        .map_err(|e| format!("Failed to save rebase state: {}", e))?;
    fs::write(dir.join("onto"), onto).map_err(|e| format!("Failed to save rebase state: {}", e))?;
    Ok(())
}

fn cleanup_rebase_state(repo_root: &Path) -> Result<(), LitError> {
    let dir = rebase_dir(repo_root);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("Failed to clean up rebase state: {}", e))?;
    }
    Ok(())
}

/// Resolve a revision to a commit hash.
fn resolve_rev(repo_root: &Path, target: &str) -> Result<String, LitError> {
    crate::core::revision::resolve(repo_root, target)
}
