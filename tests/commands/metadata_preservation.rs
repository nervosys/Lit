//! A rewrite of a commit must not destroy its metadata.
//!
//! `snapshot --metadata` is the producer and `search --metadata` is the
//! consumer, so metadata is live data and not decoration. Every command that
//! replaces a commit with a new one used `Commit::new` and hand-copied the
//! fields it remembered, and all of them forgot this one -- so `snapshot`
//! followed by `amend` silently lost an agent's annotations and `search`
//! could no longer find the commit.
//!
//! NOTE: These tests modify the current working directory and must be run
//! with `cargo test --test command_tests -- --test-threads=1`.
use std::fs;
use tempfile::TempDir;

fn init_test_repo() -> TempDir {
    let temp = tempfile::Builder::new()
        .prefix("lit_test_")
        .tempdir()
        .unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

/// The metadata on whatever HEAD points at.
fn head_metadata(repo: &std::path::Path) -> Option<serde_json::Value> {
    let store = ironvcs::storage::ObjectStore::new(repo);
    let head = ironvcs::core::read_head(repo).unwrap();
    let hash = ironvcs::core::ObjectHash::from_hex(head);
    match store.read(&hash).unwrap() {
        ironvcs::core::Object::Commit(c) => c.metadata,
        other => panic!("HEAD is not a commit: {other:?}"),
    }
}

/// A snapshot carrying metadata, as the agent-facing path produces one.
fn snapshot_with_metadata(temp: &TempDir, name: &str) {
    fs::write(temp.path().join(name), "contents").unwrap();
    ironvcs::commands::snapshot::execute(
        "snapshotted".to_string(),
        None,
        Some(serde_json::json!({"team": "infra"})),
    )
    .unwrap();
}

#[test]
fn the_producer_and_consumer_both_work() {
    // The control for every test below. If this fails, the others prove
    // nothing: a test that cannot tell "preserved" from "never written"
    // reports success either way.
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    snapshot_with_metadata(&temp, "a.txt");

    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({"team": "infra"})),
        "snapshot must put metadata on the commit"
    );
}

#[test]
fn amend_keeps_the_metadata() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    snapshot_with_metadata(&temp, "a.txt");

    ironvcs::commands::amend::execute(Some("amended".to_string()), None).unwrap();

    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({"team": "infra"})),
        "amending a message must not destroy the commit's metadata"
    );
}

#[test]
fn reword_keeps_the_metadata() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    snapshot_with_metadata(&temp, "a.txt");

    ironvcs::commands::reword::execute("reworded".to_string(), None).unwrap();

    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({"team": "infra"})),
        "rewording must not destroy the commit's metadata"
    );
}

#[test]
fn search_still_finds_an_amended_commit_by_its_metadata() {
    // The defect as a caller meets it, rather than as a field on a struct.
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    snapshot_with_metadata(&temp, "a.txt");

    let before =
        ironvcs::commands::search::execute("x".to_string(), false, Some("team=infra".into()), 100)
            .unwrap();
    assert_eq!(before.total, 1, "control: search must find it first");

    ironvcs::commands::amend::execute(Some("amended".to_string()), None).unwrap();

    let after =
        ironvcs::commands::search::execute("x".to_string(), false, Some("team=infra".into()), 100)
            .unwrap();
    assert_eq!(
        after.total, 1,
        "an amended commit must still be findable by its metadata"
    );
}

#[test]
fn a_commit_without_metadata_still_has_none_after_a_rewrite() {
    // The other direction: preservation must not invent metadata.
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    fs::write(temp.path().join("a.txt"), "contents").unwrap();
    ironvcs::commands::snapshot::execute("no meta".to_string(), None, None).unwrap();

    ironvcs::commands::amend::execute(Some("amended".to_string()), None).unwrap();

    assert_eq!(
        head_metadata(temp.path()),
        None,
        "a commit that never had metadata must not acquire any"
    );
}

#[test]
fn cherry_pick_carries_the_picked_commits_metadata() {
    // The risk here is not forgetting to preserve but preserving the wrong
    // commit's metadata: the source is the commit being picked, not HEAD.
    // HEAD deliberately carries different metadata so a mix-up fails.
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("base.txt"), "base").unwrap();
    ironvcs::commands::snapshot::execute(
        "base".to_string(),
        None,
        Some(serde_json::json!({"team": "wrong-one"})),
    )
    .unwrap();

    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    fs::write(temp.path().join("feature.txt"), "feature").unwrap();
    let picked = ironvcs::commands::snapshot::execute(
        "feature".to_string(),
        None,
        Some(serde_json::json!({"team": "infra"})),
    )
    .unwrap()
    .hash;

    ironvcs::commands::checkout::execute("main".to_string(), false, false).unwrap();
    ironvcs::commands::cherry_pick::execute(picked).unwrap();

    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({"team": "infra"})),
        "the picked commit's metadata must come across, not HEAD's"
    );
}

