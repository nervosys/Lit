use crate::core::{
    find_repo_root, list_refs, read_ref, update_head, write_ref, Object, ObjectHash, Tree,
};
use crate::response::CheckoutResponse;
use crate::storage::{Index, ObjectStore};
use std::fs;
use std::path::Path;

pub fn execute(
    target: String,
    create_new: bool,
) -> Result<CheckoutResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, target, create_new)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    target: String,
    create_new: bool,
) -> Result<CheckoutResponse, crate::errors::LitError> {
    if create_new {
        use crate::core::read_head;
        let head_hash = read_head(&repo_root)?;
        write_ref(&repo_root, &format!("heads/{}", target), &head_hash)?;
        update_head(&repo_root, &target)?;
        checkout_commit(&repo_root, &ObjectHash::from_hex(head_hash))?;
        Ok(CheckoutResponse {
            target,
            is_new_branch: true,
            is_detached: false,
        })
    } else if let Ok(commit_hash) = read_ref(&repo_root, &format!("heads/{}", target)) {
        update_head(&repo_root, &target)?;
        checkout_commit(&repo_root, &ObjectHash::from_hex(commit_hash))?;
        Ok(CheckoutResponse {
            target,
            is_new_branch: false,
            is_detached: false,
        })
    } else {
        match resolve_remote(&repo_root, &target)? {
            // `<target>` names exactly one remote's branch. Create the local
            // branch at that tip and switch to it, which is the only outcome
            // that leaves the caller able to commit: a clone fetched these
            // refs, and before this a branch it had just fetched could not be
            // checked out by name at all -- the name fell through to the hash
            // path below, was wrapped unvalidated as an object ID, and came
            // back as a missing object. The caller had to read the
            // remote-tracking ref itself and check out the raw hash.
            Remote::Branch { hash, .. } => {
                write_ref(&repo_root, &format!("heads/{}", target), &hash)?;
                update_head(&repo_root, &target)?;
                checkout_commit(&repo_root, &ObjectHash::from_hex(hash))?;
                Ok(CheckoutResponse {
                    target,
                    is_new_branch: true,
                    is_detached: false,
                })
            }
            // Spelled `<remote>/<branch>`. That names a remote-tracking ref,
            // which cannot be committed to, so this is detached on purpose
            // rather than silently creating a local branch under a name
            // containing a slash.
            Remote::Tracking { hash } => {
                checkout_commit(&repo_root, &ObjectHash::from_hex(hash.clone()))?;
                use crate::core::set_head_detached;
                set_head_detached(&repo_root, &hash)?;
                Ok(CheckoutResponse {
                    target,
                    is_new_branch: false,
                    is_detached: true,
                })
            }
            // Several remotes have a branch by this name. Picking one would be
            // a guess about which history the caller meant, and the wrong
            // guess looks like a successful checkout of the wrong code.
            Remote::Ambiguous(remotes) => Err(format!(
                "'{}' is a branch on more than one remote ({}), so which one is meant is ambiguous. \
                 Name it as <remote>/{} to choose.",
                target,
                remotes.join(", "),
                target
            )
            .into()),
            Remote::None => {
                // Not a branch, and not a remote branch. Before treating it as
                // a commit, check that it could be one: `ObjectHash::from_hex`
                // validates nothing, so `checkout typo` used to be reported as
                // a missing object, which reads as a corrupt repository rather
                // than a name that does not exist.
                if !is_object_hash(&target) {
                    return Err(format!(
                        "'{}' is not a branch, a remote branch, or a commit hash. \
                         Branch names come from `branch`; a commit hash is {} hex characters.",
                        target,
                        ObjectHash::HEX_LEN
                    )
                    .into());
                }
                let hash = ObjectHash::from_hex(target.clone());
                checkout_commit(&repo_root, &hash)?;
                use crate::core::set_head_detached;
                set_head_detached(&repo_root, &target)?;
                Ok(CheckoutResponse {
                    target,
                    is_new_branch: false,
                    is_detached: true,
                })
            }
        }
    }
}

/// Could `target` be a commit ID at all?
///
/// The object store looks hashes up by exact key -- it resolves no prefixes --
/// so anything that is not the full hex form was never going to be found, and
/// saying so beats reporting a missing object.
fn is_object_hash(target: &str) -> bool {
    target.len() == ObjectHash::HEX_LEN && target.chars().all(|c| c.is_ascii_hexdigit())
}

