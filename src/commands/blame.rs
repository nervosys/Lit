use crate::core::diff::{myers_diff, DiffOp};
use crate::core::{find_repo_root, read_head, Object, ObjectHash};
use crate::response::{BlameLineInfo, BlameResponse};
use crate::storage::ObjectStore;

pub fn execute(file: String) -> Result<BlameResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    // Get current HEAD
    let head_hash = read_head(&repo_root)?;

    // Read current file content from working tree
    let file_path = repo_root.join(&file);
    if !file_path.exists() {
        return Err(format!("File '{}' not found", file).into());
    }

    let content =
        std::fs::read_to_string(&file_path).map_err(|e| format!("Failed to read file: {}", e))?;

    let rel_file = file.replace('\\', "/");
    let rel_file = rel_file.trim_start_matches("./");

    let work_lines: Vec<&str> = content.lines().collect();

    let mut blame: Vec<BlameLineInfo> = work_lines
        .iter()
        .enumerate()
        .map(|(i, line)| BlameLineInfo {
            line_number: i + 1,
            content: line.to_string(),
            commit_hash: String::new(),
            author: String::new(),
            timestamp: 0,
        })
        .collect();

    if work_lines.is_empty() {
        return Ok(BlameResponse {
            file,
            lines: blame,
            truncated: None,
        });
    }

    // Read HEAD commit first so corrupt/unreadable HEAD reports truncation
    // cleanly before attempting any diff.
    let mut visited = std::collections::HashSet::new();
    visited.insert(head_hash.clone());
    let head_commit = match store.read(&ObjectHash::from_hex(head_hash.clone())) {
        Ok(Object::Commit(c)) => c,
        Ok(_) => {
            return Ok(BlameResponse {
                file,
                lines: blame,
                truncated: Some(format!(
                    "history stopped at {} because that object is not a commit",
                    head_hash
                )),
            });
        }
        Err(e) => {
            return Ok(BlameResponse {
                file,
                lines: blame,
                truncated: Some(format!(
                    "history stopped at {} because that object could not be read: {}",
                    head_hash, e
                )),
            });
        }
    };

    // Align working-tree lines against HEAD using Myers diff so shifted lines
    // track accurately and uncommitted local edits stay unattributed instead of
    // being misattributed to an ancestor commit.
    let Some(mut cur_content) = get_file_at_commit(&store, &head_commit.tree, rel_file) else {
        return Ok(BlameResponse {
            file,
            lines: blame,
            truncated: None,
        });
    };
    let head_lines: Vec<&str> = cur_content.lines().collect();
    let mut active: Vec<(usize, usize)> = Vec::new();
    {
        let ops = myers_diff(&head_lines, &work_lines);
        let mut old_i = 0usize;
        let mut new_i = 0usize;
        for op in ops {
            match op {
                DiffOp::Equal(_) => {
                    active.push((new_i, old_i));
                    old_i += 1;
                    new_i += 1;
                }
                DiffOp::Delete(_) => old_i += 1,
                DiffOp::Insert(_) => new_i += 1,
            }
        }
    }

    let mut truncated: Option<String> = None;
    let mut current_hash = head_hash;
    let mut current_commit = head_commit;

    loop {
        if active.is_empty() {
            break;
        }

        // Read the first parent commit before attributing lines to `current_commit`.
        // Treating an unreadable parent as `None` would make every line look
        // newly introduced by `current_commit` and misattribute the whole file.
        let parent_entry = match current_commit.parents.first() {
            Some(parent_hash) => {
                let p_hex = parent_hash.to_string();
                if !visited.insert(p_hex.clone()) {
                    truncated = Some(format!(
                        "history stopped at {} because a cycle was detected in commit ancestry",
                        p_hex
                    ));
                    break;
                }
                match store.read(parent_hash) {
                    Ok(Object::Commit(parent)) => Some((p_hex, parent)),
                    Ok(_) => {
                        truncated = Some(format!(
                            "history stopped at parent {} of {} because that object is not a commit",
                            parent_hash, current_hash
                        ));
                        break;
                    }
                    Err(e) => {
                        truncated = Some(format!(
                            "history stopped at parent {} of {} because that object could not be read: {}",
                            parent_hash, current_hash, e
                        ));
                        break;
                    }
                }
            }
            None => None,
        };

        let short_cur = current_hash[..16.min(current_hash.len())].to_string();
        let Some((parent_hash, parent_commit)) = parent_entry else {
            // Root commit — every surviving line was introduced here.
            for (work_idx, _) in active {
                blame[work_idx].commit_hash = short_cur.clone();
                blame[work_idx].author = current_commit.author.clone();
                blame[work_idx].timestamp = current_commit.timestamp;
            }
            break;
        };

        let Some(parent_content) = get_file_at_commit(&store, &parent_commit.tree, rel_file) else {
            // File did not exist in the parent commit — introduced by `current_commit`.
            for (work_idx, _) in active {
                blame[work_idx].commit_hash = short_cur.clone();
                blame[work_idx].author = current_commit.author.clone();
                blame[work_idx].timestamp = current_commit.timestamp;
            }
            break;
        };

        if cur_content == parent_content {
            // File was untouched by `current_commit`; carry all line indices straight to parent.
            current_hash = parent_hash;
            current_commit = parent_commit;
            continue;
        }

        let cur_lines: Vec<&str> = cur_content.lines().collect();
        let parent_lines: Vec<&str> = parent_content.lines().collect();
        let ops = myers_diff(&parent_lines, &cur_lines);

        // Map each line index in `cur_lines` to its surviving index in `parent_lines`
        // (or `None` if introduced/modified in `current_commit`).
        let mut cur_to_parent: Vec<Option<usize>> = vec![None; cur_lines.len()];
        let mut old_i = 0usize;
        let mut new_i = 0usize;
        for op in ops {
            match op {
                DiffOp::Equal(_) => {
                    if new_i < cur_to_parent.len() {
                        cur_to_parent[new_i] = Some(old_i);
                    }
                    old_i += 1;
                    new_i += 1;
                }
                DiffOp::Delete(_) => old_i += 1,
                DiffOp::Insert(_) => new_i += 1,
            }
        }

        let mut next_active = Vec::new();
        for (work_idx, cur_idx) in active {
            match cur_to_parent.get(cur_idx).copied().flatten() {
                Some(parent_idx) => next_active.push((work_idx, parent_idx)),
                None => {
                    blame[work_idx].commit_hash = short_cur.clone();
                    blame[work_idx].author = current_commit.author.clone();
                    blame[work_idx].timestamp = current_commit.timestamp;
                }
            }
        }

        active = next_active;
        cur_content = parent_content;
        current_hash = parent_hash;
        current_commit = parent_commit;
    }

    Ok(BlameResponse {
        file,
        lines: blame,
        truncated,
    })
}

