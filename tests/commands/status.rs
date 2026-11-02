/// Command tests for `lit status`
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
fn status_reports_a_path_head_has_that_the_index_does_not() {
    let temp = init_test_repo();

    create_commit(temp.path(), "a.txt", "a", "c1");
    let c1 = ironvcs::core::read_head(temp.path()).unwrap();
    create_commit(temp.path(), "b.txt", "b", "c2");
    let c2 = ironvcs::core::read_head(temp.path()).unwrap();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Land on c1 with a matching index and tree, then move HEAD forward
    // without the index following. Both are ordinary commands.
    ironvcs::commands::reset::execute(c1.clone(), false, true).unwrap();
    ironvcs::commands::reset::execute(c2.clone(), true, false).unwrap();

    // HEAD now names a commit holding b.txt, and b.txt is in neither the
    // index nor the working tree. `status` used to answer `clean: true` here,
    // because the index-versus-HEAD comparison only walked the index side, and
    // the next commit would then drop b.txt from history.
    let resp = ironvcs::commands::status::execute().unwrap();
    assert_eq!(
        resp.staged_deletions,
        vec!["b.txt".to_string()],
        "a path HEAD has and the index lacks must be reported"
    );
    assert!(
        !resp.clean,
        "a repository whose HEAD and index disagree is not clean"
    );
}

#[test]
fn status_is_clean_when_head_and_the_index_agree() {
    let temp = init_test_repo();
    create_commit(temp.path(), "a.txt", "a", "c1");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // The guard against the obvious way to get the above wrong: reporting a
    // deletion for every path in HEAD.
    let resp = ironvcs::commands::status::execute().unwrap();
    assert!(
        resp.staged_deletions.is_empty(),
        "nothing is missing from the index, got {:?}",
        resp.staged_deletions
    );
    assert!(resp.clean, "a freshly committed repository is clean");
}

#[test]
fn test_status_clean_working_tree() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::status::execute();
    assert!(result.is_ok(), "Status should succeed");
}

