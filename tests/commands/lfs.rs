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
