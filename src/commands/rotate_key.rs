//! Re-encrypt a repository under a new passphrase.
//!
//! Rotation replaces the key file's salt, so every byte written under the old
//! key has to be rewritten under the new one before that file is saved. The
//! order below is what makes an interrupted run survivable: everything is
//! decrypted first, the replacements are written beside the originals, and only
//! then does the key file change and the renames happen.

use crate::core::refs;
use crate::crypto::encryption::{
    clear_derived_key_cache, clear_passphrase_cache, prompt_for_passphrase, resolve_new_passphrase,
    validate_passphrase_strength, EncryptionConfig, EncryptionKey, EncryptionManager,
};
use crate::response::RotateKeyResponse;
use crate::storage::{pack, ObjectStore};
use std::fs;
use std::path::{Path, PathBuf};

/// Rotate the repository passphrase, reading the new passphrase from
/// `IRONVCS_NEW_PASSPHRASE` / `IRONVCS_NEW_PASSPHRASE_FILE` or prompting
/// interactively on a TTY.
pub fn rotate_key() -> Result<RotateKeyResponse, crate::errors::LitError> {
    rotate_key_with_options(None, None)
}

/// Rotate the repository passphrase with optional explicit CLI sources for the
/// new passphrase (`--new-passphrase` / `--new-passphrase-file`).
pub fn rotate_key_with_options(
    new_passphrase: Option<&str>,
    new_passphrase_file: Option<&str>,
) -> Result<RotateKeyResponse, crate::errors::LitError> {
    let repo_path = refs::find_repo_root()?;
    let config = EncryptionConfig::load(&repo_path)?;

    if !config.enabled {
        return Err("Encryption is not enabled for this repository".into());
    }
    if crate::commands::transaction::is_active(&repo_path) {
        return Err(
            "Cannot rotate encryption key while a transaction is in progress. Commit or roll back \
             the active transaction first."
                .into(),
        );
    }

    let old_passphrase = prompt_for_passphrase(
        repo_path.to_str().ok_or("Non-UTF-8 repository path")?,
        &config,
        "Enter current passphrase: ",
    )?;
    let new_passphrase = resolve_new_passphrase(
        new_passphrase,
        new_passphrase_file,
        "Enter new passphrase: ",
    )?;

    rotate_with_passphrases(&old_passphrase, &new_passphrase)
}

/// Where the re-encrypted copy of `path` waits until the key file has changed.
///
/// The suffix is appended rather than replacing an extension: doing the latter
/// turns `refs.enc` into `refs.new`, which is a different file from the one
/// being replaced and renames into the wrong place.
fn rotating_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".rotating");
    path.with_file_name(name)
}

/// The contents of `path` in the clear, whichever key era it belongs to.
///
/// Not everything under `.lit` is ciphertext even in an encrypted repository:
/// `lit init` writes `HEAD` before `encryption.toml` can say to encrypt it, and
/// it stays that way until something moves HEAD. Failing the rotation over that
/// would make the command unusable on any repository that had not switched
/// branches. Such a file is passed through and re-written encrypted, which is
/// also how it stops being plaintext.
fn plaintext_of(path: &Path, old_manager: &EncryptionManager) -> Result<Vec<u8>, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;

    if !EncryptionManager::is_encrypted_payload(&raw) {
        return Ok(raw);
    }

    old_manager
        .decrypt(&raw)
        .map_err(|e| format!("Failed to decrypt {}: {}", path.display(), e))
}

/// Every whole-file blob an encrypted repository writes through the cipher.
///
/// The index and HEAD were always here. `refs.enc` — the encrypted ref index
/// that holds every branch and tag, and which is the only copy once refs stop
/// being loose files — was not, so rotation left the whole ref namespace
/// encrypted under the old key.
fn encrypted_blobs(repo_path: &Path) -> Result<Vec<PathBuf>, String> {
    let lit = crate::core::layout::metadata_dir(repo_path);
    let mut paths = vec![
        lit.join("index"),
        lit.join("HEAD"),
        lit.join("refs.enc"),
        // `undo` writes the operation log through the repository's cipher
        // (`undo::encrypt_oplog`), so it is one of these blobs. It was not
        // listed here, which left the whole undo history readable only by the
        // retired passphrase -- and `undo` reads it with `Err(_) => Vec::new()`,
        // so the symptom would have been an undo history that silently emptied
        // itself after a rotation.
        lit.join("oplog.json"),
    ];

    // Loose refs, for a repository that predates the encrypted ref index.
    let refs_dir = lit.join("refs");
    if refs_dir.exists() {
        paths.extend(files_under(&refs_dir)?);
    }

    paths.retain(|p| p.exists());
    Ok(paths)
}

