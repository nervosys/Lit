/// Command tests for ``lit reset``
///
/// NOTE: These tests modify the current working directory and must be run with
/// ``cargo test --test command_tests -- --test-threads=1`` to avoid test interference.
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
fn test_reset_soft() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let hash1 = add_and_commit(&temp, "f1.txt", "v1", "commit 1");
    add_and_commit(&temp, "f2.txt", "v2", "commit 2");

    let result = ironvcs::commands::reset::execute(hash1.clone(), true, false);
    assert!(
        result.is_ok(),
        "Soft reset should succeed: {:?}",
        result.err()
    );
    let resp = result.unwrap();
    assert!(
        resp.message.contains(&hash1[..16]),
        "HEAD should point to target commit"
    );

    // Files should still exist in working tree after soft reset
    assert!(temp.path().join("f1.txt").exists());
    assert!(temp.path().join("f2.txt").exists());
}

#[test]
fn test_reset_hard() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let hash1 = add_and_commit(&temp, "first.txt", "original", "commit 1");
    add_and_commit(&temp, "first.txt", "modified", "commit 2");

    // After hard reset to commit 1, first.txt should have original content
    let result = ironvcs::commands::reset::execute(hash1.clone(), false, true);
    assert!(
        result.is_ok(),
        "Hard reset should succeed: {:?}",
        result.err()
    );

    let content = fs::read_to_string(temp.path().join("first.txt")).unwrap();
    assert_eq!(
        content, "original",
        "File should be restored to commit 1 version"
    );
}

#[test]
fn test_reset_head_tilde() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "a.txt", "a", "commit 1");
    add_and_commit(&temp, "b.txt", "b", "commit 2");
    add_and_commit(&temp, "c.txt", "c", "commit 3");

    let result = ironvcs::commands::reset::execute("HEAD~2".to_string(), true, false);
    assert!(
        result.is_ok(),
        "Reset HEAD~2 should succeed: {:?}",
        result.err()
    );
}

#[test]
fn test_reset_invalid_target() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let result = ironvcs::commands::reset::execute("nonexistent".to_string(), false, false);
    assert!(result.is_err(), "Reset to invalid target should fail");
}

/// A command that could not do part of what it was asked has to say so in its
/// response, not on stderr.
///
/// `reset --hard` reads the index to learn which files were tracked, so that
/// it can remove the ones the target commit lacks. If the index is unreadable
/// it degrades -- it leaves those files on disk rather than refusing to move
/// HEAD -- and until now it reported that only with an `eprintln!`, which the
/// agents this tool exists to serve never see. Driven against the old code the
/// response was indistinguishable from a clean reset.
///
/// Both halves are asserted: the warning is present, and the thing it warns
/// about is true.
#[test]
fn reset_hard_reports_an_unreadable_index_in_its_response() {
    use ironvcs::response::CommandResponse;

    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let first = add_and_commit(&temp, "kept.txt", "v1", "first");
    add_and_commit(&temp, "gone.txt", "v2", "second");

    // Not deleted: a missing index loads as an empty one, which is a
    // different state. This is an index that is present and will not parse.
    let index_path = ironvcs::core::layout::metadata_dir(temp.path()).join("index");
    assert!(index_path.exists(), "the test needs an index to corrupt");
    fs::write(&index_path, b"\x00\x01\x02not an index at all").unwrap();

    let resp = ironvcs::commands::reset::execute(first, false, true)
        .expect("reset --hard must still move HEAD when the index is unreadable");

    let warnings = resp.warnings();
    assert_eq!(
        warnings.len(),
        1,
        "exactly one warning was expected, got {:?}",
        warnings
    );
    assert!(
        warnings[0].contains("left on disk"),
        "the warning has to say what the consequence was, got {:?}",
        warnings[0]
    );

    // The warning is accurate: `gone.txt` is absent from the target commit and
    // would have been removed had the index been readable.
    assert!(
        temp.path().join("gone.txt").exists(),
        "the warning claims files were left on disk; they have to actually be there"
    );

    // And it reaches the wire, exactly once. `CommandOutput` flattens the
    // response into its own object, so a `warnings` field on both would put
    // the key in that object twice.
    let json = resp.to_json_output();
    assert_eq!(
        json.matches("\"warnings\"").count(),
        1,
        "warnings must appear exactly once in the response object: {}",
        json
    );
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        parsed["warnings"].as_array().map(|a| a.len()),
        Some(1),
        "the envelope has to carry the warning: {}",
        json
    );
}

/// The other half of the same guarantee: a command with nothing to report
/// emits no `warnings` key at all, so the common case is byte-identical to
/// what callers parsed before the channel existed.
#[test]
fn a_reset_with_nothing_to_report_has_no_warnings_key() {
    use ironvcs::response::CommandResponse;

    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let first = add_and_commit(&temp, "f.txt", "v1", "first");
    add_and_commit(&temp, "g.txt", "v2", "second");

    let resp = ironvcs::commands::reset::execute(first, false, true).unwrap();

    assert!(
        resp.warnings().is_empty(),
        "a clean reset has nothing to warn about: {:?}",
        resp.warnings()
    );
    let json = resp.to_json_output();
    assert!(
        !json.contains("warnings"),
        "an empty warnings list must not appear on the wire: {}",
        json
    );
}
