/// Command tests for `lit rebase`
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
fn test_rebase_non_interactive() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create base commit, then branch
    let _base_hash = add_and_commit(&temp, "base.txt", "base", "base commit");
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    // Add commit on main
    add_and_commit(&temp, "main-update.txt", "main work", "main commit");

    // Switch to feature and add commit
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(&temp, "feat.txt", "feature work", "feature commit");

    // Rebase feature onto main (non-interactive)
    let result = ironvcs::commands::rebase::execute(
        Some("main".to_string()),
        false, // not interactive
        None,  // no --onto
        false, // not abort
        false, // not continue
    );
    assert!(result.is_ok(), "Rebase should succeed: {:?}", result.err());
}

/// Build `count` commits on the current branch, each adding one file.
fn shared_history(temp: &TempDir, count: usize) {
    for i in 1..=count {
        add_and_commit(
            temp,
            &format!("shared{i}.txt"),
            &format!("s{i}"),
            &format!("shared{i}"),
        );
    }
}

/// Put `feature` one commit ahead of the fork, and `main` one ahead too.
fn diverge(temp: &TempDir) {
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(temp, "feat.txt", "f", "feature work");
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    add_and_commit(temp, "main.txt", "m", "main work");
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
}

#[test]
fn a_rebase_replays_only_the_commits_unique_to_the_branch() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 3);
    diverge(&temp);

    let resp =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();

    // One commit is unique to `feature`. The stop condition used to be the
    // upstream *tip*, which is not an ancestor of a diverged branch, so the
    // walk ran to the root and replayed all four -- duplicating every shared
    // commit under a new hash and reporting the duplication as the work done.
    assert_eq!(
        resp.rebased_commits, 1,
        "only the branch's own commit should be replayed"
    );

    let log = ironvcs::commands::log::execute(20, false).unwrap();
    let messages: Vec<&str> = log.commits.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(
        messages,
        vec!["feature work", "main work", "shared3", "shared2", "shared1"],
        "history must be linear with nothing duplicated"
    );
}

#[test]
fn a_rebase_puts_the_new_base_content_on_disk() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 1);
    diverge(&temp);

    assert!(
        !temp.path().join("main.txt").is_file(),
        "main.txt belongs to the upstream and should not be here before the rebase"
    );

    ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(temp.path().join("main.txt")).unwrap(),
        "m",
        "the rebase must write the new base's content"
    );

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("main.txt"),
        "the index must name it, or the next commit drops it"
    );
}

#[test]
fn a_commit_after_a_rebase_keeps_the_new_base_content() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 1);
    diverge(&temp);

    ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
        .unwrap();

    // The loss was here rather than in the rebase itself: a stale index meant
    // the next tree was built without the rebased-onto content.
    add_and_commit(&temp, "after.txt", "a", "work after the rebase");

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert!(
        paths.contains(&"main.txt".to_string()),
        "the commit after a rebase must still hold the new base's files, got {paths:?}"
    );
}

#[test]
fn a_branch_behind_its_upstream_has_nothing_to_rebase() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    shared_history(&temp, 1);
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    add_and_commit(&temp, "ahead.txt", "x", "main moves on");
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();

    // `feature` has no commits of its own, so there is nothing to replay. With
    // the old stop condition the walk ran past the fork to the root and
    // replayed the shared commit on top of the upstream, duplicating it.
    let resp =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert_eq!(resp.rebased_commits, 0, "nothing is unique to this branch");

    let log = ironvcs::commands::log::execute(20, false).unwrap();
    assert_eq!(
        log.commits.len(),
        1,
        "the branch should be untouched, not given a duplicate commit"
    );
}

#[test]
fn test_rebase_abort_no_session() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let result = ironvcs::commands::rebase::execute(
        None, // no base: --abort must not need one
        false, None, true, // abort
        false,
    );
    assert!(result.is_err(), "Abort without active rebase should fail");
}

#[test]
fn test_rebase_continue_no_session() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let result = ironvcs::commands::rebase::execute(
        None, // no base: --continue must not need one
        false, None, false, true, // continue
    );
    assert!(
        result.is_err(),
        "Continue without active rebase should fail"
    );
}

/// A rebase that is not `--abort` or `--continue` still needs a base, and must
/// say so. Making `base` optional to let `--abort` work without one risks the
/// opposite defect: a missing base silently defaulting to something.
#[test]
fn a_rebase_without_a_base_is_refused_with_a_reason() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "f.txt", "x", "first");

    let err = ironvcs::commands::rebase::execute(None, false, None, false, false)
        .expect_err("a plain rebase with no base must be refused");
    let suggestions = err.suggestions();
    assert!(
        suggestions.iter().any(|s| s.contains("rebase <base>")),
        "the refusal has to name the form that works, or the caller learns nothing: {:?}",
        suggestions
    );
}

