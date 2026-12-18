use crate::core::merge::{find_merge_base, is_ancestor};
use crate::core::{
    find_repo_root, get_current_branch, list_refs, read_head, read_ref, write_ref, ObjectHash,
};
use crate::errors::{ErrorDetails, LitError};
use crate::response::{CommandResponse, FileMergeInfo};
use crate::storage::ObjectStore;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// A branch in a stack (dependent chain)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackEntry {
    pub name: String,
    pub base: Option<String>,
    pub head: String,
    pub is_current: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum StackResponse {
    List {
        stacks: Vec<Vec<StackEntry>>,
    },
    Push {
        branch: String,
        base: String,
        message: String,
    },
    Restack {
        branches: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        up_to_date: Vec<String>,
        #[serde(default)]
        has_conflicts: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        paused_branch: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        conflicts: Vec<FileMergeInfo>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remaining_branches: Vec<String>,
        message: String,
        #[serde(skip)]
        warnings: Vec<String>,
    },
    Show {
        stack: Vec<StackEntry>,
    },
}

impl CommandResponse for StackResponse {
    fn warnings(&self) -> Vec<String> {
        match self {
            StackResponse::Restack { warnings, .. } => warnings.clone(),
            _ => Vec::new(),
        }
    }
    fn command_name(&self) -> &'static str {
        "stack"
    }
    fn human_readable(&self) -> String {
        match self {
            StackResponse::List { stacks } => {
                let mut out = String::new();
                for (i, stack) in stacks.iter().enumerate() {
                    out.push_str(&format!("Stack {}:\n", i + 1));
                    for entry in stack {
                        let current = if entry.is_current { "* " } else { "  " };
                        let base = entry
                            .base
                            .as_deref()
                            .map(|b| format!(" (on {})", b))
                            .unwrap_or_default();
                        out.push_str(&format!(
                            "  {}{}{} [{}]\n",
                            current,
                            entry.name,
                            base,
                            &entry.head[..8.min(entry.head.len())]
                        ));
                    }
                }
                if stacks.is_empty() {
                    out.push_str("No stacked branches\n");
                }
                out
            }
            StackResponse::Push {
                branch,
                base,
                message,
            } => format!("Pushed {} onto {}: {}\n", branch, base, message),
            StackResponse::Restack {
                branches,
                up_to_date,
                has_conflicts,
                paused_branch,
                conflicts,
                remaining_branches,
                message,
                ..
            } => {
                let mut out = format!("{}\n", message);
                for b in branches {
                    out.push_str(&format!("  Restacked: {}\n", b));
                }
                for b in up_to_date {
                    out.push_str(&format!("  Up to date: {}\n", b));
                }
                if *has_conflicts {
                    if let Some(branch) = paused_branch {
                        out.push_str(&format!("  Paused on: {}\n", branch));
                    }
                    for c in conflicts {
                        let icon = match c.status.as_str() {
                            "conflict" => "C",
                            "added" => "A",
                            "deleted" => "D",
                            "autoresolved" => "M",
                            _ => " ",
                        };
                        out.push_str(&format!("  {} {}\n", icon, c.path));
                    }
                    if !remaining_branches.is_empty() {
                        out.push_str(&format!("  Remaining: {}\n", remaining_branches.join(", ")));
                    }
                }
                out
            }
            StackResponse::Show { stack } => {
                let mut out = String::new();
                for (i, entry) in stack.iter().enumerate() {
                    let current = if entry.is_current { "* " } else { "  " };
                    let connector = if i == 0 { "  " } else { "│ " };
                    out.push_str(&format!(
                        "{}{}{} [{}]\n",
                        connector,
                        current,
                        entry.name,
                        &entry.head[..8.min(entry.head.len())]
                    ));
                    if i < stack.len() - 1 {
                        out.push_str("│\n");
                    }
                }
                out
            }
        }
    }
}

/// Stack metadata file path
fn stack_meta_path(repo_root: &std::path::Path) -> std::path::PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("stack.json")
}

/// Stack metadata: maps branch -> base branch and last-known base tip
#[derive(Debug, Default, Serialize, Deserialize)]
struct StackMeta {
    /// branch_name -> base_branch_name
    bases: HashMap<String, String>,
    /// branch_name -> commit hash of `base_branch_name` at the time `branch_name`
    /// was pushed or last restacked. Used as the rebase stop point so amending
    /// or rebasing a base branch replays only the child branch's own commits.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    base_heads: HashMap<String, String>,
}