/// Every file under `dir`, with a walk error refused rather than skipped.
///
/// All three walks in this command used `filter_map(|e| e.ok())`. A directory
/// that cannot be listed then simply contributes nothing, and rotation carries
/// on to delete the backup key file and report
/// "Old passphrase is no longer valid" -- so whatever was skipped is left
/// encrypted under a key that no longer exists anywhere. The counts in the
/// response are the least of it.
///
/// Not to be confused with `migrate_encryption::files_under`, which still has
/// this shape; see the CHANGELOG.
fn files_under(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(dir) {
        let entry = entry.map_err(|e| {
            format!(
                "{} could not be listed ({}), so which files still need re-encrypting \
                 is unknown. Rotating now would leave the ones it could not list \
                 encrypted under the old passphrase while reporting that the \
                 passphrase had changed, and this command deletes the old key file \
                 when it finishes. Nothing has been changed. Make that directory \
                 readable and run `{} rotate-key` again.",
                dir.display(),
                e,
                crate::progname::get()
            )
        })?;
        if entry.file_type().is_file() {
            out.push(entry.path().to_path_buf());
        }
    }
    Ok(out)
}

/// Rotate to `new_passphrase`, taking both passphrases as given.
///
/// Separate from [`rotate_key`] because the prompts made the actual rotation
/// untestable — the one test this command had covered the case where
/// encryption is switched off, and the path that does the work had never run.
pub fn rotate_with_passphrases(
    old_passphrase: &str,
    new_passphrase: &str,
) -> Result<RotateKeyResponse, crate::errors::LitError> {
    let repo_path = refs::find_repo_root()?;
    let config = EncryptionConfig::load(&repo_path)?;

    if !config.enabled {
        return Err("Encryption is not enabled for this repository".into());
    }
    if crate::commands::transaction::is_active(&repo_path) {
        return Err(
            "Cannot rotate encryption key while a transaction is in progress. Commit or roll back \
             the active transaction first."
                .into(),
        );
    }
    validate_passphrase_strength(new_passphrase)?;

    let mut old_manager = EncryptionManager::new(config.clone());
    old_manager.initialize(old_passphrase)?;

    // The new key is derived here rather than by initializing a manager from
    // the key file, which still holds the old salt.
    let new_salt = EncryptionKey::generate_salt()?;
    let new_key = EncryptionKey::from_passphrase(new_passphrase, &new_salt)?;
    let new_manager = EncryptionManager::from_key(config.clone(), &new_key)?;

    // --- Read everything under the old key ---

    let objects_dir = crate::core::layout::metadata_dir(&repo_path).join("objects");
    let mut objects = Vec::new();
    if objects_dir.exists() {
        for path in files_under(&objects_dir)?
            .into_iter()
            // Leftovers from a run that died before the renames. They are not
            // objects, and decrypting them would fail the whole rotation.
            .filter(|p| p.extension().is_none_or(|ext| ext != "rotating"))
        {
            let plaintext = plaintext_of(&path, &old_manager)?;
            objects.push((path, plaintext));
        }
    }

    let mut blobs = Vec::new();
    for path in encrypted_blobs(&repo_path)? {
        let plaintext = plaintext_of(&path, &old_manager)?;
        blobs.push((path, plaintext));
    }

    // Packed objects are encrypted individually inside the pack, and a pack
    // cannot be rewritten in place without recomputing every offset and its
    // index. Rotation therefore explodes packs back to loose objects under the
    // new key, exactly as `migrate-encryption` does; `lit gc` packs them again.
    // Leaving them alone — which is what happened before — left every packed
    // object readable only by a key that no longer existed anywhere.
    let packs_dir = pack::packs_dir(&repo_path);
    let packed = pack::load_all(&packs_dir);
    let mut unpacked = Vec::new();
    for (hash, (pack_path, offset)) in &packed {
        let object: crate::core::Object = pack::read_pack_object(pack_path, *offset, &old_manager)
            .map_err(|e| format!("Failed to read {} from its pack: {}", &hash[..8], e))?;
        unpacked.push((hash, object));
    }

    let objects_count = objects.len() + unpacked.len();
    // HEAD and the ref index are references; the staging index and the undo
    // log are not, and counting them as such overstates what was rotated.
    let refs_count = blobs
        .iter()
        .filter(|(p, _)| {
            p.file_name()
                .is_some_and(|n| n != "index" && n != "oplog.json")
        })
        .count();

    // --- Write everything under the new key, beside the originals ---

    for (path, plaintext) in &objects {
        let encrypted = new_manager.encrypt(plaintext)?;
        let temp = rotating_path(path);
        fs::write(&temp, encrypted)
            .map_err(|e| format!("Failed to write {}: {}", temp.display(), e))?;
    }

    for (path, plaintext) in &blobs {
        let encrypted = new_manager.encrypt(plaintext)?;
        let temp = rotating_path(path);
        fs::write(&temp, encrypted)
            .map_err(|e| format!("Failed to write {}: {}", temp.display(), e))?;
    }

    // Objects out of a pack have no loose file to replace, so they are written
    // straight to their final path. Nothing reads them until the pack is gone.
    if !unpacked.is_empty() {
        let store = ObjectStore::with_encryption_manager(&repo_path, new_manager);
        for (hash, object) in unpacked {
            store.write_existing(&object, hash)?;
        }
    }

    // --- Commit ---

    let key_file_buf = crate::core::layout::expand_tilde(&config.key_file)?;
    let key_file_path = key_file_buf.as_path();
    let backup_key_path = key_file_path.with_extension("bak");
    if key_file_path.exists() {
        fs::copy(key_file_path, &backup_key_path)
            .map_err(|e| format!("Failed to backup key file: {}", e))?;
    }

    let key_file_str = key_file_path.to_string_lossy();
    new_key.save(key_file_str.as_ref(), new_passphrase)?;

    // Past this point the key file already describes the new passphrase, so a
    // failure here leaves some files rotated and some not. There is no way back
    // to a consistent repository by unwinding — what recovers it is finishing.
    // Say where the pieces are rather than leaving that to be worked out.
    for (path, _) in objects.iter().chain(blobs.iter()) {
        let temp = rotating_path(path);
        fs::rename(&temp, path).map_err(|e| {
            format!(
                "Failed to replace {} while finishing rotation: {}. The key file now \
                 holds the new passphrase and some files have been replaced. Every \
                 remaining `.rotating` file under {} is that file's new-passphrase \
                 content and needs to be renamed over the original; the previous key \
                 file is at {}.",
                path.display(),
                e,
                crate::core::layout::metadata_dir(&repo_path).display(),
                backup_key_path.display()
            )
        })?;
    }

    // This walk is past the point of no return, so it cannot refuse the way
    // `files_under` does -- but it must not silently skip a pack either. A pack
    // left behind is encrypted under the retired passphrase, and `pack::load_all`
    // will try to read it.
    // An absent pack directory is the normal unpacked case, and `WalkDir`
    // reports it as an entry error -- the same absent-versus-unreadable
    // distinction the rest of this release turns on. The two read walks get this
    // guard from their callers; this one needs its own.
    let stale_packs = if packs_dir.exists() {
        let mut out = Vec::new();
        for entry in walkdir::WalkDir::new(&packs_dir) {
            let entry = entry.map_err(|e| {
                format!(
                    "The pack directory {} could not be listed ({}) while finishing \
                     rotation. The key file now holds the new passphrase and every \
                     object, ref and the undo log have been replaced, so the \
                     repository is usable -- but the old pack files could not be \
                     enumerated and are still there, encrypted under the previous \
                     passphrase. Delete everything under that directory by hand: the \
                     objects those packs held have already been written out loose \
                     under the new passphrase, so nothing is lost by removing them.",
                    packs_dir.display(),
                    e
                )
            })?;
            if entry.file_type().is_file() {
                out.push(entry.path().to_path_buf());
            }
        }
        out
    } else {
        Vec::new()
    };
    for path in stale_packs {
        fs::remove_file(&path)
            .map_err(|e| format!("Failed to remove {}: {}", path.display(), e))?;
    }

    if backup_key_path.exists() {
        fs::remove_file(&backup_key_path).ok();
    }

    // Both caches key off the old passphrase, and the derived-key cache is
    // consulted before the key file is even opened. Left in place, the rest of
    // this process would keep encrypting with the key that was just retired.
    clear_passphrase_cache();
    clear_derived_key_cache();

    Ok(RotateKeyResponse {
        objects_rotated: objects_count,
        refs_rotated: refs_count,
    })
}