#[test]
fn rebase_auto_merges_non_overlapping_changes_in_the_same_file() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(
        &temp,
        "doc.txt",
        "line1\nline2\nline3\nline4\nline5\n",
        "base",
    );
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    // Main inserts two lines at the top (shifting line numbers).
    add_and_commit(
        &temp,
        "doc.txt",
        "header1\nheader2\nline1\nline2\nline3\nline4\nline5\n",
        "main adds header",
    );

    // Feature edits the bottom line.
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(
        &temp,
        "doc.txt",
        "line1\nline2\nline3\nline4\nline5-feature\n",
        "feature updates footer",
    );

    let resp =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert!(!resp.has_conflicts, "non-overlapping edits must auto-merge");
    assert_eq!(resp.rebased_commits, 1);

    let on_disk = fs::read_to_string(temp.path().join("doc.txt")).unwrap();
    assert_eq!(
        on_disk,
        "header1\nheader2\nline1\nline2\nline3\nline4\nline5-feature\n"
    );
}

#[test]
fn conflicted_rebase_pauses_refuses_premature_continue_and_completes_via_resolve() {
    use std::process::Command;

    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "shared.txt", "line1\noriginal\nline3\n", "base");
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    // Main modifies shared.txt and adds upstream.txt.
    create_file(temp.path(), "shared.txt", "line1\nmain version\nline3\n");
    create_file(temp.path(), "upstream.txt", "from main\n");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute("main change".to_string(), None).unwrap();

    // Feature modifies the same line of shared.txt and adds nested sub/feat.txt.
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_file(temp.path(), "shared.txt", "line1\nfeature version\nline3\n");
    fs::create_dir_all(temp.path().join("sub")).unwrap();
    create_file(temp.path(), "sub/feat.txt", "nested feature file\n");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute("feature change".to_string(), None).unwrap();

    // 1. Rebase pauses with structured conflict info and conflict markers on disk.
    let paused =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert!(paused.has_conflicts, "rebase should pause on conflict");
    assert_eq!(paused.rebased_commits, 0);
    assert!(paused.paused_commit.is_some());
    assert_eq!(paused.conflicts.len(), 1);
    assert_eq!(paused.conflicts[0].path, "shared.txt");

    let marked = fs::read_to_string(temp.path().join("shared.txt")).unwrap();
    assert!(
        marked.contains("<<<<<<< HEAD (new base)"),
        "marked:\n{marked}"
    );
    assert!(marked.contains("main version"));
    assert!(marked.contains("======="));
    assert!(marked.contains("feature version"));
    assert!(marked.contains(">>>>>>> "));
    // Non-conflicting files from both sides are staged and on disk while paused.
    assert_eq!(
        fs::read_to_string(temp.path().join("upstream.txt")).unwrap(),
        "from main\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("sub/feat.txt")).unwrap(),
        "nested feature file\n"
    );

    // 2. Starting another rebase while paused is refused with curated suggestions.
    let dup_err =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .expect_err("second rebase while paused must be refused");
    assert!(
        dup_err
            .suggestions()
            .iter()
            .any(|s| s.contains("rebase --continue")),
        "suggestions: {:?}",
        dup_err.suggestions()
    );

    // 3. Premature `rebase --continue` through the real binary surfaces details.paths
    //    and actionable suggestions (verifying caller-visible sanitized output).
    let premature = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(temp.path())
        .args(["rebase", "--continue"])
        .output()
        .expect("binary should run");
    assert!(
        !premature.status.success(),
        "premature continue must fail while conflicts remain"
    );
    let err_json: serde_json::Value =
        serde_json::from_slice(&premature.stderr).expect("CLI should emit JSON error envelope");
    assert_eq!(err_json["status"], "error");
    assert_eq!(err_json["error"]["details"]["paths"][0], "shared.txt");
    let suggestions = err_json["error"]["suggestions"].as_array().unwrap();
    assert!(
        suggestions
            .iter()
            .any(|s| s.as_str().unwrap_or("").contains("resolve <file>")),
        "missing resolve guidance: {:?}",
        suggestions
    );

    // 4. Resolve via `resolve shared.txt --strategy=theirs`, then `rebase --continue`.
    let resolved = ironvcs::commands::resolve::execute(
        Some("shared.txt".to_string()),
        Some("theirs".to_string()),
        false,
        false,
    )
    .unwrap();
    assert_eq!(resolved.resolved_files, vec!["shared.txt".to_string()]);
    assert_eq!(resolved.remaining_conflicts, 0);
    assert!(!resolved.merge_complete);
    assert_eq!(
        fs::read_to_string(temp.path().join("shared.txt")).unwrap(),
        "line1\nfeature version\nline3\n"
    );

    let done = ironvcs::commands::rebase::execute(None, false, None, false, true).unwrap();
    assert!(!done.has_conflicts);
    assert_eq!(done.rebased_commits, 1);
    assert!(
        !temp.path().join(".ironvcs").join("rebase").exists(),
        "rebase state directory must be cleaned up on completion"
    );

    // Final committed tree holds all three paths including nested sub/feat.txt.
    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert_eq!(
        paths,
        vec![
            "shared.txt".to_string(),
            "sub/feat.txt".to_string(),
            "upstream.txt".to_string()
        ]
    );
    let log = ironvcs::commands::log::execute(10, false).unwrap();
    let messages: Vec<&str> = log.commits.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(messages, vec!["feature change", "main change", "base"]);
}

