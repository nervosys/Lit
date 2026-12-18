//! End-to-end tests for `absorb` — hunk-level attribution, in-memory 3-way
//! commutation verification, `--dry-run`, `--base`, partial file absorption,
//! merge-commit boundaries, and unmatched safety.

use ironvcs::commands::{absorb, add, branch, checkout, commit, init, merge, snapshot, status};
use ironvcs::core::diff::tree_files_by_path;
use ironvcs::core::{read_head, read_ref, Object, ObjectHash};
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
    add::execute(paths).unwrap();
    commit::execute(message.to_string(), None).unwrap();
    read_head(repo).unwrap()
}

fn read_commit_file(repo: &Path, commit_hash: &str, rel_path: &str) -> String {
    let store = ObjectStore::new(repo);
    let commit = match store
        .read(&ObjectHash::from_hex(commit_hash.to_string()))
        .unwrap()
    {
        Object::Commit(c) => c,
        other => panic!("expected commit, got {}", other.type_name()),
    };
    let files = tree_files_by_path(&store, &commit.tree).unwrap();
    let (blob_hash, _) = files
        .get(rel_path)
        .unwrap_or_else(|| panic!("path '{}' missing from commit {}", rel_path, commit_hash));
    match store
        .read(&ObjectHash::from_hex(blob_hash.clone()))
        .unwrap()
    {
        Object::Blob(b) => String::from_utf8(b.content).unwrap(),
        other => panic!("expected blob, got {}", other.type_name()),
    }
}

fn read_commit(repo: &Path, commit_hash: &str) -> ironvcs::core::Commit {
    let store = ObjectStore::new(repo);
    match store
        .read(&ObjectHash::from_hex(commit_hash.to_string()))
        .unwrap()
    {
        Object::Commit(c) => c,
        other => panic!("expected commit, got {}", other.type_name()),
    }
}

#[test]
fn absorb_routes_multiple_hunks_in_same_file_to_distinct_ancestor_commits_and_preserves_metadata() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // C0: create nested `src/app.rs` with `fn a()` and agent metadata.
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(temp.path().join("src/app.rs"), "fn a() {\n    1\n}\n").unwrap();
    let meta = serde_json::json!({
        "agent_id": "agent-alpha",
        "task_id": "task-101",
        "confidence": 0.92,
        "intent": "add fn a"
    });
    let c0_resp = snapshot::execute("C0: add fn a".to_string(), None, Some(meta)).unwrap();
    let c0_orig = c0_resp.hash;

    // C1: prepend a header line (shifting `fn a()` down by 1 line!) and append `fn b()`,
    // plus create `notes.txt`.
    let c1_orig = write_and_commit(
        temp.path(),
        &[
            (
                "src/app.rs",
                "// header\nfn a() {\n    1\n}\nfn b() {\n    2\n}\n",
            ),
            ("notes.txt", "draft\n"),
        ],
        "C1: add header and fn b",
    );

    // C2: unrelated edit to `notes.txt`.
    let c2_orig = write_and_commit(
        temp.path(),
        &[("notes.txt", "final\n")],
        "C2: finalize notes",
    );

    // In working tree (unstaged), edit BOTH `fn a()` (from C0) and `fn b()` (from C1).
    let desired = "// header\nfn a() {\n    100\n}\nfn b() {\n    200\n}\n";
    fs::write(temp.path().join("src/app.rs"), desired).unwrap();

    // 1. `--dry-run` computes the exact plan without modifying HEAD or index.
    let dry = absorb::execute(None, true).expect("dry-run should succeed");
    assert!(dry.unmatched.is_empty());
    assert_eq!(dry.absorbed.len(), 2);
    assert_eq!(dry.absorbed[0].file, "src/app.rs");
    assert_eq!(dry.absorbed[0].target_commit, c0_orig);
    assert_eq!(dry.absorbed[0].hunks, 1);
    assert_eq!(dry.absorbed[1].file, "src/app.rs");
    assert_eq!(dry.absorbed[1].target_commit, c1_orig);
    assert_eq!(dry.absorbed[1].hunks, 1);
    assert_eq!(
        read_head(temp.path()).unwrap(),
        c2_orig,
        "dry-run must not rewrite HEAD"
    );

    // 2. Real absorb rewrites C0 -> C1 -> C2 cleanly and leaves status clean.
    let resp = absorb::execute(None, false).expect("absorb should succeed");
    assert!(resp.unmatched.is_empty());
    assert_eq!(resp.absorbed.len(), 2);
    let c0_new = resp.absorbed[0].target_commit.clone();
    let c1_new = resp.absorbed[1].target_commit.clone();
    let c2_new = read_head(temp.path()).unwrap();

    assert_ne!(c0_new, c0_orig);
    assert_ne!(c1_new, c1_orig);
    assert_ne!(c2_new, c2_orig);

    // Verify commit chain parentage and preserved metadata/messages.
    let c0_obj = read_commit(temp.path(), &c0_new);
    let c1_obj = read_commit(temp.path(), &c1_new);
    let c2_obj = read_commit(temp.path(), &c2_new);
    assert!(c0_obj.parents.is_empty());
    assert_eq!(c1_obj.parents[0].as_str(), c0_new);
    assert_eq!(c2_obj.parents[0].as_str(), c1_new);
    assert_eq!(c0_obj.message, "C0: add fn a");
    assert_eq!(c1_obj.message, "C1: add header and fn b");
    assert_eq!(c2_obj.message, "C2: finalize notes");
    assert_eq!(
        c0_obj
            .metadata
            .as_ref()
            .and_then(|m| m.get("agent_id"))
            .and_then(|v| v.as_str()),
        Some("agent-alpha"),
        "commit metadata must survive absorb rewrite"
    );

    // Verify each rewritten commit's tree has ONLY the hunks that belong to it.
    assert_eq!(
        read_commit_file(temp.path(), &c0_new, "src/app.rs"),
        "fn a() {\n    100\n}\n"
    );
    assert_eq!(
        read_commit_file(temp.path(), &c1_new, "src/app.rs"),
        desired
    );
    assert_eq!(
        read_commit_file(temp.path(), &c2_new, "src/app.rs"),
        desired
    );
    assert_eq!(
        read_commit_file(temp.path(), &c2_new, "notes.txt"),
        "final\n"
    );

    // Working tree and index must now be completely clean.
    let st = status::execute().unwrap();
    assert!(
        st.clean,
        "status should be clean after absorbing all hunks: {:?}",
        st
    );
}

