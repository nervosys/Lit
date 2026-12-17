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

#[test]
fn clone_with_branch_clones_only_requested_branch_and_checks_it_out() {
    use ironvcs::commands::clone::{execute_with_options, CloneOptions};
    use std::fs;

    let source = setup_test_env();
    ironvcs::commands::init::execute(false, Some(source.path().to_str().unwrap().to_string()))
        .unwrap();

    let release_head = {
        let _cwd = super::test_helpers::CwdGuard::new(source.path());
        fs::write(source.path().join("main.txt"), "from main\n").unwrap();
        ironvcs::commands::add::execute(vec!["main.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("main initial".to_string(), None).unwrap();

        ironvcs::commands::branch::execute(Some("release".to_string()), false, false).unwrap();
        ironvcs::commands::checkout::execute("release".to_string(), false, false).unwrap();
        fs::write(source.path().join("release.txt"), "from release\n").unwrap();
        ironvcs::commands::add::execute(vec!["release.txt".to_string()]).unwrap();
        let rel = ironvcs::commands::commit::execute("release commit".to_string(), None).unwrap();

        // Return source HEAD to main so default branch != release
        ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
        rel.hash
    };

    let dest_root = setup_test_env();
    let _cwd = super::test_helpers::CwdGuard::new(dest_root.path());
    let target = dest_root.path().join("rel-clone");

    let resp = execute_with_options(
        source.path().to_str().unwrap().to_string(),
        Some(target.to_str().unwrap().to_string()),
        CloneOptions {
            branch: Some("release".to_string()),
            rev: None,
            depth: None,
        },
    )
    .expect("clone --branch release should succeed");

    assert_eq!(resp.head_branch.as_deref(), Some("release"));
    assert_eq!(resp.head_commit.as_deref(), Some(release_head.as_str()));
    assert_eq!(resp.branches_cloned, vec!["release".to_string()]);
    assert_eq!(
        fs::read_to_string(target.join("release.txt")).unwrap(),
        "from release\n"
    );
    assert!(
        ironvcs::core::refs::read_ref(&target, "remotes/origin/main").is_err(),
        "single-branch clone should not create tracking refs for other branches"
    );

    // Nonexistent branch fails cleanly and leaves no directory behind
    let missing_target = dest_root.path().join("missing-branch");
    let err = execute_with_options(
        source.path().to_str().unwrap().to_string(),
        Some(missing_target.to_str().unwrap().to_string()),
        CloneOptions {
            branch: Some("no-such-branch".to_string()),
            rev: None,
            depth: None,
        },
    )
    .expect_err("missing branch must fail");
    assert!(err.suggestions().iter().any(|s| s.contains("--branch")));
    assert!(!missing_target.exists());
}

#[test]
fn clone_with_rev_checks_out_detached_commit_or_tag() {
    use ironvcs::commands::clone::{execute_with_options, CloneOptions};
    use std::fs;

    let source = setup_test_env();
    ironvcs::commands::init::execute(false, Some(source.path().to_str().unwrap().to_string()))
        .unwrap();

    let c1_hash = {
        let _cwd = super::test_helpers::CwdGuard::new(source.path());
        fs::write(source.path().join("v1.txt"), "v1\n").unwrap();
        ironvcs::commands::add::execute(vec!["v1.txt".to_string()]).unwrap();
        let c1 = ironvcs::commands::commit::execute("v1".to_string(), None).unwrap();
        ironvcs::commands::tag::execute(
            Some("v1.0".to_string()),
            None,
            false,
            false,
            false,
            false,
            false,
            None,
        )
        .unwrap();

        fs::write(source.path().join("v2.txt"), "v2\n").unwrap();
        ironvcs::commands::add::execute(vec!["v2.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("v2".to_string(), None).unwrap();
        c1.hash
    };

    let dest_root = setup_test_env();
    let _cwd = super::test_helpers::CwdGuard::new(dest_root.path());

    // 1. Clone by exact commit hash
    let by_hash = dest_root.path().join("by-hash");
    let resp = execute_with_options(
        source.path().to_str().unwrap().to_string(),
        Some(by_hash.to_str().unwrap().to_string()),
        CloneOptions {
            branch: None,
            rev: Some(c1_hash.clone()),
            depth: None,
        },
    )
    .expect("clone --rev <hash> should succeed");
    assert_eq!(resp.head_branch, None);
    assert_eq!(resp.head_commit.as_deref(), Some(c1_hash.as_str()));
    assert!(by_hash.join("v1.txt").exists());
    assert!(!by_hash.join("v2.txt").exists());
    assert_eq!(ironvcs::core::read_head(&by_hash).unwrap(), c1_hash);

    // 2. Clone by tag name
    let by_tag = dest_root.path().join("by-tag");
    let resp_tag = execute_with_options(
        source.path().to_str().unwrap().to_string(),
        Some(by_tag.to_str().unwrap().to_string()),
        CloneOptions {
            branch: None,
            rev: Some("v1.0".to_string()),
            depth: None,
        },
    )
    .expect("clone --rev <tag> should succeed");
    assert_eq!(resp_tag.head_commit.as_deref(), Some(c1_hash.as_str()));
    assert!(by_tag.join("v1.txt").exists());
    assert!(!by_tag.join("v2.txt").exists());

    // `verify` succeeds cleanly on a detached-HEAD clone
    {
        let _inner = super::test_helpers::CwdGuard::new(&by_hash);
        let verify_resp = ironvcs::commands::verify::execute().unwrap();
        assert!(
            verify_resp.valid,
            "detached --rev clone should verify valid: {:?}",
            verify_resp.checks
        );
    }
}

#[test]
fn clone_with_depth_creates_shallow_clone_verified_by_log_and_verify() {
    use ironvcs::commands::clone::{execute_with_options, CloneOptions};
    use ironvcs::core::ObjectHash;
    use ironvcs::storage::ObjectStore;
    use std::fs;

    let source = setup_test_env();
    ironvcs::commands::init::execute(false, Some(source.path().to_str().unwrap().to_string()))
        .unwrap();

    let commits: Vec<String> = {
        let _cwd = super::test_helpers::CwdGuard::new(source.path());
        (1..=4)
            .map(|i| {
                fs::write(source.path().join(format!("f{i}.txt")), format!("v{i}\n")).unwrap();
                ironvcs::commands::add::execute(vec![format!("f{i}.txt")]).unwrap();
                ironvcs::commands::commit::execute(format!("commit {i}"), None)
                    .unwrap()
                    .hash
            })
            .collect()
    };

    let dest_root = setup_test_env();
    let _cwd = super::test_helpers::CwdGuard::new(dest_root.path());
    let shallow_dir = dest_root.path().join("shallow-2");

    execute_with_options(
        source.path().to_str().unwrap().to_string(),
        Some(shallow_dir.to_str().unwrap().to_string()),
        CloneOptions {
            branch: None,
            rev: None,
            depth: Some(2),
        },
    )
    .expect("shallow clone --depth 2 should succeed");

    // Commits 4 and 3 exist; commits 2 and 1 were not downloaded.
    let store = ObjectStore::new(&shallow_dir);
    assert!(store.exists(&ObjectHash::from_hex(commits[3].clone())));
    assert!(store.exists(&ObjectHash::from_hex(commits[2].clone())));
    assert!(!store.exists(&ObjectHash::from_hex(commits[1].clone())));
    assert!(!store.exists(&ObjectHash::from_hex(commits[0].clone())));

    // Shallow boundary file records commit 3.
    let boundaries = ironvcs::network::transport::read_shallow_commits(&shallow_dir);
    assert!(boundaries.contains(&commits[2]));

    // `log` stops cleanly at the shallow boundary, and `verify` reports valid.
    let log_resp = ironvcs::commands::log::execute_at(shallow_dir.clone(), 10, false).unwrap();
    assert_eq!(log_resp.commits.len(), 2);
    assert_eq!(log_resp.commits[0].message, "commit 4");
    assert_eq!(log_resp.commits[1].message, "commit 3");
    assert!(log_resp
        .truncated
        .as_deref()
        .is_some_and(|t| t.contains("shallow clone boundary")));

    {
        let _inner = super::test_helpers::CwdGuard::new(&shallow_dir);
        let verify_resp = ironvcs::commands::verify::execute().unwrap();
        assert!(
            verify_resp.valid,
            "shallow clone must verify valid: {:?}",
            verify_resp.checks
        );
    }
}

#[test]
fn clone_cli_refuses_zero_depth_and_branch_plus_rev_with_suggestions() {
    use serde_json::Value;
    use std::process::Command;

    let temp = setup_test_env();
    let out_zero = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(temp.path())
        .args(["clone", "http://127.0.0.1:1", "d0", "--depth", "0"])
        .output()
        .unwrap();
    assert!(!out_zero.status.success());
    let err_zero: Value = serde_json::from_slice(&out_zero.stderr).unwrap();
    assert_eq!(err_zero["error"]["code"], "INVALID_INPUT");
    assert!(err_zero["error"]["suggestions"]
        .to_string()
        .contains("--depth"));
    assert!(!temp.path().join("d0").exists());

    let out_both = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(temp.path())
        .args([
            "clone",
            "http://127.0.0.1:1",
            "db",
            "--branch",
            "main",
            "--rev",
            "HEAD",
        ])
        .output()
        .unwrap();
    assert!(!out_both.status.success());
    let err_both: Value = serde_json::from_slice(&out_both.stderr).unwrap();
    assert_eq!(err_both["error"]["code"], "INVALID_INPUT");
    assert!(err_both["error"]["suggestions"]
        .to_string()
        .contains("--rev"));
    assert!(!temp.path().join("db").exists());
}
