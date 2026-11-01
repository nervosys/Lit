//! One module for one defect class: commands that walked a tree only one
//! level deep.
//!
//! A `Tree` entry's `name` is a single path component, and a `"tree"` entry
//! names a subtree object that has to be read to reach the blobs under it.
//! `core::diff::collect_tree_files` has always recursed. Six commands wrote
//! their own non-recursive walk instead and keyed a map on `entry.name`, so
//! every file in a subdirectory was invisible to them.
//!
//! For `cherry-pick`, `revert` and `rebase` -- three byte-identical copies of
//! one `load_tree_files` -- the map fed the tree they wrote, so the new commit
//! was written *without* those files while the response reported success.
//! `rebase` is the worst of the three: rebasing a branch dropped every nested
//! file from every rebased commit, and said "Successfully rebased N
//! commit(s)".
//!
//! These tests assert against the committed tree rather than the working tree,
//! because the working tree is where the defect was invisible: the files were
//! still on disk, untouched, so nothing looked wrong until the branch was
//! checked out somewhere else.
//!
//! They are grouped by the defect rather than by the command on purpose. The
//! three copies were found by looking for the shape, and a reader who finds a
//! seventh copy should have one obvious place to add the test for it.

use std::fs;
use tempfile::TempDir;

fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

/// Write `content` to `rel`, creating any parent directory it needs.
fn write_nested(dir: &std::path::Path, rel: &str, content: &str) {
    let full = dir.join(rel);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, content).unwrap();
}

fn add_all_and_commit(msg: &str) -> String {
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute(msg.to_string(), None)
        .unwrap()
        .hash
}

/// Every path in the tree of the commit `HEAD` points at.
///
/// This is the question the defect got wrong, asked directly. Going through
/// `diff` or `status` would answer it too, but through a second walk that had
/// its own copy of the bug.
fn head_tree_paths(repo_root: &std::path::Path) -> Vec<String> {
    let store = ironvcs::storage::ObjectStore::new(repo_root);
    let head = ironvcs::core::read_head(repo_root).unwrap();
    let commit = match store
        .read(&ironvcs::core::ObjectHash::from_hex(head))
        .unwrap()
    {
        ironvcs::core::Object::Commit(c) => c,
        other => panic!("HEAD is not a commit: {:?}", other),
    };
    let mut paths: Vec<String> = ironvcs::core::diff::tree_files_by_path(&store, &commit.tree)
        .unwrap()
        .into_keys()
        .collect();
    paths.sort();
    paths
}

#[test]
fn a_rebased_commit_keeps_a_file_in_a_subdirectory() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "top.txt", "base");
    write_nested(temp.path(), "sub/deep.txt", "base");
    add_all_and_commit("base");

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    write_nested(temp.path(), "sub/deep.txt", "feature work");
    add_all_and_commit("feature changes a nested file");

    // Move main on, so the rebase has something to replay onto.
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    write_nested(temp.path(), "other.txt", "main");
    add_all_and_commit("main moves on");

    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    let resp =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert!(
        resp.rebased_commits > 0,
        "nothing was rebased, so this test is not exercising the replay: {:?}",
        resp
    );

    let paths = head_tree_paths(temp.path());
    assert!(
        paths.iter().any(|p| p == "sub/deep.txt"),
        "the rebased commit lost the nested file; its tree holds {:?}. A rebase that \
         reports success and drops files from history is the worst form of this defect, \
         because the file is still on disk and nothing looks wrong until the branch is \
         checked out elsewhere.",
        paths
    );
}

#[test]
fn a_cherry_picked_commit_keeps_a_file_in_a_subdirectory() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "top.txt", "base");
    write_nested(temp.path(), "sub/deep.txt", "base");
    add_all_and_commit("base");

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    write_nested(temp.path(), "sub/deep.txt", "feature work");
    let feature = add_all_and_commit("feature changes a nested file");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    ironvcs::commands::cherry_pick::execute(feature).unwrap();

    let paths = head_tree_paths(temp.path());
    assert!(
        paths.iter().any(|p| p == "sub/deep.txt"),
        "the cherry-picked commit lost the nested file; its tree holds {:?}",
        paths
    );
}

#[test]
fn a_reverted_commit_keeps_a_file_in_a_subdirectory() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "top.txt", "base");
    write_nested(temp.path(), "sub/deep.txt", "base");
    add_all_and_commit("base");

    write_nested(temp.path(), "top.txt", "changed");
    let changed = add_all_and_commit("change the top-level file");

    ironvcs::commands::revert::execute(changed).unwrap();

    // The revert undoes `top.txt`. It must not also drop `sub/deep.txt`, which
    // the commit being reverted never touched.
    let paths = head_tree_paths(temp.path());
    assert!(
        paths.iter().any(|p| p == "sub/deep.txt"),
        "the revert commit dropped a nested file the reverted commit never touched; \
         its tree holds {:?}",
        paths
    );
}

#[test]
fn the_shared_walk_reaches_a_blob_two_levels_down() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "top.txt", "one");
    write_nested(temp.path(), "a/mid.txt", "two");
    write_nested(temp.path(), "a/b/deep.txt", "three");
    add_all_and_commit("three levels");

    let paths = head_tree_paths(temp.path());
    for want in ["top.txt", "a/mid.txt", "a/b/deep.txt"] {
        assert!(
            paths.iter().any(|p| p == want),
            "the shared walk did not reach {}; it found {:?}",
            want,
            paths
        );
    }
}

