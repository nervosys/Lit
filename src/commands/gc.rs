use crate::core::{find_repo_root, Object, ObjectHash};
use crate::response::GcResponse;
use crate::storage::ObjectStore;
use std::fs;

// The pack format lives in `storage::pack`, next to the ObjectStore that reads
// it back. These re-exports keep the previously public paths resolving.
pub use crate::storage::pack::{
    load_pack_index, read_pack_object, write_pack, write_pack_index, PackIndexEntry, INDEX_MAGIC,
    INDEX_VERSION, PACK_MAGIC, PACK_VERSION,
};

/// Execute the `gc` (garbage collection) command.
/// Packs all loose objects into a single pack file and removes the loose files.
pub fn execute() -> Result<GcResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    let all_hashes = store
        .list()
        .map_err(|e| format!("Failed to list objects: {}", e))?;

    if all_hashes.is_empty() {
        return Ok(GcResponse {
            objects_packed: 0,
            packs_created: 0,
            loose_removed: 0,
            bytes_saved: 0,
            message: "No objects to pack".to_string(),
        });
    }

    // Read all loose objects
    let mut objects: Vec<(ObjectHash, Object)> = Vec::new();
    let mut total_loose_bytes: u64 = 0;
    for hash in &all_hashes {
        let obj = store.read(hash)?;
        // Never collect model weights in the in-memory pack builder.
        if matches!(obj, Object::Chunk(_) | Object::Model(_)) {
            continue;
        }
        // Track size of loose file
        let loose_path = crate::core::layout::metadata_dir(&repo_root)
            .join("objects")
            .join(&hash.as_str()[..4])
            .join(&hash.as_str()[4..]);
        if let Ok(meta) = fs::metadata(&loose_path) {
            total_loose_bytes += meta.len();
        }
        objects.push((hash.clone(), obj));
    }

    // Create packs directory
    let packs_dir = crate::core::layout::metadata_dir(&repo_root).join("packs");
    fs::create_dir_all(&packs_dir)
        .map_err(|e| format!("Failed to create packs directory: {}", e))?;

    // Generate pack name from timestamp
    let pack_name = format!("pack-{}", chrono::Utc::now().format("%Y%m%d%H%M%S"));
    let pack_path = packs_dir.join(format!("{}.pack", pack_name));
    let index_path = packs_dir.join(format!("{}.idx", pack_name));

    // Write pack and index
    // Pack through the store's own encryption manager, so a packed object is
    // protected exactly as the loose one it replaces was.
    let encryption = store.encryption();
    let index_entries = {
        let encryption = encryption
            .lock()
            .map_err(|e| format!("Failed to acquire encryption lock: {}", e))?;
        write_pack(&objects, &pack_path, &encryption)?
    };
    write_pack_index(&index_entries, &index_path)?;

    let pack_bytes = fs::metadata(&pack_path).map(|m| m.len()).unwrap_or(0);
    let index_bytes = fs::metadata(&index_path).map(|m| m.len()).unwrap_or(0);

    // Read the pack back before deleting anything.
    //
    // Everything below this point destroys the only other copy of these
    // objects. `write_pack` is `fs::write` followed by `Ok`, so until now
    // nothing has established that the file on disk is the file that was
    // meant to be written -- and the loose objects were being deleted on the
    // strength of that unexamined assumption.
    //
    // The checksums the index already records make this cheap: they cover the
    // stored bytes, so this needs no key, no decompression and not the
    // encryption lock held above. On any mismatch, delete NOTHING. A partial
    // cleanup would leave the repository holding a pack known to be wrong and
    // missing the loose objects that still had the content, which is strictly
    // worse than leaving the pack unused.
    let report = crate::storage::pack::verify_pack_crcs(&index_path).map_err(|e| {
        format!(
            "Packed objects could not be read back from {}, so no loose object was deleted: {}",
            pack_path.display(),
            e
        )
    })?;
    if !report.is_intact() {
        return Err(format!(
            "{} of {} objects in the new pack {} do not match the checksums just recorded for them, so the pack is not a usable copy and no loose object was deleted. The repository is unchanged apart from the unused pack, which is safe to remove. First mismatched object: {}",
            report.mismatched.len(),
            report.mismatched.len() + report.verified,
            pack_path.display(),
            report.mismatched.first().map(|h| h.as_str()).unwrap_or("none")
        )
        .into());
    }

    // Remove loose objects
    let mut loose_removed = 0u64;
    let mut loose_failed = 0u64;
    for (hash, _) in &objects {
        let dir = hash.as_str()[..4].to_string();
        let file = hash.as_str()[4..].to_string();
        let loose_path = crate::core::layout::metadata_dir(&repo_root)
            .join("objects")
            .join(&dir)
            .join(&file);
        if loose_path.exists() {
            match fs::remove_file(&loose_path) {
                Ok(()) => loose_removed += 1,
                // A delete that fails is not nothing. The object is safely in
                // the pack, so the repository is intact and this is not worth
                // failing the command over -- but `is_ok()` discarded the
                // reason entirely, and the loose file then sat there counting
                // against the disk space the summary claimed to have freed.
                Err(e) => {
                    eprintln!(
                        "gc: {} is packed but its loose copy could not be removed: {}",
                        hash.short(),
                        e
                    );
                    loose_failed += 1;
                }
            }
            // Clean up empty shard dirs
            let shard_dir = crate::core::layout::metadata_dir(&repo_root)
                .join("objects")
                .join(&dir);
            if let Ok(mut entries) = fs::read_dir(&shard_dir) {
                if entries.next().is_none() {
                    let _ = fs::remove_dir(&shard_dir);
                }
            }
        }
    }

    // `bytes_saved` is the difference between the loose files that were removed
    // and the pack written in their place. It is NOT the change in the
    // repository's size, and the field has been read as if it were: nothing
    // here deletes the packs from previous runs, and `store.list()` returns
    // packed objects as well as loose ones, so a second `gc` re-packs the whole
    // repository and leaves the earlier pack on disk. The message below says
    // which of the two it is reporting.
    let bytes_saved = total_loose_bytes.saturating_sub(pack_bytes + index_bytes);

    Ok(GcResponse {
        objects_packed: objects.len() as u64,
        packs_created: 1,
        loose_removed,
        bytes_saved,
        message: format!(
            "Packed {} objects into {} and verified the stored bytes against their recorded checksums. {} bytes of loose objects replaced by {} bytes of pack and index{}",
            objects.len(),
            pack_path.display(),
            total_loose_bytes,
            pack_bytes + index_bytes,
            if loose_failed > 0 {
                format!(
                    "; {} loose file(s) are packed but could not be deleted and still occupy disk, see the server log",
                    loose_failed
                )
            } else {
                String::new()
            }
        ),
    })
}