#[test]
fn a_new_commit_is_stamped_with_the_configured_metadata() {
    // `agent.default_metadata` reaches an ordinary `commit`. The value is
    // passed rather than read from the process-global configuration, because
    // filling that would stamp every other commit in this test binary --
    // including the one above asserting a commit carries nothing.
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "x").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();

    ironvcs::commands::commit::execute_at_with_metadata(
        temp.path().to_path_buf(),
        "stamped".to_string(),
        None,
        Some(serde_json::json!({"team": "infra"})),
    )
    .unwrap();

    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({"team": "infra"})),
        "a new commit must carry the configured agent metadata"
    );
}

#[test]
fn a_new_commit_with_no_configured_metadata_carries_none() {
    // The control: the stamp must come from the setting, not from the path
    // being taken at all.
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "x").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();

    ironvcs::commands::commit::execute_at_with_metadata(
        temp.path().to_path_buf(),
        "unstamped".to_string(),
        None,
        None,
    )
    .unwrap();

    assert_eq!(head_metadata(temp.path()), None);
}

#[test]
fn an_amended_stamped_commit_keeps_the_stamp_rather_than_being_restamped() {
    // A rewrite carries the *source* commit's metadata, not whatever this
    // process is configured for now. Otherwise amending someone else's
    // commit would silently relabel it as yours.
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    fs::write(temp.path().join("a.txt"), "x").unwrap();
    ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute_at_with_metadata(
        temp.path().to_path_buf(),
        "original".to_string(),
        None,
        Some(serde_json::json!({"team": "original-author"})),
    )
    .unwrap();

    ironvcs::commands::amend::execute(Some("amended".to_string()), None).unwrap();

    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({"team": "original-author"})),
        "a rewrite preserves the source's metadata, it does not restamp"
    );
}

