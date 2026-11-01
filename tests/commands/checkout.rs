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

/// The same refusal, for a checkout by commit hash.
///
/// `execute_at` has four paths that rewrite the working tree, and when the
/// guard above was added it was wired into two of them. This is one of the two
/// that was missed: a detached checkout by hash called `checkout_commit`
/// directly, so it went on silently overwriting modified files while the
/// release notes said the behaviour was fixed.
///
/// The gap survived because the test above covers the branch path, and a
/// branch name and a hash do not take the same route through `execute_at`.
/// One test per guard is not the same as one test per path that needs it.
#[test]
fn a_detached_checkout_by_hash_will_not_destroy_uncommitted_work_either() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "first").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("first".to_string(), None).unwrap();
    let first = ironvcs::core::read_head(temp.path()).unwrap();

    fs::write(temp.path().join("a.txt"), "second").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("second".to_string(), None).unwrap();

    fs::write(temp.path().join("a.txt"), "UNCOMMITTED").unwrap();

    let result = ironvcs::commands::checkout::execute(first.clone(), false, false);
    assert!(
        result.is_err(),
        "checkout by hash overwrote uncommitted work and reported success"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "UNCOMMITTED",
        "the refusal still overwrote the file"
    );

    // And `--force` still gets through, so the guard has not simply made the
    // path unusable.
    ironvcs::commands::checkout::execute(first, false, true)
        .expect("--force should discard the edit and check out the hash");
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "first",
        "--force did not actually check the commit out"
    );
}

/// A checkout that would overwrite uncommitted work is refused, and the work
/// is still there afterwards.
///
/// Driven before the guard existed: with an uncommitted edit to `a.txt`,
/// `checkout feature` returned `{"status":"ok"}` and the edit was gone. The
/// content had never been committed, so no blob for it existed anywhere and it
/// was recoverable by nothing at all.
#[test]
fn a_checkout_that_would_destroy_uncommitted_work_is_refused() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "committed").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("init".to_string(), None).unwrap();
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    fs::write(temp.path().join("a.txt"), "UNCOMMITTED").unwrap();

    let result = ironvcs::commands::checkout::execute("feature".to_string(), false, false);
    assert!(
        result.is_err(),
        "checkout overwrote uncommitted work and reported success"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "UNCOMMITTED",
        "the refusal still overwrote the file"
    );

    // --force is the documented way through, and it really does discard.
    ironvcs::commands::checkout::execute("feature".to_string(), false, true)
        .expect("--force should proceed");
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "committed",
        "--force did not actually check the branch out"
    );
}

/// Staging is not enough to lift the refusal.
///
/// `add` writes a blob, so the content does survive as an object -- but
/// `checkout_commit` rebuilds the index from the target tree, destroying the
/// only reference to that hash. An earlier version of this guard allowed
/// staged edits through on the reasoning that they were recoverable; they are
/// not recoverable in any way the tool offers.
#[test]
fn staging_does_not_make_a_destructive_checkout_safe() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "committed").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("init".to_string(), None).unwrap();
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    fs::write(temp.path().join("a.txt"), "STAGED-ONLY").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();

    assert!(
        ironvcs::commands::checkout::execute("feature".to_string(), false, false).is_err(),
        "a staged-only change was overwritten by a checkout that reported success"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "STAGED-ONLY"
    );
}

/// `checkout -b` keeps local modifications.
///
/// The new branch starts at the current HEAD, so there is nothing to write --
/// but the old code ran a full tree checkout anyway and so wrote HEAD's
/// version over every locally modified file.
#[test]
fn creating_a_branch_keeps_local_modifications() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "committed").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("init".to_string(), None).unwrap();

    fs::write(temp.path().join("a.txt"), "WORK IN PROGRESS").unwrap();

    ironvcs::commands::checkout::execute("newbranch".to_string(), true, false)
        .expect("checkout -b should succeed with a dirty tree");
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "WORK IN PROGRESS",
        "checkout -b overwrote a local modification with HEAD's version"
    );
}

