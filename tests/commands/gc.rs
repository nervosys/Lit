/// Command tests for `lit gc`
use std::fs;
use tempfile::TempDir;

#[test]
fn test_gc_empty_repo() {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();

    ironvcs::commands::init::execute(false, Some(repo_path.clone())).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::gc::execute();

    assert!(
        result.is_ok(),
        "GC should succeed on empty repo: {:?}",
        result
    );
    let response = result.unwrap();
    assert_eq!(
        response.objects_packed, 0,
        "Empty repo should have 0 objects"
    );
}

#[test]
fn test_gc_packs_loose_objects() {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();

    ironvcs::commands::init::execute(false, Some(repo_path.clone())).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create several files
    let mut file_names = Vec::new();
    for i in 0..5 {
        let name = format!("file{}.txt", i);
        fs::write(temp.path().join(&name), format!("content {}\n", i)).unwrap();
        file_names.push(name);
    }
    let add_result = ironvcs::commands::add::execute(file_names);
    assert!(add_result.is_ok(), "Add should succeed: {:?}", add_result);

    let commit_result = ironvcs::commands::commit::execute("add files".to_string(), None);
    assert!(
        commit_result.is_ok(),
        "Commit should succeed: {:?}",
        commit_result
    );

    let result = ironvcs::commands::gc::execute();

    assert!(result.is_ok(), "GC should succeed: {:?}", result);
    let response = result.unwrap();
    assert!(
        response.objects_packed > 0,
        "Should pack at least some objects"
    );
    assert!(
        response.packs_created > 0,
        "Should create at least one pack"
    );
}

#[test]
fn test_gc_leaves_objects_readable() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(temp.path().join("src").join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(temp.path().join("README.md"), "# readme\n").unwrap();
    ironvcs::commands::add::execute(vec!["src/main.rs".to_string(), "README.md".to_string()])
        .unwrap();
    ironvcs::commands::commit::execute("packed".to_string(), None).unwrap();

    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let before: Vec<String> = store
        .list()
        .unwrap()
        .iter()
        .map(|h| h.as_str().to_string())
        .collect();
    assert!(!before.is_empty(), "there should be objects to pack");

    let response = ironvcs::commands::gc::execute().unwrap();
    assert!(response.objects_packed > 0, "gc should pack something");
    assert!(
        response.loose_removed > 0,
        "gc should remove the loose copies"
    );

    // gc deletes the loose objects once they are in a pack, so everything below
    // is served from the pack. Before the pack reader existed this left the
    // repository unreadable: `show`, `diff`, `checkout` and `export-git` all
    // failed and `list()` came back empty.
    let mut after: Vec<String> = store
        .list()
        .unwrap()
        .iter()
        .map(|h| h.as_str().to_string())
        .collect();
    let mut expected = before.clone();
    after.sort();
    expected.sort();
    assert_eq!(after, expected, "packed objects should still be listed");

    for hash in &expected {
        let hash = ironvcs::core::ObjectHash::from_hex(hash.clone());
        assert!(store.exists(&hash), "{} should still exist", hash.short());
        assert!(
            store.read(&hash).is_ok(),
            "{} should still be readable from the pack",
            hash.short()
        );
    }
}

/// Locate the single pack and index a freshly-`gc`ed repository has.
///
/// `layout::metadata_dir` rather than a literal `.ironvcs`, so this keeps
/// working against a legacy-layout repository.
fn sole_pack(repo: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let packs = ironvcs::core::layout::metadata_dir(repo).join("packs");
    let mut idx: Vec<std::path::PathBuf> = fs::read_dir(&packs)
        .expect("gc wrote no packs directory")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("idx"))
        .collect();
    idx.sort();
    assert_eq!(
        idx.len(),
        1,
        "expected exactly one pack index, found {:?}",
        idx
    );
    let index_path = idx.remove(0);
    let pack_path = index_path.with_extension("pack");
    assert!(pack_path.exists(), "index with no pack beside it");
    (pack_path, index_path)
}

