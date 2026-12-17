use crate::core::{find_repo_root, get_current_branch, read_head, Object, ObjectHash};
use crate::response::{CommitEntry, LogResponse};
use crate::storage::ObjectStore;

pub fn execute(count: usize, oneline: bool) -> Result<LogResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, count, oneline)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    count: usize,
    oneline: bool,
) -> Result<LogResponse, crate::errors::LitError> {
    let store = ObjectStore::new(&repo_root);

    // Get current HEAD.
    //
    // Every error used to return an empty log with `status: ok`. That
    // conflates "this repository has no commits yet" with "HEAD could not be
    // read" -- and the second case was reached by, among other things, a
    // repository whose encryption config had become unparseable, which
    // reported `commits: []` and `branch: null` for a repository with a real
    // history.
    let head_hash = match read_head(&repo_root) {
        Ok(hash) => hash,
        // No commits yet: HEAD, or the branch it names, does not exist. An
        // empty log is the correct answer.
        Err(e) if crate::network::transport::ref_error_means_absent(&e) => {
            return Ok(LogResponse {
                branch: get_current_branch(&repo_root).ok(),
                commits: vec![],
                oneline,
                truncated: None,
            });
        }
        Err(e) => {
            return Err(format!(
                "HEAD could not be read ({}), so the commit history is unknown. Refusing \
                 rather than reporting an empty history: no commits and an unreadable \
                 HEAD are different answers.",
                e
            )
            .into());
        }
    };

    let current_branch = get_current_branch(&repo_root).ok();
    let shallow = crate::network::transport::read_shallow_commits(&repo_root);

    // Walk commit history
    let mut truncated: Option<String> = None;
    let mut commits = Vec::new();
    let mut current = ObjectHash::from_hex(head_hash.clone());

    for _ in 0..count {
        match store.read(&current) {
            Ok(Object::Commit(commit)) => {
                let is_head = current.to_string() == head_hash;
                commits.push(CommitEntry {
                    hash: current.to_string(),
                    short_hash: current.short().to_string(),
                    author: commit.author.clone(),
                    timestamp: commit.timestamp,
                    message: commit.message.clone(),
                    is_head,
                });

                if commit.parents.is_empty() {
                    break;
                }

                let next = commit.parents[0].clone();
                if shallow.contains(current.as_str()) && !store.exists(&next) {
                    truncated = Some(format!(
                        "shallow clone boundary reached at {} (older commits were not fetched)",
                        current.short()
                    ));
                    break;
                }

                current = next;
            }
            Ok(_) => return Err("Expected commit object".into()),
            // Say that the history stops here and why, rather than returning
            // a short list as though it were the whole history.
            Err(e) => {
                truncated = Some(format!(
                    "the history stops at {} because that object could not be read: {}",
                    current, e
                ));
                break;
            }
        }
    }

    Ok(LogResponse {
        branch: current_branch,
        commits,
        oneline,
        truncated,
    })
}
