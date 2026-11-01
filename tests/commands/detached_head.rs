//! One module for one defect class: commands that wrote to the branch `main`
//! when HEAD was detached.
//!
//! Ten commands resolved the branch to write with
//! `get_current_branch(..).unwrap_or_else(|_| "main".to_string())` and then
//! wrote `heads/{branch}`. `get_current_branch` fails *precisely* when HEAD is
//! detached, so the fallback was never a neutral default -- it named a
//! specific, real, usually-important branch that the caller was not on.
//!
//! Driven before the fix, `ironvcs commit` on a detached HEAD reported success
//! and moved `main` to the new commit, leaving `main`'s previous tip
//! unreachable from any ref, and leaving HEAD where it was so the new commit
//! was not reachable from HEAD either.
//!
//! `reset::move_head` had the correct logic -- the branch if on one, detached
//! HEAD otherwise -- private, since before most of those sites were written. It
//! is now `core::refs::advance_current_ref` and all of them call it.
//!
//! Before this module, `amend`, `reword`, `squash` and `uncommit` had no tests
//! at all.
//!
//! Every test asserts two things, because either alone is satisfiable by a
//! command that does nothing: that `main` did **not** move, and that HEAD
//! **did**. A command that refused outright would pass the first and fail the
//! second.

use tempfile::TempDir;

fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

fn write_and_commit(dir: &std::path::Path, name: &str, content: &str, msg: &str) -> String {
    std::fs::write(dir.join(name), content).unwrap();
    ironvcs::commands::add::execute(vec![name.to_string()]).unwrap();
    ironvcs::commands::commit::execute(msg.to_string(), None)
        .unwrap()
        .hash
}

fn main_tip(repo_root: &std::path::Path) -> String {
    ironvcs::core::read_ref(repo_root, "heads/main").unwrap()
}

fn head(repo_root: &std::path::Path) -> String {
    ironvcs::core::read_head(repo_root).unwrap()
}

/// Four commits on `main`, then HEAD detached onto the third.
///
/// Three properties, each needed by a different test:
///
/// - `main` is ahead of the detach point, so a command that writes to `main`
///   both moves a branch the caller is not on *and* orphans the commit beyond
///   it. Asserting the tip is unchanged catches both at once.
/// - the detach point has a parent, so `uncommit` has somewhere to move back
///   to. Detaching onto the root commit would make `uncommit` fail for a
///   reason unrelated to this defect, and the test would look fine while
///   proving nothing.
/// - there are two commits at and behind the detach point, so `squash 2` is
///   legal there.
struct Detached {
    temp: TempDir,
    detach_point: String,
    main_before: String,
}

fn detached_repo() -> Detached {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_and_commit(temp.path(), "f.txt", "one\n", "one");
    write_and_commit(temp.path(), "f.txt", "two\n", "two");
    let detach_point = write_and_commit(temp.path(), "f.txt", "three\n", "three");
    write_and_commit(temp.path(), "f.txt", "four\n", "four");

    let main_before = main_tip(temp.path());
    assert_ne!(
        detach_point, main_before,
        "the fixture needs main ahead of the detach point, or nothing is detectable"
    );

    ironvcs::core::set_head_detached(temp.path(), &detach_point).unwrap();
    assert_eq!(
        head(temp.path()),
        detach_point,
        "the fixture must start detached"
    );

    Detached {
        temp,
        detach_point,
        main_before,
    }
}

/// `main` did not move, and HEAD did.
fn assert_moved_head_not_main(d: &Detached, what: &str) {
    assert_eq!(
        main_tip(d.temp.path()),
        d.main_before,
        "`{}` on a detached HEAD moved `main`, a branch the caller was not on. Its \
         previous tip is now unreachable from any ref.",
        what
    );
    assert_ne!(
        head(d.temp.path()),
        d.detach_point,
        "`{}` left HEAD where it was, so whatever it created is not reachable from \
         HEAD. Not moving `main` is only half of correct.",
        what
    );
}

#[test]
fn commit_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    std::fs::write(d.temp.path().join("f.txt"), "five\n").unwrap();
    ironvcs::commands::add::execute(vec!["f.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("made while detached".to_string(), None).unwrap();

    assert_moved_head_not_main(&d, "commit");
}

#[test]
fn amend_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    ironvcs::commands::amend::execute(Some("amended while detached".to_string()), None).unwrap();

    assert_moved_head_not_main(&d, "amend");
}

#[test]
fn reword_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    ironvcs::commands::reword::execute("reworded while detached".to_string(), None).unwrap();

    assert_moved_head_not_main(&d, "reword");
}

