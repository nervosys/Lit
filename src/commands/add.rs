use crate::core::{find_repo_root, Blob, Object};
use crate::response::AddResponse;
use crate::storage::{Index, ObjectStore};
use std::fs;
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

    for file_pattern in &files {
        if file_pattern == "." {
            total_added += add_directory(&repo_root, &repo_root, &store, &mut index)?;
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
                total_added += add_directory(&repo_root, &full_path, &store, &mut index)?;
            } else {
                add_file(&repo_root, &full_path, &store, &mut index)?;
                total_added += 1;
            }
        }
    }

    index.save(&repo_root)?;

    Ok(AddResponse {
        files_added: total_added,
    })
}

fn add_file(
    repo_root: &Path,
    file_path: &Path,
    store: &ObjectStore,
    index: &mut Index,
) -> Result<(), crate::errors::LitError> {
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
    if file_path
        .components()
        .any(|c| crate::core::layout::is_metadata_dir_name(&c.as_os_str().to_string_lossy()))
    {
        return Ok(());
    }

    // Read file content
    let content = fs::read(file_path).map_err(|e| {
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

    // Create blob object
    let blob = Blob::new(content);
    let object = Object::Blob(blob);

    // Write to object store
    let hash = store.write(&object)?;

    // Get relative path from repo root
    let rel_path = file_path
        .strip_prefix(repo_root)
        .map_err(|e| format!("Path error: {}", e))?
        .to_string_lossy()
        .replace('\\', "/");

    // Add to index
    index.add(rel_path, hash.to_string(), "100644".to_string());

    Ok(())
}

fn add_directory(
    repo_root: &Path,
    dir_path: &Path,
    store: &ObjectStore,
    index: &mut Index,
) -> Result<usize, crate::errors::LitError> {
    let mut count = 0usize;
    for entry in WalkDir::new(dir_path)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e))
    {
        let entry = entry.map_err(|e| format!("Failed to read directory: {}", e))?;

        if entry.file_type().is_file() {
            add_file(repo_root, entry.path(), store, index)?;
            count += 1;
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
