use crate::core::{find_repo_root, read_head, Commit, Object, ObjectHash};
use crate::errors::LitError;
use crate::response::CommitResponse;
use crate::storage::ObjectStore;
use std::collections::HashSet;

/// Reword the commit message of HEAD or an ancestor commit on the current
/// first-parent history (`--target <rev>`).
///
/// When `target` names an ancestor of `HEAD`, `target` is rewritten with
/// `new_message` and every commit between `target` and `HEAD` is replayed on
/// top of the new hash (preserving each commit's tree, author, metadata, and
/// message) before advancing the current ref (or detached `HEAD`). Refuses
/// cleanly without moving any ref if `target` is not on the first-parent
/// history of `HEAD` or if a merge commit lies strictly between `target` and
/// `HEAD`.
pub fn execute(
    new_message: String,
    target: Option<String>,
) -> Result<CommitResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    let head_hash = read_head(&repo_root)?;
    let target_hash = match target.as_deref() {
        Some(spec) => crate::core::revision::resolve(&repo_root, spec)?,
        None => head_hash.clone(),
    };

    // Validate that the resolved target exists and is a commit object before walking.
    match store.read(&ObjectHash::from_hex(target_hash.clone()))? {
        Object::Commit(_) => {}
        _ => return Err(LitError::invalid_input("Target revision is not a commit")),
    }

    // Walk first-parent history from HEAD back to target_hash.
    let mut chain: Vec<Commit> = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut current = head_hash;

    loop {
        if !visited.insert(current.clone()) {
            return Err(LitError::Repository(
                "Commit graph contains a cycle".to_string(),
            ));
        }

        let commit = match store.read(&ObjectHash::from_hex(current.clone()))? {
            Object::Commit(c) => c,
            _ => {
                return Err(LitError::Repository(
                    "Expected commit object while walking history for reword".to_string(),
                ))
            }
        };

        if current == target_hash {
            chain.push(commit);
            break;
        }

        if commit.parents.len() > 1 {
            return Err(LitError::invalid_input(
                "Cannot reword across a merge commit between the target and HEAD",
            ));
        }

        let next = commit
            .parents
            .first()
            .ok_or_else(|| {
                LitError::invalid_input(
                    "Target commit is not an ancestor of HEAD on the current first-parent history",
                )
            })?
            .as_str()
            .to_string();

        chain.push(commit);
        current = next;
    }

    // `chain` is ordered [HEAD, ..., child_of_target, target]. Reverse to rewrite
    // `target` first and replay every descendant commit on top of the new hash.
    let mut iter = chain.into_iter().rev();
    let old_target = iter
        .next()
        .ok_or_else(|| LitError::general("Reword chain unexpectedly empty"))?;

    let target_parents = old_target.parents.clone();
    let target_parent_str = target_parents.first().map(|p| p.to_string());
    let target_author = old_target.author.clone();
    let target_tree = old_target.tree.clone();

    let rewritten_target = Commit::rewriting(
        &old_target,
        target_tree.clone(),
        target_parents,
        target_author.clone(),
        new_message.clone(),
    );
    let target_timestamp = rewritten_target.timestamp;
    let rewritten_target_hash = store.write(&Object::Commit(rewritten_target))?;

    let mut new_head_hash = rewritten_target_hash.clone();
    for descendant in iter {
        let replayed = Commit::rewriting(
            &descendant,
            descendant.tree.clone(),
            vec![new_head_hash],
            descendant.author.clone(),
            descendant.message.clone(),
        );
        new_head_hash = store.write(&Object::Commit(replayed))?;
    }

    // Move whatever HEAD is on. Detached, this used to reword onto `main`.
    crate::core::refs::advance_current_ref(&repo_root, new_head_hash.as_str())?;

    Ok(CommitResponse {
        warnings: Vec::new(),
        hash: rewritten_target_hash.to_string(),
        short_hash: rewritten_target_hash.short().to_string(),
        tree: target_tree.to_string(),
        parent: target_parent_str,
        author: target_author,
        message: new_message,
        timestamp: target_timestamp,
    })
}
