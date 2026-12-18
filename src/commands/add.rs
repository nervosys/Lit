use crate::core::find_repo_root;
use crate::response::AddResponse;
use crate::storage::{Index, ObjectStore};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub fn execute(files: Vec<String>) -> Result<AddResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, files)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    files: Vec<String>,
) -> Result<AddResponse, crate::errors::LitError> {
    let store = ObjectStore::new(&repo_root);
    let mut index = Index::load(&repo_root)?;

    let mut total_added = 0usize;
    let mut staged_records: Vec<(String, String, bool)> = Vec::new();

    for file_pattern in &files {
        if file_pattern == "." {
            total_added += add_directory(
                &repo_root,
                &repo_root,
                &store,
                &mut index,
                &mut staged_records,
            )?;
        } else {
            let file_path = PathBuf::from(file_pattern);
            let full_path = if file_path.is_absolute() {
                file_path
            } else {
                std::env::current_dir()
                    .map_err(|e| format!("Failed to get current directory: {}", e))?
                    .join(&file_path)
            };

            if !full_path.exists() {
                return Err(format!("File not found: {}", file_pattern).into());
            }

            if full_path.is_dir() {
                total_added += add_directory(
                    &repo_root,
                    &full_path,
                    &store,
                    &mut index,
                    &mut staged_records,
                )?;
            } else if let Some((rel, hash)) = add_file(&repo_root, &full_path, &store, &mut index)?
            {
                staged_records.push((rel, hash, true));
                total_added += 1;
            } else {
                // Named one file, got it declined. Reporting `files_added: 0`
                // would at least be true, but a caller who asked for this
                // exact path has to notice a zero to learn anything; a walk of
                // `.` skipping the same file is a different situation and
                // still just counts what it staged.
                return Err(refuse_metadata_path(file_pattern));
            }
        }
    }

    index.save(&repo_root)?;
    if !staged_records.is_empty() {
        crate::commands::rebase::mark_paths_resolved_by_add(&repo_root, &staged_records)?;
    }

    Ok(AddResponse {
        files_added: total_added,
    })
}

/// Stage one file, answering whether it was staged.
///
/// The `bool` is the point. This used to return `Result<(), _>` and skip
/// metadata paths with a bare `Ok(())`, which both callers read as "staged"
/// and counted -- so `add .ironvcs/config` answered `files_added: 1` having
/// staged nothing. **A guard that declines must not return the same value as
/// a guard that passed.**
fn add_file(
    repo_root: &Path,
    file_path: &Path,
    store: &ObjectStore,
    index: &mut Index,
) -> Result<Option<(String, String)>, crate::errors::LitError> {
    // Get the repository-relative path first: it is what the metadata check
    // below has to judge, and it is also the only path that can fail.
    let rel_path = file_path
        .strip_prefix(repo_root)
        .map_err(|e| format!("Path error: {}", e))?;

    // Never stage a metadata directory's contents, under either spelling.
    //
    // This checked only `metadata_dir`, which is whichever directory this
    // repository actually uses -- so in an `.ironvcs` repository an explicit
    // `add .lit` staged the legacy directory's objects and refs as if they
    // were the user's files. A repository that still had a `.lit` from before
    // a migration would quietly get its old metadata committed into history.
    //
    // Checking every component rather than just the prefix also covers a
    // nested one, which `starts_with` against the repository root would miss:
    // a vendored or test fixture repository inside the working tree has its
    // own metadata directory, and that is not content either.
    //
    // It is judged against the *relative* path. Judging the absolute one, as
    // this did, meant a repository that merely lived somewhere under a
    // directory named `.lit` or `.ironvcs` could stage nothing at all: every
    // file matched, every add reported success, and `status` went on listing
    // the files as untracked. The tool's own user-level directory is `~/.lit`,
    // so a repository kept under it was bricked by its own location.
    if rel_path
        .components()
        .any(|c| crate::core::layout::is_metadata_dir_name(&c.as_os_str().to_string_lossy()))
    {
        return Ok(None);
    }

    // Read file content
    let hash = store.stage_file(file_path).map_err(|e| {
        // The path is in the authored message for the log, and repeated
        // into `details` -- repository-relative -- for the caller. Before
        // the sanitization fix in `batch` this authored message was what
        // the caller got verbatim, absolute path and all.
        crate::errors::LitError::io(format!(
            "Failed to read file {}: {}",
            file_path.display(),
            e
        ))
        .with_details(crate::errors::ErrorDetails::paths(repo_root, [file_path]))
    })?;

    let rel_path = rel_path.to_string_lossy().replace('\\', "/");
    let hash_hex = hash.to_string();

    // Add to index
    index.add(rel_path.clone(), hash_hex.clone(), "100644".to_string());

    Ok(Some((rel_path, hash_hex)))
}

/// Refuse an explicitly named path inside a metadata directory.
fn refuse_metadata_path(pattern: &str) -> crate::errors::LitError {
    crate::errors::LitError::invalid_input(format!(
        "'{}' is inside a repository metadata directory and is not content",
        pattern
    ))
}

fn add_directory(
    repo_root: &Path,
    dir_path: &Path,
    store: &ObjectStore,
    index: &mut Index,
    staged_records: &mut Vec<(String, String, bool)>,
) -> Result<usize, crate::errors::LitError> {
    let mut count = 0usize;
    for entry in WalkDir::new(dir_path)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e))
    {
        let entry = entry.map_err(|e| format!("Failed to read directory: {}", e))?;

        if entry.file_type().is_file() {
            if let Some((rel, hash)) = add_file(repo_root, entry.path(), store, index)? {
                staged_records.push((rel, hash, false));
                count += 1;
            }
        }
    }

    Ok(count)
}

fn is_hidden(entry: &walkdir::DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .map(|s| s.starts_with('.'))
        .unwrap_or(false)
}