#[test]
fn test_checkout_create_new_branch() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::checkout::execute("new-branch".to_string(), true, false);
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
    let result = ironvcs::commands::checkout::execute("feature".to_string(), false, false);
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
    ironvcs::commands::checkout::execute("branch2".to_string(), false, false).unwrap();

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
    ironvcs::commands::checkout::execute("new-branch".to_string(), true, false).unwrap();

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
    ironvcs::commands::checkout::execute("new-branch".to_string(), true, false).unwrap();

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

    // Checking out the current branch over a modified file discards the
    // modification, so it now needs `--force`.
    //
    // This test used to pass `force: false` and assert that the modification
    // was gone, which made the defect the specification: an uncommitted edit
    // destroyed by a branch switch that reported success. The restore it
    // describes is still available and still tested -- it is just opt-in now.
    // That the same call without `--force` refuses, and leaves the file alone,
    // is covered by `a_checkout_that_would_destroy_uncommitted_work_is_refused`.
    assert!(
        ironvcs::commands::checkout::execute("main".to_string(), false, false).is_err(),
        "a checkout that would discard an uncommitted edit should refuse without --force"
    );
    ironvcs::commands::checkout::execute("main".to_string(), false, true).unwrap();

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
    let result = ironvcs::commands::checkout::execute("new-branch".to_string(), true, false);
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
    let result = ironvcs::commands::checkout::execute(commit_hash.clone(), false, false);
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

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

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

    let r = ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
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

    let r =
        ironvcs::commands::checkout::execute("origin/feature".to_string(), false, false).unwrap();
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

    let err = ironvcs::commands::checkout::execute("shared".to_string(), false, false)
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
    let r =
        ironvcs::commands::checkout::execute("upstream/shared".to_string(), false, false).unwrap();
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

    let err = ironvcs::commands::checkout::execute("no-such-thing".to_string(), false, false)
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

// ── Switching branches has to remove what the target does not have ─────────
//
// Without this a branch switch left the working tree as the union of both
// branches. Worse than untidy: the leftover file became *untracked*, so it
// survived `reset --hard` too (which correctly leaves untracked files alone)
// and stuck permanently, an `add .` on the target branch would commit the
// other branch's file into it, and `status` reported a freshly checked-out
// branch as not clean.

/// A fixture with `common.txt` on both branches and `feature-only.txt` on
/// `feature` alone. Leaves HEAD on `feature`.
fn repo_with_a_file_only_on_feature() -> TempDir {
    let temp = init_test_repo();
    create_commit(temp.path(), "common.txt", "base", "base");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_file(temp.path(), "feature-only.txt", "only on feature");
    ironvcs::commands::add::execute(vec!["feature-only.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("feature adds a file".to_string(), None).unwrap();
    temp
}

#[test]
fn switching_branches_removes_a_file_the_target_does_not_have() {
    let temp = repo_with_a_file_only_on_feature();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    assert!(
        !temp.path().join("feature-only.txt").exists(),
        "the file from `feature` survived the switch to `main`, so the working tree is \
         the union of both branches"
    );
    assert!(
        temp.path().join("common.txt").exists(),
        "the removal reached a file the target branch does have"
    );

    // It is removed, not lost: it is committed on `feature`.
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("feature-only.txt")).unwrap(),
        "only on feature",
        "switching back must restore it from the commit that has it"
    );
}

#[test]
fn a_freshly_switched_branch_is_clean() {
    let temp = repo_with_a_file_only_on_feature();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    let status = ironvcs::commands::status::execute().unwrap();
    assert!(
        status.clean,
        "a branch that was just checked out reports as dirty: untracked {:?}, modified \
         {:?}. The leftover file was untracked, which is how it escaped `reset --hard` \
         as well.",
        status.untracked, status.modified
    );
}

/// The guard only ever looked at files the checkout would *write*.
///
/// That was consistent while nothing was deleted. Once a switch removes files
/// the target does not have, a local edit to one of them is destroyable work,
/// and it has to be in the same refusal as an overwrite.
#[test]
fn switching_refuses_when_a_file_it_would_delete_holds_uncommitted_work() {
    let temp = repo_with_a_file_only_on_feature();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "feature-only.txt", "edited, never committed");

    let err = ironvcs::commands::checkout::execute("main".to_string(), false, false)
        .expect_err("a switch that would delete uncommitted work must refuse");

    assert_eq!(
        fs::read_to_string(temp.path().join("feature-only.txt")).unwrap(),
        "edited, never committed",
        "the refusal must leave the file alone"
    );
    let paths = err.details().map(|d| d.paths.clone()).unwrap_or_default();
    assert!(
        paths.iter().any(|p| p.ends_with("feature-only.txt")),
        "the refusal has to name which file is at risk, or the caller cannot act on it: \
         {:?}",
        paths
    );
}

#[test]
fn force_discards_a_file_the_target_does_not_have() {
    let temp = repo_with_a_file_only_on_feature();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "feature-only.txt", "edited, never committed");

    ironvcs::commands::checkout::execute("main".to_string(), false, true).unwrap();

    assert!(
        !temp.path().join("feature-only.txt").exists(),
        "--force means discard, including for a deletion"
    );
}

#[test]
fn switching_branches_leaves_an_untracked_file_alone() {
    let temp = repo_with_a_file_only_on_feature();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Never added, so in no commit and in no index.
    create_file(temp.path(), "scratch.txt", "mine");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    assert!(
        temp.path().join("scratch.txt").exists(),
        "the removal deleted an untracked file. Only files the branch being left tracked \
         may be removed: an untracked file is in no commit, so nothing else holds it and \
         deleting it destroys work the repository has no record of."
    );
}
