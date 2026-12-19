/// Command tests for `lit revert`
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

fn add_and_commit(temp: &TempDir, filename: &str, content: &str, msg: &str) -> String {
    create_file(temp.path(), filename, content);
    ironvcs::commands::add::execute(vec![filename.to_string()]).unwrap();
    let resp = ironvcs::commands::commit::execute(msg.to_string(), None).unwrap();
    resp.hash
}

#[test]
fn test_revert_commit() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "base.txt", "base content", "initial");
    let target_hash = add_and_commit(&temp, "added.txt", "added content", "add file");

    assert!(temp.path().join("added.txt").exists());

    let result = ironvcs::commands::revert::execute(target_hash);
    assert!(result.is_ok(), "Revert should succeed: {:?}", result.err());
}

#[test]
fn test_revert_invalid_target() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let result = ironvcs::commands::revert::execute("nonexistent".to_string());
    assert!(result.is_err(), "Revert of invalid target should fail");
}

#[test]
fn test_revert_three_way_merges_non_overlapping_later_edits_and_writes_nested_trees() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::create_dir_all(temp.path().join("src/app")).unwrap();
    add_and_commit(&temp, "src/app/lib.rs", "l1\nl2\nl3\nl4\n", "C0");
    let bad = add_and_commit(&temp, "src/app/lib.rs", "l1-bad\nl2\nl3\nl4\n", "C1 bad");
    add_and_commit(
        &temp,
        "src/app/lib.rs",
        "l1-bad\nl2\nl3\nl4-keep\n",
        "C2 keep",
    );

    ironvcs::commands::revert::execute(bad).expect("non-overlapping revert must merge");
    assert_eq!(
        fs::read_to_string(temp.path().join("src/app/lib.rs")).unwrap(),
        "l1\nl2\nl3\nl4-keep\n",
        "revert must undo C1 while preserving C2's non-overlapping edit"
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
        "revert wrote flat '/' path into root tree: {:?}",
        root_tree.entries
    );
    assert!(root_tree
        .entries
        .iter()
        .any(|e| e.name == "src" && e.object_type == "tree"));
}

#[test]
fn test_revert_refuses_overlapping_conflict_without_moving_head() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "shared.txt", "orig\n", "C0");
    let c1 = add_and_commit(&temp, "shared.txt", "c1\n", "C1");
    let c2 = add_and_commit(&temp, "shared.txt", "c2\n", "C2");

    let err = ironvcs::commands::revert::execute(c1)
        .expect_err("overlapping revert must refuse rather than clobber C2");
    assert!(err.internal_message().contains("Revert conflict in"));
    assert!(err
        .suggestions()
        .iter()
        .any(|s| s.contains("overlap with the commit being reverted")));
    assert_eq!(
        err.details().map(|d| d.paths.clone()),
        Some(vec!["shared.txt".to_string()])
    );
    assert_eq!(ironvcs::core::read_head(temp.path()).unwrap(), c2);
    assert_eq!(
        fs::read_to_string(temp.path().join("shared.txt")).unwrap(),
        "c2\n"
    );
}
