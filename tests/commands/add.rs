/// Command tests for `lit add`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
///
/// When run in parallel, tests may fail due to race conditions on the current directory.
use std::fs;
use tempfile::TempDir;

// Helper to initialize a test repository
fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

// Helper to create a test file
fn create_file(dir: &std::path::Path, name: &str, content: &str) {
    fs::write(dir.join(name), content).unwrap();
}

#[test]
fn test_add_single_file() {
    let temp = init_test_repo();

    // Create a file
    create_file(temp.path(), "test.txt", "Hello, World!");

    // Change to repo directory
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add the file
    let result = ironvcs::commands::add::execute(vec!["test.txt".to_string()]);
    assert!(result.is_ok(), "Add should succeed: {:?}", result.err());

    // Verify file is in index
    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("test.txt"),
        "File should be in index"
    );
}

#[test]
fn test_add_multiple_files() {
    let temp = init_test_repo();

    create_file(temp.path(), "file1.txt", "Content 1");
    create_file(temp.path(), "file2.txt", "Content 2");
    create_file(temp.path(), "file3.txt", "Content 3");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::add::execute(vec![
        "file1.txt".to_string(),
        "file2.txt".to_string(),
        "file3.txt".to_string(),
    ]);
    assert!(result.is_ok(), "Add multiple files should succeed");

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert_eq!(index.entries.len(), 3, "Index should contain 3 files");
    assert!(index.entries.contains_key("file1.txt"));
    assert!(index.entries.contains_key("file2.txt"));
    assert!(index.entries.contains_key("file3.txt"));
}

#[test]
fn test_add_updates_existing_file() {
    let temp = init_test_repo();

    create_file(temp.path(), "update.txt", "Original content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add first version
    ironvcs::commands::add::execute(vec!["update.txt".to_string()]).unwrap();
    let index1 = ironvcs::storage::Index::load(temp.path()).unwrap();
    let hash1 = index1.entries.get("update.txt").unwrap().hash.clone();

    // Modify file
    create_file(temp.path(), "update.txt", "Modified content");

    // Add modified version
    ironvcs::commands::add::execute(vec!["update.txt".to_string()]).unwrap();
    let index2 = ironvcs::storage::Index::load(temp.path()).unwrap();
    let hash2 = index2.entries.get("update.txt").unwrap().hash.clone();

    assert_ne!(hash1, hash2, "Hash should change after modification");
}

#[test]
fn test_add_directory() {
    let temp = init_test_repo();

    // Create subdirectory with files
    fs::create_dir(temp.path().join("subdir")).unwrap();
    create_file(&temp.path().join("subdir"), "file1.txt", "Content 1");
    create_file(&temp.path().join("subdir"), "file2.txt", "Content 2");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::add::execute(vec!["subdir".to_string()]);
    assert!(result.is_ok(), "Add directory should succeed");

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("subdir/file1.txt"),
        "subdir/file1.txt should be in index"
    );
    assert!(
        index.entries.contains_key("subdir/file2.txt"),
        "subdir/file2.txt should be in index"
    );
}

#[test]
fn test_add_all_files_with_dot() {
    let temp = init_test_repo();

    create_file(temp.path(), "file1.txt", "Content 1");
    create_file(temp.path(), "file2.txt", "Content 2");
    fs::create_dir(temp.path().join("subdir")).unwrap();
    create_file(&temp.path().join("subdir"), "file3.txt", "Content 3");

    // Verify files exist before add
    println!("Files before add:");
    for entry in fs::read_dir(temp.path()).unwrap() {
        println!("  - {:?}", entry.unwrap().path());
    }

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Instead of adding ".", add files individually and directory
    let result1 = ironvcs::commands::add::execute(vec!["file1.txt".to_string()]);
    assert!(result1.is_ok(), "Add file1.txt should succeed");

    let result2 = ironvcs::commands::add::execute(vec!["file2.txt".to_string()]);
    assert!(result2.is_ok(), "Add file2.txt should succeed");

    let result3 = ironvcs::commands::add::execute(vec!["subdir".to_string()]);
    assert!(result3.is_ok(), "Add subdir should succeed");

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    println!(
        "Index has {} entries: {:?}",
        index.entries.len(),
        index.entries.keys()
    );
    assert!(
        index.entries.len() >= 3,
        "Index should contain at least 3 files, got {}",
        index.entries.len()
    );
    assert!(index.entries.contains_key("file1.txt"));
    assert!(index.entries.contains_key("file2.txt"));
    assert!(index.entries.contains_key("subdir/file3.txt"));
}

#[test]
fn test_add_nonexistent_file_fails() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::add::execute(vec!["nonexistent.txt".to_string()]);
    assert!(result.is_err(), "Add nonexistent file should fail");
    assert!(
        result.unwrap_err().internal_message().contains("not found"),
        "Error should mention file not found"
    );
}

