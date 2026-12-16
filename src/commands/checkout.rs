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
    force: bool,
) -> Result<CheckoutResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, target, create_new, force)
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
    force: bool,
) -> Result<CheckoutResponse, crate::errors::LitError> {
    if create_new {
        use crate::core::read_head;
        // `checkout -b` is a branch creation, and it was the one that could
        // replace a branch. `branch <name>` has refused this since it was
        // written; here the same `write_ref` moved an existing branch's tip to
        // HEAD and reported a successful checkout of a new branch.
        crate::commands::branch::refuse_if_branch_exists(&repo_root, &target)?;
        let head_hash = read_head(&repo_root)?;
        write_ref(&repo_root, &format!("heads/{}", target), &head_hash)?;
        update_head(&repo_root, &target)?;
        // Deliberately no `checkout_commit` here. The new branch starts at the
        // current HEAD, so the working tree and index already hold the right
        // content and rewriting them changes nothing -- except that it wrote
        // HEAD's version over every locally modified file, which is how
        // `checkout -b` came to destroy uncommitted work. Moving the ref and
        // HEAD is the whole operation.
        return Ok(CheckoutResponse {
            warnings: Vec::new(),
            target,
            is_new_branch: true,
            is_detached: false,
        });
    }

    // What the branch being left tracks, captured before anything moves HEAD.
    //
    // It lives here, above every path that switches, because it must be read
    // before HEAD moves and there are four such paths. Read inside
    // `checkout_commit` it was wrong for whichever callers moved HEAD first;
    // read here it is unambiguous for all of them.
    //
    // A failure is not fatal, for the same reason as in `reset`: the
    // consequence is that files absent from the target are left on disk, which
    // is the behaviour this command had until now, so it degrades instead of
    // refusing to switch branches.
    let mut warnings: Vec<String> = Vec::new();
    let previously_tracked = tracked_by_head(&repo_root, &mut warnings);

    if let Ok(commit_hash) = read_ref(&repo_root, &format!("heads/{}", target)) {
        let hash = ObjectHash::from_hex(commit_hash);
        refuse_if_work_would_be_lost(&repo_root, &hash, force, &target)?;
        // HEAD last. See the note on `checkout_commit`.
        checkout_commit(&repo_root, &hash, &previously_tracked)?;
        update_head(&repo_root, &target)?;
        Ok(CheckoutResponse {
            warnings,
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
                let object = ObjectHash::from_hex(hash.clone());
                refuse_if_work_would_be_lost(&repo_root, &object, force, &target)?;
                write_ref(&repo_root, &format!("heads/{}", target), &hash)?;
                // HEAD last. See the note on `checkout_commit`. Creating the
                // branch ref first is fine and deliberate: a ref nothing points
                // at is inert, where a HEAD pointing at a half-written tree is
                // not.
                checkout_commit(&repo_root, &object, &previously_tracked)?;
                update_head(&repo_root, &target)?;
                Ok(CheckoutResponse {
                    warnings,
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
                let object = ObjectHash::from_hex(hash.clone());
                refuse_if_work_would_be_lost(&repo_root, &object, force, &target)?;
                checkout_commit(&repo_root, &object, &previously_tracked)?;
                use crate::core::set_head_detached;
                set_head_detached(&repo_root, &hash)?;
                Ok(CheckoutResponse {
                    warnings,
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
                if !ObjectHash::is_valid_hex(&target) {
                    return Err(format!(
                        "'{}' is not a branch, a remote branch, or a commit hash. \
                         Branch names come from `branch`; a commit hash is {} hex characters (192 for legacy IDs).",
                        target,
                        ObjectHash::HEX_LEN
                    )
                    .into());
                }
                let hash = ObjectHash::from_hex(target.clone());
                refuse_if_work_would_be_lost(&repo_root, &hash, force, &target)?;
                checkout_commit(&repo_root, &hash, &previously_tracked)?;
                use crate::core::set_head_detached;
                set_head_detached(&repo_root, &target)?;
                Ok(CheckoutResponse {
                    warnings,
                    target,
                    is_new_branch: false,
                    is_detached: true,
                })
            }
        }
    }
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

/// Refuse a checkout that would overwrite uncommitted work.
///
/// Called by every path in `execute_at` that reaches `checkout_commit`. There
/// are four, and when this guard was introduced it was wired into two: the
/// branch path and `Remote::Branch`. `Remote::Tracking` and the raw-hash
/// `Remote::None` path called `checkout_commit` directly, so
/// `checkout <hash>` and `checkout origin/main` went on overwriting modified
/// files without a word -- the behaviour this function exists to prevent, and
/// which the release notes described as fixed.
///
/// The guard was not missed for want of attention; it was written, documented
/// and tested, for one caller shape. `create_new` is the only path that
/// legitimately skips it, and it does so by not calling `checkout_commit` at
/// all, which is the arrangement that makes the omission visible: if a path
/// writes the working tree, it comes through here first.
///
/// `checkout` wrote every blob of the target tree over whatever was on disk
/// and returned `{"status":"ok"}`. Driven before this guard existed: with an
/// uncommitted edit to `a.txt`, `checkout feature` reported success and the
/// edit was gone.
///
/// The test is whether the bytes on disk exist in history. A file whose disk
/// content matches the committed version is replaced harmlessly -- the old
/// content is still in HEAD. A file whose disk content matches neither the
/// committed version nor what the checkout would write holds work that exists
/// only on disk, and overwriting it destroys it outright.
///
/// Staging is deliberately *not* enough to make a file safe. `add` does write
/// a blob, so the content survives as an object -- but `checkout_commit`
/// rebuilds the index from the target tree, which destroys the only reference
/// to that hash. "Recoverable by hash" with the hash recorded nowhere is not
/// recoverable, and an earlier version of this guard let staged edits through
/// on exactly that reasoning. It was wrong, and `git` refuses this case too.
fn refuse_if_work_would_be_lost(
    repo_root: &Path,
    commit_hash: &ObjectHash,
    force: bool,
    target: &str,
) -> Result<(), crate::errors::LitError> {
    if force {
        return Ok(());
    }
    let store = ObjectStore::new(repo_root);

    let mut target_files = std::collections::BTreeMap::new();
    flatten_tree(
        &store,
        &tree_of(&store, commit_hash)?,
        "",
        &mut target_files,
    )?;

    // HEAD's own tree: the content that is already safely in history.
    let mut committed = std::collections::BTreeMap::new();
    if let Ok(head) = crate::core::read_head(repo_root) {
        let head_hash = ObjectHash::from_hex(head);
        if let Ok(head_tree) = tree_of(&store, &head_hash) {
            flatten_tree(&store, &head_tree, "", &mut committed)?;
        }
    }

    let mut at_risk = Vec::new();
    for (path, target_blob) in &target_files {
        let full_path = repo_root.join(path);
        if !full_path.exists() {
            // Nothing there to lose; the checkout creates it.
            continue;
        }
        let on_disk = match fs::read(&full_path) {
            Ok(bytes) => bytes,
            // Present but unreadable. It cannot be compared, so it cannot be
            // declared safe to overwrite.
            Err(_) => {
                at_risk.push(path.clone());
                continue;
            }
        };
        if on_disk == blob_bytes(&store, target_blob)? {
            // The checkout would write what is already there.
            continue;
        }
        let matches_history = match committed.get(path) {
            Some(head_blob) => on_disk == blob_bytes(&store, head_blob)?,
            None => false,
        };
        if !matches_history {
            at_risk.push(path.clone());
        }
    }

    // The files the checkout will *delete*, which this guard did not consider
    // at all.
    //
    // It only ever walked `target_files` -- what the checkout writes -- so a
    // file tracked on the current branch and absent from the target was outside
    // the question it asked. That was consistent while nothing was deleted;
    // now that the checkout removes those files, a local edit to one of them is
    // destroyable work and belongs in the same refusal.
    //
    // A file whose content matches HEAD is safe to delete: that content is in
    // history on the branch being left. A file that differs is not.
    for (path, head_blob) in &committed {
        if target_files.contains_key(path) {
            continue;
        }
        let full_path = repo_root.join(path);
        if !full_path.is_file() {
            continue;
        }
        let on_disk = match fs::read(&full_path) {
            Ok(bytes) => bytes,
            Err(_) => {
                at_risk.push(path.clone());
                continue;
            }
        };
        if on_disk != blob_bytes(&store, head_blob)? {
            at_risk.push(path.clone());
        }
    }

    at_risk.sort();
    at_risk.dedup();

    if at_risk.is_empty() {
        return Ok(());
    }

    // The names go in the message for the log and in `details` for the
    // caller. The message is sanitized to a fixed phrase on the way out, so
    // without the second half the caller is told that some files are at risk
    // and never which.
    Err(crate::errors::LitError::general(format!(
        "Checking out '{}' would overwrite or delete {} file(s) holding changes that \
         are not in any commit, so they could not be recovered afterwards: {}. Commit \
         them, stash them, or pass --force to discard them.",
        target,
        at_risk.len(),
        at_risk.join(", ")
    ))
    .with_details(crate::errors::ErrorDetails::paths(repo_root, &at_risk)))
}

fn tree_of(store: &ObjectStore, commit_hash: &ObjectHash) -> Result<Tree, crate::errors::LitError> {
    let commit = match store.read(commit_hash)? {
        Object::Commit(c) => c,
        _ => return Err("Not a commit".into()),
    };
    match store.read(&commit.tree)? {
        Object::Tree(t) => Ok(t),
        _ => Err("Not a tree".into()),
    }
}

fn blob_bytes(store: &ObjectStore, hash: &ObjectHash) -> Result<Vec<u8>, crate::errors::LitError> {
    match store.read(hash)? {
        Object::Blob(b) => Ok(b.content),
        _ => Err("Expected blob".into()),
    }
}

/// Every blob in `tree`, keyed by full path, following subtrees.
fn flatten_tree(
    store: &ObjectStore,
    tree: &Tree,
    prefix: &str,
    out: &mut std::collections::BTreeMap<String, ObjectHash>,
) -> Result<(), crate::errors::LitError> {
    for entry in &tree.entries {
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{}/{}", prefix, entry.name)
        };
        match entry.object_type.as_str() {
            "blob" => {
                out.insert(path, entry.hash.clone());
            }
            "tree" => {
                let subtree = match store.read(&entry.hash)? {
                    Object::Tree(t) => t,
                    _ => return Err("Expected tree".into()),
                };
                flatten_tree(store, &subtree, &path, out)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Write `commit_hash`'s tree to the working directory and the index, and
/// remove the files `previously_tracked` holds that it does not.
///
/// `previously_tracked` is passed in rather than read from HEAD here, and the
/// first version of this change got that wrong: it called `read_head` inside
/// this function, on the stated assumption that the caller moves HEAD
/// afterwards. That is true of one of the three callers. The other two run
/// `update_head` first, so HEAD already named the target, the set matched the
/// tree being written, and nothing was ever removed -- the branch-switch case,
/// which is the one that matters. Driving it is what caught that; the guard
/// half of the same change worked, so the refusal looked correct while the
/// removal silently did nothing.
///
/// An assumption about call order that holds for one caller is the defect shape
/// this release has found most often. Taking the set as an argument makes it
/// the caller's job to capture it before anything moves, which is checkable at
/// each call site instead of being a comment here.
/// The blobs tracked by the commit HEAD currently names, keyed by full path.
///
/// Empty when HEAD or its tree cannot be read, with a warning. Not being able
/// to tell what the current branch tracked means this checkout removes
/// nothing, which is what the command did until removal was added. Refusing to
/// switch branches over it would be a worse answer than switching and leaving
/// files behind.
fn tracked_by_head(
    repo_root: &Path,
    warnings: &mut Vec<String>,
) -> std::collections::BTreeMap<String, ObjectHash> {
    let store = ObjectStore::new(repo_root);
    let mut tracked = std::collections::BTreeMap::new();
    let head = match crate::core::read_head(repo_root) {
        Ok(head) => head,
        Err(e) => {
            // `read_head` is one of the functions that still returns a plain
            // `String` error, so there is no `internal_message` to ask for --
            // `e` *is* the authored text.
            warnings.push(format!("HEAD is unreadable; {}: {}", LEFTOVER, e));
            return tracked;
        }
    };
    let head_tree = match tree_of(&store, &ObjectHash::from_hex(head)) {
        Ok(t) => t,
        Err(e) => {
            warnings.push(format!(
                "The current commit is unreadable; {}: {}",
                LEFTOVER,
                e.internal_message()
            ));
            return tracked;
        }
    };
    if let Err(e) = flatten_tree(&store, &head_tree, "", &mut tracked) {
        warnings.push(format!(
            "The current tree could not be walked; {}: {}",
            LEFTOVER,
            e.internal_message()
        ));
        tracked.clear();
    }
    tracked
}

/// What the warnings in `tracked_by_head` all say happens as a result.
const LEFTOVER: &str = "files the target commit does not have are left on disk";

/// Make the working tree and the index match `commit_hash`.
///
/// **Call this before moving HEAD, never after.** `execute_at` has four
/// switching paths. Two used to move HEAD first and two moved it after;
/// nothing marked the difference and nothing enforced either. All four now
/// move it after.
///
/// The order matters for one case, and it is the case that actually happens: a
/// working-tree write that fails partway. With HEAD already moved, HEAD names
/// the target while the files on disk are still partly the branch being left,
/// so `status` reports the difference as the caller's *own uncommitted
/// modifications* -- it reads as local work, and a caller who believes it can
/// commit a half-switched tree. With HEAD moved last, a failure leaves HEAD
/// where it was and `status` describes the damage against the commit the
/// repository is still on, which is both true and recoverable by re-running
/// the checkout.
///
/// This function deliberately reads no HEAD -- that is why
/// `previously_tracked` is a parameter rather than something it looks up. An
/// earlier version did read HEAD, with a comment asserting that the caller
/// moves HEAD afterwards. That was true of two of its four callers and
/// silently false for the other two. Keeping it HEAD-independent is what makes
/// the ordering above a free choice rather than a constraint.
fn checkout_commit(
    repo_root: &Path,
    commit_hash: &ObjectHash,
    previously_tracked: &std::collections::BTreeMap<String, ObjectHash>,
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

    // Remove files the target commit does not have.
    //
    // Without this a branch switch left the working tree as the union of both
    // branches, and the leftover file became *untracked* -- so it survived
    // `reset --hard` too (which correctly leaves untracked files alone) and
    // stuck permanently, and an `add .` on the target branch would commit the
    // other branch's file into it. `status` also reported a freshly checked-out
    // branch as not clean.
    //
    // Only files tracked by the branch being left are removed. Untracked files
    // are never touched: they were never in a commit, so nothing else holds
    // them. Anything here with uncommitted changes has already been refused by
    // `refuse_if_work_would_be_lost`, unless --force was passed, which means
    // discard.
    for path in previously_tracked.keys() {
        if index.entries.contains_key(path) {
            continue;
        }
        let full_path = repo_root.join(path);
        if !full_path.is_file() {
            continue;
        }
        fs::remove_file(&full_path).map_err(|e| format!("Failed to remove {}: {}", path, e))?;
        crate::core::worktree::prune_empty_parents(repo_root, &full_path);
    }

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
