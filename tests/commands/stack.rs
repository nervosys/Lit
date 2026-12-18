//! End-to-end tests for stacked branch management (`stack push`, `stack show`,
//! `stack list`, and cascading `stack restack`).

use ironvcs::commands::{amend, branch, checkout, commit, init, rebase, resolve, stack, status};
use ironvcs::core::{get_current_branch, read_ref, Object, ObjectHash};
use ironvcs::response::CommandResponse;
use ironvcs::storage::ObjectStore;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn init_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    init::execute(false, Some(temp.path().to_string_lossy().to_string())).unwrap();
    temp
}

fn write_and_commit(repo: &Path, files: &[(&str, &str)], message: &str) -> String {
    let mut paths = Vec::new();
    for (rel, content) in files {
        let full = repo.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
        paths.push((*rel).to_string());
    }
    ironvcs::commands::add::execute(paths).unwrap();
    commit::execute(message.to_string(), None).unwrap();
    ironvcs::core::read_head(repo).unwrap()
}

fn first_parent(repo: &Path, commit_hash: &str) -> Option<String> {
    let store = ObjectStore::new(repo);
    match store
        .read(&ObjectHash::from_hex(commit_hash.to_string()))
        .unwrap()
    {
        Object::Commit(c) => c.parents.first().map(|p| p.to_string()),
        other => panic!("expected commit, got {:?}", other.type_name()),
    }
}

fn commit_chain_len(repo: &Path, tip: &str) -> usize {
    let mut count = 0;
    let mut cur = Some(tip.to_string());
    while let Some(h) = cur {
        count += 1;
        cur = first_parent(repo, &h);
    }
    count
}

#[test]
fn stack_restack_cascades_across_multi_level_stack_when_root_advances() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Build main -> feat-1 -> feat-2 -> feat-3.
    let _m0 = write_and_commit(temp.path(), &[("base.txt", "v0\n")], "M0");

    stack::execute_push("feat-1".to_string()).unwrap();
    let _f1 = write_and_commit(temp.path(), &[("f1.txt", "feat1\n")], "F1");

    stack::execute_push("feat-2".to_string()).unwrap();
    let _f2 = write_and_commit(temp.path(), &[("f2.txt", "feat2\n")], "F2");

    stack::execute_push("feat-3".to_string()).unwrap();
    let _f3 = write_and_commit(temp.path(), &[("f3.txt", "feat3\n")], "F3");

    // Advance main with a new commit M1.
    checkout::execute("main".to_string(), false, false).unwrap();
    let m1 = write_and_commit(
        temp.path(),
        &[("base.txt", "v1\n"), ("upstream.txt", "up\n")],
        "M1",
    );

    // Run restack from the middle of the stack (`feat-2`).
    checkout::execute("feat-2".to_string(), false, false).unwrap();
    let resp = stack::execute_restack().expect("cascading restack should succeed");
    match resp {
        stack::StackResponse::Restack {
            branches,
            up_to_date,
            has_conflicts,
            paused_branch,
            conflicts,
            remaining_branches,
            ..
        } => {
            assert!(!has_conflicts);
            assert!(paused_branch.is_none());
            assert!(conflicts.is_empty());
            assert!(remaining_branches.is_empty());
            assert!(up_to_date.is_empty());
            assert_eq!(branches, vec!["feat-1", "feat-2", "feat-3"]);
        }
        other => panic!("unexpected response: {:?}", other),
    }

    // Original branch (`feat-2`) must be restored with clean status and updated tree.
    assert_eq!(get_current_branch(temp.path()).unwrap(), "feat-2");
    assert_eq!(
        fs::read_to_string(temp.path().join("base.txt")).unwrap(),
        "v1\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("upstream.txt")).unwrap(),
        "up\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("f1.txt")).unwrap(),
        "feat1\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("f2.txt")).unwrap(),
        "feat2\n"
    );
    assert!(!temp.path().join("f3.txt").exists());
    let st = status::execute().unwrap();
    assert!(st.staged.is_empty() && st.modified.is_empty() && st.staged_deletions.is_empty());

    // Verify strictly linear rebased ancestry with zero duplicate commits.
    let f1_tip = read_ref(temp.path(), "heads/feat-1").unwrap();
    let f2_tip = read_ref(temp.path(), "heads/feat-2").unwrap();
    let f3_tip = read_ref(temp.path(), "heads/feat-3").unwrap();
    assert_eq!(
        first_parent(temp.path(), &f1_tip).as_deref(),
        Some(m1.as_str())
    );
    assert_eq!(
        first_parent(temp.path(), &f2_tip).as_deref(),
        Some(f1_tip.as_str())
    );
    assert_eq!(
        first_parent(temp.path(), &f3_tip).as_deref(),
        Some(f2_tip.as_str())
    );
    assert_eq!(commit_chain_len(temp.path(), &f3_tip), 5); // M0 -> M1 -> F1' -> F2' -> F3'

    // Check top of stack has every file from all 4 levels.
    checkout::execute("feat-3".to_string(), false, false).unwrap();
    for (file, expected) in [
        ("base.txt", "v1\n"),
        ("upstream.txt", "up\n"),
        ("f1.txt", "feat1\n"),
        ("f2.txt", "feat2\n"),
        ("f3.txt", "feat3\n"),
    ] {
        assert_eq!(
            fs::read_to_string(temp.path().join(file)).unwrap(),
            expected
        );
    }

    // Re-running restack is a clean no-op reporting all branches up to date.
    let second = stack::execute_restack().unwrap();
    match second {
        stack::StackResponse::Restack {
            branches,
            up_to_date,
            has_conflicts,
            ..
        } => {
            assert!(!has_conflicts);
            assert!(branches.is_empty());
            assert_eq!(up_to_date, vec!["feat-1", "feat-2", "feat-3"]);
        }
        other => panic!("unexpected response: {:?}", other),
    }
}