/// The recorded stack relationships, or a refusal.
///
/// This returned `StackMeta` and could not fail. A `stack.json` that was
/// present but unreadable, or present and not valid JSON, became
/// `StackMeta::default()` -- an empty map, indistinguishable from a repository
/// that has no stacks at all.
///
/// Which would be survivable if nothing wrote the value back. `execute_push`
/// inserts one entry into whatever this returns and saves it, so one corrupt
/// byte in `stack.json` meant the next `stack push` rewrote the file with a
/// single base and silently destroyed every other stack relationship in the
/// repository.
///
/// A missing file is still an empty map, because that is what it means. The
/// distinction the old code could not make is between "there are no stacks"
/// and "I could not find out", and only the first one is safe to write over.
fn load_stack_meta(repo_root: &std::path::Path) -> Result<StackMeta, LitError> {
    let path = stack_meta_path(repo_root);
    if !path.exists() {
        return Ok(StackMeta::default());
    }
    let data = std::fs::read_to_string(&path).map_err(|e| {
        LitError::io(format!(
            "stack.json exists but could not be read, so the stack relationships are \
             unknown and must not be overwritten: {}",
            e
        ))
    })?;
    serde_json::from_str(&data).map_err(|e| {
        LitError::general(format!(
            "stack.json is not valid JSON, so the stack relationships are unknown and \
             must not be overwritten. Repair or remove it: {}",
            e
        ))
    })
}

fn save_stack_meta(repo_root: &std::path::Path, meta: &StackMeta) -> Result<(), LitError> {
    let path = stack_meta_path(repo_root);
    let data = serde_json::to_string_pretty(meta)
        .map_err(|e| LitError::general(format!("Failed to serialize stack meta: {}", e)))?;
    crate::commands::transaction::record_path_before_write(repo_root, &path)?;
    std::fs::write(path, data)
        .map_err(|e| LitError::io(format!("Failed to write stack meta: {}", e)))?;
    Ok(())
}

/// Order all stacked `(branch, base)` pairs parent-before-child so every base
/// branch is restacked before any branch stacked on top of it.
///
/// Fails if `stack.json` contains a cycle (including a self-loop).
fn topological_stack_order(meta: &StackMeta) -> Result<Vec<(String, String)>, LitError> {
    fn visit(
        branch: &str,
        bases: &HashMap<String, String>,
        state: &mut HashMap<String, u8>,
        order: &mut Vec<(String, String)>,
    ) -> Result<(), LitError> {
        match state.get(branch).copied() {
            Some(2) => return Ok(()),
            Some(1) => {
                return Err(LitError::general(format!(
                    "Stack metadata contains a cycle involving branch '{}'",
                    branch
                ))
                .with_details(ErrorDetails::names(vec![branch.to_string()])));
            }
            _ => {}
        }
        state.insert(branch.to_string(), 1);
        if let Some(base) = bases.get(branch) {
            if bases.contains_key(base) {
                visit(base, bases, state, order)?;
            }
            order.push((branch.to_string(), base.clone()));
        }
        state.insert(branch.to_string(), 2);
        Ok(())
    }

    let mut keys: Vec<String> = meta.bases.keys().cloned().collect();
    keys.sort();

    let mut state: HashMap<String, u8> = HashMap::new();
    let mut order: Vec<(String, String)> = Vec::with_capacity(keys.len());
    for branch in &keys {
        visit(branch, &meta.bases, &mut state, &mut order)?;
    }
    Ok(order)
}

