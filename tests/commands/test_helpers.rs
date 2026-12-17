/// Thread-safe working directory guard for parallel test execution.
///
/// `set_current_dir` is process-global, so parallel tests that change
/// the working directory race with each other. This module provides a
/// mutex-backed RAII guard that serialises directory changes.
///
/// The guard is **reentrant**: if the current thread already holds the
/// CWD mutex (e.g. a test function acquired a `CwdGuard` and then
/// calls a helper like `create_commit` which also creates one), the
/// inner guard just changes the directory without re-locking.
use std::cell::Cell;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

static CWD_MUTEX: Mutex<()> = Mutex::new(());

thread_local! {
    static CWD_LOCKED: Cell<bool> = const { Cell::new(false) };
}

/// RAII guard that holds the CWD mutex, changes to `path`, and restores
/// the original directory on drop.
pub struct CwdGuard {
    original: std::path::PathBuf,
    /// `None` when this is a reentrant (inner) guard — the outer guard
    /// owns the real lock and will restore the directory.
    _lock: Option<MutexGuard<'static, ()>>,
}

impl CwdGuard {
    /// Acquire the global CWD lock and change to `path`.
    ///
    /// If the current thread already holds the lock, this is a no-lock
    /// reentrant acquisition that still changes the directory but will
    /// *not* restore it on drop (the outer guard does that).
    pub fn new(path: &Path) -> Self {
        let already_held = CWD_LOCKED.with(|c| c.get());
        if already_held {
            // Reentrant: just change dir, no lock, no restore on drop.
            std::env::set_current_dir(path).unwrap();
            return CwdGuard {
                original: std::path::PathBuf::new(),
                _lock: None,
            };
        }
        let lock = CWD_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        CWD_LOCKED.with(|c| c.set(true));
        let original = std::env::current_dir().unwrap();
        std::env::set_current_dir(path).unwrap();
        CwdGuard {
            original,
            _lock: Some(lock),
        }
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        if self._lock.is_some() {
            let _ = std::env::set_current_dir(&self.original);
            CWD_LOCKED.with(|c| c.set(false));
        }
    }
}

/// The paths a commit's tree actually holds.
///
/// Written for the `merge` regression tests and moved here the moment `rebase`
/// needed the same thing, which is the rule this release keeps relearning: the
/// second copy gets written because the first one was private.
///
/// It exists because response fields are the wrong thing to assert on. A test
/// that reads `resp.merged` is reading a literal from the source; a test that
/// reads this is reading what the command actually recorded.
pub fn paths_in_commit(repo_root: &Path, commit_hash: &str) -> Vec<String> {
    use ironvcs::core::{Object, ObjectHash};

    let store = ironvcs::storage::ObjectStore::new(repo_root);
    let commit = match store
        .read(&ObjectHash::from_hex(commit_hash.to_string()))
        .unwrap()
    {
        Object::Commit(c) => c,
        _ => panic!("{} is not a commit", commit_hash),
    };
    let tree = match store.read(&commit.tree).unwrap() {
        Object::Tree(t) => t,
        _ => panic!("commit {} does not name a tree", commit_hash),
    };
    let mut paths: Vec<String> = ironvcs::core::diff::collect_tree_blobs(&tree, &store, "")
        .unwrap()
        .into_iter()
        .map(|(path, _hash, _mode)| path)
        .collect();
    paths.sort();
    paths
}

/// Overwrite a loose object file on disk with invalid bytes so `ObjectStore::read`
/// fails with a read/parse error. IronVCS shards loose objects by the first 4
/// hex characters (`objects/<hash[..4]>/<hash[4..]>`, see `ObjectStore::object_path`).
pub fn corrupt_loose_object(repo_root: &Path, hash: &str) {
    let path = repo_root
        .join(".ironvcs")
        .join("objects")
        .join(&hash[..4])
        .join(&hash[4..]);
    assert!(path.exists(), "expected loose object at {}", path.display());
    std::fs::write(&path, b"corrupt object bytes").unwrap();
}
