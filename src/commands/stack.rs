use crate::core::{find_repo_root, get_current_branch, list_refs, read_head, write_ref};
use crate::errors::LitError;
use crate::response::CommandResponse;
use serde::{Deserialize, Serialize};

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
        message: String,
    },
    Show {
        stack: Vec<StackEntry>,
    },
}

impl CommandResponse for StackResponse {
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
            StackResponse::Restack { branches, message } => {
                let mut out = format!("{}\n", message);
                for b in branches {
                    out.push_str(&format!("  Restacked: {}\n", b));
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

/// Stack metadata: maps branch -> base branch
#[derive(Debug, Default, Serialize, Deserialize)]
struct StackMeta {
    /// branch_name -> base_branch_name
    bases: std::collections::HashMap<String, String>,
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
    std::fs::write(path, data)
        .map_err(|e| LitError::io(format!("Failed to write stack meta: {}", e)))?;
    Ok(())
}

/// List all stacks
pub fn execute_list() -> Result<StackResponse, LitError> {
    let repo_root = find_repo_root()?;
    let meta = load_stack_meta(&repo_root)?;
    let current = get_current_branch(&repo_root).ok();
    let refs = list_refs(&repo_root, "heads").unwrap_or_default();

    // Build adjacency: find root branches (no base or base not in stack)
    let mut children: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut roots: Vec<String> = Vec::new();

    for (branch, _base) in &meta.bases {
        children
            .entry(_base.clone())
            .or_default()
            .push(branch.clone());
    }

    // Find roots: branches that are bases but not stacked on anything
    for base in meta.bases.values() {
        if !meta.bases.contains_key(base) && !roots.contains(base) {
            roots.push(base.clone());
        }
    }

    let mut stacks = Vec::new();
    for root in &roots {
        let mut stack = Vec::new();
        let mut queue = vec![root.clone()];
        while let Some(branch) = queue.pop() {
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
                for c in ch {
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

    // Record stack relationship
    let mut meta = load_stack_meta(&repo_root)?;
    meta.bases.insert(name.clone(), current.clone());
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

/// Restack: rebase all child branches after amending/editing commits.
///
/// Not implemented, and it now says so instead of claiming to have done it.
///
/// The previous body read both refs into `let _base_hash` and
/// `let _branch_hash`, discarded them, pushed every branch name onto a
/// `restacked` list and returned "All stacked branches restacked". Its own
/// comment said "In a full implementation, this would rebase branch onto
/// base". So the command rebased nothing, and reported every stacked branch
/// as rebased -- unconditionally, with no failure needed to trigger it. An
/// agent running `stack restack` after amending a base commit was told its
/// stack was consistent when none of it had moved.
///
/// Refusing is the same call made for `rebase` on a real conflict and for
/// the transaction WAL: a code path that reads as though it handles a case
/// and handles it by doing nothing is worse than its absence.
pub fn execute_restack() -> Result<StackResponse, LitError> {
    let repo_root = find_repo_root()?;
    let meta = load_stack_meta(&repo_root)?;

    let mut stacked: Vec<String> = meta.bases.keys().cloned().collect();
    stacked.sort();

    Err(LitError::not_implemented(format!(
        "`stack restack` is not implemented: it does not rebase anything. It previously \
         reported every stacked branch as restacked without touching any of them. There \
         {} stacked branch(es) recorded{}{}.",
        if stacked.len() == 1 { "is 1" } else { "are" },
        if stacked.len() == 1 {
            String::new()
        } else {
            format!(" ({})", stacked.len())
        },
        if stacked.is_empty() {
            String::new()
        } else {
            format!(": {}", stacked.join(", "))
        }
    )))
}

/// Show the stack containing the current branch
pub fn execute_show() -> Result<StackResponse, LitError> {
    let repo_root = find_repo_root()?;
    let current = get_current_branch(&repo_root)?;
    let meta = load_stack_meta(&repo_root)?;
    let refs = list_refs(&repo_root, "heads").unwrap_or_default();

    // Walk up to find root
    let mut root = current.clone();
    while let Some(base) = meta.bases.get(&root) {
        root = base.clone();
    }

    // Walk down to collect full stack
    let mut stack = Vec::new();
    let mut queue = vec![root];
    while let Some(branch) = queue.pop() {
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
        for (child, base) in &meta.bases {
            if base == &branch {
                queue.push(child.clone());
            }
        }
    }

    Ok(StackResponse::Show { stack })
}