/// List all stacks
pub fn execute_list() -> Result<StackResponse, LitError> {
    let repo_root = find_repo_root()?;
    let meta = load_stack_meta(&repo_root)?;
    let current = get_current_branch(&repo_root).ok();
    let refs = list_refs(&repo_root, "heads").unwrap_or_default();

    // Build adjacency: find root branches (no base or base not in stack)
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut roots: Vec<String> = Vec::new();

    for (branch, base) in &meta.bases {
        children
            .entry(base.clone())
            .or_default()
            .push(branch.clone());
    }
    for ch in children.values_mut() {
        ch.sort();
    }

    // Find roots: branches that are bases but not stacked on anything
    for base in meta.bases.values() {
        if !meta.bases.contains_key(base) && !roots.contains(base) {
            roots.push(base.clone());
        }
    }
    roots.sort();

    let mut stacks = Vec::new();
    for root in &roots {
        let mut stack = Vec::new();
        let mut queue = vec![root.clone()];
        let mut visited: HashSet<String> = HashSet::new();
        while let Some(branch) = queue.pop() {
            if !visited.insert(branch.clone()) {
                continue;
            }
            let head = refs
                .iter()
                .find(|r| r.name == branch)
                .map(|r| r.hash.clone())
                .unwrap_or_else(|| "unknown".to_string());
            stack.push(StackEntry {
                name: branch.clone(),
                base: meta.bases.get(&branch).cloned(),
                head,
                is_current: Some(&branch) == current.as_ref(),
            });
            if let Some(ch) = children.get(&branch) {
                for c in ch.iter().rev() {
                    queue.push(c.clone());
                }
            }
        }
        if stack.len() > 1 {
            stacks.push(stack);
        }
    }

    Ok(StackResponse::List { stacks })
}

/// Push a new branch onto the current branch (creating a stacked branch)
pub fn execute_push(name: String) -> Result<StackResponse, LitError> {
    let repo_root = find_repo_root()?;
    let current = get_current_branch(&repo_root)?;
    let head_hash = read_head(&repo_root)?;

    // Create the new branch at HEAD. "Create" is the word in the comment and
    // was not what the code did: `write_ref` is unconditional, so pushing a
    // stack entry whose name was already a branch moved that branch to HEAD.
    crate::commands::branch::refuse_if_branch_exists(&repo_root, &name)?;
    write_ref(&repo_root, &format!("heads/{}", name), &head_hash)?;

    // Record stack relationship and base tip hash so future restacks know the
    // exact commit where this stacked branch diverged from its base.
    let mut meta = load_stack_meta(&repo_root)?;
    meta.bases.insert(name.clone(), current.clone());
    meta.base_heads.insert(name.clone(), head_hash.clone());
    save_stack_meta(&repo_root, &meta)?;

    // Checkout the new branch.
    //
    // Second of the two hand-rolled HEAD writes this release removed; see the
    // note in `clone.rs`. This one also wrote no trailing newline, where every
    // other writer does -- harmless today because `read_head` trims, and
    // exactly the kind of divergence that having one writer prevents.
    crate::core::refs::update_head(&repo_root, &name)?;

    Ok(StackResponse::Push {
        branch: name,
        base: current,
        message: "Stacked branch created".to_string(),
    })
}

