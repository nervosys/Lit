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

#[test]
fn test_pull_from_local_remote() {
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

    let result = ironvcs::commands::pull::execute("origin".to_string(), "main".to_string());
    assert!(result.is_ok(), "Pull should succeed: {:?}", result.err());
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
