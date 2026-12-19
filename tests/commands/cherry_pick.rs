/// Command tests for ``lit cherry-pick``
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
fn test_cherry_pick_commit() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create base commit on main
    add_and_commit(&temp, "base.txt", "base", "base commit");

    // Create a feature branch with a unique commit
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    let pick_hash = add_and_commit(&temp, "feature.txt", "feature content", "feature commit");

    // Switch back to main
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    // Cherry-pick the feature commit onto main
    let result = ironvcs::commands::cherry_pick::execute(pick_hash);
    assert!(
        result.is_ok(),
        "Cherry-pick should succeed: {:?}",
        result.err()
    );

    // Verify the file was brought in
    assert!(temp.path().join("feature.txt").exists());
    let content = fs::read_to_string(temp.path().join("feature.txt")).unwrap();
    assert_eq!(content, "feature content");
}

#[test]
fn test_cherry_pick_invalid_target() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let result = ironvcs::commands::cherry_pick::execute("nonexistent_hash".to_string());
    assert!(result.is_err(), "Cherry-pick of invalid target should fail");
}

#[test]
fn test_cherry_pick_three_way_merges_non_overlapping_edits_and_writes_nested_trees() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::create_dir_all(temp.path().join("src/app")).unwrap();
    add_and_commit(&temp, "src/app/lib.rs", "l1\nl2\nl3\nl4\n", "base");

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    fs::write(temp.path().join("src/app/lib.rs"), "l1\nl2\nl3\nl4-feat\n").unwrap();
    fs::write(temp.path().join("src/app/extra.rs"), "extra\n").unwrap();
    ironvcs::commands::add::execute(vec![
        "src/app/lib.rs".to_string(),
        "src/app/extra.rs".to_string(),
    ])
    .unwrap();
    let pick_hash = ironvcs::commands::commit::execute("feature edit".to_string(), None)
        .unwrap()
        .hash;

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    add_and_commit(
        &temp,
        "src/app/lib.rs",
        "l1-main\nl2\nl3\nl4\n",
        "main edit",
    );

    ironvcs::commands::cherry_pick::execute(pick_hash).expect("non-overlapping pick must merge");
    assert_eq!(
        fs::read_to_string(temp.path().join("src/app/lib.rs")).unwrap(),
        "l1-main\nl2\nl3\nl4-feat\n",
        "cherry-pick must preserve HEAD's non-overlapping edit via 3-way merge"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("src/app/extra.rs")).unwrap(),
        "extra\n"
    );

    // Verify proper recursive nested tree structure (no '/' in root tree entry names).
    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let commit = match store
        .read(&ironvcs::core::ObjectHash::from_hex(head))
        .unwrap()
    {
        ironvcs::core::Object::Commit(c) => c,
        _ => panic!("expected commit"),
    };
    let root_tree = match store.read(&commit.tree).unwrap() {
        ironvcs::core::Object::Tree(t) => t,
        _ => panic!("expected tree"),
    };
    assert!(
        root_tree.entries.iter().all(|e| !e.name.contains('/')),
        "cherry-pick wrote flat '/' path into root tree: {:?}",
        root_tree.entries
    );
    assert!(root_tree
        .entries
        .iter()
        .any(|e| e.name == "src" && e.object_type == "tree"));
}

#[test]
fn test_cherry_pick_refuses_overlapping_conflict_without_moving_head() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "shared.txt", "line1\nline2\n", "base");

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    let pick_hash = add_and_commit(&temp, "shared.txt", "feat-line1\nline2\n", "feat edit");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    let main_head = add_and_commit(&temp, "shared.txt", "main-line1\nline2\n", "main edit");

    let err = ironvcs::commands::cherry_pick::execute(pick_hash)
        .expect_err("overlapping cherry-pick must refuse rather than clobber HEAD");
    assert!(err.internal_message().contains("Cherry-pick conflict in"));
    assert!(err
        .suggestions()
        .iter()
        .any(|s| s.contains("overlaps with changes already on HEAD")));
    assert_eq!(
        err.details().map(|d| d.paths.clone()),
        Some(vec!["shared.txt".to_string()])
    );
    assert_eq!(ironvcs::core::read_head(temp.path()).unwrap(), main_head);
    assert_eq!(
        fs::read_to_string(temp.path().join("shared.txt")).unwrap(),
        "main-line1\nline2\n"
    );
}
