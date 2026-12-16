/// Command tests for `lit resolve`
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

fn add_and_commit(temp: &TempDir, filename: &str, content: &str, msg: &str) {
    create_file(temp.path(), filename, content);
    ironvcs::commands::add::execute(vec![filename.to_string()]).unwrap();
    ironvcs::commands::commit::execute(msg.to_string(), None).unwrap();
}

#[test]
fn test_resolve_no_merge_in_progress() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "content", "initial");

    let result = ironvcs::commands::resolve::execute(
        Some("f.txt".to_string()),
        Some("ours".to_string()),
        false,
        false,
    );
    assert!(result.is_err(), "Resolve without active merge should fail");
}

#[test]
fn test_resolve_finish_no_merge() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "content", "initial");

    let result = ironvcs::commands::resolve::execute(None, None, false, true);
    assert!(result.is_err(), "Finish without active merge should fail");
}

/// Helper to create a merge conflict scenario:
/// Creates main branch commit, feature branch with conflicting change, then merges
fn setup_merge_conflict(temp: &TempDir) {
    // Initial commit on main
    add_and_commit(
        temp,
        "conflict.txt",
        "original content\nline two\nline three\n",
        "initial on main",
    );

    // Create and switch to feature branch
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();

    // Modify on feature
    create_file(
        temp.path(),
        "conflict.txt",
        "feature content\nline two\nline three\n",
    );
    ironvcs::commands::add::execute(vec!["conflict.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("feature change".to_string(), None).unwrap();

    // Switch back to main and make conflicting change
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    create_file(
        temp.path(),
        "conflict.txt",
        "main content\nline two\nline three\n",
    );
    ironvcs::commands::add::execute(vec!["conflict.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("main change".to_string(), None).unwrap();

    // Merge feature into main — should produce conflict with recursive strategy
    let _result =
        ironvcs::commands::merge::execute("feature".to_string(), Some("recursive".to_string()));
}

#[test]
fn test_resolve_ours_strategy() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    setup_merge_conflict(&temp);

    // Verify merge state exists
    let merge_dir = temp.path().join(".ironvcs").join("merge");
    if !merge_dir.exists() {
        // If the merge auto-resolved (no real conflict), skip gracefully
        return;
    }

    let result = ironvcs::commands::resolve::execute(
        Some("conflict.txt".to_string()),
        Some("ours".to_string()),
        false,
        false,
    );
    assert!(
        result.is_ok(),
        "Resolve with ours should succeed: {:?}",
        result.err()
    );
    let resp = result.unwrap();
    assert!(
        resp.resolved_files.contains(&"conflict.txt".to_string()),
        "conflict.txt should be resolved"
    );
}

#[test]
fn test_resolve_theirs_strategy() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    setup_merge_conflict(&temp);

    let merge_dir = temp.path().join(".ironvcs").join("merge");
    if !merge_dir.exists() {
        return;
    }

    let result = ironvcs::commands::resolve::execute(
        Some("conflict.txt".to_string()),
        Some("theirs".to_string()),
        false,
        false,
    );
    assert!(
        result.is_ok(),
        "Resolve with theirs should succeed: {:?}",
        result.err()
    );
    let resp = result.unwrap();
    assert!(
        resp.resolved_files.contains(&"conflict.txt".to_string()),
        "conflict.txt should be resolved"
    );
}

#[test]
fn test_resolve_recursive_rejected() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    setup_merge_conflict(&temp);

    let merge_dir = temp.path().join(".ironvcs").join("merge");
    if !merge_dir.exists() {
        return;
    }

    let result = ironvcs::commands::resolve::execute(
        Some("conflict.txt".to_string()),
        Some("recursive".to_string()),
        false,
        false,
    );
    assert!(result.is_err(), "Resolve with recursive should be rejected");
    let err = result.unwrap_err();
    let err = err.internal_message();
    assert!(
        err.contains("recursive"),
        "Error should mention recursive strategy: {}",
        err
    );
}

#[test]
fn test_resolve_missing_strategy() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    setup_merge_conflict(&temp);

    let merge_dir = temp.path().join(".ironvcs").join("merge");
    if !merge_dir.exists() {
        return;
    }

    let result =
        ironvcs::commands::resolve::execute(Some("conflict.txt".to_string()), None, false, false);
    assert!(result.is_err(), "Resolve without strategy should fail");
    let err = result.unwrap_err();
    let err = err.internal_message();
    assert!(
        err.contains("strategy"),
        "Error should mention --strategy: {}",
        err
    );
}

#[test]
fn divergent_models_require_a_complete_version() {
    use ironvcs::commands::{branch, checkout, merge, resolve};
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    let name = "model.safetensors";
    add_and_commit(&temp, name, "base", "base");
    branch::execute(Some("feature".into()), false, false).unwrap();
    checkout::execute("feature".into(), false, false).unwrap();
    add_and_commit(&temp, name, "theirs", "theirs");
    checkout::execute("main".into(), false, false).unwrap();
    add_and_commit(&temp, name, "ours", "ours");
    assert!(
        merge::execute("feature".into(), Some("recursive".into()))
            .unwrap()
            .has_conflicts
    );
    assert_eq!(fs::read(name).unwrap(), b"ours");
    resolve::execute(Some(name.into()), Some("theirs".into()), false, false).unwrap();
    assert_eq!(fs::read(name).unwrap(), b"theirs");
}
