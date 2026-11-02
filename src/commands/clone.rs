use crate::core::ObjectHash;
use crate::network::transport::{self, RemoteRepo};
use crate::network::AirgapValidator;
use crate::response::CloneResponse;
use crate::storage::ObjectStore;
use std::fs;
use std::path::Path;

/// Clone `url` into `directory`.
///
/// The directory this creates is removed again if the clone fails part way.
/// A clone is many round trips and any of them can fail -- a 403 from the
/// remote, a dropped connection, a bad object -- and what was left behind was
/// a `.lit/` with no objects in it: not a repository, but enough of one that
/// the next attempt refused the target as already existing. Nothing else is
/// touched, because `clone_into` refuses a target that already exists, so the
/// directory removed here is always one this call made.
pub fn execute(
    url: String,
    directory: Option<String>,
) -> Result<CloneResponse, crate::errors::LitError> {
    let (target, dir_name) = resolve_target(&url, directory)?;

    match clone_into(&url, &target, &dir_name) {
        Ok(response) => Ok(response),
        Err(e) => {
            if let Err(cleanup) = fs::remove_dir_all(&target) {
                // Report the clone's failure, not the cleanup's -- but say the
                // directory is still there, since the next attempt will refuse
                // it and the reason would otherwise be invisible.
                if cleanup.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!(
                        "{} (the partial clone in '{}' could not be removed: {})",
                        e.internal_message(),
                        dir_name,
                        cleanup
                    )
                    .into());
                }
            }
            Err(e)
        }
    }
}

/// Where the clone will go, without creating anything.
fn resolve_target(
    url: &str,
    directory: Option<String>,
) -> Result<(std::path::PathBuf, String), crate::errors::LitError> {
    let validator = AirgapValidator::new()?;
    validator.validate_transport(url)?;

    // Determine target directory
    let dir_name = if let Some(d) = directory {
        d
    } else {
        // Extract a sensible name from the URL
        let name = url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("repo")
            .trim_end_matches(".git")
            .trim_end_matches(".lit")
            .trim_end_matches(".ironvcs");
        if name.is_empty() {
            "repo".to_string()
        } else {
            name.to_string()
        }
    };

    // `join` discards the base when `dir_name` is absolute, which is how an
    // absolute `directory` argument lands where it was asked for rather than
    // under the working directory. `tests/commands/clone.rs` pins that.
    let target = std::env::current_dir()
        .map_err(|e| format!("Failed to get current directory: {}", e))?
        .join(&dir_name);

    if target.exists() {
        return Err(format!("Directory '{}' already exists", dir_name).into());
    }

    Ok((target, dir_name))
}