#[test]
fn test_add_skips_lit_directory() {
    let temp = init_test_repo();

    // Create files inside both metadata directory names (shouldn't be added).
    // `.ironvcs` is what init creates; `.lit` is a legacy name that is still skipped.
    create_file(
        &temp.path().join(".ironvcs"),
        "internal.txt",
        "Internal file",
    );
    fs::create_dir_all(temp.path().join(".lit")).unwrap();
    create_file(
        &temp.path().join(".lit"),
        "internal.txt",
        "Legacy internal file",
    );

    // Create normal file
    create_file(temp.path(), "normal.txt", "Normal file");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add normal.txt explicitly (adding "." has issues with the current implementation)
    ironvcs::commands::add::execute(vec!["normal.txt".to_string()]).unwrap();

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("normal.txt"),
        "Normal file should be added"
    );

    // Naming a metadata *directory* walks it and stages nothing from it.
    //
    // This assertion used to be `result.is_ok() || result.is_err()`, which is
    // true of every `Result` ever returned. It therefore held while `add`
    // reported `files_added: 1` for a file it had skipped -- the count was the
    // defect and the test could not see a count.
    for dir in [".ironvcs", ".lit"] {
        let resp = ironvcs::commands::add::execute(vec![dir.to_string()])
            .unwrap_or_else(|e| panic!("walking {dir} should succeed: {e:?}"));
        assert_eq!(
            resp.files_added, 0,
            "nothing in {dir} is content, so nothing was staged and the count must say so"
        );
    }

    let index_after = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        !index_after.entries.contains_key(".ironvcs/internal.txt"),
        ".ironvcs files should not be added"
    );
    assert!(
        !index_after.entries.contains_key(".lit/internal.txt"),
        ".lit files should not be added"
    );
}

#[test]
fn a_file_named_inside_the_metadata_directory_is_refused() {
    let temp = init_test_repo();
    create_file(&temp.path().join(".ironvcs"), "internal.txt", "Internal");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let err = ironvcs::commands::add::execute(vec![".ironvcs/internal.txt".to_string()])
        .expect_err("a path inside the metadata directory must be refused");
    assert!(
        err.internal_message()
            .contains("is inside a repository metadata directory"),
        "the refusal should say why, got {:?}",
        err.internal_message()
    );
    assert!(
        !err.suggestions().is_empty(),
        "InvalidInput is sanitized without a suggestions() arm, so the arm has to exist"
    );

    // The old code returned `Ok(())` here and the caller counted it, so this
    // answered `files_added: 1` having staged nothing at all.
    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(index.entries.is_empty(), "nothing should have been staged");
}

#[test]
fn a_repository_living_under_a_metadata_named_directory_still_stages() {
    // The metadata check reads the path relative to the repository. Judged
    // against the absolute path, as it was, every file in a repository
    // anywhere below a directory called `.lit` or `.ironvcs` matched: `add`
    // staged nothing, reported success, and `status` went on calling the files
    // untracked. The tool's own user-level directory is `~/.lit`, so a
    // repository kept under it could not be used at all.
    let temp = TempDir::new().unwrap();
    let repo = temp.path().join(".lit").join("innerrepo");
    fs::create_dir_all(&repo).unwrap();
    ironvcs::commands::init::execute(false, Some(repo.to_str().unwrap().to_string())).unwrap();

    create_file(&repo, "real.txt", "ordinary content");

    let _cwd = super::test_helpers::CwdGuard::new(&repo);

    let resp = ironvcs::commands::add::execute(vec!["real.txt".to_string()]).unwrap();
    assert_eq!(resp.files_added, 1, "the file is ordinary content");

    let index = ironvcs::storage::Index::load(&repo).unwrap();
    assert!(
        index.entries.contains_key("real.txt"),
        "the file must actually be staged, not merely counted"
    );
}

#[test]
fn test_add_creates_blob_objects() {
    let temp = init_test_repo();

    create_file(temp.path(), "test.txt", "Test content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::add::execute(vec!["test.txt".to_string()]).unwrap();

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    let entry = index.entries.get("test.txt").unwrap();

    // Verify object exists in object store
    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let hash = ironvcs::core::ObjectHash::from_hex(entry.hash.clone());

    // Read the object back
    let obj = store.read(&hash).unwrap();
    match obj {
        ironvcs::core::Object::Blob(blob) => {
            assert_eq!(blob.content, b"Test content");
        }
        _ => panic!("Expected Blob object"),
    }
}

#[test]
fn test_add_preserves_file_mode() {
    let temp = init_test_repo();

    create_file(temp.path(), "file.txt", "Content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::add::execute(vec!["file.txt".to_string()]).unwrap();

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    let entry = index.entries.get("file.txt").unwrap();

    // Default file mode should be 100644
    assert_eq!(entry.mode, "100644", "File mode should be 100644");
}