#[test]
fn absorb_respects_base_boundary_and_partially_absorbs_file_leaving_unmatched_hunks_on_disk() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let m0 = write_and_commit(
        temp.path(),
        &[("config.toml", "base_key = 1\n# section\n")],
        "M0",
    );

    checkout::execute("feature".to_string(), true, false).unwrap();
    let _f1 = write_and_commit(
        temp.path(),
        &[("config.toml", "base_key = 1\n# section\nfeat_key = 2\n")],
        "F1: add feat_key",
    );

    // Modify BOTH `base_key` (belongs to `main` = outside `--base main`) and
    // `feat_key` (belongs to `F1` = inside `--base main`), separated by an
    // unchanged line so they form two distinct hunks.
    fs::write(
        temp.path().join("config.toml"),
        "base_key = 99\n# section\nfeat_key = 200\n",
    )
    .unwrap();

    let resp = absorb::execute(Some("main".to_string()), false).unwrap();
    assert_eq!(resp.absorbed.len(), 1);
    assert_eq!(resp.absorbed[0].file, "config.toml");
    assert_eq!(resp.absorbed[0].hunks, 1);
    assert_eq!(resp.unmatched, vec!["config.toml"]);

    // `main` must not move; `F1'` must contain ONLY the absorbed `feat_key` fix.
    assert_eq!(read_ref(temp.path(), "heads/main").unwrap(), m0);
    let f1_new = read_head(temp.path()).unwrap();
    assert_eq!(
        read_commit(temp.path(), &f1_new).parents[0].as_str(),
        m0.as_str()
    );
    assert_eq!(
        read_commit_file(temp.path(), &f1_new, "config.toml"),
        "base_key = 1\n# section\nfeat_key = 200\n"
    );

    // Working tree must preserve the unmatched `base_key = 99` change cleanly.
    assert_eq!(
        fs::read_to_string(temp.path().join("config.toml")).unwrap(),
        "base_key = 99\n# section\nfeat_key = 200\n"
    );
    let st = status::execute().unwrap();
    assert!(st.staged.is_empty());
    assert_eq!(st.modified, vec!["config.toml"]);
}

#[test]
fn absorb_leaves_ambiguous_hunks_new_files_and_binary_files_unmatched() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("mix.txt"), "from_c0\n").unwrap();
    fs::write(temp.path().join("bin.dat"), [0u8, 1, 2, 3]).unwrap();
    add::execute(vec!["mix.txt".to_string(), "bin.dat".to_string()]).unwrap();
    commit::execute("C0".to_string(), None).unwrap();

    let c1 = write_and_commit(temp.path(), &[("mix.txt", "from_c0\nfrom_c1\n")], "C1");

    // 1. Ambiguous hunk spanning both C0's line and C1's line.
    fs::write(temp.path().join("mix.txt"), "replaced_both\n").unwrap();
    // 2. Binary modification.
    fs::write(temp.path().join("bin.dat"), [0u8, 9, 9, 9]).unwrap();
    // 3. Staged brand-new file not in HEAD.
    fs::write(temp.path().join("new.txt"), "brand new\n").unwrap();
    add::execute(vec!["new.txt".to_string()]).unwrap();

    let resp = absorb::execute(None, false).unwrap();
    assert!(resp.absorbed.is_empty());
    assert_eq!(resp.unmatched, vec!["bin.dat", "mix.txt", "new.txt"]);
    assert_eq!(
        read_head(temp.path()).unwrap(),
        c1,
        "HEAD must not move when nothing is absorbed"
    );

    // All unmatched working tree and staged changes remain intact.
    assert_eq!(
        fs::read_to_string(temp.path().join("mix.txt")).unwrap(),
        "replaced_both\n"
    );
    assert_eq!(
        fs::read(temp.path().join("bin.dat")).unwrap(),
        vec![0u8, 9, 9, 9]
    );
    let st = status::execute().unwrap();
    assert_eq!(st.staged, vec!["new.txt"]);
    assert_eq!(st.modified, vec!["bin.dat", "mix.txt"]);
}

