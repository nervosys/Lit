/// Command tests for `ironvcs undo`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test
/// interference.
///
/// `undo` existed for a long time and did nothing: `record_operation` had no
/// caller, so `undo list` was empty in every repository however much work had
/// been done in it, and `undo revert` always failed. These tests cover the
/// recording half that was missing, and -- more importantly -- the three
/// refusals that make an incomplete log safe to act on. The branch check in
/// particular was added after the first implementation moved the wrong branch
/// in a test run.
use std::fs;
use tempfile::TempDir;

fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

fn add_and_commit(temp: &TempDir, filename: &str, content: &str, msg: &str) -> String {
    fs::write(temp.path().join(filename), content).unwrap();
    ironvcs::commands::add::execute(vec![filename.to_string()]).unwrap();
    ironvcs::commands::commit::execute(msg.to_string(), None)
        .unwrap()
        .hash
}

fn head() -> String {
    let root = ironvcs::core::find_repo_root().unwrap();
    ironvcs::core::read_head(&root).unwrap()
}

#[test]
fn a_commit_is_recorded_and_can_be_undone() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "one", "first");
    let after_first = head();
    add_and_commit(&temp, "f.txt", "two", "second");

    let listed = ironvcs::commands::undo::execute_list(10).unwrap();
    let entries = listed.entries.expect("list must return entries");
    assert_eq!(
        entries.len(),
        2,
        "both commits must be recorded; an empty log is the defect this covers"
    );

    let undone = ironvcs::commands::undo::execute_undo(None).unwrap();
    assert_eq!(
        head(),
        after_first,
        "undo must move the branch back to where it was before the second commit"
    );
    assert!(
        undone
            .message
            .contains("working tree and index were not touched"),
        "the response has to say what it did not do, or a caller assumes a full restore: {}",
        undone.message
    );
}

#[test]
fn the_first_commit_cannot_be_undone() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "one", "only");
    let before = head();

    let err = ironvcs::commands::undo::execute_undo(None)
        .expect_err("there is no commit for the branch to point at");
    assert!(
        err.suggestions()
            .iter()
            .any(|s| s.contains("first commit on the branch")),
        "the refusal must explain itself: {:?}",
        err.suggestions()
    );
    assert_eq!(head(), before, "a refused undo must change nothing");
}

/// An entry belongs to the branch it moved.
///
/// The first version of this checked only that HEAD matched the commit the
/// entry recorded. A fast-forward leaves two branches on the same commit, so
/// an entry recorded on `main` matched while `side` was checked out, and
/// `undo` moved `side` -- a branch that entry had never touched. It was
/// harmless in that run only because the two branches had reached the commit
/// by the same route.
#[test]
fn an_entry_is_not_replayed_against_another_branch() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "a", "base");
    ironvcs::commands::branch::execute(Some("side".to_string()), false, false).unwrap();
    add_and_commit(&temp, "g.txt", "b", "on main");

    // Fast-forward `side` to exactly where the `main` entry left HEAD, so the
    // commit hash matches and only the branch name distinguishes them.
    ironvcs::commands::checkout::execute("side".to_string(), false, false).unwrap();
    ironvcs::commands::merge::execute("main".to_string(), None).unwrap();
    let side_before = head();

    let err = ironvcs::commands::undo::execute_undo(None)
        .expect_err("an entry recorded on main must not be replayed on side");
    assert!(
        err.suggestions()
            .iter()
            .any(|s| s.contains("belongs to the branch it moved")),
        "the refusal must name the reason: {:?}",
        err.suggestions()
    );
    assert_eq!(head(), side_before, "a refused undo must change nothing");

    // And it still works on the branch it was recorded for.
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    ironvcs::commands::undo::execute_undo(None)
        .expect("on its own branch the same entry must apply");
}

/// If something unrecorded moved the branch, undoing would discard it.
#[test]
fn an_unrecorded_move_blocks_the_undo() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "a", "base");
    ironvcs::commands::branch::execute(Some("side".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("side".to_string(), false, false).unwrap();
    add_and_commit(&temp, "g.txt", "b", "on side");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    add_and_commit(&temp, "h.txt", "c", "on main");

    // A merge commit moves `main` and records no undo entry.
    ironvcs::commands::merge::execute("side".to_string(), None).unwrap();
    let after_merge = head();

    let err = ironvcs::commands::undo::execute_undo(None)
        .expect_err("HEAD is no longer where the entry left it");
    assert!(
        err.suggestions()
            .iter()
            .any(|s| s.contains("does not record an undo entry")),
        "the refusal must say why: {:?}",
        err.suggestions()
    );
    assert_eq!(
        head(),
        after_merge,
        "the merge must survive a refused undo -- discarding it is the harm being prevented"
    );
}

#[test]
fn a_reset_is_recorded_too() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "one", "first");
    add_and_commit(&temp, "f.txt", "two", "second");
    let before_reset = head();

    let first = {
        let listed = ironvcs::commands::undo::execute_list(10).unwrap();
        let entries = listed.entries.unwrap();
        entries
            .iter()
            .find(|e| e.description.contains("first"))
            .expect("the first commit is in the log")
            .after_snapshot
            .clone()
    };

    ironvcs::commands::reset::execute(first.clone(), false, true).unwrap();
    assert_eq!(head(), first, "the reset must have moved the branch");

    ironvcs::commands::undo::execute_undo(None).expect("the reset must be undoable");
    assert_eq!(
        head(),
        before_reset,
        "undoing the reset must return the branch to where it was"
    );
}
