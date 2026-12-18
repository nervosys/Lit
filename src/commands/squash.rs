use crate::core::{find_repo_root, read_head, Commit, Object, ObjectHash};
use crate::response::CommitResponse;
use crate::storage::ObjectStore;

/// Combine metadata across folded commits (ordered oldest to newest).
///
/// Strategy:
/// - If no folded commit carries metadata, fall back to `configured_default`.
/// - If a single folded commit carries metadata, keep it verbatim.
/// - If multiple folded commits carry JSON object metadata, take their shallow
///   key union in chronological order (newer commits override colliding keys,
///   preserving distinct annotations from every folded commit so `search
///   --metadata` continues to find them).
/// - If any folded metadata is a non-object JSON value, keep the newest.
pub fn merge_squashed_metadata(
    oldest_to_newest: &[Option<serde_json::Value>],
    configured_default: Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    let present: Vec<&serde_json::Value> = oldest_to_newest.iter().flatten().collect();
    match present.as_slice() {
        [] => configured_default,
        [only] => Some((*only).clone()),
        many => {
            if many.iter().all(|v| v.is_object()) {
                let mut merged = serde_json::Map::new();
                for v in many {
                    if let Some(obj) = v.as_object() {
                        for (k, val) in obj {
                            merged.insert(k.clone(), val.clone());
                        }
                    }
                }
                Some(serde_json::Value::Object(merged))
            } else {
                many.last().map(|v| (*v).clone())
            }
        }
    }
}

/// Squash the last N commits into a single commit.
pub fn execute(
    count: usize,
    message: Option<String>,
) -> Result<CommitResponse, crate::errors::LitError> {
    if count < 2 {
        return Err("Squash requires at least 2 commits".into());
    }

    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    let head_hash = read_head(&repo_root)?;

    // Walk back `count` commits to find the base (the parent of the oldest
    // squashed commit, or `None` when squashing all the way to the root commit).
    let mut current_hash = head_hash;
    let mut messages: Vec<String> = Vec::new();
    let mut metadatas: Vec<Option<serde_json::Value>> = Vec::new();
    let mut final_tree = String::new();
    let mut final_author = String::new();
    let mut parent_of_oldest: Option<ObjectHash> = None;

    for i in 0..count {
        let obj = store.read(&ObjectHash::from_hex(current_hash.clone()))?;
        match obj {
            Object::Commit(c) => {
                if i == 0 {
                    final_tree = c.tree.to_string();
                    final_author = c.author.clone();
                }
                messages.push(c.message.clone());
                metadatas.push(c.metadata.clone());
                if i == count - 1 {
                    parent_of_oldest = c.parents.first().cloned();
                } else if let Some(parent) = c.parents.first() {
                    current_hash = parent.to_string();
                } else {
                    return Err(format!(
                        "Only {} commits available, cannot squash {}",
                        i + 1,
                        count
                    )
                    .into());
                }
            }
            _ => return Err("Unexpected non-commit object in history".into()),
        }
    }

    messages.reverse();
    metadatas.reverse();

    let parents: Vec<ObjectHash> = parent_of_oldest.into_iter().collect();
    let parent_str = parents.first().map(|p| p.to_string());

    let squash_message = message.unwrap_or_else(|| {
        let mut msg = String::from("Squashed commits:\n\n");
        for m in &messages {
            msg.push_str(&format!("* {}\n", m));
        }
        msg
    });

    let merged_metadata = merge_squashed_metadata(
        &metadatas,
        crate::config::active().agent.default_metadata.clone(),
    );

    let tree_hash = ObjectHash::from_hex(final_tree.clone());
    let commit = Commit::new(
        tree_hash,
        parents,
        final_author.clone(),
        squash_message.clone(),
        merged_metadata,
    );
    let timestamp = commit.timestamp;
    let commit_object = Object::Commit(commit);
    let commit_hash = store.write(&commit_object)?;

    // Move whatever HEAD is on. Detached, this used to squash onto `main`.
    crate::core::refs::advance_current_ref(&repo_root, commit_hash.as_str())?;

    Ok(CommitResponse {
        warnings: Vec::new(),
        hash: commit_hash.to_string(),
        short_hash: commit_hash.short().to_string(),
        tree: final_tree,
        parent: parent_str,
        author: final_author,
        message: squash_message,
        timestamp,
    })
}
