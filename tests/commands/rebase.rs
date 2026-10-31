/// Command tests for `lit rebase`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use std::fs;
use tempfile::TempDir;

fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

fn create_file(dir: &std::path::Path, name: &str, content: &str) {
    fs::write(dir.join(name), content).unwrap();
}

fn add_and_commit(temp: &TempDir, filename: &str, content: &str, msg: &str) -> String {
    create_file(temp.path(), filename, content);
    ironvcs::commands::add::execute(vec![filename.to_string()]).unwrap();
    let resp = ironvcs::commands::commit::execute(msg.to_string(), None).unwrap();
    resp.hash
}

#[test]
fn test_rebase_non_interactive() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create base commit, then branch
    let _base_hash = add_and_commit(&temp, "base.txt", "base", "base commit");
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    // Add commit on main
    add_and_commit(&temp, "main-update.txt", "main work", "main commit");

    // Switch to feature and add commit
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(&temp, "feat.txt", "feature work", "feature commit");

    // Rebase feature onto main (non-interactive)
    let result = ironvcs::commands::rebase::execute(
        Some("main".to_string()),
        false, // not interactive
        None,  // no --onto
        false, // not abort
        false, // not continue
    );
    assert!(result.is_ok(), "Rebase should succeed: {:?}", result.err());
}

#[test]
fn test_rebase_abort_no_session() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let result = ironvcs::commands::rebase::execute(
        None, // no base: --abort must not need one
        false, None, true, // abort
        false,
    );
    assert!(result.is_err(), "Abort without active rebase should fail");
}

#[test]
fn test_rebase_continue_no_session() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let result = ironvcs::commands::rebase::execute(
        None, // no base: --continue must not need one
        false, None, false, true, // continue
    );
    assert!(
        result.is_err(),
        "Continue without active rebase should fail"
    );
}

/// A rebase that is not `--abort` or `--continue` still needs a base, and must
/// say so. Making `base` optional to let `--abort` work without one risks the
/// opposite defect: a missing base silently defaulting to something.
#[test]
fn a_rebase_without_a_base_is_refused_with_a_reason() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let err = ironvcs::commands::rebase::execute(None, false, None, false, false)
        .expect_err("a plain rebase with no base must be refused");
    let suggestions = err.suggestions();
    assert!(
        suggestions.iter().any(|s| s.contains("rebase <base>")),
        "the refusal has to name the form that works, or the caller learns nothing: {:?}",
        suggestions
    );
}
