use crate::core::{find_repo_root, get_current_branch};
use crate::response::StatusResponse;
use crate::storage::Index;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use walkdir::WalkDir;

/// Maximum files to visit during the untracked-file walk before stopping.
const MAX_WALK_FILES: usize = 50_000;

pub fn execute() -> Result<StatusResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
) -> Result<StatusResponse, crate::errors::LitError> {
    let index = Index::load(&repo_root)?;

    let branch = get_current_branch(&repo_root).ok();
    let ignore_dirs = load_ignore_dirs(&repo_root);

    // Phase 1: index entries, which answer two different questions.
    //
    // `tracked` is "is this path in the index at all", which is what the
    // untracked walk below needs. It is NOT the same as "staged", and
    // conflating the two was a bug worth describing, because it made `status`
    // useless rather than slightly wrong: every index entry was reported as
    // staged, and `commit` does not clear the index, so a repository that had
    // just been committed and not touched since reported every one of its
    // files as staged and `clean: false`. There was no sequence of commands
    // that produced a clean status.
    //
    // A path is staged when the index disagrees with HEAD about it: a
    // different blob hash, or no entry in HEAD at all. That is the question
    // "what would the next commit change", which is what a caller deciding
    // whether to commit is asking.
    //
    // The comparison runs in both directions, and it used to run in one.
    //
    // `staged` below iterates the index and asks whether HEAD disagrees, which
    // finds additions and modifications. A path in HEAD that the index does
    // *not* have was never examined, so it was invisible.
    //
    // This was justified on the grounds that nothing removes a path from the
    // index -- there is no `rm` -- so a staged deletion could not arise. That
    // was true of `rm` and false overall: the case arises whenever something
    // moves HEAD *forward* without updating the index, which is exactly what
    // `merge`, `rebase` and `resolve --finish` each did before they were
    // fixed, and is still reachable with `reset --hard <old>` followed by
    // `reset --soft <new>`.
    //
    // The cost of the omission was that those three defects reported
    // `clean: true` while the repository sat on a commit whose files were on
    // neither the disk nor the index, and the next commit dropped them from
    // history. `staged_deletions` is the canary: with no `rm`, a non-empty
    // value means a command moved HEAD and left the index behind.
    let tracked: HashSet<String> = index.entries.keys().cloned().collect();

    let head_files = head_tree_files(&repo_root)?;
    let mut staged: Vec<String> = index
        .entries
        .iter()
        .filter(|(path, entry)| match head_files.get(path.as_str()) {
            Some(head_hash) => head_hash != &entry.hash,
            None => true,
        })
        .map(|(path, _)| path.clone())
        .collect();

    let mut staged_deletions: Vec<String> = head_files
        .keys()
        .filter(|path| !index.entries.contains_key(path.as_str()))
        .cloned()
        .collect();

    let mut modified = Vec::new();
    for file in &tracked {
        if is_modified(&repo_root, file, &index)? {
            modified.push(file.clone());
        }
    }

    // Phase 2: Walk for untracked files.
    // Walk from CWD if it's inside repo_root (scopes the search to what the
    // user is actually working on), otherwise fall back to repo_root.
    let cwd = std::env::current_dir().unwrap_or_else(|_| repo_root.clone());
    let walk_root = if cwd.starts_with(&repo_root) {
        &cwd
    } else {
        &repo_root
    };

    let mut untracked = Vec::new();
    let mut visited: usize = 0;
    for entry in WalkDir::new(walk_root)
        .into_iter()
        .filter_entry(|e| !should_skip_entry(e, &ignore_dirs))
    {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };

        if entry.file_type().is_file() {
            visited += 1;
            if visited > MAX_WALK_FILES {
                break;
            }
            if let Ok(rel_path) = entry.path().strip_prefix(&repo_root) {
                let path_str = rel_path.to_string_lossy().replace('\\', "/");
                if !tracked.contains(&path_str) {
                    untracked.push(path_str);
                }
            }
        }
    }

    modified.sort();
    untracked.sort();
    staged.sort();
    staged_deletions.sort();

    let clean = staged.is_empty()
        && staged_deletions.is_empty()
        && modified.is_empty()
        && untracked.is_empty();

    let head = crate::core::read_head(&repo_root).ok();

    Ok(StatusResponse {
        branch,
        head,
        staged,
        staged_deletions,
        modified,
        untracked,
        clean,
    })
}