#[test]
fn stack_restack_after_amending_middle_branch_does_not_duplicate_old_base_commits() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let _m0 = write_and_commit(temp.path(), &[("base.txt", "v0\n")], "M0");

    stack::execute_push("feat-1".to_string()).unwrap();
    let _f1_orig = write_and_commit(temp.path(), &[("f1.txt", "draft\n")], "F1 draft");

    stack::execute_push("feat-2".to_string()).unwrap();
    let _f2_orig = write_and_commit(temp.path(), &[("f2.txt", "child\n")], "F2");

    // Amend `feat-1` in place, rewriting `f1.txt`. Without `base_heads`, a naive
    // `rebase feat-1` on `feat-2` would try to replay the old `F1 draft` onto
    // `F1 amended` and fail with an add/add conflict on `f1.txt`.
    checkout::execute("feat-1".to_string(), false, false).unwrap();
    fs::write(temp.path().join("f1.txt"), "amended\n").unwrap();
    ironvcs::commands::add::execute(vec!["f1.txt".to_string()]).unwrap();
    amend::execute(Some("F1 amended".to_string()), None).unwrap();
    let f1_amended = read_ref(temp.path(), "heads/feat-1").unwrap();

    let resp = stack::execute_restack().expect("restack after amend should succeed cleanly");
    match resp {
        stack::StackResponse::Restack {
            branches,
            up_to_date,
            has_conflicts,
            ..
        } => {
            assert!(!has_conflicts);
            assert_eq!(up_to_date, vec!["feat-1"]);
            assert_eq!(branches, vec!["feat-2"]);
        }
        other => panic!("unexpected response: {:?}", other),
    }

    assert_eq!(get_current_branch(temp.path()).unwrap(), "feat-1");
    let f2_tip = read_ref(temp.path(), "heads/feat-2").unwrap();
    assert_eq!(
        first_parent(temp.path(), &f2_tip).as_deref(),
        Some(f1_amended.as_str())
    );
    assert_eq!(commit_chain_len(temp.path(), &f2_tip), 3); // M0 -> F1' -> F2'

    checkout::execute("feat-2".to_string(), false, false).unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("f1.txt")).unwrap(),
        "amended\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("f2.txt")).unwrap(),
        "child\n"
    );
}

