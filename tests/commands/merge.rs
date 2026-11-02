/// Command tests for `lit merge`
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
fn test_merge_fast_forward() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create a branch and add a commit on it
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(
        temp.path(),
        "feature.txt",
        "feature content",
        "Feature commit",
    );

    // Switch back to main and merge feature (should fast-forward)
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    let result = ironvcs::commands::merge::execute("feature".to_string(), None);
    assert!(result.is_ok(), "Merge should succeed: {:?}", result.err());
    let resp = result.unwrap();
    assert!(resp.merged, "Merge should be marked as merged");
    assert!(resp.fast_forward, "Should be a fast-forward merge");
    assert!(!resp.has_conflicts, "Should have no conflicts");
}

#[test]
fn a_fast_forward_merge_puts_the_merged_file_on_disk() {
    let temp = init_test_repo();
    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "feature.txt", "feature content", "Feature");
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    // The checkout off the branch removes it, which is the state a merge
    // starts from and the reason the file's presence afterwards is the merge's
    // doing and not a leftover.
    assert!(
        !temp.path().join("feature.txt").is_file(),
        "the branch switch should have removed feature.txt before the merge"
    );

    ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();

    assert_eq!(
        std::fs::read_to_string(temp.path().join("feature.txt")).unwrap(),
        "feature content",
        "a fast-forward merge must write the merged branch's files"
    );

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("feature.txt"),
        "the index must name the merged file, or the next commit drops it"
    );
}

#[test]
fn a_commit_after_a_fast_forward_merge_keeps_the_merged_file() {
    let temp = init_test_repo();
    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "feature.txt", "feature content", "Feature");
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();

    // This is the loss, and it is one step removed from the merge: the merge
    // left the index holding the pre-merge content, so the tree built from it
    // here had no feature.txt in it and history forgot the branch.
    create_commit(temp.path(), "test.txt", "changed", "Work after the merge");

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert!(
        paths.contains(&"feature.txt".to_string()),
        "the commit after a merge must still contain the merged file, got {:?}",
        paths
    );
}

#[test]
fn a_true_merge_puts_both_sides_on_disk() {
    let temp = init_test_repo();
    create_commit(temp.path(), "base.txt", "base", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "theirs.txt", "theirs", "Their side");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    create_commit(temp.path(), "ours.txt", "ours", "Our side");

    // Divergent now, so this cannot fast-forward and has to build a tree.
    let resp = ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();
    assert!(resp.merged, "the merge should have been made");
    assert!(!resp.fast_forward, "divergent branches cannot fast-forward");

    assert_eq!(
        std::fs::read_to_string(temp.path().join("theirs.txt")).unwrap(),
        "theirs",
        "the merged branch's file must be on disk"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("ours.txt")).unwrap(),
        "ours",
        "our own file must survive the merge"
    );

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    assert_eq!(
        super::test_helpers::paths_in_commit(temp.path(), &head),
        vec![
            "base.txt".to_string(),
            "ours.txt".to_string(),
            "theirs.txt".to_string()
        ],
        "the merge commit must hold both sides"
    );
}

/// A repository where `main` and `feature` conflict on one file, and `feature`
/// also carries a file `main` has never seen.
///
/// That second file is the point. It is the one a conflicted merge used to
/// lose: `merge` recorded it in `conflicts.json` as `added` and then staged
/// nothing, so `resolve --finish` built its tree from an index that had never
/// heard of it.
fn conflicting_repo() -> TempDir {
    let temp = init_test_repo();

    create_commit(temp.path(), "shared.txt", "base", "base");
    create_commit(temp.path(), "conflicted.txt", "orig", "add conflicted");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "conflicted.txt", "theirs", "their change");
    create_commit(
        temp.path(),
        "theirs_only.txt",
        "theirs-only",
        "their new file",
    );

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    create_commit(temp.path(), "conflicted.txt", "ours", "our change");

    temp
}

#[test]
fn a_conflicted_merge_writes_a_conflict_list_that_can_be_read_back() {
    let temp = conflicting_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let resp = ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();
    assert!(resp.has_conflicts, "these branches conflict");

    // `conflicts` carried `skip_serializing_if` and no `default`, so every
    // clean or added entry was written without the field and serde refused to
    // read the file back. `resolve` deserializes it before dispatching any
    // subcommand, so the whole command was unreachable -- and a second `merge`
    // is refused while the state exists, which left the repository stuck.
    let path = ironvcs::core::layout::metadata_dir(temp.path())
        .join("merge")
        .join("conflicts.json");
    let data = std::fs::read_to_string(&path).unwrap();
    let parsed: Result<Vec<ironvcs::core::merge::FileMergeResult>, _> = serde_json::from_str(&data);
    assert!(
        parsed.is_ok(),
        "merge must write a conflict list it can read back: {:?}",
        parsed.err()
    );

    let entries = parsed.unwrap();
    assert!(
        entries.iter().any(|e| e.path == "theirs_only.txt"),
        "the incoming-only file should be listed, got {:?}",
        entries.iter().map(|e| &e.path).collect::<Vec<_>>()
    );
}

#[test]
fn finishing_a_conflicted_merge_keeps_the_file_only_the_other_branch_had() {
    let temp = conflicting_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();

    // Staged by the merge, so it survives into the merge commit.
    assert_eq!(
        std::fs::read_to_string(temp.path().join("theirs_only.txt")).unwrap(),
        "theirs-only",
        "a non-conflicting incoming file should be on disk while conflicts are settled"
    );

    ironvcs::commands::resolve::execute(None, Some("ours".to_string()), true, false).unwrap();
    let done = ironvcs::commands::resolve::execute(None, None, false, true).unwrap();
    assert!(done.merge_complete, "the merge should have been finished");

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert_eq!(
        paths,
        vec![
            "conflicted.txt".to_string(),
            "shared.txt".to_string(),
            "theirs_only.txt".to_string()
        ],
        "the merge commit must hold every path from both sides"
    );

    // `--strategy=ours` was asked for, so the conflicted file keeps our side.
    assert_eq!(
        std::fs::read_to_string(temp.path().join("conflicted.txt")).unwrap(),
        "ours"
    );
}

#[test]
fn test_merge_already_up_to_date() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Merge current branch into itself
    let result = ironvcs::commands::merge::execute("main".to_string(), None);
    assert!(
        result.is_ok(),
        "Self-merge should succeed: {:?}",
        result.err()
    );
    let resp = result.unwrap();
    assert!(resp.message.contains("up to date"));
}

#[test]
fn test_merge_with_nonexistent_branch() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::merge::execute("nonexistent".to_string(), None);
    assert!(result.is_err(), "Merge with nonexistent branch should fail");
}
