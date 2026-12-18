use crate::core::merge::{is_ancestor, merge_trees, require_merge_base, MergeStrategy};
use crate::core::{find_repo_root, read_head, read_ref, Commit, Object, ObjectHash};
use crate::response::MergeResponse;
use crate::storage::ObjectStore;
use std::str::FromStr;

pub fn execute(
    branch: String,
    strategy: Option<String>,
) -> Result<MergeResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, branch, strategy)
}

/// Which strategy to merge with: what was asked for, else what is configured.
///
/// Takes the configured default as an argument rather than reading it, so the
/// precedence can be tested without a process-global.
///
/// `--strategy` used to carry clap's `default_value = "recursive"`, so this
/// function was handed `Some("recursive")` on every invocation and the `None`
/// arm was unreachable: `merge.default_strategy` could not take effect no
/// matter what it said. That is the same two-defaults shape as the `fips_mode`
/// contradiction -- a default beside the reader and another beside the parser,
/// with nothing forcing them to agree. Here they agreed on the word, so
/// removing clap's changes nothing for a caller without a configuration file
/// and finally lets one matter for a caller with it.
fn resolve_strategy(
    requested: Option<&str>,
    configured: &str,
) -> Result<MergeStrategy, crate::errors::LitError> {
    match requested {
        Some(s) => Ok(MergeStrategy::from_str(s)?),
        None => Ok(MergeStrategy::from_str(configured)?),
    }
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    branch: String,
    strategy: Option<String>,
) -> Result<MergeResponse, crate::errors::LitError> {
    let branch_res = crate::identity::ucan::current_branch_resource(&repo_root);
    crate::identity::ucan::authorize_action(&repo_root, &branch_res, "merge")?;

    let store = ObjectStore::new(&repo_root);

    // A merge already waiting on conflicts must not be started over.
    //
    // Without this, a second `merge` overwrote conflicts.json and MERGE_HEAD
    // with the new merge's, discarding whatever the caller had already
    // resolved. Worse, a second merge that conflicts with nothing skips the
    // state-writing branch entirely and leaves the first merge's conflict list
    // and MERGE_HEAD in place while moving the branch -- so a later
    // `resolve --continue` would commit a merge naming a second parent that
    // has nothing to do with the conflicts it was given.
    let merge_dir = crate::core::layout::metadata_dir(&repo_root).join("merge");
    if merge_dir.join("conflicts.json").exists() || merge_dir.join("MERGE_HEAD").exists() {
        return Err(crate::errors::LitError::general(
            "a merge is already in progress and is waiting on conflicts",
        ));
    }

    let strategy = resolve_strategy(
        strategy.as_deref(),
        &crate::config::active().merge.default_strategy,
    )?;

    // Read before anything replaces the index, so the restores below know
    // which files to remove. Both writing paths need it and the cheap read
    // is done once, up here, rather than duplicated into each.
    let mut warnings: Vec<String> = Vec::new();
    let prev_tracked =
        crate::core::worktree::tracked_paths(&repo_root, "this merge", &mut warnings);

    // Resolve HEAD (ours)
    let head_hash_str = read_head(&repo_root)?;
    let head_hash = ObjectHash::from_hex(head_hash_str);

    // Resolve target branch (try heads/, then remotes/)
    let target_hash_str = read_ref(&repo_root, &format!("heads/{}", branch))
        .or_else(|_| read_ref(&repo_root, &format!("remotes/{}", branch)))?;
    let target_hash = ObjectHash::from_hex(target_hash_str);

    // Check if already up to date
    if head_hash.to_string() == target_hash.to_string() {
        return Ok(MergeResponse {
            warnings,
            merged: true,
            fast_forward: false,
            commit_hash: None,
            message: "Already up to date.".to_string(),
            has_conflicts: false,
            file_results: vec![],
            strategy: format!("{:?}", strategy).to_lowercase(),
        });
    }

    // Check for fast-forward: if HEAD is an ancestor of target
    if is_ancestor(&store, &head_hash, &target_hash)? {
        // Fast-forward: move whatever HEAD is on to the target. Detached,
        // this used to fast-forward `main` instead.
        crate::core::refs::advance_current_ref(&repo_root, target_hash.as_str())?;

        // Put the result on disk.
        //
        // This path moved the ref and returned `merged: true` without touching
        // the working tree or the index, so a fast-forward merge changed no
        // files. `status` then reported `clean`, because it compares the
        // working tree against the index and both still held the pre-merge
        // content -- the divergence was between HEAD and the index, which
        // nothing compares. The merge looked like it had worked from every
        // surface a caller can read.
        //
        // The loss came one step later: the next `commit` builds its tree from
        // that index, so it wrote a tree without the merged branch's files and
        // silently dropped them from history.
        crate::core::worktree::restore_to_commit(&repo_root, &store, &target_hash, &prev_tracked)?;

        return Ok(MergeResponse {
            warnings,
            merged: true,
            fast_forward: true,
            commit_hash: Some(target_hash.to_string()),
            message: format!("Fast-forward merge to {}", target_hash.short()),
            has_conflicts: false,
            file_results: vec![],
            strategy: format!("{:?}", strategy).to_lowercase(),
        });
    }

    // Check if target is ancestor of HEAD (already merged)
    if is_ancestor(&store, &target_hash, &head_hash)? {
        return Ok(MergeResponse {
            warnings,
            merged: true,
            fast_forward: false,
            commit_hash: None,
            message: "Already up to date.".to_string(),
            has_conflicts: false,
            file_results: vec![],
            strategy: format!("{:?}", strategy).to_lowercase(),
        });
    }

    // Find merge base. Required, not optional: see `require_merge_base`.
    let base_hash = require_merge_base(&store, &head_hash, &target_hash)?;

    // Load trees
    let ours_tree = get_commit_tree(&store, &head_hash)?;
    let theirs_tree = get_commit_tree(&store, &target_hash)?;
    let base_tree = Some(get_commit_tree(&store, &base_hash)?);

    // Perform 3-way merge
    let merge_result = merge_trees(
        &store,
        base_tree.as_ref(),
        &ours_tree,
        &theirs_tree,
        strategy,
    )?;

    let file_results: Vec<crate::response::FileMergeInfo> = merge_result
        .file_results
        .iter()
        .map(|r| crate::response::FileMergeInfo {
            path: r.path.clone(),
            status: format!("{:?}", r.status).to_lowercase(),
            conflict_count: r.conflicts.len(),
        })
        .collect();

    if merge_result.has_conflicts && strategy == MergeStrategy::Recursive {
        // Write conflict state for later resolution
        let conflict_dir = crate::core::layout::metadata_dir(&repo_root).join("merge");
        std::fs::create_dir_all(&conflict_dir)
            .map_err(|e| format!("Failed to create merge state dir: {}", e))?;

        // Save conflict metadata
        let conflict_data = serde_json::to_string_pretty(&merge_result.file_results)
            .map_err(|e| format!("Failed to serialize conflicts: {}", e))?;
        let conflicts_file = conflict_dir.join("conflicts.json");
        crate::commands::transaction::record_path_before_write(&repo_root, &conflicts_file)?;
        std::fs::write(&conflicts_file, conflict_data)
            .map_err(|e| format!("Failed to write conflict state: {}", e))?;

        // Save merge head
        let merge_head_file = conflict_dir.join("MERGE_HEAD");
        crate::commands::transaction::record_path_before_write(&repo_root, &merge_head_file)?;
        std::fs::write(&merge_head_file, target_hash.to_string())
            .map_err(|e| format!("Failed to write MERGE_HEAD: {}", e))?;

        let conflict_count: usize = merge_result
            .file_results
            .iter()
            .filter(|r| r.status == crate::core::merge::FileMergeStatus::Conflict)
            .count();

        // Stage the merge so far, so finishing it commits the whole merge.
        //
        // Nothing used to be written here: the conflict path recorded
        // `conflicts.json` and `MERGE_HEAD` and returned. The index therefore
        // still held only our side, and `resolve --finish` builds its tree
        // from the index -- so a file present only on the merged branch was
        // dropped from the merge commit, silently, having been listed in
        // `conflicts.json` as `added` a moment earlier.
        //
        // Conflicted paths are staged with our content as a placeholder, which
        // is what they already had on disk; `resolve <file> --strategy=...`
        // replaces them. The conflict list, not the file content, is what
        // records that a decision is outstanding, and `resolve --finish`
        // refuses while any entry in it is still a conflict.
        if let Some(staged_tree) = &merge_result.tree {
            crate::core::worktree::restore_to_tree(&repo_root, &store, staged_tree, &prev_tracked)?;
        }

        return Ok(MergeResponse {
            warnings,
            merged: false,
            fast_forward: false,
            commit_hash: None,
            message: format!(
                "CONFLICT: Merge of '{}' has {} conflicting file(s). Use '{} resolve' to resolve.",
                branch,
                conflict_count,
                crate::progname::get()
            ),
            has_conflicts: true,
            file_results,
            strategy: format!("{:?}", strategy).to_lowercase(),
        });
    }

    // Create merge commit
    let tree_hash = merge_result.tree.ok_or("Merge failed to produce a tree")?;

    let author = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "Unknown".to_string());

    let commit = Commit::new(
        tree_hash.clone(),
        vec![head_hash, target_hash],
        author,
        format!("Merge branch '{}'", branch),
        crate::config::active().agent.default_metadata.clone(),
    );

    let commit_obj = Object::Commit(commit);
    let commit_hash = store.write(&commit_obj)?;

    // Detached, this used to write the merge commit onto `main`.
    crate::core::refs::advance_current_ref(&repo_root, commit_hash.as_str())?;

    // Put the merged content on disk. Same defect as the fast-forward path
    // above: the merged tree was written to the object store and named by the
    // commit, and then nothing put it anywhere a caller could see.
    //
    // This is also what makes `file_results` true. Every entry in it was
    // computed by `merge_trees` and reported per path -- "merged", "ours",
    // "theirs" -- describing writes that never happened.
    crate::core::worktree::restore_to_tree(&repo_root, &store, &tree_hash, &prev_tracked)?;

    // Clean up any merge state
    let merge_dir = crate::core::layout::metadata_dir(&repo_root).join("merge");
    if merge_dir.exists() {
        let _ = std::fs::remove_dir_all(&merge_dir);
    }

    Ok(MergeResponse {
        warnings,
        merged: true,
        fast_forward: false,
        commit_hash: Some(commit_hash.to_string()),
        message: format!("Merge branch '{}' ({})", branch, commit_hash.short()),
        has_conflicts: false,
        file_results,
        strategy: format!("{:?}", strategy).to_lowercase(),
    })
}

