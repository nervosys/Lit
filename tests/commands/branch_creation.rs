//! Every command that creates a branch must refuse to replace one.
//!
//! One module rather than a test in each command's file, because the guard
//! belongs to the mutation and not to any one command. Four commands end in a
//! `write_ref` to `heads/<name>`, which writes unconditionally, and only
//! `branch` looked first -- so `checkout -b`, `stack push` and
//! `workspace create` each moved an existing branch's tip to HEAD and left its
//! commits reachable only from the reflog.
//!
//! Keeping the four cases together is the point. Scattered across four files
//! they are four tests that happen to resemble each other; here, the next
//! command that creates a branch has an obvious place to be added, and the
//! absence of its case is visible.

use std::fs;
use tempfile::TempDir;

/// A repository with one commit on `main` and an existing branch `taken`
/// pointing at a *second* commit, so replacing it is detectable.
fn repo_with_taken_branch() -> (TempDir, String) {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_string_lossy().to_string()))
        .unwrap();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "one").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("one".to_string(), None).unwrap();

    // `taken` is created here, at the first commit.
    ironvcs::commands::branch::execute(Some("taken".to_string()), false, false).unwrap();
    let taken_tip = ironvcs::core::read_ref(temp.path(), "heads/taken").unwrap();

    // HEAD moves on, so a `write_ref` of HEAD over `taken` would change it.
    fs::write(temp.path().join("a.txt"), "two").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("two".to_string(), None).unwrap();

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    assert_ne!(
        taken_tip, head,
        "the fixture is useless unless HEAD has moved off the branch tip"
    );

    drop(_cwd);
    (temp, taken_tip)
}

fn tip_of_taken(repo: &std::path::Path) -> String {
    ironvcs::core::read_ref(repo, "heads/taken").unwrap()
}

#[test]
fn branch_refuses_to_replace_an_existing_branch() {
    let (temp, taken_tip) = repo_with_taken_branch();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::branch::execute(Some("taken".to_string()), false, false);
    assert!(result.is_err(), "branch replaced an existing branch");
    assert_eq!(tip_of_taken(temp.path()), taken_tip, "the tip moved anyway");
}

/// `checkout -b` is a branch creation, and it was the one that could replace a
/// branch while reporting a successful checkout of a new one.
#[test]
fn checkout_b_refuses_to_replace_an_existing_branch() {
    let (temp, taken_tip) = repo_with_taken_branch();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::checkout::execute("taken".to_string(), true, false);
    assert!(
        result.is_err(),
        "checkout -b replaced an existing branch and reported a new one"
    );
    assert_eq!(tip_of_taken(temp.path()), taken_tip, "the tip moved anyway");
}

#[test]
fn stack_push_refuses_to_replace_an_existing_branch() {
    let (temp, taken_tip) = repo_with_taken_branch();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::stack::execute_push("taken".to_string());
    assert!(result.is_err(), "stack push replaced an existing branch");
    assert_eq!(tip_of_taken(temp.path()), taken_tip, "the tip moved anyway");
}

/// The case `workspace create`'s own duplicate check could not see.
///
/// It checks `meta.branches` -- the virtual-branch list in `workspace.json` --
/// and never the ref on disk. `taken` here was made by `branch`, so it exists
/// as a ref and is absent from that list: the check passed and the `write_ref`
/// below it moved the branch. A guard that asks the wrong question reads as
/// though the case is handled, which is why this test names the distinction
/// rather than just asserting an error.
#[test]
fn workspace_create_refuses_a_name_taken_by_a_real_branch_it_does_not_track() {
    let (temp, taken_tip) = repo_with_taken_branch();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::workspace::execute_create("taken".to_string());
    assert!(
        result.is_err(),
        "workspace create replaced a branch its own metadata did not know about"
    );
    assert_eq!(tip_of_taken(temp.path()), taken_tip, "the tip moved anyway");
}

/// A fresh name still works through every one of them, so the guard has not
/// simply made branch creation impossible.
#[test]
fn a_name_that_is_free_is_still_accepted() {
    let (temp, _) = repo_with_taken_branch();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("free-one".to_string()), false, false)
        .expect("branch should still create a branch");
    ironvcs::commands::checkout::execute("free-two".to_string(), true, false)
        .expect("checkout -b should still create a branch");
    ironvcs::commands::stack::execute_push("free-three".to_string())
        .expect("stack push should still create a branch");
    ironvcs::commands::workspace::execute_create("free-four".to_string())
        .expect("workspace create should still create a branch");

    for name in ["free-one", "free-two", "free-three", "free-four"] {
        assert!(
            ironvcs::core::read_ref(temp.path(), &format!("heads/{}", name)).is_ok(),
            "{} was not created",
            name
        );
    }
}