// ── `reset`: the recovery command left `status` permanently broken ──────────
//
// Same defect, two more copies. `reset_index_to_tree` keyed the index on
// `entry.name`, so a subdirectory was recorded as a blob carrying the
// subtree's hash and `status` then called `fs::read` on a directory. This is
// the mechanism `checkout_commit`'s comment describes as already fixed -- in
// `checkout`, one file away from the code that still had it.

#[test]
fn a_plain_reset_leaves_status_working() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "top.txt", "one");
    write_nested(temp.path(), "sub/deep.txt", "one");
    let first = add_all_and_commit("one");
    write_nested(temp.path(), "top.txt", "two");
    add_all_and_commit("two");

    // The default mode. No flags. This is the form that broke `status`.
    ironvcs::commands::reset::execute(first, false, false).unwrap();

    let status = ironvcs::commands::status::execute();
    assert!(
        status.is_ok(),
        "`status` fails after a plain `reset`, so the reset corrupted the index it \
         rebuilt: {:?}",
        status.err()
    );
}

#[test]
fn reset_hard_restores_a_file_in_a_subdirectory() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "top.txt", "committed");
    write_nested(temp.path(), "sub/deep.txt", "committed");
    let base = add_all_and_commit("base");

    write_nested(temp.path(), "top.txt", "modified");
    write_nested(temp.path(), "sub/deep.txt", "modified");

    ironvcs::commands::reset::execute(base, false, true).unwrap();

    assert_eq!(
        fs::read_to_string(temp.path().join("top.txt")).unwrap(),
        "committed"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("sub/deep.txt")).unwrap(),
        "committed",
        "`reset --hard` reported HEAD was at the target and left the nested file \
         modified. The top-level file alongside it was restored, which is what made \
         this hard to see."
    );
}

#[test]
fn reset_hard_removes_a_file_the_target_commit_does_not_have() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "keep.txt", "keep");
    let base = add_all_and_commit("base");

    write_nested(
        temp.path(),
        "added/later.txt",
        "added after the target commit",
    );
    add_all_and_commit("add a file");

    ironvcs::commands::reset::execute(base, false, true).unwrap();

    assert!(
        !temp.path().join("added/later.txt").exists(),
        "`reset --hard` left a tracked file the target commit does not have. Its \
         documented purpose is to discard changes, and a file added after the target \
         is a change."
    );
    assert!(
        temp.path().join("keep.txt").exists(),
        "the removal reached a file the target commit does have"
    );
}

#[test]
fn reset_hard_leaves_an_untracked_file_alone() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "tracked.txt", "tracked");
    let base = add_all_and_commit("base");

    // Never added, so never in any commit and never in the index.
    write_nested(temp.path(), "scratch/notes.txt", "mine");

    ironvcs::commands::reset::execute(base, false, true).unwrap();

    assert!(
        temp.path().join("scratch/notes.txt").exists(),
        "the new removal deleted an untracked file. `reset --hard` discards changes to \
         tracked content; a file that was never committed is not a change to it, and \
         deleting it would make this command destroy work it has no record of."
    );
}

// ── `stash`: two defects cancelling inside one passing test ────────────────
//
// `a_nested_file_is_stashed_and_restored` passed throughout with both halves
// broken: push could not revert a nested file and pop could not restore one,
// so the content looked right at the end because nothing had happened to it in
// the middle. These two tests exist separately because a round-trip test
// proves the round trip and neither half -- and when the halves share a defect,
// it proves nothing at all.

#[test]
fn stash_push_reverts_a_file_in_a_subdirectory() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "top.txt", "committed");
    write_nested(temp.path(), "sub/deep.txt", "committed");
    add_all_and_commit("base");

    write_nested(temp.path(), "top.txt", "work in progress");
    write_nested(temp.path(), "sub/deep.txt", "work in progress");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();

    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push { message: None }))
        .unwrap();

    assert_eq!(
        fs::read_to_string(temp.path().join("sub/deep.txt")).unwrap(),
        "committed",
        "`stash push` reported \"Saved working directory and index state\" and left the \
         nested file at its modified content. This is the half that was invisible: a \
         later pop then restored the same content and the round trip looked correct."
    );
}

#[test]
fn stash_pop_restores_a_file_in_a_subdirectory_from_the_stash() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_nested(temp.path(), "sub/deep.txt", "committed");
    add_all_and_commit("base");

    write_nested(temp.path(), "sub/deep.txt", "work in progress");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Push { message: None }))
        .unwrap();

    // Overwrite with a sentinel before popping. Without this the assertion
    // below would also pass if the pop did nothing and the push had failed to
    // revert -- which is exactly how the original round-trip test passed.
    write_nested(temp.path(), "sub/deep.txt", "sentinel");

    ironvcs::commands::stash::execute(Some(ironvcs::StashCommands::Pop)).unwrap();

    assert_eq!(
        fs::read_to_string(temp.path().join("sub/deep.txt")).unwrap(),
        "work in progress",
        "`stash pop` did not restore the nested file from the stash"
    );
}
