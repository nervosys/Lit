use crate::core::{
    find_repo_root, get_current_branch, read_head, write_ref, Commit, Object, ObjectHash, Tree,
};
use crate::response::RebaseResponse;
use crate::storage::ObjectStore;
use serde::{Deserialize, Serialize};
use std::fs;

/// Rebase todo entry for interactive rebase
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebaseTodoEntry {
    pub action: String,
    pub hash: String,
    pub short_hash: String,
    pub message: String,
}

pub fn execute(
    base: Option<String>,
    interactive: bool,
    onto: Option<String>,
    abort: bool,
    cont: bool,
) -> Result<RebaseResponse, crate::errors::LitError> {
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
        crate::errors::LitError::general("rebase needs a base: the branch or commit to rebase onto")
    })?;

    if interactive {
        return rebase_interactive(&repo_root, &base);
    }

    rebase_noninteractive(&repo_root, &base, onto)
}

fn rebase_noninteractive(
    repo_root: &std::path::Path,
    base: &str,
    onto: Option<String>,
) -> Result<RebaseResponse, crate::errors::LitError> {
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
            onto: onto_hash[..16.min(onto_hash.len())].to_string(),
            branch: current_branch,
            message: "Already up to date, nothing to rebase".to_string(),
            todo: None,
        });
    }

    // Save rebase state
    save_rebase_state(repo_root, &current_branch, &head_hash, &onto_hash)?;

    // Replay commits one by one onto the new base
    let mut current_parent = onto_hash.clone();
    let mut replayed = 0;

    for (_commit_hash, commit) in commits_to_replay.iter().rev() {
        let new_parent_obj = ObjectHash::from_hex(current_parent.clone());

        // Apply this commit's changes on top of current_parent
        let new_tree = apply_commit_onto(&store, commit, &new_parent_obj)?;

        let new_commit = Commit::rewriting(
            commit,
            new_tree,
            vec![new_parent_obj],
            commit.author.clone(),
            commit.message.clone(),
        );

        let new_hash = store.write(&Object::Commit(new_commit))?;
        current_parent = new_hash.to_string();
        replayed += 1;
    }

    // Read before the ref moves, so the restore knows what to remove.
    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(repo_root, "this rebase", &mut warnings);

    // Update branch ref
    write_ref(
        repo_root,
        &format!("heads/{}", current_branch),
        &current_parent,
    )?;

    // Put the rebased content on disk.
    //
    // This moved the branch ref and reported `rebased_commits: N` without
    // touching the working tree or the index, so the files stayed as they were
    // before the rebase while the branch pointed at the replayed commits.
    // `status` then reported clean, because it compares the working tree
    // against the index and both were stale together. The next commit built
    // its tree from that index and discarded everything the rebase had pulled
    // in -- the same chain as the `merge` defect fixed alongside this one.
    let final_commit = ObjectHash::from_hex(current_parent.clone());
    crate::core::worktree::restore_to_commit(repo_root, &store, &final_commit, &prev_tracked)?;

    // Clean up rebase state
    cleanup_rebase_state(repo_root)?;

    Ok(RebaseResponse {
        warnings,
        rebased_commits: replayed,
        onto: onto_hash[..16.min(onto_hash.len())].to_string(),
        branch: current_branch,
        message: format!(
            "Successfully rebased {} commit(s) onto {}",
            replayed,
            &onto_hash[..16.min(onto_hash.len())]
        ),
        todo: None,
    })
}

