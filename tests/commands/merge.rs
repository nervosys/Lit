/// Command tests for `lit merge`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use std::fs;
use tempfile::TempDir;

// Helper to initialize a test repository
fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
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
fn test_merge_fast_forward() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Create a branch and add a commit on it
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(
        temp.path(),
        "feature.txt",
        "feature content",
        "Feature commit",
    );

    // Switch back to main and merge feature (should fast-forward)
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    let result = ironvcs::commands::merge::execute("feature".to_string(), None);
    assert!(result.is_ok(), "Merge should succeed: {:?}", result.err());
    let resp = result.unwrap();
    assert!(resp.merged, "Merge should be marked as merged");
    assert!(resp.fast_forward, "Should be a fast-forward merge");
    assert!(!resp.has_conflicts, "Should have no conflicts");
}

#[test]
fn a_fast_forward_merge_puts_the_merged_file_on_disk() {
    let temp = init_test_repo();
    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "feature.txt", "feature content", "Feature");
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    // The checkout off the branch removes it, which is the state a merge
    // starts from and the reason the file's presence afterwards is the merge's
    // doing and not a leftover.
    assert!(
        !temp.path().join("feature.txt").is_file(),
        "the branch switch should have removed feature.txt before the merge"
    );

    ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();

    assert_eq!(
        std::fs::read_to_string(temp.path().join("feature.txt")).unwrap(),
        "feature content",
        "a fast-forward merge must write the merged branch's files"
    );

    let index = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(
        index.entries.contains_key("feature.txt"),
        "the index must name the merged file, or the next commit drops it"
    );
}

#[test]
fn a_commit_after_a_fast_forward_merge_keeps_the_merged_file() {
    let temp = init_test_repo();
    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "feature.txt", "feature content", "Feature");
    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();

    ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();

    // This is the loss, and it is one step removed from the merge: the merge
    // left the index holding the pre-merge content, so the tree built from it
    // here had no feature.txt in it and history forgot the branch.
    create_commit(temp.path(), "test.txt", "changed", "Work after the merge");

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert!(
        paths.contains(&"feature.txt".to_string()),
        "the commit after a merge must still contain the merged file, got {:?}",
        paths
    );
}

#[test]
fn a_true_merge_puts_both_sides_on_disk() {
    let temp = init_test_repo();
    create_commit(temp.path(), "base.txt", "base", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "theirs.txt", "theirs", "Their side");

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    create_commit(temp.path(), "ours.txt", "ours", "Our side");

    // Divergent now, so this cannot fast-forward and has to build a tree.
    let resp = ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();
    assert!(resp.merged, "the merge should have been made");
    assert!(!resp.fast_forward, "divergent branches cannot fast-forward");

    assert_eq!(
        std::fs::read_to_string(temp.path().join("theirs.txt")).unwrap(),
        "theirs",
        "the merged branch's file must be on disk"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("ours.txt")).unwrap(),
        "ours",
        "our own file must survive the merge"
    );

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    assert_eq!(
        super::test_helpers::paths_in_commit(temp.path(), &head),
        vec![
            "base.txt".to_string(),
            "ours.txt".to_string(),
            "theirs.txt".to_string()
        ],
        "the merge commit must hold both sides"
    );
}

/// A repository where `main` and `feature` conflict on one file, and `feature`
/// also carries a file `main` has never seen.
///
/// That second file is the point. It is the one a conflicted merge used to
/// lose: `merge` recorded it in `conflicts.json` as `added` and then staged
/// nothing, so `resolve --finish` built its tree from an index that had never
/// heard of it.
fn conflicting_repo() -> TempDir {
    let temp = init_test_repo();

    create_commit(temp.path(), "shared.txt", "base", "base");
    create_commit(temp.path(), "conflicted.txt", "orig", "add conflicted");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    create_commit(temp.path(), "conflicted.txt", "theirs", "their change");
    create_commit(
        temp.path(),
        "theirs_only.txt",
        "theirs-only",
        "their new file",
    );

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    create_commit(temp.path(), "conflicted.txt", "ours", "our change");

    temp
}

#[test]
fn a_conflicted_merge_writes_a_conflict_list_that_can_be_read_back() {
    let temp = conflicting_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let resp = ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();
    assert!(resp.has_conflicts, "these branches conflict");

    // `conflicts` carried `skip_serializing_if` and no `default`, so every
    // clean or added entry was written without the field and serde refused to
    // read the file back. `resolve` deserializes it before dispatching any
    // subcommand, so the whole command was unreachable -- and a second `merge`
    // is refused while the state exists, which left the repository stuck.
    let path = ironvcs::core::layout::metadata_dir(temp.path())
        .join("merge")
        .join("conflicts.json");
    let data = std::fs::read_to_string(&path).unwrap();
    let parsed: Result<Vec<ironvcs::core::merge::FileMergeResult>, _> = serde_json::from_str(&data);
    assert!(
        parsed.is_ok(),
        "merge must write a conflict list it can read back: {:?}",
        parsed.err()
    );

    let entries = parsed.unwrap();
    assert!(
        entries.iter().any(|e| e.path == "theirs_only.txt"),
        "the incoming-only file should be listed, got {:?}",
        entries.iter().map(|e| &e.path).collect::<Vec<_>>()
    );
}

