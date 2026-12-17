//! Encrypt a repository that was created before encryption was switched on.
//!
//! Turning `enabled = true` on an existing repository used to leave it
//! unreadable: the index and objects already on disk carry no encryption
//! header, so every command failed. This walks that content and encrypts it in
//! place, which is the step that was missing.
//!
//! The walk is per file and idempotent. Anything already encrypted is left
//! alone, so an interrupted run is finished by running it again rather than
//! leaving the repository half-converted.

use crate::core::{find_repo_root, Object};
use crate::crypto::encryption::{EncryptionConfig, EncryptionManager};
use crate::response::MigrateEncryptionResponse;
use crate::storage::{pack, ObjectStore};
use std::fs;
use std::path::{Path, PathBuf};

/// First byte of anything this repository encrypted.
const ENCRYPTION_VERSION: u8 = 1;

/// Whether `data` has already been through the cipher.
///
/// The version byte alone would be a guess — a zlib stream could in principle
/// begin with it — so the header is confirmed by actually decrypting.
fn already_encrypted(data: &[u8], encryption: &EncryptionManager) -> bool {
    data.first() == Some(&ENCRYPTION_VERSION) && encryption.decrypt(data).is_ok()
}

/// Encrypt one file in place unless it already is.
///
/// Returns whether anything was written. The temporary file and rename keep a
/// crash from leaving a half-written object behind; the original stays intact
/// until the replacement is complete.
fn encrypt_file(
    path: &Path,
    encryption: &EncryptionManager,
) -> Result<bool, crate::errors::LitError> {
    let data = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;

    if already_encrypted(&data, encryption) {
        return Ok(false);
    }

    let encrypted = encryption.encrypt(&data)?;
    let temp = path.with_extension("migrating");
    fs::write(&temp, &encrypted)
        .map_err(|e| format!("Failed to write {}: {}", temp.display(), e))?;
    fs::rename(&temp, path).map_err(|e| format!("Failed to replace {}: {}", path.display(), e))?;

    Ok(true)
}

/// Every regular file under `dir`, if it exists.
/// Every file under `dir`, with a walk error refused rather than skipped.
///
/// An unreadable directory used to contribute nothing, which left its objects
/// in plaintext while the response reported the repository as encrypted -- and
/// below, where this feeds a deletion, it would have deleted nothing while
/// claiming to have removed the loose refs.
fn files_under(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(dir) {
        let entry = entry.map_err(|e| {
            format!(
                "{} could not be listed ({}), so which files still need encrypting is \
                 unknown. Encrypting now would leave the ones it could not list in \
                 plaintext while reporting the repository as encrypted. Nothing has \
                 been changed.",
                dir.display(),
                e
            )
        })?;
        if entry.file_type().is_file() {
            out.push(entry.path().to_path_buf());
        }
    }
    Ok(out)
}

