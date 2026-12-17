//! Tests for `ironvcs reword` including `--target <commit>` ancestor rewriting.

use ironvcs::core::{read_head, Commit, Object, ObjectHash};
use ironvcs::storage::ObjectStore;
use serde_json::{json, Value};
use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn read_commit(store: &ObjectStore, hex: &str) -> Commit {
    match store.read(&ObjectHash::from_hex(hex.to_string())).unwrap() {
        Object::Commit(c) => c,
        other => panic!("expected commit at {hex}, got {other:?}"),
    }
}

#[test]
fn reword_target_rewrites_ancestor_and_replays_descendants_preserving_trees_and_metadata() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // C1
    fs::write(temp.path().join("a.txt"), "one\n").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    let c1 = ironvcs::commands::commit::execute("first commit".to_string(), None).unwrap();

    // C2 with metadata
    fs::write(temp.path().join("b.txt"), "two\n").unwrap();
    ironvcs::commands::add::execute(vec!["b.txt".to_string()]).unwrap();
    let c2 = ironvcs::commands::commit::execute_at_with_metadata(
        temp.path().to_path_buf(),
        "second commit".to_string(),
        None,
        Some(json!({ "agent_id": "agent-two", "task_id": "task-2" })),
    )
    .unwrap();

    // C3 with metadata
    fs::write(temp.path().join("c.txt"), "three\n").unwrap();
    ironvcs::commands::add::execute(vec!["c.txt".to_string()]).unwrap();
    let c3 = ironvcs::commands::commit::execute_at_with_metadata(
        temp.path().to_path_buf(),
        "third commit".to_string(),
        None,
        Some(json!({ "agent_id": "agent-three", "task_id": "task-3" })),
    )
    .unwrap();

    // Reword C1 (HEAD~2)
    let resp = ironvcs::commands::reword::execute(
        "first commit (reworded)".to_string(),
        Some("HEAD~2".to_string()),
    )
    .unwrap();
    assert_eq!(resp.message, "first commit (reworded)");
    assert_eq!(resp.tree, c1.tree);
    assert_ne!(resp.hash, c1.hash);

    let store = ObjectStore::new(temp.path());
    let new_head_hex = read_head(temp.path()).unwrap();
    assert_ne!(new_head_hex, c3.hash);

    // Inspect replayed C3' -> C2' -> C1'
    let c3_new = read_commit(&store, &new_head_hex);
    assert_eq!(c3_new.message, "third commit");
    assert_eq!(c3_new.tree.as_str(), c3.tree);
    assert_eq!(
        c3_new
            .metadata
            .as_ref()
            .and_then(|m| m["agent_id"].as_str()),
        Some("agent-three")
    );
    assert_eq!(c3_new.parents.len(), 1);

    let c2_new = read_commit(&store, c3_new.parents[0].as_str());
    assert_eq!(c2_new.message, "second commit");
    assert_eq!(c2_new.tree.as_str(), c2.tree);
    assert_eq!(
        c2_new
            .metadata
            .as_ref()
            .and_then(|m| m["agent_id"].as_str()),
        Some("agent-two")
    );
    assert_eq!(c2_new.parents.len(), 1);

    let c1_new_hex = c2_new.parents[0].as_str();
    assert_eq!(c1_new_hex, resp.hash);
    let c1_new = read_commit(&store, c1_new_hex);
    assert_eq!(c1_new.message, "first commit (reworded)");
    assert_eq!(c1_new.tree.as_str(), c1.tree);
    assert!(c1_new.parents.is_empty());

    // Also reword C2' by its explicit full commit hash
    let c2_new_hex = c3_new.parents[0].as_str().to_string();
    let resp2 =
        ironvcs::commands::reword::execute("second commit (by hash)".to_string(), Some(c2_new_hex))
            .unwrap();
    assert_eq!(resp2.message, "second commit (by hash)");

    let final_head = read_commit(&store, &read_head(temp.path()).unwrap());
    assert_eq!(final_head.message, "third commit");
    let final_c2 = read_commit(&store, final_head.parents[0].as_str());
    assert_eq!(final_c2.message, "second commit (by hash)");
    assert_eq!(final_c2.parents[0].as_str(), c1_new_hex);
}

#[test]
fn reword_target_refuses_non_ancestor_commit_with_actionable_suggestions() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("base.txt"), "base\n").unwrap();
    ironvcs::commands::add::execute(vec!["base.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("base".to_string(), None).unwrap();

    // Divergent branch `side`
    ironvcs::commands::branch::execute(Some("side".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("side".to_string(), false, false).unwrap();
    fs::write(temp.path().join("side.txt"), "side\n").unwrap();
    ironvcs::commands::add::execute(vec!["side.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("side commit".to_string(), None).unwrap();

    // Return to main and add a commit
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    fs::write(temp.path().join("main.txt"), "main\n").unwrap();
    ironvcs::commands::add::execute(vec!["main.txt".to_string()]).unwrap();
    let main_head = ironvcs::commands::commit::execute("main commit".to_string(), None).unwrap();

    // Attempt to reword `side` while on `main` through the real CLI binary
    let output = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(temp.path())
        .args(["reword", "should fail", "--target", "side"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let err: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(err["error"]["code"], "INVALID_INPUT");
    let sugg = err["error"]["suggestions"].to_string();
    assert!(
        sugg.contains("first-parent history"),
        "expected curated reword ancestor suggestion, got: {sugg}"
    );

    // HEAD on main must not have moved
    assert_eq!(read_head(temp.path()).unwrap(), main_head.hash);
}

#[test]
fn reword_target_refuses_intervening_merge_but_allows_rewording_head_merge() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("base.txt"), "base\n").unwrap();
    ironvcs::commands::add::execute(vec!["base.txt".to_string()]).unwrap();
    let c1 = ironvcs::commands::commit::execute("base".to_string(), None).unwrap();

    ironvcs::commands::branch::execute(Some("side".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("side".to_string(), false, false).unwrap();
    fs::write(temp.path().join("side.txt"), "side\n").unwrap();
    ironvcs::commands::add::execute(vec!["side.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("side work".to_string(), None).unwrap();

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    fs::write(temp.path().join("main.txt"), "main\n").unwrap();
    ironvcs::commands::add::execute(vec!["main.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("main work".to_string(), None).unwrap();

    // Non-FF merge creating a 2-parent merge commit at HEAD
    ironvcs::commands::merge::execute("side".to_string(), None).unwrap();
    let merge_head = read_head(temp.path()).unwrap();
    let store = ObjectStore::new(temp.path());
    let merge_commit = read_commit(&store, &merge_head);
    assert_eq!(merge_commit.parents.len(), 2);

    // Trying to reword C1 across the merge commit must fail cleanly without moving HEAD
    let output = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(temp.path())
        .args(["reword", "rewrite before merge", "--target", &c1.hash])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let err: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(err["error"]["code"], "INVALID_INPUT");
    let sugg = err["error"]["suggestions"].to_string();
    assert!(
        sugg.contains("merge commit"),
        "expected curated merge-commit refusal suggestion, got: {sugg}"
    );
    assert_eq!(read_head(temp.path()).unwrap(), merge_head);

    // Rewording the merge commit itself (HEAD) succeeds and preserves both parents
    let reworded = ironvcs::commands::reword::execute(
        "clean merge message".to_string(),
        Some("HEAD".to_string()),
    )
    .unwrap();
    assert_eq!(reworded.message, "clean merge message");
    let updated_merge = read_commit(&store, &read_head(temp.path()).unwrap());
    assert_eq!(updated_merge.message, "clean merge message");
    assert_eq!(updated_merge.parents, merge_commit.parents);
}