/// What a target that is not a local branch turned out to be.
enum Remote {
    /// One remote has a branch by this name.
    Branch { hash: String },
    /// The target was spelled `<remote>/<branch>` and names a tracking ref.
    Tracking { hash: String },
    /// More than one remote has a branch by this name.
    Ambiguous(Vec<String>),
    /// No remote-tracking ref matches.
    None,
}

/// Resolve `target` against the remote-tracking refs.
///
/// Both spellings are accepted because both are things a caller has in hand: a
/// bare branch name is what `clone` reports and what a human types, and
/// `<remote>/<branch>` is what `branch --all` prints.
fn resolve_remote(
    repo_root: &std::path::Path,
    target: &str,
) -> Result<Remote, crate::errors::LitError> {
    // One listing, not one `read_ref` per remote: this also has to find the
    // remote names, and an encrypted repository keeps its refs in an index
    // rather than as files, so walking directories would miss them.
    let refs = list_refs(repo_root, "remotes")?;

    // An exact `<remote>/<branch>` hit wins over the bare-name search. It is
    // the more specific spelling, so treating it as ambiguous would make the
    // disambiguation this function suggests useless.
    if let Some(r) = refs.iter().find(|r| r.name == target) {
        return Ok(Remote::Tracking {
            hash: r.hash.clone(),
        });
    }

    let suffix = format!("/{}", target);
    let mut matches: Vec<&crate::core::refs::Reference> =
        refs.iter().filter(|r| r.name.ends_with(&suffix)).collect();
    matches.sort_by(|a, b| a.name.cmp(&b.name));

    match matches.len() {
        0 => Ok(Remote::None),
        1 => Ok(Remote::Branch {
            hash: matches[0].hash.clone(),
        }),
        _ => Ok(Remote::Ambiguous(
            matches
                .iter()
                .map(|r| r.name.strip_suffix(&suffix).unwrap_or(&r.name).to_string())
                .collect(),
        )),
    }
}

fn checkout_commit(
    repo_root: &Path,
    commit_hash: &ObjectHash,
) -> Result<(), crate::errors::LitError> {
    let store = ObjectStore::new(repo_root);

    // Read commit
    let commit = match store.read(commit_hash)? {
        Object::Commit(c) => c,
        _ => return Err("Not a commit".into()),
    };

    // Read tree
    let tree = match store.read(&commit.tree)? {
        Object::Tree(t) => t,
        _ => return Err("Not a tree".into()),
    };

    // Update the working directory and the index in one walk.
    //
    // These were two walks, and only this one recursed. The index was rebuilt
    // from the root tree's entries alone, keyed by entry name, so a
    // subdirectory was recorded as though it were a file — `src` with the
    // subtree's hash — and the blobs beneath it got no entry at all. `status`
    // then called `fs::read` on a directory and failed outright, so any
    // repository with a subdirectory was broken by a checkout. Populating the
    // index from the same recursion that writes the files keeps the two in
    // step by construction.
    let mut index = Index::new();
    checkout_tree(repo_root, &tree, &store, "", &mut index)?;
    index.save(repo_root)?;

    Ok(())
}

/// Write a tree to the working directory, recording each blob in `index`
/// under its full path.
fn checkout_tree(
    repo_root: &Path,
    tree: &Tree,
    store: &ObjectStore,
    prefix: &str,
    index: &mut Index,
) -> Result<(), crate::errors::LitError> {
    for entry in &tree.entries {
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{}/{}", prefix, entry.name)
        };

        let full_path = repo_root.join(&path);

        match entry.object_type.as_str() {
            "blob" => {
                // Write file
                let blob = match store.read(&entry.hash)? {
                    Object::Blob(b) => b,
                    _ => return Err("Expected blob".into()),
                };

                if let Some(parent) = full_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed to create directory: {}", e))?;
                }

                fs::write(&full_path, &blob.content)
                    .map_err(|e| format!("Failed to write file: {}", e))?;

                index.add(path, entry.hash.to_string(), entry.mode.clone());
            }
            "tree" => {
                // Recursively checkout subtree
                let subtree = match store.read(&entry.hash)? {
                    Object::Tree(t) => t,
                    _ => return Err("Expected tree".into()),
                };

                checkout_tree(repo_root, &subtree, store, &path, index)?;
            }
            _ => {}
        }
    }

    Ok(())
}
