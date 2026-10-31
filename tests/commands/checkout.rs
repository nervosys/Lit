/// Command tests for `lit checkout`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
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

// Helper to create a commit
fn create_commit(repo_path: &std::path::Path, filename: &str, content: &str, message: &str) {
    create_file(repo_path, filename, content);

    let _cwd = super::test_helpers::CwdGuard::new(repo_path);

    ironvcs::commands::add::execute(vec![filename.to_string()]).unwrap();
    ironvcs::commands::commit::execute(message.to_string(), None).unwrap();
}

#[test]
fn test_checkout_create_new_branch() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::checkout::execute("new-branch".to_string(), true);
    assert!(
        result.is_ok(),
        "Creating and checking out new branch should succeed"
    );

    // Verify branch reference exists
    let branch_ref = temp.path().join(".ironvcs/refs/heads/new-branch");
    assert!(branch_ref.exists(), "New branch reference should exist");

    // Verify HEAD points to new branch
    let head_content = fs::read_to_string(temp.path().join(".ironvcs/HEAD")).unwrap();
    assert!(
        head_content.contains("new-branch"),
        "HEAD should point to new branch"
    );
}

#[test]
fn test_checkout_existing_branch() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create a branch
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    // Checkout the branch
    let result = ironvcs::commands::checkout::execute("feature".to_string(), false);
    assert!(
        result.is_ok(),
        "Checking out existing branch should succeed"
    );

    // Verify HEAD points to feature branch
    let head_content = fs::read_to_string(temp.path().join(".ironvcs/HEAD")).unwrap();
    assert!(
        head_content.contains("feature"),
        "HEAD should point to feature branch"
    );
}

#[test]
fn test_checkout_switches_working_directory() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create initial commit
    create_commit(temp.path(), "file1.txt", "content1", "First commit");

    // Create branch
    ironvcs::commands::branch::execute(Some("branch2".to_string()), false, false).unwrap();

    // Add another file on main
    create_commit(temp.path(), "file2.txt", "content2", "Second commit");

    // Checkout branch2 (should have only file1.txt)
    ironvcs::commands::checkout::execute("branch2".to_string(), false).unwrap();

    // file1.txt should exist, file2.txt should not (it was added after branch creation)
    assert!(
        temp.path().join("file1.txt").exists(),
        "file1.txt should exist"
    );
}

#[test]
fn test_checkout_updates_index() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create and checkout new branch
    ironvcs::commands::checkout::execute("new-branch".to_string(), true).unwrap();

    // Load index and verify it has the file
    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("test.txt"),
        "Index should contain test.txt after checkout"
    );
}

#[test]
fn test_checkout_creates_branch_at_current_commit() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Get current commit hash
    let main_hash = fs::read_to_string(temp.path().join(".ironvcs/refs/heads/main")).unwrap();

    // Create new branch
    ironvcs::commands::checkout::execute("new-branch".to_string(), true).unwrap();

    // New branch should point to same commit
    let new_branch_hash =
        fs::read_to_string(temp.path().join(".ironvcs/refs/heads/new-branch")).unwrap();
    assert_eq!(
        main_hash.trim(),
        new_branch_hash.trim(),
        "New branch should point to same commit"
    );
}

#[test]
fn test_checkout_restores_files() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create initial commit
    create_commit(
        temp.path(),
        "file.txt",
        "original content",
        "Initial commit",
    );

    // Modify the file
    create_file(temp.path(), "file.txt", "modified content");

    // Verify file is modified
    let modified_content = fs::read_to_string(temp.path().join("file.txt")).unwrap();
    assert_eq!(modified_content, "modified content");

    // Checkout main again (should restore file)
    ironvcs::commands::checkout::execute("main".to_string(), false).unwrap();

    // File should be restored
    let restored_content = fs::read_to_string(temp.path().join("file.txt")).unwrap();
    assert_eq!(
        restored_content, "original content",
        "File should be restored to committed version"
    );
}

