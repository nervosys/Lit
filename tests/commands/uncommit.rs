//! End-to-end tests for `uncommit` and `uncommit --discard`.

use ironvcs::commands::{add, commit, init, status, uncommit};
use ironvcs::core::{read_head, Object, ObjectHash};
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
    commit::execute(message.to_string(), None).unwrap().hash
}

#[test]
fn uncommit_keeps_changes_in_working_tree_and_resets_index_to_parent() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let c0 = write_and_commit(
        temp.path(),
        &[("base.txt", "v1\n"), ("nested/keep.txt", "keep\n")],
        "C0: initial",
    );
    let _c1 = write_and_commit(
        temp.path(),
        &[("base.txt", "v2\n"), ("nested/added.txt", "new\n")],
        "C1: edit and add",
    );

    let store = ObjectStore::new(temp.path());
    let c0_tree = match store.read(&ObjectHash::from_hex(c0.clone())).unwrap() {
        Object::Commit(c) => c.tree.to_string(),
        _ => panic!("expected commit"),
    };

    let resp = uncommit::execute(false).expect("uncommit should succeed");
    assert_eq!(resp.hash, c0);
    assert_eq!(resp.tree, c0_tree);
    assert!(resp.parent.is_none());
    assert_eq!(read_head(temp.path()).unwrap(), c0);

    // Working tree must preserve the uncommitted commit's changes.
    assert_eq!(
        fs::read_to_string(temp.path().join("base.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("nested/added.txt")).unwrap(),
        "new\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("nested/keep.txt")).unwrap(),
        "keep\n"
    );

    // Index must be reset to C0 so changes appear unstaged in `status`.
    let st = status::execute().unwrap();
    assert!(st.staged.is_empty(), "expected nothing staged: {:?}", st);
    assert!(st.staged_deletions.is_empty());
    assert_eq!(st.modified, vec!["base.txt"]);
    assert_eq!(st.untracked, vec!["nested/added.txt"]);
}

#[test]
fn uncommit_discard_restores_working_tree_and_index_and_preserves_untracked() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let c0 = write_and_commit(temp.path(), &[("base.txt", "v1\n")], "C0: initial");
    let _c1 = write_and_commit(
        temp.path(),
        &[("base.txt", "v2\n"), ("sub/dir/added.txt", "drop me\n")],
        "C1: to discard",
    );

    // Untracked file must survive `--discard`.
    fs::write(temp.path().join("scratch.txt"), "untracked\n").unwrap();

    let resp = uncommit::execute(true).expect("uncommit --discard should succeed");
    assert_eq!(resp.hash, c0);
    assert!(resp.message.contains("(discarded)"));
    assert_eq!(read_head(temp.path()).unwrap(), c0);

    assert_eq!(
        fs::read_to_string(temp.path().join("base.txt")).unwrap(),
        "v1\n"
    );
    assert!(
        !temp.path().join("sub/dir/added.txt").exists(),
        "file introduced by discarded commit must be removed from working tree"
    );
    assert!(
        !temp.path().join("sub").exists(),
        "empty parent directories left by discarded files should be pruned"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("scratch.txt")).unwrap(),
        "untracked\n",
        "untracked files must never be removed by --discard"
    );

    let st = status::execute().unwrap();
    assert!(st.staged.is_empty());
    assert!(st.staged_deletions.is_empty());
    assert!(st.modified.is_empty());
    assert_eq!(st.untracked, vec!["scratch.txt"]);
}

#[test]
fn uncommit_refuses_initial_commit_without_touching_head_or_files() {
    let temp = init_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let c0 = write_and_commit(temp.path(), &[("base.txt", "v1\n")], "C0: root");

    let err_keep = uncommit::execute(false).expect_err("root uncommit must fail");
    assert!(err_keep
        .internal_message()
        .contains("Cannot uncommit the initial commit"));

    let err_discard = uncommit::execute(true).expect_err("root uncommit --discard must fail");
    assert!(err_discard
        .internal_message()
        .contains("Cannot uncommit the initial commit"));

    assert_eq!(read_head(temp.path()).unwrap(), c0);
    assert_eq!(
        fs::read_to_string(temp.path().join("base.txt")).unwrap(),
        "v1\n"
    );
}
