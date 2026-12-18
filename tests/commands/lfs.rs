/// Command tests for `lit lfs`
use std::fs;
use tempfile::TempDir;

#[test]
fn test_lfs_track_creates_the_attributes_file() {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();

    ironvcs::commands::init::execute(false, Some(repo_path.clone())).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result =
        ironvcs::commands::lfs::execute_track(vec!["*.bin".to_string(), "*.dat".to_string()]);

    assert!(result.is_ok(), "LFS track should succeed: {:?}", result);
    let response = result.unwrap();
    assert_eq!(response.patterns.len(), 2, "Should add 2 patterns");

    // A repository with neither name gets the current one. This test asserted
    // `.litattributes` until the attributes file was renamed, which is the
    // whole reason the rename needed a decision rather than a search and
    // replace: it is a file the tool CREATES, so the write side had to pick.
    let attrs_path = temp.path().join(".ironvcsattributes");
    assert!(attrs_path.exists(), ".ironvcsattributes should exist");
    assert!(
        !temp.path().join(".litattributes").exists(),
        "the legacy name must not be created in a repository that had neither"
    );

    let content = fs::read_to_string(&attrs_path).unwrap();
    assert!(content.contains("*.bin"), "Should contain *.bin pattern");
    assert!(content.contains("*.dat"), "Should contain *.dat pattern");
}

#[test]
fn test_lfs_track_writes_back_to_an_existing_legacy_attributes_file() {
    // The rule this pins: write back to whichever name is already there.
    //
    // Preferring the new name unconditionally would leave the repository with
    // TWO attributes files -- the new one holding the patterns, the old one
    // still listing whatever it listed before -- and the loader reads only the
    // first of the two. The user's file would stop taking effect without ever
    // being changed or removed, which is the kind of silent substitution this
    // whole pass exists to remove. A test that only checked "track still
    // succeeds" would pass in that broken state.
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();

    ironvcs::commands::init::execute(false, Some(repo_path.clone())).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let legacy = temp.path().join(".litattributes");
    fs::write(
        &legacy,
        "*.psd filter=lfs diff=lfs merge=lfs -text\n* text=auto\n",
    )
    .unwrap();

    let result = ironvcs::commands::lfs::execute_track(vec!["*.bin".to_string()]);
    assert!(result.is_ok(), "LFS track should succeed: {:?}", result);

    assert!(
        !temp.path().join(".ironvcsattributes").exists(),
        "a second attributes file must not be created beside the existing one"
    );

    let content = fs::read_to_string(&legacy).unwrap();
    assert!(
        content.contains("*.bin"),
        "the new pattern must be written into the file that was already there: {}",
        content
    );
    assert!(
        content.contains("*.psd"),
        "the pattern already tracked must survive: {}",
        content
    );
    assert!(
        content.contains("* text=auto"),
        "a non-LFS line the user wrote must survive a rewrite: {}",
        content
    );
}

#[test]
fn test_lfs_track_reads_patterns_from_a_legacy_attributes_file() {
    // The read side of the same compatibility: patterns already tracked in a
    // `.litattributes` have to be visible, or `lfs track` would report a
    // tracked set that omits them and then rewrite the file to match.
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();

    ironvcs::commands::init::execute(false, Some(repo_path.clone())).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(
        temp.path().join(".litattributes"),
        "*.psd filter=lfs diff=lfs merge=lfs -text\n",
    )
    .unwrap();

    let response = ironvcs::commands::lfs::execute_track(vec!["*.bin".to_string()]).unwrap();
    assert_eq!(
        response.patterns.len(),
        2,
        "the already-tracked pattern must be counted, got {:?}",
        response.patterns
    );
    assert!(response.patterns.iter().any(|p| p == "*.psd"));
}

#[test]
fn test_lfs_track_deduplicates_patterns() {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();

    ironvcs::commands::init::execute(false, Some(repo_path.clone())).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::lfs::execute_track(vec!["*.bin".to_string()]).unwrap();
    let result =
        ironvcs::commands::lfs::execute_track(vec!["*.bin".to_string(), "*.dat".to_string()]);

    assert!(result.is_ok(), "Second track should succeed: {:?}", result);
    let response = result.unwrap();
    // Should have both patterns but no duplicates
    assert_eq!(response.patterns.len(), 2, "Should have 2 unique patterns");
}