fn rebase_interactive(
    repo_root: &std::path::Path,
    base: &str,
) -> Result<RebaseResponse, crate::errors::LitError> {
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
            onto: base_hash[..16.min(base_hash.len())].to_string(),
            branch: current_branch,
            message: "Nothing to rebase".to_string(),
            todo: None,
        });
    }

    // Build interactive todo list (reversed so oldest first)
    let todo: Vec<RebaseTodoEntry> = commits
        .iter()
        .rev()
        .map(|(hash, commit)| RebaseTodoEntry {
            action: "pick".to_string(),
            hash: hash.clone(),
            short_hash: hash[..16.min(hash.len())].to_string(),
            message: commit.message.clone(),
        })
        .collect();

    // Save the todo to disk for the agent to modify and then `--continue`
    save_rebase_state(repo_root, &current_branch, &head_hash, &base_hash)?;
    let todo_path = crate::core::layout::metadata_dir(repo_root)
        .join("rebase")
        .join("todo.json");
    let todo_json = serde_json::to_string_pretty(&todo)
        .map_err(|e| format!("Failed to serialize rebase todo: {}", e))?;
    fs::write(&todo_path, &todo_json).map_err(|e| format!("Failed to write rebase todo: {}", e))?;

    Ok(RebaseResponse {
        warnings: Vec::new(),
        rebased_commits: 0,
        onto: base_hash[..16.min(base_hash.len())].to_string(),
        branch: current_branch,
        message: format!(
            "Interactive rebase started with {} commit(s). Edit <metadata dir>/rebase/todo.json \
             and run `{} rebase --continue`",
            todo.len(),
            crate::progname::get()
        ),
        todo: Some(serde_json::to_value(&todo).unwrap_or_default()),
    })
}

fn rebase_continue(repo_root: &std::path::Path) -> Result<RebaseResponse, crate::errors::LitError> {
    let rebase_dir = crate::core::layout::metadata_dir(repo_root).join("rebase");
    if !rebase_dir.exists() {
        return Err("No rebase in progress".into());
    }

    let store = ObjectStore::new(repo_root);

    let branch = fs::read_to_string(rebase_dir.join("branch"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let onto_hash = fs::read_to_string(rebase_dir.join("onto"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let todo_path = rebase_dir.join("todo.json");
    let todo_json =
        fs::read_to_string(&todo_path).map_err(|e| format!("Failed to read rebase todo: {}", e))?;
    let todo: Vec<RebaseTodoEntry> = serde_json::from_str(&todo_json)
        .map_err(|e| format!("Failed to parse rebase todo: {}", e))?;

    let mut current_parent = onto_hash.clone();
    let mut replayed = 0;

    for entry in &todo {
        match entry.action.as_str() {
            "pick" | "p" => {
                let hash = ObjectHash::from_hex(entry.hash.clone());
                let commit = match store.read(&hash)? {
                    Object::Commit(c) => c,
                    _ => return Err(format!("'{}' is not a commit", entry.hash).into()),
                };

                let parent_obj = ObjectHash::from_hex(current_parent.clone());
                let new_tree = apply_commit_onto(&store, &commit, &parent_obj)?;

                let new_commit = Commit::rewriting(
                    &commit,
                    new_tree,
                    vec![parent_obj],
                    commit.author.clone(),
                    commit.message.clone(),
                );

                let new_hash = store.write(&Object::Commit(new_commit))?;
                current_parent = new_hash.to_string();
                replayed += 1;
            }
            "drop" | "d" => {
                // Skip this commit
                continue;
            }
            "reword" | "r" => {
                let hash = ObjectHash::from_hex(entry.hash.clone());
                let commit = match store.read(&hash)? {
                    Object::Commit(c) => c,
                    _ => return Err(format!("'{}' is not a commit", entry.hash).into()),
                };

                let parent_obj = ObjectHash::from_hex(current_parent.clone());
                let new_tree = apply_commit_onto(&store, &commit, &parent_obj)?;

                // Use the message from the todo entry (agent may have modified it)
                let new_commit = Commit::rewriting(
                    &commit,
                    new_tree,
                    vec![parent_obj],
                    commit.author.clone(),
                    entry.message.clone(),
                );

                let new_hash = store.write(&Object::Commit(new_commit))?;
                current_parent = new_hash.to_string();
                replayed += 1;
            }
            other => {
                return Err(format!("Unknown rebase action: '{}'", other).into());
            }
        }
    }

    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(repo_root, "this rebase", &mut warnings);

    write_ref(repo_root, &format!("heads/{}", branch), &current_parent)?;

    // Same omission as the non-interactive path above.
    let final_commit = ObjectHash::from_hex(current_parent.clone());
    crate::core::worktree::restore_to_commit(repo_root, &store, &final_commit, &prev_tracked)?;

    cleanup_rebase_state(repo_root)?;

    Ok(RebaseResponse {
        warnings,
        rebased_commits: replayed,
        onto: onto_hash[..16.min(onto_hash.len())].to_string(),
        branch,
        message: format!("Successfully rebased {} commit(s)", replayed),
        todo: None,
    })
}

fn rebase_abort(repo_root: &std::path::Path) -> Result<RebaseResponse, crate::errors::LitError> {
    let rebase_dir = crate::core::layout::metadata_dir(repo_root).join("rebase");
    if !rebase_dir.exists() {
        return Err("No rebase in progress".into());
    }

    let branch = fs::read_to_string(rebase_dir.join("branch"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let orig_head = fs::read_to_string(rebase_dir.join("orig_head"))
        .map_err(|e| format!("Failed to read rebase state: {}", e))?
        .trim()
        .to_string();

    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(repo_root, "this rebase abort", &mut warnings);

    // Restore original HEAD
    write_ref(repo_root, &format!("heads/{}", branch), &orig_head)?;

    // And the working tree with it. The message below says "HEAD restored to
    // original position", which was true of the ref and of nothing else: an
    // abort left whatever files the abandoned rebase had produced, so the one
    // command whose entire purpose is to undo left the damage in place and
    // reported success.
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
    })
}

/// The commits unique to `head`, walking back to but not including `stop`.
///
/// `stop` must be an ancestor of `head` -- in practice the merge base, which
/// [`fork_point`] computes. Passing the upstream *tip* instead is what this
/// used to get, and it is only an ancestor of `head` when the branch has not
/// diverged, which is exactly the case where a rebase has nothing to do. For
/// any genuinely divergent branch the walk never matched, ran to the root, and
/// returned the whole history, which was then replayed on top of the upstream.
/// A three-commit shared history came back with every one of those commits
/// duplicated under a new hash, and `rebased_commits` reported the duplication
/// as the work done.
///
/// Reaching the root without finding `stop` is now an error. It cannot happen
/// when `stop` is a merge base, and that is the point: the condition that used
/// to produce a silently wrong answer produces a refusal instead.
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
                    &stop[..16.min(stop.len())],
                    &head[..16.min(head.len())]
                ))
            }
        }
    }
}