#[test]
fn test_status_with_untracked_files() {
    let temp = init_test_repo();

    // Create a file without adding it
    create_file(temp.path(), "untracked.txt", "untracked content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::status::execute();
    assert!(result.is_ok(), "Status with untracked files should succeed");
}

#[test]
fn test_status_with_staged_files() {
    let temp = init_test_repo();

    create_file(temp.path(), "staged.txt", "staged content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add file to staging
    ironvcs::commands::add::execute(vec!["staged.txt".to_string()]).unwrap();

    let result = ironvcs::commands::status::execute();
    assert!(result.is_ok(), "Status with staged files should succeed");
}

#[test]
fn test_status_with_modified_files() {
    let temp = init_test_repo();

    create_commit(
        temp.path(),
        "file.txt",
        "original content",
        "Initial commit",
    );

    // Modify the file
    create_file(temp.path(), "file.txt", "modified content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::status::execute();
    assert!(result.is_ok(), "Status with modified files should succeed");
}

#[test]
fn test_status_shows_current_branch() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Status should show we're on main branch
    let result = ironvcs::commands::status::execute();
    assert!(result.is_ok(), "Status should succeed");
}

#[test]
fn test_status_empty_repository() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::status::execute();
    assert!(result.is_ok(), "Status on empty repository should succeed");
}

#[test]
fn test_status_with_multiple_untracked() {
    let temp = init_test_repo();

    create_file(temp.path(), "file1.txt", "content1");
    create_file(temp.path(), "file2.txt", "content2");
    create_file(temp.path(), "file3.txt", "content3");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::status::execute();
    assert!(
        result.is_ok(),
        "Status with multiple untracked files should succeed"
    );
}

#[test]
fn test_status_with_subdirectory() {
    let temp = init_test_repo();

    fs::create_dir(temp.path().join("subdir")).unwrap();
    create_file(&temp.path().join("subdir"), "nested.txt", "nested content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::status::execute();
    assert!(result.is_ok(), "Status with subdirectory should succeed");
}

#[test]
fn test_status_ignores_lit_directory() {
    let temp = init_test_repo();

    // Create files inside both metadata directory names. `.ironvcs` is what init
    // creates; `.lit` is a legacy name that status must also skip.
    create_file(
        &temp.path().join(".ironvcs"),
        "internal.txt",
        "internal content",
    );
    fs::create_dir_all(temp.path().join(".lit")).unwrap();
    create_file(
        &temp.path().join(".lit"),
        "internal.txt",
        "legacy internal content",
    );

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::status::execute();
    assert!(
        result.is_ok(),
        "Status should ignore .ironvcs and .lit directories"
    );
}

/// A committed, untouched repository must report `clean: true`.
///
/// It never did. `staged` was every entry in the index, and `commit` does not
/// clear the index, so there was no sequence of commands that produced a clean
/// status in a repository with any content in it. `clean` was a field every
/// consumer could read and it was always wrong, which is worse than a missing
/// field: a caller deciding whether it was safe to switch branches got "no"
/// forever.
///
/// The whole lifecycle is asserted in one test on purpose. Each state is only
/// meaningful next to the others — a fix that reported clean unconditionally
/// would pass a test that checked step 2 alone.
#[test]
fn the_staged_set_tracks_head_across_the_whole_lifecycle() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // 1. A fresh file is untracked, and nothing is staged.
    create_file(temp.path(), "a.txt", "one");
    let s = ironvcs::commands::status::execute().unwrap();
    assert_eq!(s.untracked, vec!["a.txt".to_string()]);
    assert!(s.staged.is_empty(), "nothing added yet: {:?}", s.staged);
    assert!(!s.clean);

    // 2. Added but not committed: staged, because HEAD has no such path.
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let s = ironvcs::commands::status::execute().unwrap();
    assert_eq!(s.staged, vec!["a.txt".to_string()]);
    assert!(s.untracked.is_empty());
    assert!(!s.clean);

    // 3. Committed and untouched: clean. This is the assertion that failed
    //    before the fix, and it failed for every repository.
    ironvcs::commands::commit::execute("one".to_string(), None).unwrap();
    let s = ironvcs::commands::status::execute().unwrap();
    assert!(
        s.staged.is_empty(),
        "a committed file is not a staged change: {:?}",
        s.staged
    );
    assert!(s.modified.is_empty());
    assert!(s.untracked.is_empty());
    assert!(s.clean, "a committed, untouched repository must be clean");

    // 4. Edited in the working tree but not re-added: modified, not staged.
    //    These are different questions and conflating them was the bug.
    create_file(temp.path(), "a.txt", "one changed");
    let s = ironvcs::commands::status::execute().unwrap();
    assert_eq!(s.modified, vec!["a.txt".to_string()]);
    assert!(
        s.staged.is_empty(),
        "an unstaged edit is not staged: {:?}",
        s.staged
    );
    assert!(!s.clean);

    // 5. Re-added: now it differs from HEAD, so it is staged again.
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let s = ironvcs::commands::status::execute().unwrap();
    assert_eq!(s.staged, vec!["a.txt".to_string()]);
    assert!(!s.clean);

    // 6. Committing the change returns to clean.
    ironvcs::commands::commit::execute("two".to_string(), None).unwrap();
    let s = ironvcs::commands::status::execute().unwrap();
    assert!(s.clean, "clean again after the second commit: {:?}", s);
}

/// A checkout rebuilds the index from the tree, which is correct. Status must
/// then report clean rather than reporting every file as staged.
///
/// This is the shape that made the bug visible to an external integration:
/// check out a commit, then a branch at it, and the tree looks dirty with
/// nothing changed by hand.
#[test]
fn status_is_clean_after_a_checkout() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "a.txt", "one");
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let commit = ironvcs::commands::commit::execute("one".to_string(), None).unwrap();

    ironvcs::commands::checkout::execute(commit.hash.clone(), false, false).unwrap();
    let s = ironvcs::commands::status::execute().unwrap();
    assert!(s.clean, "clean after a detached checkout: {:?}", s);

    ironvcs::commands::checkout::execute("feature".to_string(), true, false).unwrap();
    let s = ironvcs::commands::status::execute().unwrap();
    assert!(s.clean, "clean after creating a branch here: {:?}", s);
}
