use crate::core::{find_repo_root, Object, ObjectHash};
use crate::response::GcResponse;
use crate::storage::pack;
use crate::storage::ObjectStore;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

// The pack format lives in `storage::pack`, next to the ObjectStore that reads
// it back. These re-exports keep the previously public paths resolving.
pub use crate::storage::pack::{
    load_pack_index, read_pack_object, write_pack, write_pack_index, PackIndexEntry, INDEX_MAGIC,
    INDEX_VERSION, PACK_MAGIC, PACK_VERSION,
};

/// Automatically consolidate and retire older packs once this many packs have
/// accumulated in `packs/`.
pub const PACK_CONSOLIDATION_THRESHOLD: usize = 4;

static PACK_NAME_SEQ: AtomicU64 = AtomicU64::new(0);

/// Generate a collision-free `(pack_path, index_path)` pair inside `packs_dir`.
///
/// Pack names used to have 1-second resolution (`pack-%Y%m%d%H%M%S`), so two
/// `gc` runs inside the same second overwrote the earlier pack file. Including
/// milliseconds plus a random suffix (and probing for collisions on disk)
/// guarantees every new pack lands at a distinct path.
fn unique_pack_paths(packs_dir: &Path) -> (PathBuf, PathBuf) {
    loop {
        let ts = chrono::Utc::now().format("%Y%m%d%H%M%S%3f");
        let suffix = match crate::crypto::random::array::<4>() {
            Ok(bytes) => hex::encode(bytes),
            Err(_) => {
                let seq = PACK_NAME_SEQ.fetch_add(1, Ordering::Relaxed);
                format!("{:04x}{:04x}", std::process::id() & 0xffff, seq & 0xffff)
            }
        };
        let pack_name = format!("pack-{}-{}", ts, suffix);
        let pack_path = packs_dir.join(format!("{}.pack", pack_name));
        let index_path = packs_dir.join(format!("{}.idx", pack_name));
        if !pack_path.exists() && !index_path.exists() {
            return (pack_path, index_path);
        }
    }
}

/// Return sorted `.idx` paths currently present in `packs_dir`.
fn list_pack_indices(packs_dir: &Path) -> Vec<PathBuf> {
    let mut indices = Vec::new();
    let Ok(entries) = fs::read_dir(packs_dir) else {
        return indices;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("idx") {
            indices.push(path);
        }
    }
    indices.sort();
    indices
}

/// Execute incremental garbage collection.
///
/// Packs only loose objects that are not already stored in an intact pack,
/// verifies the written pack's recorded CRC32 checksums before removing any
/// loose files, and automatically consolidates and retires superseded packs
/// once [`PACK_CONSOLIDATION_THRESHOLD`] packs have accumulated.
pub fn execute() -> Result<GcResponse, crate::errors::LitError> {
    execute_with_options(false)
}