/// Flip the last byte of a pack.
///
/// The final byte is inside the last entry's stored data -- past the file
/// header and past every entry header -- so this changes bytes the recorded
/// CRC32 covers without disturbing the structure the reader walks. Garbage
/// bytes rather than truncation, following the house rule in `reset.rs`: a
/// file that is present and wrong is a different state from one that is
/// missing, and it is the state a bad disk produces.
fn flip_last_byte(path: &std::path::Path) {
    let mut bytes = fs::read(path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    fs::write(path, &bytes).unwrap();
}

fn commit_a_few_files(temp: &std::path::Path) {
    for i in 0..3 {
        fs::write(temp.join(format!("f{}.txt", i)), format!("content {}\n", i)).unwrap();
    }
    ironvcs::commands::add::execute((0..3).map(|i| format!("f{}.txt", i)).collect::<Vec<_>>())
        .unwrap();
    ironvcs::commands::commit::execute("packed".to_string(), None).unwrap();
}

/// The checksums `gc` records are actually checked, and catch a changed byte.
///
/// Before this, `write_pack` computed a CRC32 per object, `write_pack_index`
/// wrote it to the `.idx`, and `load_pack_index` read it into `_crc32` and
/// threw it away. A grep for `crc32` across `src/` found ten hits, all in
/// `storage/pack.rs`, and not one of them was a comparison -- so the
/// "CRC32 integrity" the ontology advertised had never once been verified.
#[test]
fn a_changed_byte_in_a_pack_fails_the_recorded_checksum() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    commit_a_few_files(temp.path());
    ironvcs::commands::gc::execute().unwrap();

    let (pack_path, index_path) = sole_pack(temp.path());

    // Intact first, so a test that passes for the wrong reason -- a checker
    // that calls everything damaged -- cannot look like a pass.
    let clean = ironvcs::storage::pack::verify_pack_crcs(&index_path)
        .expect("an intact pack should be checkable");
    assert!(
        clean.is_intact(),
        "a pack straight out of gc reported {} mismatch(es)",
        clean.mismatched.len()
    );
    assert!(
        clean.verified > 0,
        "the check verified nothing, so it would pass on an empty pack too"
    );

    flip_last_byte(&pack_path);

    let damaged = ironvcs::storage::pack::verify_pack_crcs(&index_path)
        .expect("a pack with a changed byte is still structurally readable");
    assert!(
        !damaged.is_intact(),
        "one byte of the pack was changed and every checksum still matched"
    );
}

/// The check needs no passphrase, which is the reason it is a CRC over the
/// stored bytes rather than a decode-and-compare.
///
/// `gc` holds the encryption lock while packing, and `verify` has to work for
/// a caller who does not hold the repository's key at all -- a check that
/// decrypted would turn verify from a diagnostic into a gate. This asserts the
/// property that makes that possible: the checksums are verifiable against an
/// encrypted repository's pack.
#[test]
fn pack_checksums_are_checkable_without_the_encryption_key() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    commit_a_few_files(temp.path());
    ironvcs::commands::gc::execute().unwrap();

    let (_pack, index_path) = sole_pack(temp.path());

    // No ObjectStore, no EncryptionManager, no passphrase in scope: the only
    // inputs are the two files on disk.
    let report = ironvcs::storage::pack::verify_pack_crcs(&index_path).unwrap();
    assert!(report.is_intact(), "intact pack reported as damaged");
    assert!(report.verified > 0, "nothing was checked");
}