/// Where `head` and `upstream` diverged.
///
/// This is the commit a rebase must replay from. Unrelated histories have no
/// fork point and are refused: replaying onto an unrelated root would graft
/// one project's history onto another's and report success.
fn fork_point(
    store: &ObjectStore,
    head: &str,
    upstream: &str,
) -> Result<String, crate::errors::LitError> {
    let head_hash = ObjectHash::from_hex(head.to_string());
    let upstream_hash = ObjectHash::from_hex(upstream.to_string());
    match crate::core::merge::find_merge_base(store, &head_hash, &upstream_hash)? {
        Some(base) => Ok(base.to_string()),
        None => Err(crate::errors::LitError::general(format!(
            "{} and {} share no common commit, so there is no point to rebase from",
            &head[..16.min(head.len())],
            &upstream[..16.min(upstream.len())]
        ))),
    }
}

/// The refusal for a path three commits disagree about.
///
/// Phrased so `suggestions()` can match it, and so the caller is told which
/// path and which commit, because "rebase failed" is not something an agent
/// can act on.
fn conflict(path: &str, commit: &Commit) -> crate::errors::LitError {
    format!(
        "rebase conflict on '{}': the commit being replayed and the new base both changed it, \
         and replaying would discard one of the two changes. Commit: {}",
        path,
        commit
            .message
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(60)
            .collect::<String>()
    )
    .into()
}