/// Resolve a repo-relative path (including nested subdirectories such as
/// `src/app/lib.rs`, as well as legacy 1-level tree entries) within `tree_hash`
/// and return its UTF-8 blob text.
fn get_file_at_commit(
    store: &ObjectStore,
    tree_hash: &ObjectHash,
    file_path: &str,
) -> Option<String> {
    let parts: Vec<&str> = file_path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }

    let mut current_tree_hash = tree_hash.clone();
    for (idx, segment) in parts.iter().enumerate() {
        let tree = match store.read(&current_tree_hash) {
            Ok(Object::Tree(t)) => t,
            _ => return None,
        };
        let remainder = parts[idx..].join("/");
        if let Some(entry) = tree
            .entries
            .iter()
            .find(|e| e.object_type == "blob" && e.name == remainder)
        {
            return match store.read(&entry.hash) {
                Ok(Object::Blob(blob)) => std::str::from_utf8(&blob.content)
                    .ok()
                    .map(|s| s.to_string()),
                _ => None,
            };
        }
        if idx + 1 == parts.len() {
            return None;
        }
        let next_tree = tree
            .entries
            .iter()
            .find(|e| e.name == *segment && e.object_type == "tree")?;
        current_tree_hash = next_tree.hash.clone();
    }

    None
}
