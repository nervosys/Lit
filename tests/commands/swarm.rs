/// Command tests for `lit swarm`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use tempfile::TempDir;

fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

#[test]
fn test_swarm_register_agent() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::swarm::execute_register("agent-001".to_string());
    assert!(
        result.is_ok(),
        "Register agent should succeed: {:?}",
        result.err()
    );
}

#[test]
fn test_swarm_list_agents() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::swarm::execute_register("agent-a".to_string()).unwrap();
    ironvcs::commands::swarm::execute_register("agent-b".to_string()).unwrap();

    let result = ironvcs::commands::swarm::execute_list();
    assert!(result.is_ok(), "List agents should succeed");
}

#[test]
fn test_swarm_lease_acquire_and_release() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::swarm::execute_register("agent-x".to_string()).unwrap();

    let result = ironvcs::commands::swarm::execute_lease_acquire(
        "agent-x".to_string(),
        "src/main.rs".to_string(),
        60,
    );
    assert!(
        result.is_ok(),
        "Lease acquire should succeed: {:?}",
        result.err()
    );

    let result = ironvcs::commands::swarm::execute_lease_release(
        "agent-x".to_string(),
        "src/main.rs".to_string(),
    );
    assert!(
        result.is_ok(),
        "Lease release should succeed: {:?}",
        result.err()
    );
}

#[test]
fn test_swarm_lease_conflict() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::swarm::execute_register("agent-1".to_string()).unwrap();
    ironvcs::commands::swarm::execute_register("agent-2".to_string()).unwrap();

    ironvcs::commands::swarm::execute_lease_acquire(
        "agent-1".to_string(),
        "shared.txt".to_string(),
        3600,
    )
    .unwrap();

    let result = ironvcs::commands::swarm::execute_lease_acquire(
        "agent-2".to_string(),
        "shared.txt".to_string(),
        3600,
    );
    assert!(
        result.is_err(),
        "Second agent should fail to acquire held lease"
    );
}

#[test]
fn test_swarm_lease_list() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::swarm::execute_register("agent-z".to_string()).unwrap();
    ironvcs::commands::swarm::execute_lease_acquire(
        "agent-z".to_string(),
        "file1.rs".to_string(),
        60,
    )
    .unwrap();

    let result = ironvcs::commands::swarm::execute_lease_list();
    assert!(result.is_ok(), "Lease list should succeed");
}

/// The two halves of the lease system have to address the same file.
///
/// `swarm.rs` and `intent.rs` each had a private `lease_file_name`. When
/// `swarm`'s was fixed to hash the path, `intent`'s kept the old sanitizer,
/// and from then on the same path mapped to two different files -- so neither
/// half could see the other's lease. Driven before the fix: both agents were
/// told "lease acquired" on `src/main.rs`, and `lease-list` reported two
/// unexpired leases on that one path.
#[test]
fn an_intent_lease_blocks_a_swarm_lease_on_the_same_path() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::intent::execute_create(
        "work".to_string(),
        "alice".to_string(),
        vec!["src/main.rs".to_string()],
        ironvcs::commands::intent::IntentPriority::Medium,
        None,
        None,
    )
    .unwrap();

    let err = ironvcs::commands::swarm::execute_lease_acquire(
        "bob".to_string(),
        "src/main.rs".to_string(),
        300,
    )
    .expect_err("alice holds an intent lease on this path");
    assert!(
        err.internal_message().contains("alice"),
        "the refusal must name the holder, got {:?}",
        err.internal_message()
    );

    // The witness that made the defect visible: a second lease file.
    let listed = ironvcs::commands::swarm::execute_lease_list().unwrap();
    let leases = listed.details.as_ref().unwrap()["leases"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        leases.len(),
        1,
        "one path must have one lease, got {:?}",
        leases
    );
}

#[test]
fn a_swarm_lease_blocks_an_intent_lease_on_the_same_path() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::swarm::execute_lease_acquire(
        "alice".to_string(),
        "src/main.rs".to_string(),
        300,
    )
    .unwrap();

    // The other direction. `intent create` does not fail here -- the intent is
    // still created -- but it must not claim it holds the path.
    let resp = ironvcs::commands::intent::execute_create(
        "work".to_string(),
        "bob".to_string(),
        vec!["src/main.rs".to_string()],
        ironvcs::commands::intent::IntentPriority::Medium,
        None,
        None,
    )
    .unwrap();
    let unleased = resp.details.as_ref().unwrap()["unleased"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        unleased.len(),
        1,
        "the scoped path is held by alice and must be reported unleased, got {:?}",
        unleased
    );
    assert!(
        !resp
            .message
            .contains("a lease was acquired on every scoped path"),
        "it does not hold every scoped path: {}",
        resp.message
    );
}

/// The collision the shared name exists to prevent, driven through `intent`,
/// which kept the non-injective sanitizer: `src/main.rs` and `src_main.rs`
/// both became `src_main.rs.json`, so the second path was refused and the
/// caller told another agent held it, when none did.
#[test]
fn two_paths_that_sanitize_alike_get_separate_intent_leases() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    ironvcs::commands::intent::execute_create(
        "a".to_string(),
        "alice".to_string(),
        vec!["src/main.rs".to_string()],
        ironvcs::commands::intent::IntentPriority::Medium,
        None,
        None,
    )
    .unwrap();

    let resp = ironvcs::commands::intent::execute_create(
        "b".to_string(),
        "bob".to_string(),
        vec!["src_main.rs".to_string()],
        ironvcs::commands::intent::IntentPriority::Medium,
        None,
        None,
    )
    .unwrap();
    let unleased = resp.details.as_ref().unwrap()["unleased"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        unleased.is_empty(),
        "`src_main.rs` is a different path from `src/main.rs` and nobody holds it, got {:?}",
        unleased
    );
}