#[test]
fn test_lfs_migrate_empty_repo() {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();

    ironvcs::commands::init::execute(false, Some(repo_path.clone())).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::lfs::execute_migrate(Some(1024));

    assert!(result.is_ok(), "LFS migrate should succeed: {:?}", result);
    let response = result.unwrap();
    assert_eq!(
        response.files_migrated, 0,
        "Empty repo should migrate 0 files"
    );
}

#[test]
fn lfs_migrate_consults_per_content_type_threshold_and_skips_magic_byte_models() {
    use ironvcs::commands::lfs::{read_lfs_object, LfsPointer};

    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // 600 KiB sits above `cad/stl`'s 512 KiB per-type threshold and well below
    // the 10 MiB global `performance.lfs_threshold` default.
    let size = 600 * 1024;
    let stl_bytes = vec![b'S'; size];
    let txt_bytes = vec![b'T'; size];
    let st_bytes = vec![b'M'; size];
    let mut gguf_bytes = vec![0u8; size];
    gguf_bytes[..4].copy_from_slice(b"GGUF");

    fs::write(temp.path().join("part.stl"), &stl_bytes).unwrap();
    fs::write(temp.path().join("notes.txt"), &txt_bytes).unwrap();
    fs::write(temp.path().join("weights.safetensors"), &st_bytes).unwrap();
    fs::write(temp.path().join("extensionless_model"), &gguf_bytes).unwrap();

    let resp = ironvcs::commands::lfs::execute_migrate(None).unwrap();
    assert_eq!(
        resp.files_migrated, 1,
        "only part.stl should migrate under its 512 KiB content-type threshold: {:?}",
        resp
    );

    let pointer_bytes = fs::read(temp.path().join("part.stl")).unwrap();
    assert!(
        LfsPointer::is_pointer(&pointer_bytes),
        "part.stl should have been replaced with an LFS pointer"
    );
    let pointer = LfsPointer::from_pointer_text(std::str::from_utf8(&pointer_bytes).unwrap())
        .expect("pointer must parse cleanly");
    assert_eq!(pointer.size, size as u64);
    assert_eq!(read_lfs_object(temp.path(), &pointer).unwrap(), stl_bytes);

    // Text file below global 10 MiB threshold and both models stay untouched.
    assert_eq!(fs::read(temp.path().join("notes.txt")).unwrap(), txt_bytes);
    assert_eq!(
        fs::read(temp.path().join("weights.safetensors")).unwrap(),
        st_bytes
    );
    assert_eq!(
        fs::read(temp.path().join("extensionless_model")).unwrap(),
        gguf_bytes
    );
}

#[test]
fn lfs_migrate_honors_custom_repo_type_threshold_and_explicit_override() {
    use ironvcs::commands::lfs::LfsPointer;

    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Register a custom content type with a 128-byte LFS threshold.
    let ct_dir = temp.path().join(".ironvcs").join("content-types");
    fs::create_dir_all(&ct_dir).unwrap();
    fs::write(
        ct_dir.join("custom_mesh.json"),
        serde_json::json!({
            "id": "custom/mesh",
            "name": "Custom Mesh",
            "domain": "Cad",
            "mime_types": [],
            "extensions": ["xyz"],
            "magic_bytes": [],
            "diff_strategy": "Opaque",
            "merge_strategy": "ManualResolve",
            "storage_tier": "Lfs",
            "lfs_threshold": 128,
            "metadata_schema": null,
            "structural_diff": false,
            "component_locking": false,
            "description": "Custom test mesh"
        })
        .to_string(),
    )
    .unwrap();

    fs::write(temp.path().join("mesh.xyz"), vec![b'X'; 256]).unwrap();
    fs::write(temp.path().join("small.stl"), vec![b'S'; 256]).unwrap();

    // Without `--threshold`: custom 128-byte threshold migrates mesh.xyz only;
    // small.stl (256 B < 512 KiB) remains inline.
    let r1 = ironvcs::commands::lfs::execute_migrate(None).unwrap();
    assert_eq!(r1.files_migrated, 1);
    assert!(LfsPointer::is_pointer(
        &fs::read(temp.path().join("mesh.xyz")).unwrap()
    ));
    assert!(!LfsPointer::is_pointer(
        &fs::read(temp.path().join("small.stl")).unwrap()
    ));

    // Explicit `--threshold 100` overrides the builtin 512 KiB threshold and
    // migrates small.stl (while skipping already-migrated mesh.xyz).
    let r2 = ironvcs::commands::lfs::execute_migrate(Some(100)).unwrap();
    assert_eq!(r2.files_migrated, 1);
    assert!(LfsPointer::is_pointer(
        &fs::read(temp.path().join("small.stl")).unwrap()
    ));
}