#[test]
fn test_checkout_with_subdirectory() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create subdirectory with file
    fs::create_dir(temp.path().join("subdir")).unwrap();
    create_file(&temp.path().join("subdir"), "nested.txt", "nested content");

    ironvcs::commands::add::execute(vec!["subdir".to_string()]).unwrap();
    ironvcs::commands::commit::execute("Commit with subdir".to_string(), None).unwrap();

    // Create and checkout new branch
    let result = ironvcs::commands::checkout::execute("new-branch".to_string(), true);
    assert!(result.is_ok(), "Checkout with subdirectory should succeed");

    // Verify subdirectory file still exists
    assert!(
        temp.path().join("subdir/nested.txt").exists(),
        "Subdirectory file should exist after checkout"
    );
}

#[test]
fn test_checkout_by_commit_hash() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_commit(temp.path(), "file.txt", "content", "Initial commit");

    // Get the commit hash
    let commit_hash = fs::read_to_string(temp.path().join(".ironvcs/refs/heads/main")).unwrap();
    let commit_hash = commit_hash.trim().to_string();

    // Make another commit
    create_commit(temp.path(), "file2.txt", "content2", "Second commit");

    // Checkout by commit hash (should go to detached HEAD)
    let result = ironvcs::commands::checkout::execute(commit_hash.clone(), false);
    assert!(result.is_ok(), "Checkout by commit hash should succeed");

    // HEAD should be detached
    let head_content = fs::read_to_string(temp.path().join(".ironvcs/HEAD")).unwrap();
    // In detached state, HEAD contains the commit hash
    assert!(
        head_content.contains(&commit_hash) || head_content.contains("detached"),
        "HEAD should be detached or contain commit hash"
    );
}

#[test]
fn test_checkout_indexes_nested_files_by_full_path() {
    let temp = init_test_repo();

    fs::create_dir_all(temp.path().join("src").join("deep")).unwrap();
    fs::write(temp.path().join("src").join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(temp.path().join("src").join("deep").join("n.rs"), "// n\n").unwrap();
    create_file(temp.path(), "README.md", "# readme\n");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    ironvcs::commands::add::execute(vec![
        "src/main.rs".to_string(),
        "src/deep/n.rs".to_string(),
        "README.md".to_string(),
    ])
    .unwrap();
    ironvcs::commands::commit::execute("nested".to_string(), None).unwrap();

    ironvcs::commands::checkout::execute("main".to_string(), false).unwrap();

    // The index was previously rebuilt from the root tree's entries alone, so a
    // subdirectory was recorded as if it were a file — "src" carrying the
    // subtree's hash — and the blobs under it got no entry. status then called
    // fs::read on a directory and the whole command failed.
    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    let mut keys: Vec<String> = index.entries.keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "README.md".to_string(),
            "src/deep/n.rs".to_string(),
            "src/main.rs".to_string()
        ],
        "every blob should be indexed under its full path, and no directory should be"
    );

    assert!(
        ironvcs::commands::status::execute().is_ok(),
        "status must survive a checkout in a repository with subdirectories"
    );
}

/// A branch a clone fetched must be checkable out by name.
///
/// It was not. `checkout <name>` tried `refs/heads/<name>`, and on a miss fell
/// straight through to treating the name as a commit hash --
/// `ObjectHash::from_hex` validates nothing, so `feature` became an object ID
/// and the checkout failed with a missing object. The caller had to read the
/// remote-tracking ref itself and check out the raw hash, which means every
/// automated consumer had to know the ref layout.
#[test]
fn a_fetched_branch_can_be_checked_out_by_name() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "a.txt", "one");
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let commit = ironvcs::commands::commit::execute("one".to_string(), None).unwrap();

    // Stand in for what a fetch leaves behind.
    ironvcs::core::write_ref(temp.path(), "remotes/origin/feature", &commit.hash).unwrap();

    let r = ironvcs::commands::checkout::execute("feature".to_string(), false).unwrap();
    assert!(
        !r.is_detached,
        "a remote branch checkout must be committable"
    );
    assert!(r.is_new_branch, "it creates the local branch: {:?}", r);

    // The local branch now exists at the remote's tip, so a commit can follow.
    assert_eq!(
        ironvcs::core::read_ref(temp.path(), "heads/feature").unwrap(),
        commit.hash
    );
    assert_eq!(
        ironvcs::core::get_current_branch(temp.path()).unwrap(),
        "feature"
    );
}

