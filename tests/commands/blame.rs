/// Command tests for `lit blame`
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
fn test_blame_single_commit() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "hello.txt", "line1\nline2\nline3\n");
    ironvcs::commands::add::execute(vec!["hello.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("initial".to_string(), None).unwrap();

    let result = ironvcs::commands::blame::execute("hello.txt".to_string());
    assert!(result.is_ok(), "Blame should succeed: {:?}", result.err());
}

#[test]
fn test_blame_nonexistent_file() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "dummy.txt", "x");
    ironvcs::commands::add::execute(vec!["dummy.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("first".to_string(), None).unwrap();

    let result = ironvcs::commands::blame::execute("nonexistent.txt".to_string());
    assert!(result.is_err(), "Blame on missing file should fail");
}

#[test]
fn test_blame_multiple_commits() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "file.txt", "line1\n");
    ironvcs::commands::add::execute(vec!["file.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("first commit".to_string(), None).unwrap();

    create_file(temp.path(), "file.txt", "line1\nline2\n");
    ironvcs::commands::add::execute(vec!["file.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("second commit".to_string(), None).unwrap();

    let result = ironvcs::commands::blame::execute("file.txt".to_string());
    assert!(result.is_ok(), "Blame should succeed with history");
    let resp = result.unwrap();
    assert!(
        resp.truncated.is_none(),
        "intact history should not report truncation"
    );
}

#[test]
fn test_blame_reports_truncation_and_avoids_misattribution_on_corrupt_parent() {
    use ironvcs::response::CommandResponse;

    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "file.txt", "line1\n");
    ironvcs::commands::add::execute(vec!["file.txt".to_string()]).unwrap();
    let c1 = ironvcs::commands::commit::execute("first commit".to_string(), None).unwrap();

    create_file(temp.path(), "file.txt", "line1\nline2\n");
    ironvcs::commands::add::execute(vec!["file.txt".to_string()]).unwrap();
    let c2 = ironvcs::commands::commit::execute("second commit".to_string(), None).unwrap();

    create_file(temp.path(), "file.txt", "line1\nline2\nline3\n");
    ironvcs::commands::add::execute(vec!["file.txt".to_string()]).unwrap();
    let c3 = ironvcs::commands::commit::execute("third commit".to_string(), None).unwrap();

    // Corrupt c1; blame must attribute line3 to c3, stop before misattributing
    // line1/line2 to c2, and report why history was truncated.
    super::test_helpers::corrupt_loose_object(temp.path(), &c1.hash);

    let resp = ironvcs::commands::blame::execute("file.txt".to_string()).unwrap();
    let why = resp
        .truncated
        .as_deref()
        .expect("blame must report truncation when a parent commit is unreadable");
    assert!(
        why.contains(&c1.hash),
        "truncation should name corrupt commit: {}",
        why
    );
    assert!(
        resp.human_readable()
            .contains("warning: this blame is incomplete"),
        "human output must warn when blame is truncated"
    );

    assert_eq!(resp.lines.len(), 3);
    assert_eq!(resp.lines[2].commit_hash, c3.hash[..16]);
    assert!(
        resp.lines[0].commit_hash.is_empty(),
        "line1 must remain unattributed rather than misattributed to c2 ({})",
        c2.hash
    );
    assert!(
        resp.lines[1].commit_hash.is_empty(),
        "line2 must remain unattributed when c1 cannot be compared against c2"
    );
}

#[test]
fn test_blame_reports_truncation_when_head_commit_is_corrupt() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "file.txt", "line1\n");
    ironvcs::commands::add::execute(vec!["file.txt".to_string()]).unwrap();
    let c1 = ironvcs::commands::commit::execute("first commit".to_string(), None).unwrap();

    super::test_helpers::corrupt_loose_object(temp.path(), &c1.hash);

    let resp = ironvcs::commands::blame::execute("file.txt".to_string()).unwrap();
    assert!(
        resp.truncated.is_some(),
        "blame must report truncation when HEAD commit is unreadable"
    );
    assert!(resp.lines[0].commit_hash.is_empty());
}