fn apply_commit_onto(
    store: &ObjectStore,
    commit: &Commit,
    new_parent: &ObjectHash,
) -> Result<ObjectHash, crate::errors::LitError> {
    // Get parent's tree (the new base)
    let parent_commit = match store.read(new_parent)? {
        Object::Commit(c) => c,
        _ => return Err("Parent is not a commit".into()),
    };

    // Get the original parent's tree
    let orig_parent_tree = if let Some(orig_parent) = commit.parents.first() {
        match store.read(orig_parent)? {
            Object::Commit(c) => load_tree_files(store, &c.tree)?,
            _ => std::collections::HashMap::new(),
        }
    } else {
        std::collections::HashMap::new()
    };

    let commit_tree_files = load_tree_files(store, &commit.tree)?;
    let new_base_files = load_tree_files(store, &parent_commit.tree)?;

    let mut result_tree = Tree::new();

    // Start with the new base, then apply the diff from orig_parent -> commit.
    //
    // Three versions of a path can disagree here: the original parent's, the
    // commit's, and the new base's. That is a conflict, and this function used
    // to resolve it by silently preferring one side -- the commit's version
    // when both had modified the path, and the base's version when both had
    // added it. Either way a committed change vanished from the rebased
    // history with nothing reported, which is the one outcome a version
    // control system must never produce quietly. Refusing is not a merge
    // algorithm, but it is honest, and it leaves the caller's work intact.
    for (path, (hash, mode)) in &new_base_files {
        let in_orig = orig_parent_tree.get(path);
        let in_commit = commit_tree_files.get(path);

        match (in_orig, in_commit) {
            // Modified in the commit, and the new base moved it too.
            (Some(ov), Some(cv)) if ov.0 != cv.0 && *hash != ov.0 && *hash != cv.0 => {
                return Err(conflict(path, commit));
            }
            // File modified in commit -> use commit version
            (Some(ov), Some(cv)) if ov.0 != cv.0 => {
                result_tree.add_entry(
                    cv.1.clone(),
                    path.clone(),
                    ObjectHash::from_hex(cv.0.clone()),
                    "blob".to_string(),
                );
            }
            // File deleted in commit -> skip
            (Some(_), None) => continue,
            // Added in the commit, and the new base added the same path with
            // different content. Falling through to the arm below would keep
            // the base's version and drop the commit's.
            (None, Some(cv)) if cv.0 != *hash => {
                return Err(conflict(path, commit));
            }
            // No change -> keep new base version
            _ => {
                result_tree.add_entry(
                    mode.clone(),
                    path.clone(),
                    ObjectHash::from_hex(hash.clone()),
                    "blob".to_string(),
                );
            }
        }
    }

    // Files added in commit
    for (path, (hash, mode)) in &commit_tree_files {
        if !orig_parent_tree.contains_key(path) && !new_base_files.contains_key(path) {
            result_tree.add_entry(
                mode.clone(),
                path.clone(),
                ObjectHash::from_hex(hash.clone()),
                "blob".to_string(),
            );
        }
    }

    store.write(&Object::Tree(result_tree)).map_err(Into::into)
}

/// The blobs of a tree, keyed by full path.
///
/// This was a non-recursive walk keyed on `entry.name`, so every file in a
/// subdirectory was missing from the map and therefore from every tree this
/// rebase wrote -- the rebased commits lost them from history while the
/// response reported "Successfully rebased N commit(s)". It now delegates to
/// the single recursion in `core::diff::collect_tree_blobs`; see the note
/// there.
fn load_tree_files(
    store: &ObjectStore,
    tree_hash: &ObjectHash,
) -> Result<std::collections::HashMap<String, (String, String)>, crate::errors::LitError> {
    Ok(crate::core::diff::tree_files_by_path(store, tree_hash)?)
}

fn save_rebase_state(
    repo_root: &std::path::Path,
    branch: &str,
    orig_head: &str,
    onto: &str,
) -> Result<(), crate::errors::LitError> {
    let rebase_dir = crate::core::layout::metadata_dir(repo_root).join("rebase");
    fs::create_dir_all(&rebase_dir)
        .map_err(|e| format!("Failed to create rebase directory: {}", e))?;
    fs::write(rebase_dir.join("branch"), branch)
        .map_err(|e| format!("Failed to save rebase state: {}", e))?;
    fs::write(rebase_dir.join("orig_head"), orig_head)
        .map_err(|e| format!("Failed to save rebase state: {}", e))?;
    fs::write(rebase_dir.join("onto"), onto)
        .map_err(|e| format!("Failed to save rebase state: {}", e))?;
    Ok(())
}

fn cleanup_rebase_state(repo_root: &std::path::Path) -> Result<(), crate::errors::LitError> {
    let rebase_dir = crate::core::layout::metadata_dir(repo_root).join("rebase");
    if rebase_dir.exists() {
        fs::remove_dir_all(&rebase_dir)
            .map_err(|e| format!("Failed to clean up rebase state: {}", e))?;
    }
    Ok(())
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
