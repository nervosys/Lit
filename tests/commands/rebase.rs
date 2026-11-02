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

/// Build `count` commits on the current branch, each adding one file.
fn shared_history(temp: &TempDir, count: usize) {
    for i in 1..=count {
        add_and_commit(
            temp,
            &format!("shared{i}.txt"),
            &format!("s{i}"),
            &format!("shared{i}"),
        );
    }
}

/// Put `feature` one commit ahead of the fork, and `main` one ahead too.
fn diverge(temp: &TempDir) {
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(temp, "feat.txt", "f", "feature work");
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    add_and_commit(temp, "main.txt", "m", "main work");
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
}

#[test]
fn a_rebase_replays_only_the_commits_unique_to_the_branch() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 3);
    diverge(&temp);

    let resp =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();

    // One commit is unique to `feature`. The stop condition used to be the
    // upstream *tip*, which is not an ancestor of a diverged branch, so the
    // walk ran to the root and replayed all four -- duplicating every shared
    // commit under a new hash and reporting the duplication as the work done.
    assert_eq!(
        resp.rebased_commits, 1,
        "only the branch's own commit should be replayed"
    );

    let log = ironvcs::commands::log::execute(20, false).unwrap();
    let messages: Vec<&str> = log.commits.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(
        messages,
        vec!["feature work", "main work", "shared3", "shared2", "shared1"],
        "history must be linear with nothing duplicated"
    );
}

#[test]
fn a_rebase_puts_the_new_base_content_on_disk() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 1);
    diverge(&temp);

    assert!(
        !temp.path().join("main.txt").is_file(),
        "main.txt belongs to the upstream and should not be here before the rebase"
    );

    ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(temp.path().join("main.txt")).unwrap(),
        "m",
        "the rebase must write the new base's content"
    );

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("main.txt"),
        "the index must name it, or the next commit drops it"
    );
}

#[test]
fn a_commit_after_a_rebase_keeps_the_new_base_content() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 1);
    diverge(&temp);

    ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
        .unwrap();

    // The loss was here rather than in the rebase itself: a stale index meant
    // the next tree was built without the rebased-onto content.
    add_and_commit(&temp, "after.txt", "a", "work after the rebase");

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert!(
        paths.contains(&"main.txt".to_string()),
        "the commit after a rebase must still hold the new base's files, got {paths:?}"
    );
}

#[test]
fn a_branch_behind_its_upstream_has_nothing_to_rebase() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 1);
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    add_and_commit(&temp, "ahead.txt", "x", "main moves on");
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();

    // `feature` has no commits of its own, so there is nothing to replay. With
    // the old stop condition the walk ran past the fork to the root and
    // replayed the shared commit on top of the upstream, duplicating it.
    let resp =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert_eq!(resp.rebased_commits, 0, "nothing is unique to this branch");

    let log = ironvcs::commands::log::execute(20, false).unwrap();
    assert_eq!(
        log.commits.len(),
        1,
        "the branch should be untouched, not given a duplicate commit"
    );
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