#[test]
fn rewriting_preserves_timestamp_timezone_and_committer_for_git_fidelity() {
    use ironvcs::core::{read_head, write_ref, Blob, Commit, Object, ObjectHash, Tree};
    use ironvcs::storage::ObjectStore;

    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    let store = ObjectStore::new(temp.path());

    // Build an imported-Git-shaped commit with historical timestamp, non-UTC
    // timezone offset, distinct author vs committer, and agent metadata.
    let blob_hash = store
        .write(&Object::Blob(Blob::new(b"hello\n".to_vec())))
        .unwrap();
    let mut tree = Tree::new();
    tree.add_entry(
        "100644".to_string(),
        "hello.txt".to_string(),
        blob_hash,
        "blob".to_string(),
    );
    let tree_hash = store.write(&Object::Tree(tree)).unwrap();

    let imported = Commit {
        tree: tree_hash,
        parents: Vec::new(),
        author: "Alice <alice@example.com>".to_string(),
        committer: "Bob <bob@example.com>".to_string(),
        timestamp: 1_600_000_000,
        message: "original imported commit".to_string(),
        pq_signature: None,
        metadata: Some(serde_json::json!({"origin": "git"})),
        timezone: Some("-0700".to_string()),
    };
    let orig_hash = store.write(&Object::Commit(imported)).unwrap();
    write_ref(temp.path(), "heads/main", orig_hash.as_str()).unwrap();
    ironvcs::core::worktree::restore_to_commit(temp.path(), &store, &orig_hash, &[]).unwrap();

    let read_head_commit = || -> Commit {
        let h = ObjectHash::from_hex(read_head(temp.path()).unwrap());
        match store.read(&h).unwrap() {
            Object::Commit(c) => c,
            other => panic!("expected commit, got {other:?}"),
        }
    };

    // 1. Reword preserves timestamp, timezone, committer, author, and metadata.
    ironvcs::commands::reword::execute("reworded message".to_string(), None).unwrap();
    let after_reword = read_head_commit();
    assert_eq!(after_reword.timestamp, 1_600_000_000);
    assert_eq!(after_reword.timezone.as_deref(), Some("-0700"));
    assert_eq!(after_reword.author, "Alice <alice@example.com>");
    assert_eq!(after_reword.committer, "Bob <bob@example.com>");
    assert_eq!(
        after_reword.metadata,
        Some(serde_json::json!({"origin": "git"}))
    );

    // 2. Rewording back to the original message reproduces the exact original hash!
    ironvcs::commands::reword::execute("original imported commit".to_string(), None).unwrap();
    assert_eq!(
        read_head(temp.path()).unwrap(),
        orig_hash.as_str(),
        "preserving timestamp/timezone/committer makes round-trip rewrites hash-identical"
    );

    // 3. Amend preserves timestamp, timezone, committer, and metadata.
    ironvcs::commands::amend::execute(Some("amended message".to_string()), None).unwrap();
    let after_amend = read_head_commit();
    assert_eq!(after_amend.timestamp, 1_600_000_000);
    assert_eq!(after_amend.timezone.as_deref(), Some("-0700"));
    assert_eq!(after_amend.committer, "Bob <bob@example.com>");
    assert_eq!(
        after_amend.metadata,
        Some(serde_json::json!({"origin": "git"}))
    );

    // 4. Rebase preserves timestamp, timezone, committer, and metadata.
    ironvcs::commands::branch::execute(Some("feature".to_string()), false, false).unwrap();
    fs::write(temp.path().join("main-extra.txt"), "main\n").unwrap();
    ironvcs::commands::add::execute(vec!["main-extra.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("main moves on".to_string(), None).unwrap();

    ironvcs::commands::checkout::execute("feature".to_string(), false, false).unwrap();
    let feat_blob = store
        .write(&Object::Blob(Blob::new(b"feat\n".to_vec())))
        .unwrap();
    let mut feat_tree = Tree::new();
    feat_tree.add_entry(
        "100644".to_string(),
        "hello.txt".to_string(),
        store
            .write(&Object::Blob(Blob::new(b"hello\n".to_vec())))
            .unwrap(),
        "blob".to_string(),
    );
    feat_tree.add_entry(
        "100644".to_string(),
        "feat.txt".to_string(),
        feat_blob,
        "blob".to_string(),
    );
    let feat_tree_hash = store.write(&Object::Tree(feat_tree)).unwrap();
    let feat_parent = ObjectHash::from_hex(read_head(temp.path()).unwrap());
    let feat_commit = Commit {
        tree: feat_tree_hash,
        parents: vec![feat_parent],
        author: "Carol <carol@example.com>".to_string(),
        committer: "Dave <dave@example.com>".to_string(),
        timestamp: 1_700_000_000,
        message: "imported feature commit".to_string(),
        pq_signature: None,
        metadata: Some(serde_json::json!({"branch": "feat"})),
        timezone: Some("+0200".to_string()),
    };
    let feat_hash = store.write(&Object::Commit(feat_commit)).unwrap();
    write_ref(temp.path(), "heads/feature", feat_hash.as_str()).unwrap();
    ironvcs::core::worktree::restore_to_commit(temp.path(), &store, &feat_hash, &[]).unwrap();

    let rebased =
        ironvcs::commands::rebase::execute(Some("main".to_string()), false, None, false, false)
            .unwrap();
    assert_eq!(rebased.rebased_commits, 1);
    let after_rebase = read_head_commit();
    assert_eq!(after_rebase.timestamp, 1_700_000_000);
    assert_eq!(after_rebase.timezone.as_deref(), Some("+0200"));
    assert_eq!(after_rebase.author, "Carol <carol@example.com>");
    assert_eq!(after_rebase.committer, "Dave <dave@example.com>");
    assert_eq!(
        after_rebase.metadata,
        Some(serde_json::json!({"branch": "feat"}))
    );
}

#[test]
fn squash_preserves_metadata_via_chronological_union_and_handles_root_squash() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // C1 (root commit) with metadata
    fs::write(temp.path().join("a.txt"), "one\n").unwrap();
    ironvcs::commands::snapshot::execute(
        "first".to_string(),
        None,
        Some(serde_json::json!({"ticket": "ENG-42", "stage": "draft"})),
    )
    .unwrap();

    // C2 with overlapping and new metadata keys
    fs::write(temp.path().join("b.txt"), "two\n").unwrap();
    ironvcs::commands::snapshot::execute(
        "second".to_string(),
        None,
        Some(serde_json::json!({"stage": "final", "reviewer": "qa"})),
    )
    .unwrap();

    // Squash both commits back to root.
    let resp = ironvcs::commands::squash::execute(2, Some("squashed root".to_string())).unwrap();
    assert!(
        resp.parent.is_none(),
        "squashing all commits back to root must produce a parentless root commit, got {:?}",
        resp.parent
    );

    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({
            "ticket": "ENG-42",
            "stage": "final",
            "reviewer": "qa"
        })),
        "squash must union folded object metadata chronologically with newest winning collisions"
    );

    // Both annotations remain searchable via `search --metadata`.
    let by_ticket = ironvcs::commands::search::execute(
        "squashed".to_string(),
        false,
        Some("ticket=ENG-42".into()),
        10,
    )
    .unwrap();
    assert_eq!(by_ticket.total, 1);
    let by_reviewer = ironvcs::commands::search::execute(
        "squashed".to_string(),
        false,
        Some("reviewer=qa".into()),
        10,
    )
    .unwrap();
    assert_eq!(by_reviewer.total, 1);

    // Log must show exactly 1 root commit (not 2!).
    let log = ironvcs::commands::log::execute(10, false).unwrap();
    assert_eq!(log.commits.len(), 1);
    assert_eq!(log.commits[0].message, "squashed root");

    // Now add two more commits where only the older of the two carries metadata,
    // and squash them onto the root commit.
    let root_hash = resp.hash;
    fs::write(temp.path().join("c.txt"), "three\n").unwrap();
    ironvcs::commands::snapshot::execute(
        "third".to_string(),
        None,
        Some(serde_json::json!({"phase": "impl"})),
    )
    .unwrap();
    fs::write(temp.path().join("d.txt"), "four\n").unwrap();
    ironvcs::commands::snapshot::execute("fourth".to_string(), None, None).unwrap();

    let resp2 = ironvcs::commands::squash::execute(2, Some("squashed pair".to_string())).unwrap();
    assert_eq!(resp2.parent.as_deref(), Some(root_hash.as_str()));
    assert_eq!(
        head_metadata(temp.path()),
        Some(serde_json::json!({"phase": "impl"})),
        "metadata on an older folded commit must survive when the newer commit has none"
    );
}
