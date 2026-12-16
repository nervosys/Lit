use crate::core::diff::{
    collect_tree_files, diff_objects, diff_stored, diff_trees, DiffStat, FileDiff,
};
use crate::core::{find_repo_root, Object, ObjectHash};
use crate::response::DiffResponse;
use crate::storage::{Index, ObjectStore};
use std::collections::HashMap;
use std::fs;

/// Execute the diff command
///
/// Modes:
///   - No args: working tree vs index (unstaged changes)
///   - --staged: index vs HEAD (staged changes)
///   - Two refs: commit-to-commit or branch-to-branch
pub fn execute(
    staged: bool,
    stat: bool,
    word_diff: bool,
    ref1: Option<String>,
    ref2: Option<String>,
) -> Result<DiffResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, staged, stat, word_diff, ref1, ref2)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    staged: bool,
    stat: bool,
    word_diff: bool,
    ref1: Option<String>,
    ref2: Option<String>,
) -> Result<DiffResponse, crate::errors::LitError> {
    let store = ObjectStore::new(&repo_root);

    let file_diffs = if let Some(r1) = ref1 {
        let r2 = ref2.unwrap_or_else(|| "HEAD".to_string());
        // Commit-to-commit or branch-to-branch diff
        diff_refs(&repo_root, &store, &r1, &r2)?
    } else if staged {
        // Index vs HEAD
        diff_staged(&repo_root, &store)?
    } else {
        // Working tree vs index
        diff_working(&repo_root, &store)?
    };

    let stats: Vec<DiffStat> = file_diffs
        .iter()
        .map(|d| DiffStat {
            path: d.path.clone(),
            additions: d.additions,
            deletions: d.deletions,
            status: d.status,
        })
        .collect();

    let total_additions: usize = stats.iter().map(|s| s.additions).sum();
    let total_deletions: usize = stats.iter().map(|s| s.deletions).sum();
    let files_changed = file_diffs.len();

    Ok(DiffResponse {
        files: file_diffs,
        stats,
        stat_only: stat,
        word_diff,
        files_changed,
        total_additions,
        total_deletions,
    })
}

/// Diff working tree against index (unstaged changes)
fn diff_working(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<Vec<FileDiff>, crate::errors::LitError> {
    let index = Index::load(repo_root)?;
    let mut diffs = Vec::new();

    for (path, entry) in &index.entries {
        let file_path = repo_root.join(path);

        let id = ObjectHash::from_hex(entry.hash.clone());
        let old = store.read(&id)?;
        let new = if !file_path.exists() {
            None
        } else if matches!(old, Object::Model(_)) {
            let model = crate::storage::model::Model::inspect(&file_path)?;
            if matches!(&old,Object::Model(m) if m.sha512 == model.sha512) {
                continue;
            }
            Some(Object::Model(model))
        } else {
            let bytes =
                fs::read(&file_path).map_err(|e| format!("Failed to read {}: {}", path, e))?;
            if matches!(&old,Object::Blob(b) if b.content==bytes) {
                continue;
            }
            Some(Object::Blob(crate::core::Blob::new(bytes)))
        };
        diffs.push(diff_objects(
            path,
            Some(&old),
            new.as_ref(),
            Some(entry.hash.clone()),
            None,
        )?);
    }
    Ok(diffs)
}

/// Diff index (staged changes) against HEAD
fn diff_staged(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<Vec<FileDiff>, crate::errors::LitError> {
    let index = Index::load(repo_root)?;

    // Get HEAD tree files.
    //
    // Two different failures hid behind `unwrap_or_default()` here, and only
    // one of them makes an empty map correct. In a repository with no commits
    // yet, HEAD points at a branch that does not exist, every staged file
    // genuinely is new, and empty is the right answer. If HEAD exists and its
    // commit or tree cannot be read, empty means the `else` arm below is taken
    // for every indexed path and `diff --staged` reports the whole index as
    // newly added files.
    //
    // The two are told apart by the code rather than by the message text,
    // because `LitError::code` already classifies "not found" once and a
    // second copy of that classification here would be one more contract
    // derived twice.
    let head_files = match get_head_tree_files(repo_root, store) {
        Ok(files) => files,
        Err(e)
            if matches!(
                e.code(),
                crate::errors::ErrorCode::RefNotFound | crate::errors::ErrorCode::RepoNotFound
            ) =>
        {
            std::collections::HashMap::new()
        }
        Err(e) => return Err(e),
    };

    let mut diffs = Vec::new();

    // Files in index
    for (path, entry) in &index.entries {
        let new = ObjectHash::from_hex(entry.hash.clone());
        let old = head_files.get(path);
        if old != Some(&new) {
            diffs.push(diff_stored(path, store, old, Some(&new))?);
        }
    }
    for (path, old) in &head_files {
        if !index.entries.contains_key(path) {
            diffs.push(diff_stored(path, store, Some(old), None)?);
        }
    }
    diffs.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(diffs)
}

/// Diff two refs (commits or branches)
fn diff_refs(
    repo_root: &std::path::Path,
    store: &ObjectStore,
    ref1: &str,
    ref2: &str,
) -> Result<Vec<FileDiff>, crate::errors::LitError> {
    let hash1 = resolve_ref(repo_root, ref1)?;
    let hash2 = resolve_ref(repo_root, ref2)?;

    let tree1 = get_commit_tree(store, &hash1)?;
    let tree2 = get_commit_tree(store, &hash2)?;

    diff_trees(&tree1, &tree2, store).map_err(Into::into)
}

/// Resolve a ref string to an ObjectHash — supports branch names, HEAD, and raw hashes
fn resolve_ref(
    repo_root: &std::path::Path,
    reference: &str,
) -> Result<ObjectHash, crate::errors::LitError> {
    if reference == "HEAD" {
        let head = crate::core::read_head(repo_root)?;
        return Ok(ObjectHash::from_hex(head));
    }

    // Try as branch ref
    if let Ok(hash) = crate::core::read_ref(repo_root, &format!("heads/{}", reference)) {
        return Ok(ObjectHash::from_hex(hash));
    }

    // Try as tag ref
    if let Ok(hash) = crate::core::read_ref(repo_root, &format!("tags/{}", reference)) {
        return Ok(ObjectHash::from_hex(hash));
    }

    // Try as raw hash
    Ok(ObjectHash::from_hex(reference.to_string()))
}

/// Get the tree object from a commit
fn get_commit_tree(
    store: &ObjectStore,
    commit_hash: &ObjectHash,
) -> Result<crate::core::Tree, crate::errors::LitError> {
    let commit = match store.read(commit_hash)? {
        Object::Commit(c) => c,
        _ => return Err(format!("Expected commit object for {}", commit_hash).into()),
    };

    match store.read(&commit.tree)? {
        Object::Tree(t) => Ok(t),
        _ => Err(format!("Expected tree object for {}", commit.tree).into()),
    }
}

/// Get all files from HEAD's tree
fn get_head_tree_files(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<HashMap<String, ObjectHash>, crate::errors::LitError> {
    let head_hash = crate::core::read_head(repo_root)?;
    let commit_hash = ObjectHash::from_hex(head_hash);
    let tree = get_commit_tree(store, &commit_hash)?;
    let files = collect_tree_files(&tree, store, "")
        .map_err(|e: String| -> crate::errors::LitError { e.into() })?;
    Ok(files.into_iter().collect())
}