#[test]
fn conflicted_rebase_can_be_resolved_by_manual_edit_and_add() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "notes.txt", "alpha\nbase\nomega\n", "base");
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    add_and_commit(&temp, "notes.txt", "alpha\nfrom-main\nomega\n", "main edit");

    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(
        &temp,
        "notes.txt",
        "alpha\nfrom-feature\nomega\n",
        "feature edit",
    );

    let paused =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert!(paused.has_conflicts);

    // Staging the file while conflict markers are still present MUST NOT clear the conflict.
    ironvcs::commands::add::execute(vec!["notes.txt".to_string()]).unwrap();
    assert!(
        ironvcs::commands::rebase::execute(None, false, None, false, true).is_err(),
        "add must not clear conflict while markers remain"
    );

    // Hand-edit to keep BOTH sides' content, remove markers, stage with `add`, then continue.
    create_file(
        temp.path(),
        "notes.txt",
        "alpha\nfrom-main + from-feature\nomega\n",
    );
    ironvcs::commands::add::execute(vec!["notes.txt".to_string()]).unwrap();

    let done = ironvcs::commands::rebase::execute(None, false, None, false, true).unwrap();
    assert!(!done.has_conflicts);
    assert_eq!(done.rebased_commits, 1);
    assert_eq!(
        fs::read_to_string(temp.path().join("notes.txt")).unwrap(),
        "alpha\nfrom-main + from-feature\nomega\n"
    );
    let status = ironvcs::commands::status::execute().unwrap();
    assert!(status.clean, "worktree should be clean after rebase");
}

#[test]
fn multi_commit_conflicted_rebase_resumes_through_second_conflict_via_resolve_continue() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "a.txt", "base-a\n");
    create_file(temp.path(), "b.txt", "base-b\n");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute("base".to_string(), None).unwrap();

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    // Main modifies both a.txt and b.txt.
    create_file(temp.path(), "a.txt", "main-a\n");
    create_file(temp.path(), "b.txt", "main-b\n");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute("main updates both".to_string(), None).unwrap();

    // Feature makes TWO commits: F1 conflicts on a.txt; F2 conflicts on b.txt and adds c.txt.
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(&temp, "a.txt", "feat-a\n", "F1: edit a");
    create_file(temp.path(), "b.txt", "feat-b\n");
    create_file(temp.path(), "c.txt", "feat-c\n");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute("F2: edit b and add c".to_string(), None).unwrap();

    // Rebase pauses on F1 (a.txt).
    let pause1 =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert!(pause1.has_conflicts);
    assert_eq!(pause1.rebased_commits, 0);
    assert_eq!(pause1.conflicts[0].path, "a.txt");

    // Resolve a.txt with theirs and resume via `resolve --continue` -> pauses on F2 (b.txt).
    ironvcs::commands::resolve::execute(
        Some("a.txt".to_string()),
        Some("theirs".to_string()),
        false,
        false,
    )
    .unwrap();
    let pause2 = ironvcs::commands::resolve::execute(None, None, false, true).unwrap();
    assert!(
        !pause2.merge_complete,
        "F2 should pause on b.txt conflict: {:?}",
        pause2
    );
    assert_eq!(pause2.remaining_conflicts, 1);

    // Resolve b.txt with ours and finish via `resolve --continue`.
    ironvcs::commands::resolve::execute(
        Some("b.txt".to_string()),
        Some("ours".to_string()),
        false,
        false,
    )
    .unwrap();
    let finish = ironvcs::commands::resolve::execute(None, None, false, true).unwrap();
    assert!(finish.merge_complete, "rebase should complete after F2");

    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "feat-a\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("b.txt")).unwrap(),
        "main-b\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("c.txt")).unwrap(),
        "feat-c\n"
    );

    let log = ironvcs::commands::log::execute(10, false).unwrap();
    let messages: Vec<&str> = log.commits.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(
        messages,
        vec![
            "F2: edit b and add c",
            "F1: edit a",
            "main updates both",
            "base"
        ]
    );
}

