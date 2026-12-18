//! Cross-process advisory file locking for persisted server stores
//! (`users.json` and `tokens.json`).
//!
//! Locks a persistent companion `<store>.lock` file rather than the JSON file
//! itself: atomic `rename` replaces the JSON file's inode on Unix (which would
//! let a second process lock the new inode while the first still holds a lock
//! on the unlinked one) and fails on Windows while another handle holds a lock
//! on the target file.
//!
//! Uses `std::fs::File::lock` / `lock_shared` (stabilized in Rust 1.89; crate
//! MSRV is 1.98.1), which maps to `flock(2)` on Unix and `LockFileEx` on
//! Windows — zero extra dependencies and serialized across both OS processes
//! and independent handles within the same process.

use crate::crypto::encryption::restrict_to_owner;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Companion lock path `<store_path>.lock` (appended to the full filename so
/// arbitrary store names and extensions never collide).
pub(crate) fn lock_path_for(store_path: &Path) -> PathBuf {
    let mut os = store_path.as_os_str().to_os_string();
    os.push(".lock");
    PathBuf::from(os)
}

/// Unique temporary sibling path for atomic store writes (distinct across both
/// processes and concurrent threads within one process).
pub(crate) fn temp_path_for(store_path: &Path) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut os = store_path.as_os_str().to_os_string();
    os.push(format!(".{}.{}.tmp", std::process::id(), seq));
    PathBuf::from(os)
}

/// Open or create the companion lock file without recreating a missing parent
/// directory (a vanished store directory must surface as a store error).
fn open_lock_file(store_path: &Path) -> Result<File, String> {
    let lock_path = lock_path_for(store_path);

    if !lock_path.exists() {
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&lock_path) {
            Ok(file) => {
                if let Err(e) = restrict_to_owner(&lock_path) {
                    return Err(format!("Failed to restrict store lock permissions: {}", e));
                }
                return Ok(file);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Another process or thread created the lock file concurrently.
            }
            Err(e) => {
                return Err(format!("Failed to create store lock file: {}", e));
            }
        }
    }

    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("Failed to open store lock file: {}", e))
}

/// RAII guard holding an OS-level advisory lock on a store's `.lock` file.
///
/// Dropping the guard explicitly releases the lock before closing the handle.
pub(crate) struct StoreLock {
    file: File,
}

impl StoreLock {
    /// Acquire a shared (reader) lock, blocking until no writer holds an
    /// exclusive lock.
    pub(crate) fn shared(store_path: &Path) -> Result<Self, String> {
        let file = open_lock_file(store_path)?;
        file.lock_shared()
            .map_err(|e| format!("Failed to acquire shared store lock: {}", e))?;
        Ok(Self { file })
    }

    /// Acquire an exclusive (writer) lock, blocking until all readers and
    /// other writers release their locks.
    pub(crate) fn exclusive(store_path: &Path) -> Result<Self, String> {
        let file = open_lock_file(store_path)?;
        file.lock()
            .map_err(|e| format!("Failed to acquire exclusive store lock: {}", e))?;
        Ok(Self { file })
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;
    use tempfile::TempDir;

    #[test]
    fn exclusive_lock_blocks_competing_exclusive_and_shared_locks_until_dropped() {
        let dir = TempDir::new().unwrap();
        let store_path = dir.path().join("users.json");

        let guard = StoreLock::exclusive(&store_path).unwrap();
        assert!(lock_path_for(&store_path).exists());

        let acquired_excl = Arc::new(AtomicBool::new(false));
        let acquired_excl_bg = Arc::clone(&acquired_excl);
        let path_bg = store_path.clone();
        let t1 = thread::spawn(move || {
            let _g = StoreLock::exclusive(&path_bg).unwrap();
            acquired_excl_bg.store(true, Ordering::SeqCst);
        });

        let acquired_shared = Arc::new(AtomicBool::new(false));
        let acquired_shared_bg = Arc::clone(&acquired_shared);
        let path_bg2 = store_path.clone();
        let t2 = thread::spawn(move || {
            let _g = StoreLock::shared(&path_bg2).unwrap();
            acquired_shared_bg.store(true, Ordering::SeqCst);
        });

        thread::sleep(Duration::from_millis(80));
        assert!(
            !acquired_excl.load(Ordering::SeqCst),
            "second exclusive lock must block while first is held"
        );
        assert!(
            !acquired_shared.load(Ordering::SeqCst),
            "shared lock must block while exclusive lock is held"
        );

        drop(guard);
        t1.join().unwrap();
        t2.join().unwrap();
        assert!(acquired_excl.load(Ordering::SeqCst));
        assert!(acquired_shared.load(Ordering::SeqCst));
    }
}