#[test]
fn finishing_a_conflicted_merge_keeps_the_file_only_the_other_branch_had() {
    let temp = conflicting_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::merge::execute("feature".to_string(), None).unwrap();

    // Staged by the merge, so it survives into the merge commit.
    assert_eq!(
        std::fs::read_to_string(temp.path().join("theirs_only.txt")).unwrap(),
        "theirs-only",
        "a non-conflicting incoming file should be on disk while conflicts are settled"
    );

    ironvcs::commands::resolve::execute(None, Some("ours".to_string()), true, false).unwrap();
    let done = ironvcs::commands::resolve::execute(None, None, false, true).unwrap();
    assert!(done.merge_complete, "the merge should have been finished");

    let head = ironvcs::core::read_head(temp.path()).unwrap();
    let paths = super::test_helpers::paths_in_commit(temp.path(), &head);
    assert_eq!(
        paths,
        vec![
            "conflicted.txt".to_string(),
            "shared.txt".to_string(),
            "theirs_only.txt".to_string()
        ],
        "the merge commit must hold every path from both sides"
    );

    // `--strategy=ours` was asked for, so the conflicted file keeps our side.
    assert_eq!(
        std::fs::read_to_string(temp.path().join("conflicted.txt")).unwrap(),
        "ours"
    );
}

#[test]
fn test_merge_already_up_to_date() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Merge current branch into itself
    let result = ironvcs::commands::merge::execute("main".to_string(), None);
    assert!(
        result.is_ok(),
        "Self-merge should succeed: {:?}",
        result.err()
    );
    let resp = result.unwrap();
    assert!(resp.message.contains("up to date"));
}

#[test]
fn test_merge_with_nonexistent_branch() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "content", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::merge::execute("nonexistent".to_string(), None);
    assert!(result.is_err(), "Merge with nonexistent branch should fail");
}

/// Overwrite a commit object with bytes that are not a commit.
///
/// `exists` still answers true -- the file is there -- and `read` fails. That
/// is the shape of a damaged object on a real disk, and it is the shape
/// `find_merge_base` silently tolerates.
fn corrupt_object(repo_path: &std::path::Path, hash: &str) {
    let (dir, file) = hash.split_at(4);
    let path = repo_path
        .join(".ironvcs")
        .join("objects")
        .join(dir)
        .join(file);
    assert!(path.exists(), "object {} is not where it should be", hash);
    fs::write(&path, b"this is not a commit").unwrap();
}