#[test]
fn rebase_abort_mid_conflict_restores_branch_worktree_and_index() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    add_and_commit(&temp, "shared.txt", "base\n", "base");
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    create_file(temp.path(), "shared.txt", "main-val\n");
    create_file(temp.path(), "main-only.txt", "only on main\n");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute("main diverges".to_string(), None).unwrap();

    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(&temp, "first.txt", "clean first commit\n", "F1 clean");
    let orig_head = add_and_commit(&temp, "shared.txt", "feat-val\n", "F2 conflicts");

    // F1 replays cleanly, F2 pauses on conflict (writing main-only.txt and markers to disk).
    let paused =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert!(paused.has_conflicts);
    assert_eq!(paused.rebased_commits, 1);
    assert!(temp.path().join("main-only.txt").exists());

    // Abort must undo everything back to `orig_head`.
    let aborted = ironvcs::commands::rebase::execute(None, false, None, true, false).unwrap();
    assert!(!aborted.has_conflicts);
    assert_eq!(ironvcs::core::read_head(temp.path()).unwrap(), orig_head);
    assert!(
        !temp.path().join("main-only.txt").exists(),
        "abort must remove files pulled in from the new base"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("shared.txt")).unwrap(),
        "feat-val\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("first.txt")).unwrap(),
        "clean first commit\n"
    );
    assert!(!temp.path().join(".ironvcs").join("rebase").exists());
    let status = ironvcs::commands::status::execute().unwrap();
    assert!(status.clean, "worktree must be clean after rebase --abort");
}

#[test]
fn conflicted_rebase_handles_delete_modify_and_interactive_reword() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    create_file(temp.path(), "keep.txt", "keep\n");
    create_file(temp.path(), "legacy.txt", "old\n");
    ironvcs::commands::add::execute(vec![".".to_string()]).unwrap();
    ironvcs::commands::commit::execute("base".to_string(), None).unwrap();

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

    // Main deletes legacy.txt from index and commits.
    let mut index = ironvcs::storage::Index::load(temp.path()).unwrap();
    index.entries.remove("legacy.txt");
    index.save(temp.path()).unwrap();
    fs::remove_file(temp.path().join("legacy.txt")).unwrap();
    ironvcs::commands::commit::execute("main removes legacy".to_string(), None).unwrap();

    // Feature modifies legacy.txt.
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    add_and_commit(&temp, "legacy.txt", "updated by feature\n", "orig feat msg");

    // Start interactive rebase and edit todo.json to `reword` the commit.
    let start =
        ironvcs::commands::rebase::execute(Some("main".to_string()), true, None, false, false)
            .unwrap();
    assert!(!start.has_conflicts);
    let todo_path = temp
        .path()
        .join(".ironvcs")
        .join("rebase")
        .join("todo.json");
    let mut todo: Vec<ironvcs::commands::rebase::RebaseTodoEntry> =
        serde_json::from_str(&fs::read_to_string(&todo_path).unwrap()).unwrap();
    todo[0].action = "reword".to_string();
    todo[0].message = "Reworded after delete-modify conflict".to_string();
    fs::write(&todo_path, serde_json::to_string_pretty(&todo).unwrap()).unwrap();

    // Continuing interactive rebase pauses on the delete/modify conflict.
    let paused = ironvcs::commands::rebase::execute(None, false, None, false, true).unwrap();
    assert!(paused.has_conflicts);
    assert_eq!(paused.conflicts[0].path, "legacy.txt");

    // Choosing `ours` accepts main's deletion of legacy.txt cleanly.
    let resolved = ironvcs::commands::resolve::execute(
        Some("legacy.txt".to_string()),
        Some("ours".to_string()),
        false,
        false,
    )
    .unwrap();
    assert_eq!(resolved.remaining_conflicts, 0);
    assert!(!temp.path().join("legacy.txt").exists());

    let done = ironvcs::commands::rebase::execute(None, false, None, false, true).unwrap();
    assert!(!done.has_conflicts);
    assert_eq!(done.rebased_commits, 1);

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert_eq!(paths, vec!["keep.txt".to_string()]);
    let log = ironvcs::commands::log::execute(5, false).unwrap();
    assert_eq!(
        log.commits[0].message,
        "Reworded after delete-modify conflict"
    );
}
