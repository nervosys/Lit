/// Command tests for `lit clone`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use tempfile::TempDir;

// Helper for test isolation
fn setup_test_env() -> TempDir {
    TempDir::new().unwrap()
}

#[test]
fn test_clone_nonexistent_repo() {
    let temp = setup_test_env();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result =
        ironvcs::commands::clone::execute("file:///nonexistent/path/to/repo".to_string(), None);
    assert!(result.is_err(), "Clone should fail for nonexistent path");
    let error = result.unwrap_err();
    let error = error.internal_message();
    assert!(
        error.contains("Cannot resolve")
            || error.contains("not found")
            || error.contains("does not appear"),
        "Error should mention path resolution: {}",
        error
    );
}

#[test]
fn test_clone_with_file_url() {
    let temp = setup_test_env();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::clone::execute("file:///path/to/repo".to_string(), None);
    // Should validate transport but fail on implementation
    assert!(result.is_err(), "Clone should return error");
}

#[test]
fn test_clone_with_network_share() {
    let temp = setup_test_env();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::clone::execute("//server/share/repo".to_string(), None);
    // Should validate transport but fail on implementation
    assert!(result.is_err(), "Clone should return error");
}

#[test]
fn test_clone_with_directory() {
    let temp = setup_test_env();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::clone::execute(
        "file:///path/to/repo".to_string(),
        Some("target-dir".to_string()),
    );
    assert!(result.is_err(), "Clone with directory should return error");
}

#[test]
fn test_clone_validates_airgap_transport() {
    let temp = setup_test_env();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Clone should validate transport before failing on implementation
    let result = ironvcs::commands::clone::execute("file:///path/to/repo".to_string(), None);

    // Should get to validation stage (may pass or fail depending on airgap config)
    assert!(
        result.is_err(),
        "Clone should return error (not implemented)"
    );
}

/// A clone that actually clones.
///
/// Every other test in this file asserts `is_err()`, so until this one
/// nothing in the suite had ever completed a clone — the five failure cases
/// would all still pass if `execute` returned an error unconditionally.
///
/// It also pins the behaviour an embedder depends on: an **absolute**
/// `directory` argument lands where it says. `execute` resolves the target as
/// `current_dir().join(directory)`, which only does the right thing because
/// `Path::join` discards the base when the argument is absolute. That is easy
/// to break by switching to a manual concatenation, and nothing would have
/// noticed.
#[test]
fn an_absolute_target_clones_outside_the_working_directory() {
    use std::fs;

    let source = setup_test_env();
    let elsewhere = setup_test_env();

    // A source repository with one commit on its default branch.
    ironvcs::commands::init::execute(false, Some(source.path().to_str().unwrap().to_string()))
        .unwrap();
    let source_head = {
        let _cwd = super::test_helpers::CwdGuard::new(source.path());
        fs::write(source.path().join("tracked.txt"), "contents").unwrap();
        ironvcs::commands::add::execute(vec!["tracked.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("initial".to_string(), None)
            .unwrap()
            .hash
    };

    // Clone from a *different* working directory, naming an absolute target.
    let cwd = setup_test_env();
    let _cwd = super::test_helpers::CwdGuard::new(cwd.path());
    let target = elsewhere.path().join("cloned");

    let response = ironvcs::commands::clone::execute(
        source.path().to_str().unwrap().to_string(),
        Some(target.to_str().unwrap().to_string()),
    )
    .expect("clone from a local path should succeed");

    // The target is where it was asked for, not under the working directory.
    assert!(
        target.join(".ironvcs").is_dir(),
        "no repository at the target"
    );
    assert!(
        !cwd.path().join("cloned").exists(),
        "the clone was resolved against the working directory"
    );

    // The working tree and the history came across.
    assert_eq!(
        fs::read_to_string(target.join("tracked.txt")).unwrap(),
        "contents"
    );
    assert!(
        response.objects_transferred > 0,
        "a clone with a commit transferred no objects"
    );
    assert!(
        !response.branches_cloned.is_empty(),
        "no branches were cloned"
    );

    // HEAD points at a branch, and that branch is the commit the source made.
    let head = fs::read_to_string(target.join(".ironvcs").join("HEAD")).unwrap();
    let branch = head
        .trim()
        .strip_prefix("ref: refs/heads/")
        .expect("HEAD should be a symbolic ref")
        .to_string();
    assert_eq!(
        ironvcs::core::refs::read_ref(&target, &format!("heads/{}", branch)).unwrap(),
        source_head,
        "the cloned branch is not at the source's commit"
    );
}

/// A clone that fails part way must not leave a repository behind.
///
/// `RemoteRepo::open` on an HTTP URL does not connect -- it just records the
/// base URL and the token -- so the failure lands after the target directory
/// has been created and `init` has run inside it. What that used to leave was
/// a `.ironvcs/` with no objects: not usable, but enough of one that the next
/// attempt refused the target as already existing, which is how a transient
/// network failure turned into a permanent one.
#[test]
fn a_failed_clone_leaves_nothing_behind() {
    let cwd = setup_test_env();
    let _guard = super::test_helpers::CwdGuard::new(cwd.path());

    // Port 1 on loopback: nothing listens, and the connection is refused
    // rather than timing out.
    let result = ironvcs::commands::clone::execute(
        "http://127.0.0.1:1".to_string(),
        Some("half-made".to_string()),
    );
    assert!(result.is_err(), "a clone from a dead port should fail");

    assert!(
        !cwd.path().join("half-made").exists(),
        "the failed clone left its target directory behind"
    );
}
