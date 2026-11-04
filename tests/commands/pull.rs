/// Command tests for `lit pull`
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

/// Two repositories that were each `init`ed and committed to separately share
/// no root commit, so a pull between them has no merge base.
///
/// This test used to assert the pull SUCCEEDED, and it passed for as long as
/// `merge` treated a missing merge base as `None` and merged anyway. That is
/// the defect: with no base, `merge_trees` cannot tell a file one side deleted
/// from a file the other side added, so it restores every deletion and reports
/// `has_conflicts: false`. Pulling an unrelated repository was therefore a
/// silent way to resurrect deleted files. git refuses the same case with
/// "refusing to merge unrelated histories", and so does this now.
///
/// The expectation was inverted rather than the test deleted, because the
/// scenario is worth holding: it is reachable by adding a remote to a
/// repository that already has its own history, which is an easy mistake.
#[test]
fn a_pull_from_an_unrelated_history_is_refused_rather_than_merged_without_a_base() {
    // Create and populate "remote" repo
    let remote = init_test_repo();
    {
        let _cwd = super::test_helpers::CwdGuard::new(remote.path());
        create_file(remote.path(), "shared.txt", "shared content");
        ironvcs::commands::add::execute(vec!["shared.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("remote commit".to_string(), None).unwrap();
    }

    // Create local repo with its own commit, then add remote
    let local = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(local.path());
    create_file(local.path(), "local.txt", "local only");
    ironvcs::commands::add::execute(vec!["local.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("local commit".to_string(), None).unwrap();

    let remote_url = remote.path().to_str().unwrap().to_string();
    ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "origin".to_string(),
        url: remote_url,
    }))
    .unwrap();

    let before = ironvcs::core::refs::read_head(local.path()).unwrap();

    let result = ironvcs::commands::pull::execute("origin".to_string(), "main".to_string());

    let err = result.expect_err("a pull with no merge base must be refused, not merged");
    let rendered = format!("{:?}", err);
    assert!(
        rendered.contains("share no common commit"),
        "the refusal should say the histories do not meet, got: {}",
        rendered
    );

    // The advice on this refusal promises the caller's own branch is
    // untouched, which is the half that stays true even though `fetch`
    // already ran. Assert the promise rather than trusting it.
    let after = ironvcs::core::refs::read_head(local.path()).unwrap();
    assert_eq!(
        before, after,
        "the refused pull moved the local branch, which its own advice says it does not"
    );

    // `local.txt` is this side's only file and the remote does not have it. A
    // merge without a base would have left `shared.txt` here too.
    assert!(
        !local.path().join("shared.txt").exists(),
        "the refused pull wrote the remote's file into the working tree"
    );
}

/// The case that must keep working: a pull whose two sides DO share history.
///
/// Added alongside the inversion above, because that test was the only
/// coverage of pull-with-a-merge in the suite. Flipping its expectation
/// without this one would have left `pull`'s success path untested, so a later
/// change could break pulling entirely and the suite would still be green.
#[test]
fn a_pull_that_shares_history_still_merges() {
    let remote = init_test_repo();
    {
        let _cwd = super::test_helpers::CwdGuard::new(remote.path());
        create_file(remote.path(), "base.txt", "first");
        ironvcs::commands::add::execute(vec!["base.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("remote initial".to_string(), None).unwrap();
    }

    // Clone, so the local repository descends from the remote's root commit
    // and `origin` is configured for us.
    let workspace = TempDir::new().unwrap();
    let clone_dir = workspace.path().join("clone");
    ironvcs::commands::clone::execute(
        remote.path().to_str().unwrap().to_string(),
        Some(clone_dir.to_str().unwrap().to_string()),
    )
    .unwrap();

    // A second commit on the remote, which the clone has never seen.
    {
        let _cwd = super::test_helpers::CwdGuard::new(remote.path());
        create_file(remote.path(), "later.txt", "second");
        ironvcs::commands::add::execute(vec!["later.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("remote follow-up".to_string(), None).unwrap();
    }

    let _cwd = super::test_helpers::CwdGuard::new(&clone_dir);
    let result = ironvcs::commands::pull::execute("origin".to_string(), "main".to_string());
    assert!(
        result.is_ok(),
        "a pull that shares history should succeed: {:?}",
        result.err()
    );
}

#[test]
fn test_pull_nonexistent_remote() {
    let local = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(local.path());

    create_file(local.path(), "x.txt", "x");
    ironvcs::commands::add::execute(vec!["x.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("c".to_string(), None).unwrap();

    let result = ironvcs::commands::pull::execute("nonexistent".to_string(), "main".to_string());
    assert!(result.is_err(), "Pull from nonexistent remote should fail");
}
