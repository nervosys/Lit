/// Command tests for `lit converge`
///
/// `converge` had no tests at all. It is the command that takes an intent's
/// commits and merges them into the current branch on an agent's behalf, which
/// makes it the one merge path in this tool with no human looking at the
/// result -- and it shared `merge`'s defect of treating "no merge base" as
/// "merge with no base", which reverts every deletion on either side and
/// reports a clean convergence.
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

/// A repository with an intent whose only commit is the root of an unrelated
/// history, which is what converging a fetched or imported branch looks like.
fn repo_with_an_unrelated_intent() -> (TempDir, String) {
    let temp = init_test_repo();

    fs::write(temp.path().join("a.txt"), "ours\n").unwrap();
    fs::write(temp.path().join("gone.txt"), "deleted here\n").unwrap();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    ironvcs::commands::add::execute(vec!["a.txt".to_string(), "gone.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("c0".to_string(), None).unwrap();

    // Delete gone.txt on this branch. There is no `rm`, so the deletion is
    // staged by dropping the index entry.
    let mut index = ironvcs::storage::index::Index::load(temp.path()).unwrap();
    assert!(
        index.remove("gone.txt").is_some(),
        "gone.txt was never staged"
    );
    index.save(temp.path()).unwrap();
    fs::remove_file(temp.path().join("gone.txt")).unwrap();
    ironvcs::commands::commit::execute("c1: delete gone.txt".to_string(), None).unwrap();

    // A parentless commit carrying the original tree, which still has
    // gone.txt in it.
    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let head = ironvcs::core::refs::read_head(temp.path()).unwrap();
    let head_commit = match store
        .read(&ironvcs::core::ObjectHash::from_hex(head))
        .unwrap()
    {
        ironvcs::core::Object::Commit(c) => c,
        other => panic!("HEAD is a {}", other.type_name()),
    };
    // The root tree, reached through c1's parent, so the orphan really does
    // contain the deleted file.
    let root = match store.read(&head_commit.parents[0]).unwrap() {
        ironvcs::core::Object::Commit(c) => c,
        other => panic!("the parent of HEAD is a {}", other.type_name()),
    };
    let orphan = ironvcs::core::Commit::new(
        root.tree.clone(),
        vec![],
        "Another Agent".to_string(),
        "root of an unrelated history".to_string(),
        None,
    );
    let orphan_hash = store.write(&ironvcs::core::Object::Commit(orphan)).unwrap();

    let created = ironvcs::commands::intent::execute_create(
        "converge an unrelated history".to_string(),
        "test-agent".to_string(),
        vec!["a.txt".to_string()],
        ironvcs::commands::intent::IntentPriority::Medium,
        None,
        None,
    )
    .unwrap();
    let intent_id = created.intent_id.expect("intent create returned no id");
    ironvcs::commands::intent::attach_commit(temp.path(), &intent_id, orphan_hash.as_str())
        .unwrap();

    (temp, intent_id)
}

#[test]
fn converging_an_unrelated_history_is_refused_rather_than_merged_without_a_base() {
    let (temp, intent_id) = repo_with_an_unrelated_intent();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let before = ironvcs::core::refs::read_head(temp.path()).unwrap();

    let result = ironvcs::commands::converge::execute(intent_id, None, false, false, None);

    // The assertion that matters is the committed tree, not the working copy,
    // and finding that out is the reason this test was run against the
    // unfixed code before being trusted. The first version asserted on
    // `gone.txt` on disk -- the shape `merge`'s own test uses, because `merge`
    // restores the worktree -- and it went green against the bug, because
    // `converge` writes the merge commit and does not touch the worktree at
    // all. The resurrected file was sitting in HEAD's tree the whole time, so
    // the damage was real, invisible to the assertion, and would have come
    // back at the next checkout. A test that looks in the wrong place is worse
    // than no test: it is a standing claim that this path is covered.
    if let Ok(resp) = &result {
        let committed = tree_paths_at(&temp, resp.commit_hash.as_deref().unwrap());
        assert!(
            !committed.iter().any(|p| p == "gone.txt"),
            "converge committed back a file this branch deleted: tree holds {:?}",
            committed
        );
    }
    let err = result.expect_err("converge merged two unrelated histories");

    // Which refusal, not just that it refused. Converge has several earlier
    // exits -- a non-active intent, an intent with no commits, a scope
    // conflict -- and a test that only asserts `is_err()` would go green on
    // any of them while the merge-base hole stayed open.
    let advice = err.suggestions().join(" | ");
    assert!(
        advice.contains("point where the two histories meet"),
        "converge refused for some other reason: {} / advice: {}",
        err.internal_message(),
        advice
    );
    assert_eq!(
        before,
        ironvcs::core::refs::read_head(temp.path()).unwrap(),
        "converge refused but the branch had already moved"
    );
}

#[test]
fn a_converge_dry_run_does_not_report_a_plan_it_could_not_work_out() {
    let (temp, intent_id) = repo_with_an_unrelated_intent();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // The dry run's `is_ancestor` call was wrapped in `.unwrap_or(false)`,
    // which reported "this will be a 3-way merge" for a repository whose
    // ancestry could not be read at all -- a plan derived from a discarded
    // failure. Replacing it with `?` is what this guards, and in the direction
    // that could regress: a dry run over a *readable* repository must still
    // answer rather than start propagating errors, and must still write
    // nothing. It does not pin the swallowed case, which needs a damaged
    // object; `merge`'s tests cover that shape.
    let resp = ironvcs::commands::converge::execute(intent_id, None, false, true, None)
        .expect("a dry run over a readable repository should not fail");
    assert!(
        !resp.converged,
        "a dry run reported that it converged something"
    );
    assert_eq!(
        before_head(&temp),
        ironvcs::core::refs::read_head(temp.path()).unwrap(),
        "a dry run moved the branch"
    );
}

fn before_head(temp: &TempDir) -> String {
    ironvcs::core::refs::read_head(temp.path()).unwrap()
}

/// The paths in a commit's root tree.
fn tree_paths_at(temp: &TempDir, commit_hash: &str) -> Vec<String> {
    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let commit = match store
        .read(&ironvcs::core::ObjectHash::from_hex(
            commit_hash.to_string(),
        ))
        .unwrap()
    {
        ironvcs::core::Object::Commit(c) => c,
        other => panic!("{} is a {}", commit_hash, other.type_name()),
    };
    match store.read(&commit.tree).unwrap() {
        ironvcs::core::Object::Tree(t) => t.entries.iter().map(|e| e.name.clone()).collect(),
        other => panic!("the commit's tree is a {}", other.type_name()),
    }
}
