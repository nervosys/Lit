//! `absorb` must refuse rather than report work it did not do.
//!
//! The command had no tests at all before this file -- not a weak test, zero --
//! which is how a function whose two branches were byte-identical came to
//! report "Absorbed N file(s)" while writing no tree, no commit and no ref. A
//! test asserting that the target commit changed would have failed on its
//! first run.

use std::fs;
use tempfile::TempDir;

fn repo_with_a_modified_file() -> TempDir {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_string_lossy().to_string()))
        .unwrap();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "committed").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("init".to_string(), None).unwrap();

    // Uncommitted, so there is something for `absorb` to claim it absorbed.
    fs::write(temp.path().join("a.txt"), "MODIFIED").unwrap();

    drop(_cwd);
    temp
}

/// The refusal is reported as permanent, not as a failure that might not recur.
///
/// `NOT_IMPLEMENTED` rather than `GENERAL_ERROR` is the whole point for an
/// agentic caller: the first says the feature does not exist and no retry will
/// change that, and the second invites the retry.
#[test]
fn absorb_refuses_and_says_the_refusal_is_permanent() {
    let temp = repo_with_a_modified_file();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let err = ironvcs::commands::absorb::execute(None, false)
        .expect_err("absorb reported success for work it does not do");

    assert_eq!(
        err.error_code(),
        "NOT_IMPLEMENTED",
        "a permanently unimplemented command reported a code that invites a retry: {}",
        err.error_code()
    );
    assert!(
        !err.code().recoverable(),
        "absorb's refusal claims the caller can fix it and carry on"
    );
}

/// `--dry-run` gets the same answer.
///
/// It is not the honest half of the command: the targeting was a guess too --
/// the tree was bound and discarded, and the loop broke on its first pass, so
/// every file was attributed to the newest commit rather than the one that
/// last touched it.
#[test]
fn a_dry_run_is_refused_the_same_way() {
    let temp = repo_with_a_modified_file();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let err = ironvcs::commands::absorb::execute(None, true)
        .expect_err("a dry run presented a guessed plan as a plan");
    assert_eq!(err.error_code(), "NOT_IMPLEMENTED");
}

/// The refusal still names the files it would have needed to absorb.
///
/// A refusal that says only "not implemented" leaves the caller to work out
/// what to do with the changes; naming them is what makes "commit or stash
/// them instead" actionable.
#[test]
fn the_refusal_names_the_modified_files() {
    let temp = repo_with_a_modified_file();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let err = ironvcs::commands::absorb::execute(None, false).unwrap_err();
    let details = err.details().expect("no details on the refusal");
    assert!(
        details.paths.iter().any(|p| p == "a.txt"),
        "the modified file was not named: {:?}",
        details.paths
    );
}