/// Execute garbage collection with optional forced pack consolidation (`repack`).
///
/// When `repack` is `true` and 2 or more packs exist, all packs are consolidated
/// into a single freshly verified pack and the superseded packs are retired.
pub fn execute_with_options(repack: bool) -> Result<GcResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);
    let packs_dir = pack::packs_dir(&repo_root);

    let loose_hashes = store
        .list_loose()
        .map_err(|e| format!("Failed to list loose objects: {}", e))?;

    let existing_packed = pack::load_all(&packs_dir);
    let mut pack_intact_cache: HashMap<PathBuf, bool> = HashMap::new();

    let mut to_pack: Vec<(ObjectHash, Object)> = Vec::new();
    let mut redundant_loose: Vec<ObjectHash> = Vec::new();
    let mut total_loose_bytes: u64 = 0;

    for hash in &loose_hashes {
        let obj = store.read(hash)?;
        // Never collect model weights in the in-memory pack builder.
        if matches!(obj, Object::Chunk(_) | Object::Model(_)) {
            continue;
        }

        let loose_path = crate::core::layout::metadata_dir(&repo_root)
            .join("objects")
            .join(&hash.as_str()[..4])
            .join(&hash.as_str()[4..]);
        let loose_len = fs::metadata(&loose_path).map(|m| m.len()).unwrap_or(0);

        if let Some((existing_pack_path, _)) = existing_packed.get(hash.as_str()) {
            let existing_idx_path = existing_pack_path.with_extension("idx");
            let intact = *pack_intact_cache
                .entry(existing_idx_path.clone())
                .or_insert_with(|| {
                    pack::verify_pack_crcs(&existing_idx_path)
                        .map(|r| r.is_intact())
                        .unwrap_or(false)
                });
            if intact {
                total_loose_bytes += loose_len;
                redundant_loose.push(hash.clone());
                continue;
            }
            // Existing pack is damaged; pack the loose copy fresh rather than
            // discarding the only healthy copy.
        }

        total_loose_bytes += loose_len;
        to_pack.push((hash.clone(), obj));
    }

    let mut objects_packed: u64 = 0;
    let mut packs_created: u64 = 0;
    let mut written_pack_bytes: u64 = 0;
    let mut last_pack_path: Option<PathBuf> = None;

    if !to_pack.is_empty() {
        fs::create_dir_all(&packs_dir)
            .map_err(|e| format!("Failed to create packs directory: {}", e))?;

        let (pack_path, index_path) = unique_pack_paths(&packs_dir);

        // Write pack and index through the store's own encryption manager, so a
        // packed object is protected identically to the loose one it replaces.
        let encryption = store.encryption();
        let index_entries = {
            let encryption = encryption
                .lock()
                .map_err(|e| format!("Failed to acquire encryption lock: {}", e))?;
            write_pack(&to_pack, &pack_path, &encryption)?
        };
        write_pack_index(&index_entries, &index_path)?;

        // Read the pack back before deleting anything.
        //
        // Everything below destroys the only other copy of these objects. The
        // CRC32 checksums cover the stored bytes on disk, so verification needs
        // no key, no decompression, and no encryption lock. On any mismatch,
        // delete NO loose objects and remove the unverified index so
        // `ObjectStore` does not resolve objects through a corrupt pack.
        let report = match pack::verify_pack_crcs(&index_path) {
            Ok(report) => report,
            Err(e) => {
                let _ = fs::remove_file(&index_path);
                let _ = fs::remove_file(&pack_path);
                return Err(format!(
                    "Packed objects could not be read back from {}, so no loose object was deleted: {}",
                    pack_path.display(),
                    e
                )
                .into());
            }
        };
        if !report.is_intact() {
            let _ = fs::remove_file(&index_path);
            let _ = fs::remove_file(&pack_path);
            return Err(format!(
                "{} of {} objects in the new pack {} do not match the checksums just recorded for them, so the pack is not a usable copy and no loose object was deleted. First mismatched object: {}",
                report.mismatched.len(),
                report.mismatched.len() + report.verified,
                pack_path.display(),
                report.mismatched.first().map(|h| h.as_str()).unwrap_or("none")
            )
            .into());
        }

        let pack_bytes = fs::metadata(&pack_path).map(|m| m.len()).unwrap_or(0);
        let index_bytes = fs::metadata(&index_path).map(|m| m.len()).unwrap_or(0);
        written_pack_bytes += pack_bytes + index_bytes;
        objects_packed += to_pack.len() as u64;
        packs_created += 1;
        last_pack_path = Some(pack_path);
    }

    // Remove loose objects that are now safely in a verified pack (either the
    // newly created incremental pack or an already-verified existing pack).
    let mut loose_removed = 0u64;
    let mut loose_failed = 0u64;
    let to_remove = to_pack.iter().map(|(h, _)| h).chain(redundant_loose.iter());
    for hash in to_remove {
        let dir = &hash.as_str()[..4];
        let file = &hash.as_str()[4..];
        let loose_path = crate::core::layout::metadata_dir(&repo_root)
            .join("objects")
            .join(dir)
            .join(file);
        if loose_path.exists() {
            match fs::remove_file(&loose_path) {
                Ok(()) => loose_removed += 1,
                Err(e) => {
                    eprintln!(
                        "gc: {} is packed but its loose copy could not be removed: {}",
                        hash.short(),
                        e
                    );
                    loose_failed += 1;
                }
            }
            let shard_dir = crate::core::layout::metadata_dir(&repo_root)
                .join("objects")
                .join(dir);
            if let Ok(mut entries) = fs::read_dir(&shard_dir) {
                if entries.next().is_none() {
                    let _ = fs::remove_dir(&shard_dir);
                }
            }
        }
    }

    // Consolidate and retire superseded packs when explicitly requested
    // (`--repack` with >= 2 packs) or automatically once enough incremental
    // packs have accumulated.
    let existing_indices = list_pack_indices(&packs_dir);
    let should_consolidate = (repack && existing_indices.len() >= 2)
        || existing_indices.len() >= PACK_CONSOLIDATION_THRESHOLD;

    let mut packs_retired: u64 = 0;
    let mut retired_pack_bytes: u64 = 0;
    let mut consolidation_note = String::new();

    if should_consolidate {
        match consolidate_packs(&packs_dir, &store, &existing_indices) {
            Ok(outcome) => {
                packs_created += 1;
                packs_retired = outcome.packs_retired;
                retired_pack_bytes = outcome.retired_bytes;
                written_pack_bytes += outcome.new_pack_bytes;
                if objects_packed == 0 {
                    objects_packed = outcome.objects_consolidated;
                }
                last_pack_path = Some(outcome.new_pack_path);
                consolidation_note = format!(
                    "; consolidated {} unique object(s) and retired {} superseded pack(s) after checksum verification",
                    outcome.objects_consolidated, outcome.packs_retired
                );
            }
            Err(e) if repack => return Err(e),
            Err(e) => {
                // During automatic incremental `gc`, keep all existing packs
                // intact if an older pack could not be read rather than
                // failing after loose objects were already safely packed.
                consolidation_note = format!(
                    "; skipped pack consolidation and left all {} existing pack(s) untouched because an older pack could not be consolidated: {}",
                    existing_indices.len(),
                    e
                );
            }
        }
    }

    if objects_packed == 0 && loose_removed == 0 && packs_retired == 0 {
        return Ok(GcResponse {
            objects_packed: 0,
            packs_created: 0,
            packs_retired: 0,
            loose_removed: 0,
            bytes_saved: 0,
            message: "No loose objects to pack".to_string(),
        });
    }

    let replaced_bytes = total_loose_bytes + retired_pack_bytes;
    let bytes_saved = replaced_bytes.saturating_sub(written_pack_bytes);
    let pack_display = last_pack_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| packs_dir.display().to_string());

    let message = if to_pack.is_empty() && packs_retired > 0 {
        format!(
            "Consolidated {} unique object(s) into {} and verified the stored bytes against their recorded checksums; retired {} superseded pack(s) ({} bytes replaced by {} bytes){}",
            objects_packed,
            pack_display,
            packs_retired,
            replaced_bytes,
            written_pack_bytes,
            if loose_failed > 0 {
                format!(
                    "; {} loose file(s) are packed but could not be deleted and still occupy disk, see the server log",
                    loose_failed
                )
            } else {
                String::new()
            }
        )
    } else if to_pack.is_empty() {
        format!(
            "Removed {} redundant loose object(s) already verified against recorded pack checksums{}",
            loose_removed, consolidation_note
        )
    } else {
        format!(
            "Packed {} loose object(s) into {} and verified the stored bytes against their recorded checksums. {} bytes replaced by {} bytes of pack and index{}{}",
            to_pack.len(),
            pack_display,
            replaced_bytes,
            written_pack_bytes,
            consolidation_note,
            if loose_failed > 0 {
                format!(
                    "; {} loose file(s) are packed but could not be deleted and still occupy disk, see the server log",
                    loose_failed
                )
            } else {
                String::new()
            }
        )
    };

    Ok(GcResponse {
        objects_packed,
        packs_created,
        packs_retired,
        loose_removed,
        bytes_saved,
        message,
    })
}