#[test]
fn stack_restack_handles_branching_stacks_and_empty_child_fast_forward() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let _m0 = write_and_commit(temp.path(), &[("base.txt", "v0\n")], "M0");

    stack::execute_push("feat-1".to_string()).unwrap();
    let _f1 = write_and_commit(temp.path(), &[("f1.txt", "one\n")], "F1");

    // Fork two independent children plus one zero-commit child off `feat-1`.
    stack::execute_push("feat-2a".to_string()).unwrap();
    let _f2a = write_and_commit(temp.path(), &[("f2a.txt", "two-a\n")], "F2a");

    checkout::execute("feat-1".to_string(), false, false).unwrap();
    stack::execute_push("feat-2b".to_string()).unwrap();
    let _f2b = write_and_commit(temp.path(), &[("f2b.txt", "two-b\n")], "F2b");

    checkout::execute("feat-1".to_string(), false, false).unwrap();
    stack::execute_push("feat-empty".to_string()).unwrap();

    // Advance main.
    checkout::execute("main".to_string(), false, false).unwrap();
    let m1 = write_and_commit(temp.path(), &[("main2.txt", "m1\n")], "M1");

    // Restack while checked out on the zero-commit child `feat-empty`.
    checkout::execute("feat-empty".to_string(), false, false).unwrap();
    let resp = stack::execute_restack().expect("branching stack restack should succeed");
    match resp {
        stack::StackResponse::Restack {
            branches,
            has_conflicts,
            ..
        } => {
            assert!(!has_conflicts);
            assert_eq!(branches, vec!["feat-1", "feat-2a", "feat-2b", "feat-empty"]);
        }
        other => panic!("unexpected response: {:?}", other),
    }

    let f1_tip = read_ref(temp.path(), "heads/feat-1").unwrap();
    let f2a_tip = read_ref(temp.path(), "heads/feat-2a").unwrap();
    let f2b_tip = read_ref(temp.path(), "heads/feat-2b").unwrap();
    let fempty_tip = read_ref(temp.path(), "heads/feat-empty").unwrap();

    assert_eq!(
        first_parent(temp.path(), &f1_tip).as_deref(),
        Some(m1.as_str())
    );
    assert_eq!(
        first_parent(temp.path(), &f2a_tip).as_deref(),
        Some(f1_tip.as_str())
    );
    assert_eq!(
        first_parent(temp.path(), &f2b_tip).as_deref(),
        Some(f1_tip.as_str())
    );
    assert_eq!(
        fempty_tip, f1_tip,
        "zero-commit child should fast-forward directly to its restacked base"
    );

    // Current branch (`feat-empty`) must have the fast-forwarded tree on disk.
    assert_eq!(get_current_branch(temp.path()).unwrap(), "feat-empty");
    assert_eq!(
        fs::read_to_string(temp.path().join("main2.txt")).unwrap(),
        "m1\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("f1.txt")).unwrap(),
        "one\n"
    );
    let st = status::execute().unwrap();
    assert!(st.staged.is_empty() && st.modified.is_empty() && st.staged_deletions.is_empty());
}

#[test]
fn stack_restack_pauses_on_conflict_and_completes_after_resolve_and_continue() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let _m0 = write_and_commit(temp.path(), &[("shared.txt", "line1\nline2\n")], "M0");

    stack::execute_push("feat-1".to_string()).unwrap();
    let _f1 = write_and_commit(
        temp.path(),
        &[("shared.txt", "line1\nfeat1-change\n")],
        "F1 conflicting edit",
    );

    stack::execute_push("feat-2".to_string()).unwrap();
    let _f2 = write_and_commit(temp.path(), &[("f2.txt", "child\n")], "F2");

    // Make a conflicting edit on `main`.
    checkout::execute("main".to_string(), false, false).unwrap();
    let m1 = write_and_commit(
        temp.path(),
        &[("shared.txt", "line1\nmain-change\n")],
        "M1 conflicting edit",
    );

    // Start restack from `feat-2`. It should pause on `feat-1` and report `feat-2` remaining.
    checkout::execute("feat-2".to_string(), false, false).unwrap();
    let paused = stack::execute_restack().expect("conflict should return paused response");
    match paused {
        stack::StackResponse::Restack {
            branches,
            has_conflicts,
            paused_branch,
            conflicts,
            remaining_branches,
            ..
        } => {
            assert!(has_conflicts);
            assert!(branches.is_empty());
            assert_eq!(paused_branch.as_deref(), Some("feat-1"));
            assert_eq!(remaining_branches, vec!["feat-2"]);
            assert_eq!(conflicts.len(), 1);
            assert_eq!(conflicts[0].path, "shared.txt");
        }
        other => panic!("unexpected response: {:?}", other),
    }

    assert_eq!(
        get_current_branch(temp.path()).unwrap(),
        "feat-1",
        "repo must remain on the conflicting branch for resolution"
    );

    // Re-running restack while the rebase is paused must be refused.
    let while_paused = stack::execute_restack().expect_err("cannot restack during active rebase");
    assert!(while_paused
        .internal_message()
        .contains("already in progress"));

    // Resolve the conflict (taking feat-1's edit = `theirs`) and finish `feat-1` via `rebase --continue`.
    resolve::execute(
        Some("shared.txt".to_string()),
        Some("theirs".to_string()),
        false,
        false,
    )
    .unwrap();
    let cont = rebase::execute(None, false, None, false, true).unwrap();
    assert!(!cont.has_conflicts);
    assert_eq!(cont.rebased_commits, 1);

    let f1_tip = read_ref(temp.path(), "heads/feat-1").unwrap();
    assert_eq!(
        first_parent(temp.path(), &f1_tip).as_deref(),
        Some(m1.as_str())
    );

    // Now re-run `stack restack` to finish the rest of the cascade (`feat-2`).
    let resumed = stack::execute_restack().expect("restack resume should complete cleanly");
    match resumed {
        stack::StackResponse::Restack {
            branches,
            up_to_date,
            has_conflicts,
            paused_branch,
            remaining_branches,
            ..
        } => {
            assert!(!has_conflicts);
            assert!(paused_branch.is_none());
            assert!(remaining_branches.is_empty());
            assert_eq!(up_to_date, vec!["feat-1"]);
            assert_eq!(branches, vec!["feat-2"]);
        }
        other => panic!("unexpected response: {:?}", other),
    }

    let f2_tip = read_ref(temp.path(), "heads/feat-2").unwrap();
    assert_eq!(
        first_parent(temp.path(), &f2_tip).as_deref(),
        Some(f1_tip.as_str())
    );
    checkout::execute("feat-2".to_string(), false, false).unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("shared.txt")).unwrap(),
        "line1\nfeat1-change\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("f2.txt")).unwrap(),
        "child\n"
    );
}