fn get_commit_tree(
    store: &ObjectStore,
    commit_hash: &ObjectHash,
) -> Result<crate::core::Tree, crate::errors::LitError> {
    let commit = match store.read(commit_hash)? {
        Object::Commit(c) => c,
        _ => return Err(format!("Expected commit object for {}", commit_hash).into()),
    };
    match store.read(&commit.tree)? {
        Object::Tree(t) => Ok(t),
        _ => Err(format!("Expected tree object for {}", commit.tree).into()),
    }
}

#[cfg(test)]
mod strategy_tests {
    use super::*;

    #[test]
    fn an_explicit_strategy_wins_over_the_configured_one() {
        let s = resolve_strategy(Some("ours"), "theirs").unwrap();
        assert_eq!(s, MergeStrategy::Ours);
    }

    #[test]
    fn the_configured_strategy_is_used_when_none_is_asked_for() {
        // The case clap's `default_value` made unreachable: before it was
        // removed this function was handed `Some("recursive")` every time.
        let s = resolve_strategy(None, "theirs").unwrap();
        assert_eq!(s, MergeStrategy::Theirs);
    }

    #[test]
    fn the_default_configuration_still_means_recursive() {
        // Removing clap's default must change nothing for a caller with no
        // configuration file.
        let configured = crate::config::LitConfig::default().merge.default_strategy;
        assert_eq!(
            resolve_strategy(None, &configured).unwrap(),
            MergeStrategy::Recursive
        );
    }

    #[test]
    fn an_unusable_strategy_is_an_error_from_either_source() {
        assert!(resolve_strategy(Some("octopus"), "recursive").is_err());
        assert!(resolve_strategy(None, "octopus").is_err());
    }
}