struct ConsolidationOutcome {
    new_pack_path: PathBuf,
    objects_consolidated: u64,
    packs_retired: u64,
    retired_bytes: u64,
    new_pack_bytes: u64,
}

/// Consolidate `old_indices` into one fresh, checksum-verified pack and retire
/// the superseded `.idx` and `.pack` files only after verification succeeds.
fn consolidate_packs(
    packs_dir: &Path,
    store: &ObjectStore,
    old_indices: &[PathBuf],
) -> Result<ConsolidationOutcome, crate::errors::LitError> {
    let encryption = store.encryption();
    let mut unique_objects: BTreeMap<String, Object> = BTreeMap::new();

    {
        let enc_guard = encryption
            .lock()
            .map_err(|e| format!("Failed to acquire encryption lock: {}", e))?;

        for idx_path in old_indices {
            let entries = load_pack_index(idx_path).map_err(|e| {
                format!(
                    "Cannot consolidate packs: failed to read index {}: {}",
                    idx_path.display(),
                    e
                )
            })?;
            for (hash, (pack_path, offset)) in entries {
                if unique_objects.contains_key(&hash) {
                    continue;
                }
                let obj = read_pack_object(&pack_path, offset, &enc_guard).map_err(|e| {
                    format!(
                        "Cannot consolidate packs: failed to read object {} from {}: {}",
                        &hash[..16.min(hash.len())],
                        pack_path.display(),
                        e
                    )
                })?;
                if matches!(obj, Object::Chunk(_) | Object::Model(_)) {
                    continue;
                }
                unique_objects.insert(hash, obj);
            }
        }
    }

    let consolidated: Vec<(ObjectHash, Object)> = unique_objects
        .into_iter()
        .map(|(h, o)| (ObjectHash::from_hex(h), o))
        .collect();

    let (new_pack_path, new_index_path) = unique_pack_paths(packs_dir);
    let index_entries = {
        let enc_guard = encryption
            .lock()
            .map_err(|e| format!("Failed to acquire encryption lock: {}", e))?;
        write_pack(&consolidated, &new_pack_path, &enc_guard)?
    };
    write_pack_index(&index_entries, &new_index_path)?;

    // Verify the consolidated pack before retiring any superseded pack.
    let report = match pack::verify_pack_crcs(&new_index_path) {
        Ok(r) => r,
        Err(e) => {
            let _ = fs::remove_file(&new_index_path);
            let _ = fs::remove_file(&new_pack_path);
            return Err(format!(
                "Consolidated pack {} could not be verified, so no old packs were retired: {}",
                new_pack_path.display(),
                e
            )
            .into());
        }
    };
    if !report.is_intact() || report.verified != consolidated.len() {
        let _ = fs::remove_file(&new_index_path);
        let _ = fs::remove_file(&new_pack_path);
        return Err(format!(
            "Consolidated pack {} failed checksum verification ({} verified, {} mismatched), so no old packs were retired",
            new_pack_path.display(),
            report.verified,
            report.mismatched.len()
        )
        .into());
    }

    let new_pack_bytes = fs::metadata(&new_pack_path).map(|m| m.len()).unwrap_or(0)
        + fs::metadata(&new_index_path).map(|m| m.len()).unwrap_or(0);

    // Retire old packs: remove `.idx` before `.pack` so readers never observe an
    // index pointing to a deleted pack file.
    let mut packs_retired = 0u64;
    let mut retired_bytes = 0u64;
    for old_idx in old_indices {
        let old_pack = old_idx.with_extension("pack");
        retired_bytes += fs::metadata(old_idx).map(|m| m.len()).unwrap_or(0);
        retired_bytes += fs::metadata(&old_pack).map(|m| m.len()).unwrap_or(0);
        let _ = fs::remove_file(old_idx);
        let _ = fs::remove_file(&old_pack);
        packs_retired += 1;
    }

    Ok(ConsolidationOutcome {
        new_pack_path,
        objects_consolidated: consolidated.len() as u64,
        packs_retired,
        retired_bytes,
        new_pack_bytes,
    })
}