/// Build a repository whose ancestry has a hole on one side only.
///
///     c0  {a.txt, gone.txt}          <- the true merge base
///      |\
///      | \
///     c1  c3  (feature: adds f.txt)  <- c1 is then corrupted
///      |
///     c2  (main, HEAD: deletes gone.txt)
///
/// The hole has to be on main's path with the real base behind it, and that is
/// the whole point of the fixture. `find_merge_base` compares hashes *before*
/// it reads the object, so corrupting c0 -- the obvious construction -- does
/// not reproduce anything: both frontiers enqueue c0, side B finds it in
/// side A's visited set, and the function returns it. `get_commit_tree` then
/// fails on it and the merge refuses, loudly and correctly.
///
/// With c1 corrupted instead, side A's walk dies at c1 and never reaches c0,
/// side B's walk reaches c0 and finds nothing of A's there, both queues drain,
/// and the function answers `Ok(None)` -- "these histories are unrelated" --
/// about two branches that share a parent.
fn repo_with_a_hole_on_one_side() -> TempDir {
    let temp = init_test_repo();

    create_file(temp.path(), "a.txt", "shared\n");
    create_file(temp.path(), "gone.txt", "deleted on main\n");

    let hidden = {
        let _cwd = super::test_helpers::CwdGuard::new(temp.path());
        ironvcs::commands::add::execute(vec!["a.txt".to_string(), "gone.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("c0".to_string(), None).unwrap();

        ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();

        // c1 on main, the commit that will be unreadable.
        create_file(temp.path(), "m.txt", "main only\n");
        ironvcs::commands::add::execute(vec!["m.txt".to_string()]).unwrap();
        let c1 = ironvcs::commands::commit::execute("c1".to_string(), None).unwrap();

        // c2 on main deletes gone.txt. There is no `rm`, so the deletion is
        // staged the only way the tool allows: drop the index entry.
        let mut index = ironvcs::storage::index::Index::load(temp.path()).unwrap();
        assert!(
            index.remove("gone.txt").is_some(),
            "gone.txt was not staged, so the fixture would not be testing a deletion"
        );
        index.save(temp.path()).unwrap();
        fs::remove_file(temp.path().join("gone.txt")).unwrap();
        ironvcs::commands::commit::execute("c2: delete gone.txt".to_string(), None).unwrap();

        // c3 on feature, branched from c0, touching nothing main touched.
        ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
        create_file(temp.path(), "f.txt", "feature only\n");
        ironvcs::commands::add::execute(vec!["f.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("c3".to_string(), None).unwrap();

        ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
        c1.hash
    };

    corrupt_object(temp.path(), &hidden);
    temp
}

#[test]
fn a_merge_across_a_hole_in_the_ancestry_does_not_resurrect_a_deleted_file() {
    let temp = repo_with_a_hole_on_one_side();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    assert!(
        !temp.path().join("gone.txt").exists(),
        "fixture is wrong: main still has gone.txt before the merge"
    );

    let result = ironvcs::commands::merge::execute("feature".to_string(), None);

    // The merge may refuse -- that is the correct outcome and what the fix
    // produces. What it must never do is report a clean merge that puts back a
    // file this branch deleted. `a.txt` is byte-identical on both sides and
    // `m.txt`/`f.txt` are one-sided additions, so nothing here conflicts: with
    // no merge base, `gone.txt` looks to the merge like a file only the other
    // branch has, which is indistinguishable from an addition.
    if let Ok(resp) = &result {
        assert!(
            !temp.path().join("gone.txt").exists(),
            "the merge brought back a file main deleted, and reported success: \
             merged={} has_conflicts={} commit={:?}",
            resp.merged,
            resp.has_conflicts,
            resp.commit_hash
        );
    }
}

#[test]
fn a_merge_across_a_hole_in_the_ancestry_leaves_the_branch_where_it_was() {
    let temp = repo_with_a_hole_on_one_side();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let before = ironvcs::core::refs::read_head(temp.path()).unwrap();

    let result = ironvcs::commands::merge::execute("feature".to_string(), None);
    assert!(
        result.is_err(),
        "a merge whose ancestry cannot be read reported success: {:?}",
        result.ok()
    );

    // The damage is the write, not the message. A refusal that has already
    // moved the branch is not a refusal.
    let after = ironvcs::core::refs::read_head(temp.path()).unwrap();
    assert_eq!(
        before, after,
        "the merge refused but the branch had already moved"
    );
}

#[test]
fn merging_two_unrelated_histories_is_refused_and_says_so() {
    let temp = init_test_repo();
    create_commit(temp.path(), "a.txt", "ours\n", "c0");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // A second root commit. There is no `checkout --orphan`, so the only way
    // to get two genuinely unrelated histories into one repository -- which is
    // what fetching or importing an unrelated repository produces -- is to
    // write a parentless commit and point a branch at it.
    let store = ironvcs::storage::ObjectStore::new(temp.path());
    let head = ironvcs::core::refs::read_head(temp.path()).unwrap();
    let head_commit = match store
        .read(&ironvcs::core::ObjectHash::from_hex(head.clone()))
        .unwrap()
    {
        ironvcs::core::Object::Commit(c) => c,
        other => panic!("HEAD is a {}", other.type_name()),
    };
    let orphan = ironvcs::core::Commit::new(
        head_commit.tree.clone(),
        vec![],
        "Someone Else".to_string(),
        "root of an unrelated history".to_string(),
        None,
    );
    let orphan_hash = store.write(&ironvcs::core::Object::Commit(orphan)).unwrap();
    ironvcs::core::refs::write_ref(temp.path(), "heads/imported", orphan_hash.as_str()).unwrap();

    let err = ironvcs::commands::merge::execute("imported".to_string(), None)
        .expect_err("a merge between unrelated histories was allowed");

    // `suggestions()` and not the rendered message: `Display` for
    // `LitError::General` is unconditionally "Operation failed", so the
    // authored text reaches the secure log and no caller. An arm in
    // `suggestions` is the only thing that makes an error message reachable.
    let advice = err.suggestions().join(" | ");
    assert!(
        advice.contains("point where the two histories meet"),
        "the refusal did not reach the caller's advice: {}",
        advice
    );
    // The advice must say what state the repository is in. It must NOT say
    // "no ref has moved", which is what this assertion originally pinned:
    // that phrasing is false when the refusal is reached through `pull`,
    // because `pull` fetches first (`pull.rs:9`) and so arrives here with
    // the objects stored and the remote-tracking ref already moved. The
    // negative assertion is the point of this pair -- a test that only
    // checked for the true clause would pass again the moment someone
    // reinstated the convenient false one alongside it.
    assert!(
        advice.contains("the branch you are on has not moved"),
        "the advice does not say what state the repository is in: {}",
        advice
    );
    assert!(
        !advice.contains("no ref has moved"),
        "the advice claims no ref moved, which is false when this refusal is reached through `pull`: {}",
        advice
    );

    assert_eq!(
        head,
        ironvcs::core::refs::read_head(temp.path()).unwrap(),
        "the merge refused but the branch had already moved"
    );
}