/// `gc` reads the pack back before deleting the loose copies, and says so.
///
/// The deletion loop destroys the only other copy of every object it packs,
/// and `write_pack` is `fs::write` followed by `Ok` -- so nothing had
/// established that the file on disk was the file intended. This asserts the
/// read-back happened and that the summary no longer claims a disk saving it
/// cannot know (earlier packs are never removed, so the figure was never the
/// change in repository size).
///
/// NOTE on what is NOT asserted here. The guarantee that a FAILED read-back
/// deletes nothing cannot be driven through `gc::execute` from outside: the
/// window between writing the pack and deleting the loose files is internal,
/// and there is no way in from a test to corrupt the pack inside it. That is
/// precisely why the check is a shared function rather than an inline block --
/// `verify_pack_crcs` is tested directly above, and `gc` returning `Err`
/// before its deletion loop is a two-line consequence that the type system
/// holds. Asserting a promise this test cannot keep would be worse than
/// saying which part is covered by which test.
#[test]
fn gc_verifies_the_pack_before_it_deletes_the_loose_objects() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    commit_a_few_files(temp.path());

    let response = ironvcs::commands::gc::execute().unwrap();

    assert!(
        response.message.contains("checksum"),
        "gc deleted the loose objects without saying it had read the pack back: {}",
        response.message
    );
    assert!(
        !response.message.contains("bytes saved"),
        "gc still reports a saving it cannot know, since earlier packs are never removed: {}",
        response.message
    );
    assert!(
        response.loose_removed > 0,
        "nothing was removed, so this test did not exercise the path it claims to"
    );
}

fn pack_index_files(repo: &std::path::Path) -> Vec<std::path::PathBuf> {
    let packs = ironvcs::core::layout::metadata_dir(repo).join("packs");
    let mut idx: Vec<std::path::PathBuf> = fs::read_dir(&packs)
        .expect("packs directory missing")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("idx"))
        .collect();
    idx.sort();
    idx
}

#[test]
fn gc_is_idempotent_when_no_loose_objects_exist() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    commit_a_few_files(temp.path());

    let first = ironvcs::commands::gc::execute().unwrap();
    assert!(first.objects_packed > 0);
    assert_eq!(first.packs_created, 1);
    let (pack_before, idx_before) = sole_pack(temp.path());

    // Running gc again with no new loose objects must not rewrite or duplicate the pack.
    let second = ironvcs::commands::gc::execute().unwrap();
    assert_eq!(second.objects_packed, 0);
    assert_eq!(second.packs_created, 0);
    assert_eq!(second.packs_retired, 0);
    assert_eq!(second.loose_removed, 0);

    let (pack_after, idx_after) = sole_pack(temp.path());
    assert_eq!(pack_before, pack_after);
    assert_eq!(idx_before, idx_after);
}

