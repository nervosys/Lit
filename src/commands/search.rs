use crate::core::{find_repo_root, read_head, Object, ObjectHash};
use crate::response::{SearchMatch, SearchResponse};
use crate::storage::ObjectStore;
use std::fs;
use std::path::Path;
use walkdir::WalkDir;

pub fn execute(
    query: String,
    messages: bool,
    metadata_filter: Option<String>,
    max_results: usize,
) -> Result<SearchResponse, crate::errors::LitError> {
    execute_at(
        find_repo_root()?,
        query,
        messages,
        metadata_filter,
        max_results,
    )
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    query: String,
    messages: bool,
    metadata_filter: Option<String>,
    max_results: usize,
) -> Result<SearchResponse, crate::errors::LitError> {
    let store = ObjectStore::new(&repo_root);

    if messages {
        return search_commit_messages(&repo_root, &store, &query, max_results);
    }

    if let Some(filter) = metadata_filter {
        return search_metadata(&repo_root, &store, &filter, max_results);
    }

    // Default: search file contents in working tree
    search_file_contents(&repo_root, &query, max_results)
}

fn search_file_contents(
    repo_root: &Path,
    query: &str,
    max_results: usize,
) -> Result<SearchResponse, crate::errors::LitError> {
    let query_lower = query.to_lowercase();
    let mut matches = Vec::new();

    for entry in WalkDir::new(repo_root).into_iter().filter_entry(|e| {
        let name = e.file_name().to_string_lossy();
        !name.starts_with('.') && name != "target" && name != "node_modules"
    }) {
        let entry = entry.map_err(|e| format!("Walk error: {}", e))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.starts_with(crate::core::layout::metadata_dir(repo_root)) {
            continue;
        }

        // Skip binary files by checking for null bytes in first 512 bytes
        let content = match fs::read(path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        if content.iter().take(512).any(|&b| b == 0) {
            continue;
        }
        let text = match String::from_utf8(content) {
            Ok(t) => t,
            Err(_) => continue,
        };

        let rel_path = path
            .strip_prefix(repo_root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");

        for (line_num, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&query_lower) {
                matches.push(SearchMatch {
                    file: rel_path.clone(),
                    line_number: line_num + 1,
                    content: line.to_string(),
                    commit: None,
                    match_type: "content".to_string(),
                });
                if matches.len() >= max_results {
                    break;
                }
            }
        }
        if matches.len() >= max_results {
            break;
        }
    }

    let total = matches.len();
    Ok(SearchResponse {
        query: query.to_string(),
        match_type: "content".to_string(),
        matches,
        total,
        truncated: None,
    })
}

fn read_head_for_search(repo_root: &Path) -> Result<Option<String>, crate::errors::LitError> {
    match read_head(repo_root) {
        Ok(h) => Ok(Some(h)),
        Err(e) if crate::network::transport::ref_error_means_absent(&e) => Ok(None),
        Err(e) => Err(format!(
            "HEAD could not be read ({}), so the commit history could not be searched. \
             Refusing rather than reporting 0 matches: no commits and an unreadable HEAD \
             are different answers.",
            e
        )
        .into()),
    }
}

fn search_commit_messages(
    repo_root: &Path,
    store: &ObjectStore,
    query: &str,
    max_results: usize,
) -> Result<SearchResponse, crate::errors::LitError> {
    let query_lower = query.to_lowercase();
    let mut matches = Vec::new();

    let Some(head) = read_head_for_search(repo_root)? else {
        return Ok(SearchResponse {
            query: query.to_string(),
            match_type: "message".to_string(),
            matches: Vec::new(),
            total: 0,
            truncated: None,
        });
    };

    let mut truncated: Option<String> = None;
    let mut visited = std::collections::HashSet::new();
    let mut current = Some(head);
    while let Some(hash) = current {
        if matches.len() >= max_results {
            break;
        }
        if !visited.insert(hash.clone()) {
            truncated = Some(format!(
                "the search stopped at {} because a cycle was detected in commit ancestry",
                hash
            ));
            break;
        }
        let hash_obj = ObjectHash::from_hex(hash.clone());
        match store.read(&hash_obj) {
            Ok(Object::Commit(commit)) => {
                if commit.message.to_lowercase().contains(&query_lower) {
                    for (i, line) in commit.message.lines().enumerate() {
                        if line.to_lowercase().contains(&query_lower) {
                            matches.push(SearchMatch {
                                file: String::new(),
                                line_number: i + 1,
                                content: line.to_string(),
                                commit: Some(hash.clone()),
                                match_type: "message".to_string(),
                            });
                        }
                    }
                }
                current = commit.parents.first().map(|p| p.to_string());
            }
            Ok(_) => {
                truncated = Some(format!(
                    "the search stopped at {} because that object is not a commit",
                    hash
                ));
                break;
            }
            Err(e) => {
                truncated = Some(format!(
                    "the search stopped at {} because that object could not be read: {}",
                    hash, e
                ));
                break;
            }
        }
    }

    let total = matches.len();
    Ok(SearchResponse {
        query: query.to_string(),
        match_type: "message".to_string(),
        matches,
        total,
        truncated,
    })
}

fn search_metadata(
    repo_root: &Path,
    store: &ObjectStore,
    filter: &str,
    max_results: usize,
) -> Result<SearchResponse, crate::errors::LitError> {
    // Parse key=value filter
    let (key, value) = filter
        .split_once('=')
        .ok_or("Metadata filter must be in key=value format")?;

    let mut matches = Vec::new();

    let Some(head) = read_head_for_search(repo_root)? else {
        return Ok(SearchResponse {
            query: filter.to_string(),
            match_type: "metadata".to_string(),
            matches: Vec::new(),
            total: 0,
            truncated: None,
        });
    };

    let mut truncated: Option<String> = None;
    let mut visited = std::collections::HashSet::new();
    let mut current = Some(head);
    while let Some(hash) = current {
        if matches.len() >= max_results {
            break;
        }
        if !visited.insert(hash.clone()) {
            truncated = Some(format!(
                "the search stopped at {} because a cycle was detected in commit ancestry",
                hash
            ));
            break;
        }
        let hash_obj = ObjectHash::from_hex(hash.clone());
        match store.read(&hash_obj) {
            Ok(Object::Commit(commit)) => {
                if let Some(meta) = &commit.metadata {
                    if let Some(meta_value) = meta.get(key) {
                        let meta_str = match meta_value {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        if meta_str.to_lowercase() == value.to_lowercase() {
                            matches.push(SearchMatch {
                                file: String::new(),
                                line_number: 0,
                                content: format!("{}: {}", commit.message, meta),
                                commit: Some(hash.clone()),
                                match_type: "metadata".to_string(),
                            });
                        }
                    }
                }
                current = commit.parents.first().map(|p| p.to_string());
            }
            Ok(_) => {
                truncated = Some(format!(
                    "the search stopped at {} because that object is not a commit",
                    hash
                ));
                break;
            }
            Err(e) => {
                truncated = Some(format!(
                    "the search stopped at {} because that object could not be read: {}",
                    hash, e
                ));
                break;
            }
        }
    }

    let total = matches.len();
    Ok(SearchResponse {
        query: filter.to_string(),
        match_type: "metadata".to_string(),
        matches,
        total,
        truncated,
    })
}
