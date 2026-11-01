use crate::core::{find_repo_root, get_current_branch, list_refs};
use crate::errors::LitError;
use crate::response::CommandResponse;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CleanResponse {
    pub removed: Vec<String>,
    pub message: String,
}

impl CommandResponse for CleanResponse {
    fn command_name(&self) -> &'static str {
        "clean"
    }
    fn human_readable(&self) -> String {
        if self.removed.is_empty() {
            "No empty branches to clean\n".to_string()
        } else {
            let mut out = format!("{}\n", self.message);
            for b in &self.removed {
                out.push_str(&format!("  Removed: {}\n", b));
            }
            out
        }
    }
}

/// Remove empty branches from the workspace.
/// A branch is considered "empty" if it points to the same commit as its
/// base/parent branch or is identical to the default branch.
pub fn execute(dry_run: bool) -> Result<CleanResponse, LitError> {
    let repo_root = find_repo_root()?;
    let current = get_current_branch(&repo_root)?;
    // Not `unwrap_or_default()`. An unreadable ref store became zero branches,
    // zero branches have nothing to clean, and `clean` then reported a clean
    // result for a repository whose branches it had not managed to read. The
    // same shape as the `verify` defect fixed earlier in this release.
    let refs = list_refs(&repo_root, "heads").map_err(|e| {
        LitError::general(format!(
            "the branch list could not be read, so there is no way to tell which branches \
             are empty: {}",
            e
        ))
    })?;

    // Load stack metadata to understand branch relationships
    let stack_meta_path = crate::core::layout::metadata_dir(&repo_root).join("stack.json");
    let stack_bases: std::collections::HashMap<String, String> = if stack_meta_path.exists() {
        #[derive(Deserialize)]
        struct SM {
            bases: std::collections::HashMap<String, String>,
        }
        // These two were `unwrap_or_default()` and an empty map. Losing the
        // stack bases does not make this command do less -- it makes it
        // delete more. A branch WITH a recorded base is compared against
        // that base; without one it falls through to the default-branch
        // comparison below, so a stacked branch sitting on the same commit
        // as `main` becomes "empty" and gets its ref deleted. The data this
        // command needs in order to refuse is the data it was discarding.
        let data = std::fs::read_to_string(&stack_meta_path).map_err(|e| {
            LitError::io(format!(
                "stack.json exists but could not be read, so which branches are stacked \
                 is unknown and deleting any of them is unsafe: {}",
                e
            ))
        })?;
        serde_json::from_str::<SM>(&data)
            .map(|s| s.bases)
            .map_err(|e| {
                LitError::general(format!(
                    "stack.json is not valid JSON, so which branches are stacked is unknown \
                 and deleting any of them is unsafe. Repair or remove it: {}",
                    e
                ))
            })?
    } else {
        std::collections::HashMap::new()
    };

    // Find branches that point to the same commit as their base
    let mut to_remove = Vec::new();
    let default_branch_hash = refs
        .iter()
        .find(|r| r.name == "main" || r.name == "master")
        .map(|r| r.hash.clone());

    for r in &refs {
        if r.name == current {
            continue; // Never remove current branch
        }
        if r.name == "main" || r.name == "master" {
            continue; // Never remove default branch
        }

        let is_empty = if let Some(base_name) = stack_bases.get(&r.name) {
            // Check if branch points to same commit as its stack base
            refs.iter()
                .find(|br| br.name == *base_name)
                .map(|br| br.hash == r.hash)
                .unwrap_or(false)
        } else if let Some(ref dh) = default_branch_hash {
            // Check if branch points to same commit as default branch
            &r.hash == dh
        } else {
            false
        };

        if is_empty {
            to_remove.push(r.name.clone());
        }
    }

    // `removed` is reported to the caller as a list of branches that are
    // gone, and `human_readable` prints "Removed: <name>" for each. The
    // deletion result was discarded, so a branch whose ref could not be
    // deleted was still named in that list -- the response claimed work that
    // had not happened. Only what was actually deleted goes in.
    let mut removed = Vec::new();
    let mut failed = Vec::new();
    if !dry_run {
        for name in &to_remove {
            match crate::core::delete_ref(&repo_root, &format!("heads/{}", name)) {
                Ok(()) => removed.push(name.clone()),
                Err(e) => failed.push(format!("{} ({})", name, e)),
            }
        }
    } else {
        removed = to_remove;
    }

    if !failed.is_empty() {
        return Err(LitError::general(format!(
            "{} branch(es) could not be deleted: {}. {} branch(es) were deleted and have \
             not been restored: {}.",
            failed.len(),
            failed.join(", "),
            removed.len(),
            if removed.is_empty() {
                "none".to_string()
            } else {
                removed.join(", ")
            }
        )));
    }

    let msg = if dry_run {
        format!("Would remove {} empty branch(es)", removed.len())
    } else {
        format!("Removed {} empty branch(es)", removed.len())
    };

    Ok(CleanResponse {
        removed,
        message: msg,
    })
}
