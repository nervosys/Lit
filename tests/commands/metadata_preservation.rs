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