/// Restack: cascade-rebase all stacked branches onto their updated bases in
/// topological (parent-before-child) order.
///
/// Uses the per-branch `base_heads` recorded in `stack.json` as the rebase stop
/// point (`rebase --onto <base_tip> <old_base_head>`), so amending or rebasing
/// a base branch replays only each child branch's own commits rather than
/// duplicating its base's pre-rewrite commits.
///
/// If any branch encounters a merge conflict, restacking pauses on that branch
/// with `.ironvcs/rebase/` active. After resolving conflicts and running
/// `rebase --continue`, re-running `stack restack` finishes the remaining
/// downstream branches cleanly.
pub fn execute_restack() -> Result<StackResponse, LitError> {
    let repo_root = find_repo_root()?;

    // Guard against clobbering an active rebase or merge conflict session.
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

    let mut meta = load_stack_meta(&repo_root)?;
    if meta.bases.is_empty() {
        return Ok(StackResponse::Restack {
            branches: Vec::new(),
            up_to_date: Vec::new(),
            has_conflicts: false,
            paused_branch: None,
            conflicts: Vec::new(),
            remaining_branches: Vec::new(),
            message: "No stacked branches to restack".to_string(),
            warnings: Vec::new(),
        });
    }

    let ordered = topological_stack_order(&meta)?;

    // Refuse before switching branches or moving refs if the working tree or
    // index has uncommitted changes.
    let st = crate::commands::status::execute_at(repo_root.clone())?;
    if !st.staged.is_empty() || !st.staged_deletions.is_empty() || !st.modified.is_empty() {
        let mut dirty = Vec::new();
        dirty.extend(st.staged);
        dirty.extend(st.staged_deletions);
        dirty.extend(st.modified);
        dirty.sort();
        dirty.dedup();
        let dirty_paths: Vec<std::path::PathBuf> =
            dirty.iter().map(|p| repo_root.join(p)).collect();
        return Err(LitError::general(format!(
            "Cannot restack with uncommitted changes in: {}. Commit or stash them first.",
            dirty.join(", ")
        ))
        .with_details(ErrorDetails::paths(&repo_root, dirty_paths)));
    }

    // Pre-flight validation of branch refs so a missing base branch aborts
    // before any upstream ref has been rewritten.
    let mut warnings: Vec<String> = Vec::new();
    let mut active_plan: Vec<(String, String)> = Vec::new();
    for (branch, base) in ordered {
        if read_ref(&repo_root, &format!("heads/{}", branch)).is_err() {
            warnings.push(format!(
                "Skipping stacked branch '{}' because its ref no longer exists",
                branch
            ));
            continue;
        }
        if read_ref(&repo_root, &format!("heads/{}", base)).is_err() {
            return Err(LitError::general(format!(
                "Cannot restack '{}' because its base branch '{}' does not exist",
                branch, base
            ))
            .with_details(ErrorDetails::names(vec![branch, base])));
        }
        active_plan.push((branch, base));
    }

    if active_plan.is_empty() {
        return Ok(StackResponse::Restack {
            branches: Vec::new(),
            up_to_date: Vec::new(),
            has_conflicts: false,
            paused_branch: None,
            conflicts: Vec::new(),
            remaining_branches: Vec::new(),
            message: "No active stacked branches to restack".to_string(),
            warnings,
        });
    }

    let original_branch = get_current_branch(&repo_root).ok();
    let original_detached = if original_branch.is_none() {
        read_head(&repo_root).ok()
    } else {
        None
    };

    let store = ObjectStore::new(&repo_root);
    let mut restacked: Vec<String> = Vec::new();
    let mut up_to_date: Vec<String> = Vec::new();

    for (idx, (branch, base)) in active_plan.iter().enumerate() {
        let base_tip = read_ref(&repo_root, &format!("heads/{}", base))?;
        let branch_tip = read_ref(&repo_root, &format!("heads/{}", branch))?;
        let base_obj = ObjectHash::from_hex(base_tip.clone());
        let branch_obj = ObjectHash::from_hex(branch_tip.clone());

        if is_ancestor(&store, &base_obj, &branch_obj)? {
            if meta.base_heads.get(branch).map(String::as_str) != Some(base_tip.as_str()) {
                meta.base_heads.insert(branch.clone(), base_tip);
                save_stack_meta(&repo_root, &meta)?;
            }
            up_to_date.push(branch.clone());
            continue;
        }

        // Prefer the recorded base tip hash when it is still an ancestor of
        // `branch_tip` so an amended or rebased base never drags its old
        // commits into `branch`'s replay list. Fall back to the merge base for
        // stacks created before `base_heads` was persisted.
        let recorded_stop = meta.base_heads.get(branch).and_then(|recorded| {
            let rec_obj = ObjectHash::from_hex(recorded.clone());
            if store.exists(&rec_obj) && is_ancestor(&store, &rec_obj, &branch_obj).unwrap_or(false)
            {
                Some(recorded.clone())
            } else {
                None
            }
        });

        let stop_hash = match recorded_stop {
            Some(stop) => stop,
            None => match find_merge_base(&store, &branch_obj, &base_obj)? {
                Some(mb) => mb.to_string(),
                None => {
                    return Err(LitError::general(format!(
                        "{} and {} share no common commit, so there is no point to rebase from",
                        branch_obj.short(),
                        base_obj.short()
                    )));
                }
            },
        };

        // Zero unique commits on this stacked branch: fast-forward directly to
        // its base tip (syncing the working tree if this branch is checked out).
        if branch_tip == stop_hash {
            let on_this_branch =
                get_current_branch(&repo_root).ok().as_deref() == Some(branch.as_str());
            if on_this_branch {
                let prev_tracked = crate::core::worktree::tracked_paths(
                    &repo_root,
                    "this stack restack",
                    &mut warnings,
                );
                write_ref(&repo_root, &format!("heads/{}", branch), &base_tip)?;
                crate::core::worktree::restore_to_commit(
                    &repo_root,
                    &store,
                    &base_obj,
                    &prev_tracked,
                )?;
            } else {
                write_ref(&repo_root, &format!("heads/{}", branch), &base_tip)?;
            }
            meta.base_heads.insert(branch.clone(), base_tip);
            save_stack_meta(&repo_root, &meta)?;
            restacked.push(branch.clone());
            continue;
        }

        // Switch to the stacked branch and replay only `stop_hash..branch_tip`
        // onto `base_tip`.
        if get_current_branch(&repo_root).ok().as_deref() != Some(branch.as_str()) {
            let co = crate::commands::checkout::execute_at(
                repo_root.clone(),
                branch.clone(),
                false,
                false,
            )?;
            warnings.extend(co.warnings);
        }

        let resp = crate::commands::rebase::execute(
            Some(stop_hash),
            false,
            Some(base_tip.clone()),
            false,
            false,
        )?;
        warnings.extend(resp.warnings);

        if resp.has_conflicts {
            let remaining_branches: Vec<String> = active_plan[idx + 1..]
                .iter()
                .map(|(b, _)| b.clone())
                .collect();
            let prog = crate::progname::get();
            return Ok(StackResponse::Restack {
                branches: restacked,
                up_to_date,
                has_conflicts: true,
                paused_branch: Some(branch.clone()),
                conflicts: resp.conflicts,
                remaining_branches,
                message: format!(
                    "CONFLICT: Restack paused on '{}' (base '{}'). Resolve conflicts and run \
                     `{} rebase --continue`, then re-run `{} stack restack` to finish the rest \
                     of the stack.",
                    branch, base, prog, prog
                ),
                warnings,
            });
        }

        meta.base_heads.insert(branch.clone(), base_tip);
        save_stack_meta(&repo_root, &meta)?;
        restacked.push(branch.clone());
    }

    // Restore the caller's original branch (or detached commit) so the working
    // tree and HEAD reflect the updated tip of where they started.
    if let Some(orig) = original_branch {
        if get_current_branch(&repo_root).ok().as_deref() != Some(orig.as_str()) {
            let co = crate::commands::checkout::execute_at(repo_root.clone(), orig, false, false)?;
            warnings.extend(co.warnings);
        }
    } else if let Some(orig_hash) = original_detached {
        if get_current_branch(&repo_root).is_ok() {
            let co =
                crate::commands::checkout::execute_at(repo_root.clone(), orig_hash, false, false)?;
            warnings.extend(co.warnings);
        }
    }

    let message = if restacked.is_empty() {
        "All stacked branches are already up to date".to_string()
    } else if up_to_date.is_empty() {
        format!("Restacked {} branch(es)", restacked.len())
    } else {
        format!(
            "Restacked {} branch(es); {} already up to date",
            restacked.len(),
            up_to_date.len()
        )
    };

    Ok(StackResponse::Restack {
        branches: restacked,
        up_to_date,
        has_conflicts: false,
        paused_branch: None,
        conflicts: Vec::new(),
        remaining_branches: Vec::new(),
        message,
        warnings,
    })
}