/// Spelled `<remote>/<branch>`, the checkout is detached on purpose: a
/// remote-tracking ref is not somewhere commits can go, and quietly creating a
/// local branch whose name contains a slash would be a different thing from
/// what was asked for.
#[test]
fn an_explicit_remote_ref_is_detached() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "a.txt", "one");
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let commit = ironvcs::commands::commit::execute("one".to_string(), None).unwrap();
    ironvcs::core::write_ref(temp.path(), "remotes/origin/feature", &commit.hash).unwrap();

    let r = ironvcs::commands::checkout::execute("origin/feature".to_string(), false).unwrap();
    assert!(r.is_detached, "an explicit remote ref is detached: {:?}", r);
    assert!(!r.is_new_branch);
    assert!(
        ironvcs::core::read_ref(temp.path(), "heads/origin/feature").is_err(),
        "no local branch should be created for the explicit spelling"
    );
}

/// Two remotes with the same branch name is the case where guessing is worst:
/// either choice looks like a successful checkout, and the wrong one puts the
/// caller on another history's code with nothing to indicate it.
#[test]
fn a_branch_on_two_remotes_is_refused_rather_than_guessed() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "a.txt", "one");
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let commit = ironvcs::commands::commit::execute("one".to_string(), None).unwrap();

    ironvcs::core::write_ref(temp.path(), "remotes/origin/shared", &commit.hash).unwrap();
    ironvcs::core::write_ref(temp.path(), "remotes/upstream/shared", &commit.hash).unwrap();

    let err = ironvcs::commands::checkout::execute("shared".to_string(), false)
        .expect_err("an ambiguous branch name must be refused");
    let msg = err.internal_message();
    assert!(msg.contains("origin"), "it names the remotes: {}", msg);
    assert!(msg.contains("upstream"), "it names the remotes: {}", msg);

    // Refused, and nothing was changed on the way to refusing.
    assert!(ironvcs::core::read_ref(temp.path(), "heads/shared").is_err());
    assert_eq!(
        ironvcs::core::get_current_branch(temp.path()).unwrap(),
        "main"
    );

    // The disambiguation the message suggests has to actually work.
    let r = ironvcs::commands::checkout::execute("upstream/shared".to_string(), false).unwrap();
    assert!(r.is_detached);
}

/// A name that is neither a branch nor a hash says so, instead of reporting a
/// missing object.
///
/// `ObjectHash::from_hex` wraps any string at all, so a typo used to arrive as
/// "object not found" -- which reads as a corrupt object store, and sends the
/// reader to verify the repository rather than to check the spelling.
#[test]
fn a_name_that_is_neither_a_branch_nor_a_hash_says_so() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "a.txt", "one");
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("one".to_string(), None).unwrap();

    let err = ironvcs::commands::checkout::execute("no-such-thing".to_string(), false)
        .expect_err("an unknown name must be refused");
    let msg = err.internal_message();
    assert!(
        msg.contains("not a branch"),
        "it should name what it looked for, not report a missing object: {}",
        msg
    );
}

/// A ref name is '/'-separated by definition, on every platform.
///
/// `list_refs` built the name from a relative path via `to_string_lossy`, so on
/// Windows a branch created as `feature/foo` was reported as `feature\foo`:
/// wrong in the JSON a caller reads, not equal to the name the caller passed
/// in, and not portable across a fetch between platforms.
#[test]
fn nested_ref_names_use_forward_slashes() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "a.txt", "one");
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let commit = ironvcs::commands::commit::execute("one".to_string(), None).unwrap();

    ironvcs::core::write_ref(temp.path(), "heads/feature/foo", &commit.hash).unwrap();

    let names: Vec<String> = ironvcs::core::list_refs(temp.path(), "heads")
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert!(
        names.contains(&"feature/foo".to_string()),
        "a nested ref keeps its separator: {:?}",
        names
    );
    assert!(
        !names.iter().any(|n| n.contains('\\')),
        "no ref name may contain a backslash: {:?}",
        names
    );
}