#[test]
fn absorb_handles_staged_changes_interior_insertions_and_crlf_without_trailing_newline() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // C0 uses CRLF and intentionally omits a trailing newline on the final line.
    let _c0 = write_and_commit(
        temp.path(),
        &[("win.txt", "alpha\r\nbeta\r\ngamma")],
        "C0: windows file",
    );
    let _c1 = write_and_commit(temp.path(), &[("other.txt", "ok\n")], "C1: other");

    // Insert a line strictly between `alpha` and `beta` (both owned by C0) and stage it.
    let edited = "alpha\r\ninserted\r\nbeta\r\ngamma";
    fs::write(temp.path().join("win.txt"), edited).unwrap();
    add::execute(vec!["win.txt".to_string()]).unwrap();

    let resp = absorb::execute(None, false).unwrap();
    assert_eq!(resp.absorbed.len(), 1);
    assert_eq!(resp.absorbed[0].file, "win.txt");
    assert_eq!(resp.absorbed[0].hunks, 1);
    assert!(resp.unmatched.is_empty());

    let c0_new = &resp.absorbed[0].target_commit;
    assert_eq!(read_commit_file(temp.path(), c0_new, "win.txt"), edited);

    let st = status::execute().unwrap();
    assert!(st.clean, "staged absorbed change must leave status clean");
}

#[test]
fn absorb_stops_before_merge_commit_and_refuses_non_commit_base() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let base_commit = write_and_commit(temp.path(), &[("a.txt", "base\n")], "Base");

    // Create side branch, make non-conflicting commits on both branches, then merge.
    branch::execute(Some("side".to_string()), false, false).unwrap();
    let _main_c = write_and_commit(temp.path(), &[("m.txt", "main\n")], "Main commit");
    checkout::execute("side".to_string(), false, false).unwrap();
    let _side_c = write_and_commit(temp.path(), &[("s.txt", "side\n")], "Side commit");
    checkout::execute("main".to_string(), false, false).unwrap();
    let merge_resp = merge::execute("side".to_string(), None).unwrap();
    assert!(!merge_resp.has_conflicts);
    let merge_hash = read_head(temp.path()).unwrap();
    assert_eq!(read_commit(temp.path(), &merge_hash).parents.len(), 2);

    // Add a post-merge commit `C_after`.
    let _after_c = write_and_commit(
        temp.path(),
        &[("after.txt", "post-merge\n")],
        "Post-merge commit",
    );

    // Modify BOTH pre-merge `a.txt` and post-merge `after.txt`.
    fs::write(temp.path().join("a.txt"), "edited-pre-merge\n").unwrap();
    fs::write(temp.path().join("after.txt"), "edited-post-merge\n").unwrap();

    let resp = absorb::execute(Some(base_commit), false).unwrap();
    assert!(
        resp.warnings()
            .iter()
            .any(|w| w.contains("Stopped absorb range before merge commit")),
        "expected merge-boundary warning, got {:?}",
        resp.warnings()
    );
    assert_eq!(resp.absorbed.len(), 1);
    assert_eq!(resp.absorbed[0].file, "after.txt");
    assert_eq!(resp.unmatched, vec!["a.txt"]);

    // Merge commit must stay intact as the parent of the rewritten post-merge commit.
    let new_head = read_head(temp.path()).unwrap();
    assert_eq!(
        read_commit(temp.path(), &new_head).parents[0].as_str(),
        merge_hash.as_str()
    );
    assert_eq!(
        read_commit_file(temp.path(), &new_head, "after.txt"),
        "edited-post-merge\n"
    );

    // Passing a blob hash as `--base` must be refused as INVALID_INPUT with curated suggestion.
    let head_tree = read_commit(temp.path(), &new_head).tree;
    let store = ObjectStore::new(temp.path());
    let blob_hash = tree_files_by_path(&store, &head_tree)
        .unwrap()
        .get("a.txt")
        .unwrap()
        .0
        .clone();
    let err = absorb::execute(Some(blob_hash), false).expect_err("blob base must fail");
    assert_eq!(err.error_code(), "INVALID_INPUT");
    assert!(err
        .suggestions()
        .iter()
        .any(|s| s.contains("absorb --base")));
}