/// Everything that happens after the target directory is decided.
///
/// Every path out of here other than the final `Ok` leaves the caller to
/// remove `target`.
fn clone_into(
    url: &str,
    target: &Path,
    dir_name: &str,
) -> Result<CloneResponse, crate::errors::LitError> {
    let remote_repo = RemoteRepo::open(url)?;

    // Initialize the new repo
    fs::create_dir_all(target).map_err(|e| format!("Failed to create directory: {}", e))?;

    let original_dir =
        std::env::current_dir().map_err(|e| format!("Failed to get current directory: {}", e))?;
    std::env::set_current_dir(target).map_err(|e| format!("Failed to change directory: {}", e))?;

    let init_result = crate::commands::init::execute(false, None);
    std::env::set_current_dir(&original_dir)
        .map_err(|e| format!("Failed to restore directory: {}", e))?;
    init_result?;

    // Set up remote
    let remotes_config = serde_json::json!({
        "remotes": {
            "origin": {
                "url": url
            }
        }
    });
    fs::write(
        crate::core::layout::metadata_dir(target).join("remotes"),
        serde_json::to_string_pretty(&remotes_config)
            .map_err(|e| format!("Failed to serialize remotes: {}", e))?,
    )
    .map_err(|e| format!("Failed to write remotes config: {}", e))?;

    // Get remote branches and download objects
    let local_store = ObjectStore::new(target);
    let remote_branches = remote_repo.list_branches()?;

    let wants: Vec<String> = remote_branches.iter().map(|(_, h)| h.clone()).collect();
    let needed = remote_repo.negotiate_download(&local_store, &wants)?;
    let total_transferred = remote_repo.download_objects(&local_store, &needed)?;

    // Create remote-tracking refs
    for (branch_name, hash) in &remote_branches {
        transport::update_remote_tracking_ref(target, "origin", branch_name, hash)?;
    }

    // Determine default branch from remote HEAD
    let remote_head = remote_repo.read_head()?;
    let default_branch = if remote_head.starts_with("ref: refs/heads/") {
        remote_head
            .strip_prefix("ref: refs/heads/")
            .unwrap()
            .to_string()
    } else {
        "main".to_string()
    };

    // Set up local branch matching default
    let mut head_branch = None;
    let mut head_commit = None;
    if let Some((_, hash)) = remote_branches
        .iter()
        .find(|(name, _)| name == &default_branch)
    {
        crate::core::refs::write_ref(target, &format!("heads/{}", default_branch), hash)?;

        // `update_head`, not a hand-rolled `fs::write`.
        //
        // The raw write that was here produced the right bytes and put them in
        // the right place, and bypassed `write_ref_file`, which is what
        // applies the repository's encryption. In an encrypted repository this
        // left HEAD -- and so the checked-out branch name -- in plaintext.
        // Nothing failed, because `read_ref_file` deliberately reads an
        // unencrypted ref as it stands so that a repository predating
        // encryption still works, which is exactly what made this silent.
        crate::core::refs::update_head(target, &default_branch)?;

        checkout_tree(target, &ObjectHash::from_hex(hash.clone()), &local_store)?;
        head_branch = Some(default_branch.clone());
        head_commit = Some(hash.clone());
    }

    Ok(CloneResponse {
        url: url.to_string(),
        directory: dir_name.to_string(),
        branches_cloned: remote_branches.iter().map(|(n, _)| n.clone()).collect(),
        objects_transferred: total_transferred,
        head_branch,
        head_commit,
        message: format!(
            "Cloned into '{}'\n  {} objects, {} branches",
            dir_name,
            total_transferred,
            remote_branches.len()
        ),
    })
}

/// Checkout working tree from a commit
fn checkout_tree(
    repo_path: &Path,
    commit_hash: &ObjectHash,
    store: &ObjectStore,
) -> Result<(), crate::errors::LitError> {
    use crate::core::Object;

    let commit_obj = store.read(commit_hash)?;
    let commit = match commit_obj {
        Object::Commit(c) => c,
        _ => return Err("Expected commit object".into()),
    };

    let tree_obj = store.read(&commit.tree)?;
    let tree = match tree_obj {
        Object::Tree(t) => t,
        _ => return Err("Expected tree object".into()),
    };

    checkout_tree_recursive(repo_path, &tree, store, repo_path)
}

fn checkout_tree_recursive(
    base_path: &Path,
    tree: &crate::core::Tree,
    store: &ObjectStore,
    _repo_path: &Path,
) -> Result<(), crate::errors::LitError> {
    use crate::core::Object;

    for entry in &tree.entries {
        let entry_path = base_path.join(&entry.name);

        let obj = store.read(&entry.hash)?;
        match obj {
            Object::Blob(blob) => {
                if let Some(parent) = entry_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed to create directory: {}", e))?;
                }
                fs::write(&entry_path, &blob.content)
                    .map_err(|e| format!("Failed to write file '{}': {}", entry.name, e))?;
            }
            Object::Tree(subtree) => {
                fs::create_dir_all(&entry_path)
                    .map_err(|e| format!("Failed to create directory: {}", e))?;
                checkout_tree_recursive(&entry_path, &subtree, store, _repo_path)?;
            }
            _ => {}
        }
    }
    Ok(())
}
