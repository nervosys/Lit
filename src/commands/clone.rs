use crate::core::{Object, ObjectHash};
use crate::errors::LitError;
use crate::network::transport::{self, RemoteRepo};
use crate::network::AirgapValidator;
use crate::response::CloneResponse;
use crate::storage::ObjectStore;
use std::fs;
use std::path::Path;

/// Options controlling branch selection, detached revision checkout, and
/// shallow history depth for `ironvcs clone`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloneOptions {
    /// Clone and checkout a single named branch instead of the remote default.
    pub branch: Option<String>,
    /// Checkout a specific remote branch, tag, or full commit hash in detached HEAD mode.
    pub rev: Option<String>,
    /// Create a shallow clone truncated to at most this many commits.
    pub depth: Option<usize>,
}

/// Clone `url` into `directory` with default options.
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
    execute_with_options(url, directory, CloneOptions::default())
}

/// Clone `url` into `directory` with explicit `--branch`, `--rev`, and `--depth` options.
pub fn execute_with_options(
    url: String,
    directory: Option<String>,
    options: CloneOptions,
) -> Result<CloneResponse, crate::errors::LitError> {
    if options.depth == Some(0) {
        return Err(LitError::invalid_input("Clone depth must be at least 1"));
    }
    if options.branch.is_some() && options.rev.is_some() {
        return Err(LitError::invalid_input(
            "Cannot specify both --branch and --rev on clone",
        ));
    }

    let (target, dir_name) = resolve_target(&url, directory)?;

    match clone_into(&url, &target, &dir_name, &options) {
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
    options: &CloneOptions,
) -> Result<CloneResponse, crate::errors::LitError> {
    let remote_repo = RemoteRepo::open(url)?;
    let remote_branches = remote_repo.list_branches()?;

    // Resolve `--branch` or `--rev` before creating the target directory so
    // an invalid branch/revision fails cleanly without touching disk.
    enum CheckoutTarget {
        DefaultBranch,
        NamedBranch { name: String, hash: String },
        DetachedRev { hash: String },
    }

    let (checkout_target, wants, branches_to_track) = if let Some(ref wanted_branch) =
        options.branch
    {
        let (_, hash) = remote_branches
            .iter()
            .find(|(name, _)| name == wanted_branch)
            .ok_or_else(|| {
                LitError::general(format!(
                    "Remote branch '{}' not found on '{}'",
                    wanted_branch, url
                ))
            })?;
        (
            CheckoutTarget::NamedBranch {
                name: wanted_branch.clone(),
                hash: hash.clone(),
            },
            vec![hash.clone()],
            vec![(wanted_branch.clone(), hash.clone())],
        )
    } else if let Some(ref wanted_rev) = options.rev {
        let resolved_hash = if let Some((_, h)) =
            remote_branches.iter().find(|(name, _)| name == wanted_rev)
        {
            h.clone()
        } else if let Ok(tags) = remote_repo.list_refs("tags") {
            if let Some(tag_ref) = tags.iter().find(|r| r.name == *wanted_rev) {
                tag_ref.hash.clone()
            } else if ObjectHash::is_valid_hex(wanted_rev) {
                wanted_rev.clone()
            } else {
                return Err(LitError::invalid_input(format!(
                    "Remote revision '{}' not found (pass a remote branch, tag, or full commit hash)",
                    wanted_rev
                )));
            }
        } else if ObjectHash::is_valid_hex(wanted_rev) {
            wanted_rev.clone()
        } else {
            return Err(LitError::invalid_input(format!(
                "Remote revision '{}' not found (pass a remote branch, tag, or full commit hash)",
                wanted_rev
            )));
        };
        (
            CheckoutTarget::DetachedRev {
                hash: resolved_hash.clone(),
            },
            vec![resolved_hash],
            Vec::new(),
        )
    } else {
        let wants: Vec<String> = remote_branches.iter().map(|(_, h)| h.clone()).collect();
        (
            CheckoutTarget::DefaultBranch,
            wants,
            remote_branches.clone(),
        )
    };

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

    // Download objects (bounded by `--depth` when specified)
    let local_store = ObjectStore::new(target);
    let needed = remote_repo.negotiate_download_with_depth(&local_store, &wants, options.depth)?;
    let total_transferred = remote_repo.download_objects(&local_store, &needed)?;

    // Record shallow boundary commits (commits whose parents were intentionally omitted)
    if options.depth.is_some() {
        let mut shallow_boundaries = Vec::new();
        for hash in &needed {
            if let Ok(Object::Commit(commit)) = local_store.read(hash) {
                if commit.parents.iter().any(|p| !local_store.exists(p)) {
                    shallow_boundaries.push(hash.as_str().to_string());
                }
            }
        }
        transport::write_shallow_commits(target, &shallow_boundaries)?;
    }

    // Create remote-tracking refs
    for (branch_name, hash) in &branches_to_track {
        transport::update_remote_tracking_ref(target, "origin", branch_name, hash)?;
    }

    let mut head_branch = None;
    let mut head_commit = None;

    match checkout_target {
        CheckoutTarget::NamedBranch { name, hash } => {
            crate::core::refs::write_ref(target, &format!("heads/{}", name), &hash)?;
            crate::core::refs::update_head(target, &name)?;
            crate::core::worktree::restore_to_commit(
                target,
                &local_store,
                &ObjectHash::from_hex(hash.clone()),
                &[],
            )?;
            head_branch = Some(name);
            head_commit = Some(hash);
        }
        CheckoutTarget::DetachedRev { hash } => {
            let commit_hash = match local_store.read(&ObjectHash::from_hex(hash.clone()))? {
                Object::Commit(_) => hash,
                Object::Tag(tag) => {
                    let peeled = tag.target.as_str().to_string();
                    match local_store.read(&tag.target)? {
                        Object::Commit(_) => peeled,
                        _ => {
                            return Err(LitError::invalid_input(
                                "Clone --rev target is not a commit",
                            ))
                        }
                    }
                }
                _ => {
                    return Err(LitError::invalid_input(
                        "Clone --rev target is not a commit",
                    ))
                }
            };
            crate::core::refs::set_head_detached(target, &commit_hash)?;
            crate::core::worktree::restore_to_commit(
                target,
                &local_store,
                &ObjectHash::from_hex(commit_hash.clone()),
                &[],
            )?;
            head_commit = Some(commit_hash);
        }
        CheckoutTarget::DefaultBranch => {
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

            if let Some((_, hash)) = branches_to_track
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

                crate::core::worktree::restore_to_commit(
                    target,
                    &local_store,
                    &ObjectHash::from_hex(hash.clone()),
                    &[],
                )?;
                head_branch = Some(default_branch);
                head_commit = Some(hash.clone());
            }
        }
    }

    let branches_cloned: Vec<String> = branches_to_track.into_iter().map(|(n, _)| n).collect();
    let depth_note = options
        .depth
        .map(|d| format!(", depth {}", d))
        .unwrap_or_default();

    Ok(CloneResponse {
        url: url.to_string(),
        directory: dir_name.to_string(),
        branches_cloned: branches_cloned.clone(),
        objects_transferred: total_transferred,
        head_branch,
        head_commit,
        message: format!(
            "Cloned into '{}'\n  {} objects, {} branches{}",
            dir_name,
            total_transferred,
            branches_cloned.len(),
            depth_note
        ),
    })
}
