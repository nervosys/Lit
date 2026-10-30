/// Command tests for `lit remote`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use tempfile::TempDir;

// Helper to initialize a test repository
fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

#[test]
fn test_remote_list_empty() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::remote::execute(None);
    assert!(result.is_ok(), "Remote list on empty config should succeed");
}

#[test]
fn test_remote_add() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "origin".to_string(),
        url: "file:///path/to/repo".to_string(),
    }));
    assert!(result.is_ok(), "Remote add should succeed");
}

#[test]
fn test_remote_add_multiple() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "origin".to_string(),
        url: "file:///path/to/repo1".to_string(),
    }))
    .unwrap();

    ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "upstream".to_string(),
        url: "file:///path/to/repo2".to_string(),
    }))
    .unwrap();

    // List should show both
    let result = ironvcs::commands::remote::execute(None);
    assert!(result.is_ok(), "Remote list should show multiple remotes");
}

#[test]
fn test_remote_remove() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add a remote first
    ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "origin".to_string(),
        url: "file:///path/to/repo".to_string(),
    }))
    .unwrap();

    // Remove it
    let result = ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Remove {
        name: "origin".to_string(),
    }));
    assert!(result.is_ok(), "Remote remove should succeed");
}

#[test]
fn test_remote_remove_nonexistent() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Remove {
        name: "nonexistent".to_string(),
    }));
    assert!(result.is_err(), "Remote remove nonexistent should fail");
}

#[test]
fn test_remote_list_verbose() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add a remote
    ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "origin".to_string(),
        url: "file:///path/to/repo".to_string(),
    }))
    .unwrap();

    // List with verbose
    let result =
        ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::List { verbose: true }));
    assert!(result.is_ok(), "Remote list verbose should succeed");
}

#[test]
fn test_remote_list_non_verbose() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add a remote
    ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "origin".to_string(),
        url: "file:///path/to/repo".to_string(),
    }))
    .unwrap();

    // List without verbose
    let result =
        ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::List { verbose: false }));
    assert!(result.is_ok(), "Remote list should succeed");
}

#[test]
fn test_remote_config_persistence() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Add a remote
    ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "origin".to_string(),
        url: "file:///path/to/repo".to_string(),
    }))
    .unwrap();

    // Verify remotes file exists
    let remotes_file = temp.path().join(".ironvcs/remotes");
    assert!(remotes_file.exists(), "Remotes config file should exist");
}

#[test]
fn test_remote_with_network_share_url() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::remote::execute(Some(ironvcs::RemoteCommands::Add {
        name: "share".to_string(),
        url: "//server/share/repo".to_string(),
    }));
    // Should succeed (validation happens during push/pull)
    assert!(
        result.is_ok(),
        "Remote add with network share URL should succeed: {:?}",
        result.err()
    );
}