#[test]
fn stack_restack_refuses_dirty_worktree_missing_base_cycles_and_warns_on_deleted_child() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let _m0 = write_and_commit(temp.path(), &[("base.txt", "v0\n")], "M0");

    stack::execute_push("feat-1".to_string()).unwrap();
    let f1_orig = write_and_commit(temp.path(), &[("f1.txt", "one\n")], "F1");

    stack::execute_push("feat-2".to_string()).unwrap();
    let _f2_orig = write_and_commit(temp.path(), &[("f2.txt", "two\n")], "F2");

    checkout::execute("main".to_string(), false, false).unwrap();
    let _m1 = write_and_commit(temp.path(), &[("main2.txt", "m1\n")], "M1");

    // 1. Dirty worktree must be refused with curated suggestion and untouched refs.
    fs::write(temp.path().join("base.txt"), "dirty\n").unwrap();
    let dirty_err = stack::execute_restack().expect_err("dirty worktree must fail");
    assert!(dirty_err
        .internal_message()
        .contains("Cannot restack with uncommitted changes"));
    assert!(dirty_err
        .suggestions()
        .iter()
        .any(|s| s.contains("working tree and index must be clean")));
    assert_eq!(
        dirty_err.details().map(|d| d.paths.clone()),
        Some(vec!["base.txt".to_string()])
    );
    assert_eq!(read_ref(temp.path(), "heads/feat-1").unwrap(), f1_orig);
    // Restore clean working tree.
    fs::write(temp.path().join("base.txt"), "v0\n").unwrap();

    // 2. Deleted child branch (`feat-2`) is skipped with a structured warning while
    //    `feat-1` still restacks cleanly.
    branch::execute(Some("feat-2".to_string()), true, false).unwrap();
    let resp = stack::execute_restack().expect("deleted leaf branch should warn and continue");
    let warnings = resp.warnings();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("feat-2") && w.contains("no longer exists")),
        "expected warning for deleted branch, got {:?}",
        warnings
    );
    match resp {
        stack::StackResponse::Restack { branches, .. } => {
            assert_eq!(branches, vec!["feat-1"]);
        }
        other => panic!("unexpected response: {:?}", other),
    }

    // 3. Missing base branch aborts pre-flight before rewriting any ref.
    let stack_json = ironvcs::core::layout::metadata_dir(temp.path()).join("stack.json");
    fs::write(&stack_json, r#"{"bases":{"feat-1":"ghost-base"}}"#).unwrap();
    let missing_base_err = stack::execute_restack().expect_err("missing base must fail");
    assert!(missing_base_err
        .internal_message()
        .contains("because its base branch"));
    assert!(missing_base_err
        .suggestions()
        .iter()
        .any(|s| s.contains("base branch ref that no longer exists")));

    // 4. Cycle in `stack.json` is refused by both `stack restack` and `stack show`.
    fs::write(
        &stack_json,
        r#"{"bases":{"feat-1":"main","main":"feat-1"}}"#,
    )
    .unwrap();
    let cycle_restack = stack::execute_restack().expect_err("cycle must fail in restack");
    assert!(cycle_restack
        .internal_message()
        .contains("Stack metadata contains a cycle"));
    assert!(cycle_restack
        .suggestions()
        .iter()
        .any(|s| s.contains("circular base relationship")));

    let cycle_show = stack::execute_show().expect_err("cycle must fail in show");
    assert!(cycle_show
        .internal_message()
        .contains("Stack metadata contains a cycle"));
}