/// Encrypt an existing repository in place.
pub fn execute() -> Result<MigrateEncryptionResponse, crate::errors::LitError> {
    let repo = find_repo_root()?;
    let config = EncryptionConfig::load(&repo)?;

    if !config.enabled {
        return Err(
            "Encryption is not enabled for this repository. Set enabled = true in \
                    .ironvcs/encryption.toml first."
                .into(),
        );
    }
    if crate::commands::transaction::is_active(&repo) {
        return Err(
            "Cannot migrate encryption while a transaction is in progress. Commit or roll back \
             the active transaction first."
                .into(),
        );
    }

    // Needs a real key: the whole job is writing ciphertext.
    let encryption = EncryptionManager::new_auto(config.clone(), &repo);
    encryption.encrypt(b"probe")?;

    let lit = crate::core::layout::metadata_dir(&repo);
    let mut objects_encrypted = 0usize;
    let mut already = 0usize;

    // Everything the normal write path encrypts: loose objects, the index,
    // refs and HEAD.
    //
    // Refs were excluded while `write_ref` stored them in the clear —
    // encrypting them then produced files `read_ref` could not read, and
    // `branch` and `show` broke. Now that both sides of refs go through the
    // cipher, they migrate with the rest.
    for path in files_under(&lit.join("objects"))? {
        if encrypt_file(&path, &encryption)? {
            objects_encrypted += 1;
        } else {
            already += 1;
        }
    }

    // Refs move into the encrypted index rather than being encrypted in place.
    // A ref name is a filename, so leaving them loose would keep every branch
    // and tag name readable however well the contents were encrypted.
    let mut refs_encrypted = 0usize;
    for prefix in ["heads", "tags", "remotes"] {
        // `unwrap_or_default()` here was the most destructive default in the
        // codebase. An error from `list_refs` became zero refs, so nothing was
        // written into the encrypted index -- and the loop below then deleted
        // every loose ref file unconditionally. The result was a repository with
        // no branches and no tags, reported as a successful migration.
        let listed = crate::core::list_refs(&repo, prefix).map_err(|e| {
            format!(
                "The {} refs could not be listed ({}), so which branches and tags need \
                 migrating is unknown. Migrating now would write none of them into the \
                 encrypted index and then delete the loose copies, losing them. \
                 Nothing has been changed.",
                prefix, e
            )
        })?;
        for reference in listed {
            crate::core::write_ref(
                &repo,
                &format!("{}/{}", prefix, reference.name),
                &reference.hash,
            )?;
            refs_encrypted += 1;
        }
    }

    // With the index written, the loose files are what leaks the names.
    //
    // This walks all of `refs/`, not just the three prefixes migrated above, so
    // a loose ref under any other subdirectory would be deleted having never
    // been written into the index. Refuse instead of losing it.
    let refs_dir = lit.join("refs");
    let loose = files_under(&refs_dir)?;
    let unmigrated: Vec<String> = loose
        .iter()
        .filter(|p| {
            let rel = p.strip_prefix(&refs_dir).unwrap_or(p);
            !["heads", "tags", "remotes"]
                .iter()
                .any(|prefix| rel.starts_with(prefix))
        })
        .map(|p| p.display().to_string())
        .collect();
    if !unmigrated.is_empty() {
        // This used to say "The objects and HEAD have already been encrypted".
        // HEAD is encrypted below, after this return -- so the sentence named a
        // completed step that had not run, in the command whose whole job is to
        // leave the repository in a state the caller can reason about. What is
        // actually done by now is the objects (the loop above) and the refs
        // under heads/, tags/ and remotes/ (written into the encrypted index);
        // HEAD and the index are not.
        return Err(format!(
            "These loose refs are not under heads/, tags/ or remotes/, so they were not \
             written into the encrypted index, and removing the loose copies would lose \
             them: {}. The objects are encrypted and those three ref prefixes are in the \
             encrypted index; HEAD and the index are not yet, and no ref has been deleted. \
             Move or delete these yourself and run the command again -- re-running is safe, \
             because every step skips what is already encrypted.",
            unmigrated.join(", ")
        )
        .into());
    }
    for path in loose {
        fs::remove_file(&path)
            .map_err(|e| format!("Failed to remove {}: {}", path.display(), e))?;
    }

    let head = lit.join("HEAD");
    if head.exists() {
        if encrypt_file(&head, &encryption)? {
            refs_encrypted += 1;
        } else {
            already += 1;
        }
    }

    let index = lit.join("index");
    let index_encrypted = if index.exists() {
        encrypt_file(&index, &encryption)?
    } else {
        false
    };
    if index.exists() && !index_encrypted {
        already += 1;
    }

    // Packs last, so the objects written here are not walked again above.
    //
    // A pack written before encryption holds plain zlib payloads, and rewriting
    // one in place would mean recomputing every entry offset and its index.
    // Exploding it back to loose objects is simpler and self-correcting: they
    // go through the encrypted store, and `gc` can pack them again afterwards.
    let packs_dir = pack::packs_dir(&repo);
    let packed = pack::load_all(&packs_dir);
    let mut objects_unpacked = 0usize;
    let mut packs_expanded = 0usize;

    if !packed.is_empty() {
        let plaintext = EncryptionManager::new(EncryptionConfig {
            enabled: false,
            ..config.clone()
        });
        let store = ObjectStore::new(&repo);

        for (hash, (pack_path, offset)) in &packed {
            // A pack already encrypted reads through the real manager instead.
            let object: Object = pack::read_pack_object(pack_path, *offset, &plaintext)
                .or_else(|_| pack::read_pack_object(pack_path, *offset, &encryption))
                .map_err(|e| format!("Failed to read {} from its pack: {}", &hash[..8], e))?;

            store.write_existing(&object, hash)?;
            objects_unpacked += 1;
        }

        for entry in files_under(&packs_dir)? {
            fs::remove_file(&entry)
                .map_err(|e| format!("Failed to remove {}: {}", entry.display(), e))?;
            packs_expanded += 1;
        }
    }

    // The identity's private key. This was the one plaintext file holding a
    // secret that migration did not touch, so turning encryption on for an
    // existing repository reported success and left the signing key exactly as
    // it was.
    let identity_encrypted = crate::identity::did::migrate_identity_encryption(&repo)?;

    Ok(MigrateEncryptionResponse {
        identity_encrypted,
        objects_encrypted,
        objects_unpacked,
        refs_encrypted,
        index_encrypted,
        packs_expanded,
        already_encrypted: already,
        message: format!(
            "Encrypted {} loose objects, {} unpacked from {} pack files and {} refs; \
             index {}; identity {}; {} already encrypted",
            objects_encrypted,
            objects_unpacked,
            packs_expanded,
            refs_encrypted,
            if index_encrypted {
                "encrypted"
            } else {
                "left as it was"
            },
            if identity_encrypted {
                "encrypted"
            } else {
                "left as it was"
            },
            already
        ),
    })
}
