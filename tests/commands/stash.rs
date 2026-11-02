/// Command tests for `lit stash`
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

/// A file in a subdirectory is stashed and comes back.
///
/// `collect_files_to_tree` only handled `path.is_file()` at the top level and
/// never recursed, so `stash push` reported "Saved working directory and index
/// state" having captured only the root of the working tree. Edits under any
/// subdirectory were neither stashed nor reverted: the tree was not clean, the
/// stash did not hold them, and anything that later overwrote those files took
/// work with it that `stash pop` could not return.
#[test]
fn a_nested_file_is_stashed_and_restored() {
    let temp = init_test_repo();
    create_commit(temp.path(), "root.txt", "committed", "Initial commit");

    let nested_dir = temp.path().join("src").join("deep");
    fs::create_dir_all(&nested_dir).unwrap();
    let nested = nested_dir.join("buried.txt");
    fs::write(&nested, "work that must survive a stash").unwrap();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push {
        message: Some("nested".to_string()),
    }))
    .expect("stash push");

    // Whatever `stash push` leaves behind, the content must be recoverable --
    // so overwrite it, proving the restore comes from the stash and not from
    // the file having been left alone.
    fs::write(&nested, "clobbered").unwrap();

    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Pop)).expect("stash pop");

    let restored = fs::read_to_string(&nested).unwrap_or_default();
    assert_eq!(
        restored, "work that must survive a stash",
        "a file in a subdirectory did not survive stash push + pop; it read {:?}. \
         The stash captured only the top level of the working tree while reporting \
         that it had saved the working directory.",
        restored
    );
}

#[test]
fn test_stash_push() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "initial", "Initial commit");

    // Create a modification to stash
    create_file(temp.path(), "test.txt", "modified content");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push {
        message: Some("WIP: test stash".to_string()),
    }));
    assert!(
        result.is_ok(),
        "Stash push should succeed: {:?}",
        result.err()
    );
}

#[test]
fn test_stash_push_default() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "initial", "Initial commit");
    create_file(temp.path(), "test.txt", "modified");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // None command defaults to push
    let result = ironvcs::commands::stash::execute(None);
    assert!(result.is_ok(), "Stash with no subcommand should push");
}

#[test]
fn test_stash_list_empty() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "initial", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::List));
    assert!(result.is_ok(), "Stash list should succeed on empty stash");
}

#[test]
fn test_stash_push_and_list() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "initial", "Initial commit");
    create_file(temp.path(), "test.txt", "modified");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Push a stash
    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push {
        message: Some("test stash entry".to_string()),
    }))
    .unwrap();

    // List should show the entry
    let result = ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::List));
    assert!(result.is_ok(), "Stash list should succeed");
}

#[test]
fn test_stash_push_and_pop() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "initial", "Initial commit");
    create_file(temp.path(), "test.txt", "modified for pop");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Push
    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push {
        message: Some("pop test".to_string()),
    }))
    .unwrap();

    // Pop
    let result = ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Pop));
    assert!(
        result.is_ok(),
        "Stash pop should succeed: {:?}",
        result.err()
    );
}

#[test]
fn test_stash_pop_empty_fails() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "initial", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Pop));
    assert!(result.is_err(), "Pop on empty stash should fail");
}

#[test]
fn test_stash_drop() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "initial", "Initial commit");
    create_file(temp.path(), "test.txt", "modified for drop");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Push
    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push {
        message: Some("drop test".to_string()),
    }))
    .unwrap();

    // Drop
    let result =
        ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Drop { index: None }));
    assert!(
        result.is_ok(),
        "Stash drop should succeed: {:?}",
        result.err()
    );
}

/// `stash push` says "Saved working directory and index state". It has to be
/// true of a file that HEAD does not have.
///
/// `stash.rs` had a private `restore_to_commit` that only ever *wrote* files,
/// so a newly added path stayed on disk after being stashed. Driven against
/// the old code: `sub/new.txt` was still present and `status` reported
/// `clean: false, untracked: ["sub/new.txt"]` immediately after a push that
/// claimed to have saved the working directory. The shared
/// `core::worktree::restore_to_commit` takes the previously tracked paths and
/// removes the ones the target tree lacks, which is the half that was missing.
#[test]
fn a_stash_push_removes_a_file_head_does_not_have() {
    let temp = init_test_repo();
    create_commit(temp.path(), "base.txt", "base", "c1");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::create_dir_all(temp.path().join("sub")).unwrap();
    fs::write(temp.path().join("sub").join("new.txt"), "fresh").unwrap();
    ironvcs::commands::add::execute(vec!["sub/new.txt".to_string()]).unwrap();

    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push { message: None }))
        .unwrap();

    assert!(
        !temp.path().join("sub").join("new.txt").exists(),
        "a path HEAD does not have must not survive the stash that saved it"
    );
    let status = ironvcs::commands::status::execute().unwrap();
    assert!(
        status.clean,
        "the working tree is not clean after a push that said it saved it: {:?}",
        status
    );

    // The other half: it has to come back.
    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Pop)).unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("sub").join("new.txt")).unwrap(),
        "fresh",
        "the stashed file must be restored by pop"
    );
}