/// Show the stack containing the current branch
pub fn execute_show() -> Result<StackResponse, LitError> {
    let repo_root = find_repo_root()?;
    let current = get_current_branch(&repo_root)?;
    let meta = load_stack_meta(&repo_root)?;
    let refs = list_refs(&repo_root, "heads").unwrap_or_default();

    // Walk up to find root (with cycle guard)
    let mut root = current.clone();
    let mut seen_up: HashSet<String> = HashSet::new();
    seen_up.insert(root.clone());
    while let Some(base) = meta.bases.get(&root) {
        if !seen_up.insert(base.clone()) {
            return Err(LitError::general(format!(
                "Stack metadata contains a cycle involving branch '{}'",
                base
            ))
            .with_details(ErrorDetails::names(vec![base.clone()])));
        }
        root = base.clone();
    }

    // Walk down to collect full stack deterministically
    let mut stack = Vec::new();
    let mut queue = vec![root];
    let mut visited: HashSet<String> = HashSet::new();
    while let Some(branch) = queue.pop() {
        if !visited.insert(branch.clone()) {
            continue;
        }
        let head = refs
            .iter()
            .find(|r| r.name == branch)
            .map(|r| r.hash.clone())
            .unwrap_or_else(|| "unknown".to_string());
        stack.push(StackEntry {
            name: branch.clone(),
            base: meta.bases.get(&branch).cloned(),
            head,
            is_current: branch == current,
        });
        let mut children: Vec<String> = meta
            .bases
            .iter()
            .filter(|(_, base)| *base == &branch)
            .map(|(child, _)| child.clone())
            .collect();
        children.sort();
        for child in children.into_iter().rev() {
            queue.push(child);
        }
    }

    Ok(StackResponse::Show { stack })
}