#[test]
fn snapshot_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    std::fs::write(d.temp.path().join("f.txt"), "snap\n").unwrap();
    ironvcs::commands::add::execute(vec!["f.txt".to_string()]).unwrap();
    ironvcs::commands::snapshot::execute("snapshot while detached".to_string(), None, None)
        .unwrap();

    assert_moved_head_not_main(&d, "snapshot");
}

#[test]
fn squash_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    ironvcs::commands::squash::execute(2, Some("squashed while detached".to_string())).unwrap();

    assert_moved_head_not_main(&d, "squash");
}

#[test]
fn uncommit_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    ironvcs::commands::uncommit::execute(false).unwrap();

    assert_moved_head_not_main(&d, "uncommit");
}

#[test]
fn revert_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    let target = d.detach_point.clone();
    ironvcs::commands::revert::execute(target).unwrap();

    assert_moved_head_not_main(&d, "revert");
}

#[test]
fn cherry_pick_on_a_detached_head_does_not_move_main() {
    let d = detached_repo();
    let _cwd = super::test_helpers::CwdGuard::new(d.temp.path());

    // Pick the commit `main` is on, which the detach point does not have.
    let target = d.main_before.clone();
    ironvcs::commands::cherry_pick::execute(target).unwrap();

    assert_moved_head_not_main(&d, "cherry-pick");
}

#[test]
fn a_fast_forward_merge_on_a_detached_head_does_not_move_main() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let base = write_and_commit(temp.path(), "f.txt", "one\n", "one");
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    write_and_commit(temp.path(), "g.txt", "feature\n", "feature work");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    let main_before = main_tip(temp.path());
    assert_eq!(main_before, base, "main should still be at the base commit");
    ironvcs::core::set_head_detached(temp.path(), &base).unwrap();

    ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();

    assert_eq!(
        main_tip(temp.path()),
        main_before,
        "a fast-forward merge on a detached HEAD moved `main`"
    );
    assert_ne!(
        head(temp.path()),
        base,
        "the fast-forward did not move HEAD"
    );
}

/// The branch case still works.
///
/// Every test above asserts a negative -- `main` did not move -- and a command
/// that stopped writing refs altogether would pass all of them. This pins the
/// positive.
#[test]
fn committing_on_a_branch_still_moves_that_branch() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let first = write_and_commit(temp.path(), "f.txt", "one\n", "one");
    let second = write_and_commit(temp.path(), "f.txt", "two\n", "two");

    assert_ne!(first, second);
    assert_eq!(
        main_tip(temp.path()),
        second,
        "a commit on a branch must move that branch"
    );
    assert_eq!(
        head(temp.path()),
        second,
        "and HEAD must resolve to it through the branch"
    );
}

// ── `cherry-pick` and `revert` write the working tree they committed ───────
//
// Both wrote a tree, a commit and a ref and then stopped, so the working tree
// and index held the old content while HEAD held the new commit: `status`
// showed every affected file staged in the opposite direction, and committing
// again would have undone the operation. The response said `files_changed: N`
// for files that had not changed anywhere a caller could see.
//
// `test_cherry_pick_commit` has always asserted the picked file is on disk
// afterwards, and passed only because `checkout` used to leave the other
// branch's files behind -- the file it found was one an earlier checkout had
// failed to remove, not one cherry-pick wrote. Fixing `checkout` turned that
// test red, which is how this surfaced.

#[test]
fn a_cherry_pick_leaves_the_repository_clean() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_and_commit(temp.path(), "common.txt", "base\n", "base");
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    let feature = write_and_commit(temp.path(), "feature.txt", "feature\n", "add feature.txt");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    ironvcs::commands::cherry_pick::execute(feature).unwrap();

    assert_eq!(
        std::fs::read_to_string(temp.path().join("feature.txt")).unwrap(),
        "feature\n",
        "the picked file is not on disk, so the cherry-pick exists only in the commit"
    );
    let status = ironvcs::commands::status::execute().unwrap();
    assert!(
        status.clean,
        "the working tree disagrees with the commit the cherry-pick just made: staged \
         {:?}, modified {:?}. Committing again from here would undo the pick.",
        status.staged, status.modified
    );
}

#[test]
fn a_revert_leaves_the_repository_clean() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    write_and_commit(temp.path(), "f.txt", "original\n", "base");
    let changed = write_and_commit(temp.path(), "f.txt", "changed\n", "change it");

    ironvcs::commands::revert::execute(changed).unwrap();

    assert_eq!(
        std::fs::read_to_string(temp.path().join("f.txt")).unwrap(),
        "original\n",
        "the revert did not put the restored content on disk"
    );
    let status = ironvcs::commands::status::execute().unwrap();
    assert!(
        status.clean,
        "the working tree disagrees with the revert commit: staged {:?}, modified {:?}",
        status.staged, status.modified
    );
}