#[test]
fn gc_packs_incrementally_and_avoids_subsecond_filename_collisions() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // First commit + gc
    fs::write(temp.path().join("a.txt"), "alpha\n").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("first".to_string(), None).unwrap();

    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let first_loose_count = store.list_loose().unwrap().len() as u64;
    let r1 = ironvcs::commands::gc::execute().unwrap();
    assert_eq!(r1.objects_packed, first_loose_count);
    assert_eq!(r1.packs_created, 1);
    assert_eq!(store.list_loose().unwrap().len(), 0);

    // Second commit + gc immediately (typically within the same second)
    fs::write(temp.path().join("b.txt"), "beta\n").unwrap();
    ironvcs::commands::add::execute(vec!["b.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("second".to_string(), None).unwrap();

    let second_loose_count = store.list_loose().unwrap().len() as u64;
    assert!(second_loose_count > 0);
    let r2 = ironvcs::commands::gc::execute().unwrap();

    // Incremental: only the newly added loose objects are packed, not the whole repo.
    assert_eq!(
        r2.objects_packed, second_loose_count,
        "second gc should pack only new loose objects ({}), not re-pack existing packs",
        second_loose_count
    );
    assert_eq!(r2.packs_created, 1);
    assert_eq!(r2.packs_retired, 0);
    assert_eq!(
        pack_index_files(temp.path()).len(),
        2,
        "back-to-back gc runs must produce distinct pack filenames rather than overwriting"
    );

    // Every object across both packs remains listed, readable, and valid.
    let all = store.list().unwrap();
    assert_eq!(all.len() as u64, first_loose_count + second_loose_count);
    for hash in &all {
        assert!(
            store.read(hash).is_ok(),
            "object {} should remain readable after incremental gc",
            hash.short()
        );
    }
    assert!(ironvcs::commands::verify::execute().unwrap().valid);
}

#[test]
fn gc_repack_consolidates_and_retires_superseded_packs() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    for i in 0..2 {
        let name = format!("f{}.txt", i);
        fs::write(temp.path().join(&name), format!("body {}\n", i)).unwrap();
        ironvcs::commands::add::execute(vec![name]).unwrap();
        ironvcs::commands::commit::execute(format!("commit {}", i), None).unwrap();
        ironvcs::commands::gc::execute().unwrap();
    }
    assert_eq!(pack_index_files(temp.path()).len(), 2);

    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let expected = store.list().unwrap();

    let repacked = ironvcs::commands::gc::execute_with_options(true).unwrap();
    assert_eq!(repacked.packs_created, 1);
    assert_eq!(repacked.packs_retired, 2);
    assert_eq!(repacked.objects_packed as usize, expected.len());
    assert!(repacked.message.contains("checksum"));

    // Only the single consolidated pack remains on disk.
    let (_pack, idx) = sole_pack(temp.path());
    assert!(ironvcs::storage::pack::verify_pack_crcs(&idx)
        .unwrap()
        .is_intact());

    for hash in &expected {
        assert!(store.read(hash).is_ok());
    }
    assert!(ironvcs::commands::verify::execute().unwrap().valid);
}

#[test]
fn gc_auto_consolidates_at_threshold_and_retires_old_packs() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let threshold = ironvcs::commands::gc::PACK_CONSOLIDATION_THRESHOLD;
    let mut last_resp = None;
    for i in 0..threshold {
        let name = format!("batch_{}.txt", i);
        fs::write(temp.path().join(&name), format!("payload {}\n", i)).unwrap();
        ironvcs::commands::add::execute(vec![name]).unwrap();
        ironvcs::commands::commit::execute(format!("batch {}", i), None).unwrap();
        last_resp = Some(ironvcs::commands::gc::execute().unwrap());
    }

    let last = last_resp.unwrap();
    assert_eq!(
        last.packs_retired, threshold as u64,
        "hitting PACK_CONSOLIDATION_THRESHOLD should consolidate and retire all {} packs",
        threshold
    );

    // Consolidated down to a single verified pack.
    let (_pack, idx) = sole_pack(temp.path());
    assert!(ironvcs::storage::pack::verify_pack_crcs(&idx)
        .unwrap()
        .is_intact());
    assert!(ironvcs::commands::verify::execute().unwrap().valid);
}

#[test]
fn gc_repack_does_not_retire_packs_when_an_existing_pack_is_corrupt() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    for i in 0..2 {
        let name = format!("keep_{}.txt", i);
        fs::write(temp.path().join(&name), format!("data {}\n", i)).unwrap();
        ironvcs::commands::add::execute(vec![name]).unwrap();
        ironvcs::commands::commit::execute(format!("commit {}", i), None).unwrap();
        ironvcs::commands::gc::execute().unwrap();
    }

    let before_indices = pack_index_files(temp.path());
    assert_eq!(before_indices.len(), 2);

    // Corrupt the first pack so consolidation cannot read its objects.
    flip_last_byte(&before_indices[0].with_extension("pack"));

    let err = ironvcs::commands::gc::execute_with_options(true)
        .expect_err("repack must refuse when an existing pack cannot be read");
    assert!(!err.to_string().is_empty());

    // Neither old pack may be deleted when consolidation fails.
    let after_indices = pack_index_files(temp.path());
    assert_eq!(
        before_indices, after_indices,
        "failed consolidation must leave all existing packs untouched"
    );
}
