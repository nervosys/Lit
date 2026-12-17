/// Command tests for `lit search`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use std::fs;
use tempfile::TempDir;

// Helper to initialize a test repository
fn init_test_repo() -> TempDir {
    let temp = tempfile::Builder::new()
        .prefix("lit_test_")
        .tempdir()
        .unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

// Helper to create a test file
fn create_file(dir: &std::path::Path, name: &str, content: &str) {
    fs::write(dir.join(name), content).unwrap();
}

// Helper to create a commit
fn create_commit(repo_path: &std::path::Path, filename: &str, content: &str, message: &str) {
    create_file(repo_path, filename, content);

    let _cwd = super::test_helpers::CwdGuard::new(repo_path);

    ironvcs::commands::add::execute(vec![filename.to_string()]).unwrap();
    ironvcs::commands::commit::execute(message.to_string(), None).unwrap();
}

#[test]
fn test_search_file_contents() {
    let temp = init_test_repo();

    create_file(
        temp.path(),
        "hello.txt",
        "Hello World\nThis is a test file\nWith multiple lines",
    );
    create_file(temp.path(), "data.txt", "Some data\nHello again\nMore data");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::search::execute(
        "Hello".to_string(),
        false, // messages
        None,  // metadata_filter
        100,   // max_results
    );
    assert!(result.is_ok(), "Search should succeed");

    let response = result.unwrap();
    assert_eq!(response.match_type, "content");
    assert!(
        response.total >= 2,
        "Should find 'Hello' in at least 2 lines"
    );
    assert_eq!(response.query, "Hello");
}

#[test]
fn test_search_case_insensitive() {
    let temp = init_test_repo();

    create_file(
        temp.path(),
        "test.txt",
        "HELLO world\nhello WORLD\nHeLLo WoRLD",
    );

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::search::execute("hello".to_string(), false, None, 100);
    assert!(result.is_ok(), "Search should succeed");

    let response = result.unwrap();
    assert_eq!(
        response.total, 3,
        "Case-insensitive search should find all 3 lines"
    );
}

#[test]
fn test_search_no_matches() {
    let temp = init_test_repo();

    create_file(temp.path(), "test.txt", "hello world");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result =
        ironvcs::commands::search::execute("nonexistent_string_xyz".to_string(), false, None, 100);
    assert!(result.is_ok(), "Search with no matches should succeed");

    let response = result.unwrap();
    assert_eq!(response.total, 0, "Should find no matches");
}

#[test]
fn test_search_max_results() {
    let temp = init_test_repo();

    // Create file with many matching lines
    let content: String = (1..=20).map(|i| format!("match line {}\n", i)).collect();
    create_file(temp.path(), "many.txt", &content);

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::search::execute(
        "match".to_string(),
        false,
        None,
        5, // limit to 5 results
    );
    assert!(result.is_ok(), "Search with max_results should succeed");

    let response = result.unwrap();
    assert!(response.total <= 5, "Should respect max_results limit");
}

#[test]
fn test_search_commit_messages() {
    let temp = init_test_repo();

    create_commit(
        temp.path(),
        "file1.txt",
        "content1",
        "Fix critical bug in parser",
    );
    create_commit(temp.path(), "file2.txt", "content2", "Add new feature");
    create_commit(temp.path(), "file3.txt", "content3", "Fix another bug");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::search::execute(
        "Fix".to_string(),
        true, // search messages
        None,
        100,
    );
    assert!(result.is_ok(), "Message search should succeed");

    let response = result.unwrap();
    assert_eq!(response.match_type, "message");
    assert!(
        response.total >= 2,
        "Should find 'Fix' in at least 2 commit messages"
    );
}

#[test]
fn test_search_commit_messages_no_commits() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::search::execute("anything".to_string(), true, None, 100);
    assert!(
        result.is_ok(),
        "Message search with no commits should succeed"
    );

    let response = result.unwrap();
    assert_eq!(response.total, 0, "Should find no matches with no commits");
    assert!(response.truncated.is_none());
}

#[test]
fn test_search_messages_reports_truncation_on_corrupt_ancestor() {
    use ironvcs::response::CommandResponse;

    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "f1.txt", "v1");
    ironvcs::commands::add::execute(vec!["f1.txt".to_string()]).unwrap();
    let c1 = ironvcs::commands::commit::execute("Fix root bug".to_string(), None).unwrap();

    create_file(temp.path(), "f2.txt", "v2");
    ironvcs::commands::add::execute(vec!["f2.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("Fix tip bug".to_string(), None).unwrap();

    super::test_helpers::corrupt_loose_object(temp.path(), &c1.hash);

    let resp = ironvcs::commands::search::execute("Fix".to_string(), true, None, 100).unwrap();
    assert_eq!(
        resp.total, 1,
        "should still return matches before the break"
    );
    let why = resp
        .truncated
        .as_deref()
        .expect("message search must report truncation when an ancestor is unreadable");
    assert!(
        why.contains(&c1.hash),
        "truncation should name corrupt commit: {}",
        why
    );
    assert!(resp
        .human_readable()
        .contains("warning: these search results are incomplete"));
}

#[test]
fn test_search_metadata_reports_truncation_on_corrupt_ancestor() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let meta = Some(serde_json::json!({ "team": "infra" }));
    create_file(temp.path(), "f1.txt", "v1");
    ironvcs::commands::add::execute(vec!["f1.txt".to_string()]).unwrap();
    let c1 = ironvcs::commands::commit::execute_at_with_metadata(
        temp.path().to_path_buf(),
        "first".to_string(),
        None,
        meta.clone(),
    )
    .unwrap();

    create_file(temp.path(), "f2.txt", "v2");
    ironvcs::commands::add::execute(vec!["f2.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute_at_with_metadata(
        temp.path().to_path_buf(),
        "second".to_string(),
        None,
        meta,
    )
    .unwrap();

    super::test_helpers::corrupt_loose_object(temp.path(), &c1.hash);

    let resp = ironvcs::commands::search::execute(
        String::new(),
        false,
        Some("team=infra".to_string()),
        100,
    )
    .unwrap();
    assert_eq!(resp.total, 1);
    let why = resp
        .truncated
        .as_deref()
        .expect("metadata search must report truncation when an ancestor is unreadable");
    assert!(why.contains(&c1.hash));
}

#[test]
fn test_search_refuses_unreadable_head_instead_of_reporting_zero_matches() {
    let temp = init_test_repo();
    create_commit(temp.path(), "f1.txt", "v1", "Fix something");

    // Corrupt HEAD with invalid UTF-8 so `read_head` fails for a non-absent reason
    fs::write(temp.path().join(".ironvcs").join("HEAD"), [0xff, 0xfe]).unwrap();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    assert!(
        ironvcs::commands::search::execute("Fix".to_string(), true, None, 100).is_err(),
        "message search must refuse when HEAD cannot be read"
    );
    assert!(
        ironvcs::commands::search::execute(
            String::new(),
            false,
            Some("team=infra".to_string()),
            100
        )
        .is_err(),
        "metadata search must refuse when HEAD cannot be read"
    );
}