/// Load directory names to ignore from built-in defaults plus the
/// repository's ignore file (`.ironvcsignore`, or `.litignore`).
fn load_ignore_dirs(repo_root: &Path) -> HashSet<String> {
    let mut dirs: HashSet<String> = [
        // VCS / build
        "target",
        "node_modules",
        "venv",
        "__pycache__",
        "dist",
        "out",
        "bin",
        "obj",
        // Toolchain caches
        ".cargo",
        ".rustup",
        ".npm",
        ".nvm",
        ".pyenv",
        ".conda",
        ".local",
        ".cache",
        ".thumbnails",
        // OS user-profile directories (home-dir-as-repo safety)
        "AppData",
        "Application Data",
        "Library",
        "Caches",
        // Cloud sync
        "OneDrive",
        "Dropbox",
        "Google Drive",
        // Windows user folders
        "Documents",
        "Downloads",
        "Desktop",
        "Music",
        "Pictures",
        "Videos",
        "Contacts",
        "Favorites",
        "Links",
        "Saved Games",
        "Searches",
        "3D Objects",
        "scoop",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    // One directory name per line, # for comments. `.ironvcsignore` wins
    // over `.litignore` when a repository somehow has both.
    if let Some(content) =
        crate::core::layout::first_existing(repo_root, &crate::core::layout::IGNORE_FILES)
            .and_then(|path| fs::read_to_string(path).ok())
    {
        for line in content.lines() {
            let line = line.trim().trim_end_matches('/');
            if !line.is_empty() && !line.starts_with('#') {
                dirs.insert(line.to_string());
            }
        }
    }

    dirs
}

/// Decide whether a walkdir entry should be pruned.
fn should_skip_entry(entry: &walkdir::DirEntry, ignore_dirs: &HashSet<String>) -> bool {
    // `filter_entry` is applied to the walk root as well as to what is under
    // it, and rejecting the root yields nothing at all. So the root is never
    // skipped, whatever it is called.
    //
    // Without this, a repository inside a dot-prefixed directory -- a
    // checkout under `~/.config`, or anything in a temporary directory, since
    // `tempfile` names them `.tmpXXXXXX` -- reported zero untracked files,
    // always. That second case is why no test caught it: every test in this
    // repository that exercises `status` runs inside a `.tmp` directory, so
    // the walk returned nothing and the assertions, which only checked that
    // the call succeeded, passed anyway.
    if entry.depth() == 0 {
        return false;
    }

    let name = entry.file_name().to_string_lossy();

    // Always skip hidden (dot-prefixed)
    if name.starts_with('.') {
        return true;
    }

    // Skip directories by name
    entry.file_type().is_dir() && ignore_dirs.contains(name.as_ref())
}

/// The blob hash of every path in HEAD's tree.
///
/// An empty map when there is no HEAD — an unborn branch in a fresh
/// repository — which makes every index entry count as a staged addition.
/// That is the right answer: before the first commit, everything added is
/// about to be created.
///
/// A HEAD that points at something unreadable is also reported as an empty
/// map rather than an error, so `status` still describes the working tree in a
/// damaged repository instead of refusing to say anything. `verify` is the
/// command for finding out that the object store is broken.
fn head_tree_files(
    repo_root: &Path,
) -> Result<std::collections::HashMap<String, String>, crate::errors::LitError> {
    use crate::core::{Object, ObjectHash};
    use crate::storage::ObjectStore;

    let Ok(head_hash) = crate::core::read_head(repo_root) else {
        return Ok(std::collections::HashMap::new());
    };

    let store = ObjectStore::new(repo_root);
    let commit = match store.read(&ObjectHash::from_hex(head_hash)) {
        Ok(Object::Commit(c)) => c,
        _ => return Ok(std::collections::HashMap::new()),
    };
    let tree = match store.read(&commit.tree) {
        Ok(Object::Tree(t)) => t,
        _ => return Ok(std::collections::HashMap::new()),
    };

    let files = crate::core::diff::collect_tree_files(&tree, &store, "")
        .map_err(|e: String| -> crate::errors::LitError { e.into() })?;

    Ok(files
        .into_iter()
        .map(|(path, hash)| (path, hash.to_string()))
        .collect())
}

fn is_modified(
    repo_root: &Path,
    file: &str,
    index: &Index,
) -> Result<bool, crate::errors::LitError> {
    let file_path = repo_root.join(file);

    if let Some(entry) = index.entries.get(file) {
        // Fast path: if file was deleted, it's modified
        if !file_path.exists() {
            return Ok(true);
        }

        let current_content =
            fs::read(&file_path).map_err(|e| format!("Failed to read file {}: {}", file, e))?;

        use crate::core::{Blob, Object};
        let blob = Blob::new(current_content);
        let object = Object::Blob(blob);
        let current_hash = crate::core::ObjectHash::recompute(&object.to_bytes(), &entry.hash);

        Ok(current_hash.to_string() != entry.hash)
    } else {
        Ok(false)
    }
}
