/// Command tests for `lit transaction`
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

// Helper to clean up any stale transaction state
fn cleanup_transaction(repo_path: &std::path::Path) {
    let lock = repo_path.join(".ironvcs/transaction.lock");
    let state = repo_path.join(".ironvcs/transaction.json");
    let _ = fs::remove_file(&lock);
    let _ = fs::remove_file(&state);
}

#[test]
fn test_transaction_begin() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "hello", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::transaction::execute_begin();
    assert!(result.is_ok(), "Transaction begin should succeed");

    let response = result.unwrap();
    assert_eq!(response.action, "begin");
    assert!(response.tx_id.is_some(), "Should have a transaction ID");

    // Lock file should exist
    assert!(
        temp.path().join(".ironvcs/transaction.lock").exists(),
        "Transaction lock should exist"
    );

    cleanup_transaction(temp.path());
}

#[test]
fn test_transaction_begin_commit_lifecycle() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "hello", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Begin
    let begin_result = ironvcs::commands::transaction::execute_begin();
    assert!(begin_result.is_ok(), "Transaction begin should succeed");

    // Commit
    let commit_result = ironvcs::commands::transaction::execute_commit_tx();
    assert!(commit_result.is_ok(), "Transaction commit should succeed");

    let response = commit_result.unwrap();
    assert_eq!(response.action, "commit");

    // Lock file should be gone
    assert!(
        !temp.path().join(".ironvcs/transaction.lock").exists(),
        "Transaction lock should be removed after commit"
    );
}

#[test]
fn test_transaction_begin_rollback_lifecycle() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "hello", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Begin
    let begin_result = ironvcs::commands::transaction::execute_begin();
    assert!(begin_result.is_ok(), "Transaction begin should succeed");

    // Rollback
    let rollback_result = ironvcs::commands::transaction::execute_rollback();
    assert!(
        rollback_result.is_ok(),
        "Transaction rollback should succeed"
    );

    let response = rollback_result.unwrap();
    assert_eq!(response.action, "rollback");

    // Lock file should be gone
    assert!(
        !temp.path().join(".ironvcs/transaction.lock").exists(),
        "Transaction lock should be removed after rollback"
    );
}

#[test]
fn test_transaction_double_begin_fails() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "hello", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // First begin succeeds
    let result1 = ironvcs::commands::transaction::execute_begin();
    assert!(result1.is_ok(), "First begin should succeed");

    // Second begin should fail (lock already exists)
    let result2 = ironvcs::commands::transaction::execute_begin();
    assert!(
        result2.is_err(),
        "Second begin should fail due to existing lock"
    );

    cleanup_transaction(temp.path());
}

/// Begin a transaction and then destroy its state file, which is the state a
/// crash between `begin`'s two writes leaves behind.
fn wedge_transaction(temp: &std::path::Path) {
    ironvcs::commands::transaction::execute_begin().unwrap();
    let state = ironvcs::core::layout::metadata_dir(temp).join("transaction.json");
    fs::remove_file(&state).unwrap();
    assert!(
        ironvcs::core::layout::metadata_dir(temp)
            .join("transaction.lock")
            .exists(),
        "the lock should still be held"
    );
}

#[test]
fn a_rollback_can_abort_a_transaction_whose_state_is_unreadable() {
    let temp = init_test_repo();
    create_commit(temp.path(), "a.txt", "a", "c1");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    wedge_transaction(temp.path());

    // Rollback is the escape `begin`'s refusal names, and it used to fail here
    // on the same `?` as commit, which left a lock no command could clear.
    let resp = ironvcs::commands::transaction::execute_rollback().unwrap();
    assert_eq!(
        resp.restored,
        Some(0),
        "an unknown write-ahead log restores nothing, and must say so"
    );
    assert!(
        !ironvcs::core::layout::metadata_dir(temp.path())
            .join("transaction.lock")
            .exists(),
        "the lock must be gone, or there is no way out"
    );

    // The point of clearing it.
    ironvcs::commands::transaction::execute_begin()
        .expect("a new transaction must be possible after the abort");
}

#[test]
fn a_commit_refuses_an_unreadable_transaction_state() {
    let temp = init_test_repo();
    create_commit(temp.path(), "a.txt", "a", "c1");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    wedge_transaction(temp.path());

    // Committing asserts the transaction's work is accounted for, so an
    // unreadable state is refused rather than assumed. What matters is that
    // the refusal is reachable advice, not a dead end.
    let err = ironvcs::commands::transaction::execute_commit_tx()
        .expect_err("an unreadable state cannot be committed");
    assert!(
        err.internal_message()
            .contains("the transaction state file is missing or cannot be parsed"),
        "got {:?}",
        err.internal_message()
    );
    assert!(
        err.suggestions().iter().any(|s| s.contains("tx rollback")),
        "the refusal has to name the way out, got {:?}",
        err.suggestions()
    );
}

#[test]
fn test_transaction_commit_without_begin_fails() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "hello", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Commit without begin should fail
    let result = ironvcs::commands::transaction::execute_commit_tx();
    assert!(result.is_err(), "Commit without begin should fail");
}

#[test]
fn test_transaction_rollback_without_begin_fails() {
    let temp = init_test_repo();

    create_commit(temp.path(), "test.txt", "hello", "Initial commit");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Rollback without begin should fail
    let result = ironvcs::commands::transaction::execute_rollback();
    assert!(result.is_err(), "Rollback without begin should fail");
}

#[test]
fn test_transaction_rollback_restores_commit_branch_and_worktree() {
    let temp = init_test_repo();

    create_commit(temp.path(), "app.txt", "v1\n", "c1");
    let head_before = ironvcs::core::read_head(temp.path()).unwrap();
    let branch_before = ironvcs::core::get_current_branch(temp.path()).unwrap();

    // Create a second branch with a different file layout so checkout mutates worktree
    {
        let _cwd = super::test_helpers::CwdGuard::new(temp.path());
        ironvcs::commands::checkout::execute("other".to_string(), true, false).unwrap();
        fs::write(temp.path().join("app.txt"), "from-other\n").unwrap();
        fs::write(temp.path().join("only_other.txt"), "extra\n").unwrap();
        ironvcs::commands::add::execute(vec!["app.txt".to_string(), "only_other.txt".to_string()])
            .unwrap();
        ironvcs::commands::commit::execute("other commit".to_string(), None).unwrap();
        // Return to main before opening the transaction
        ironvcs::commands::checkout::execute(branch_before.clone(), false, false).unwrap();
    }

    assert_eq!(
        fs::read_to_string(temp.path().join("app.txt")).unwrap(),
        "v1\n"
    );
    assert!(!temp.path().join("only_other.txt").exists());

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Begin transaction, switch branches (writes app.txt, creates only_other.txt, updates HEAD & index),
    // create a new branch, and make an additional commit.
    ironvcs::commands::transaction::execute_begin().unwrap();
    ironvcs::commands::checkout::execute("other".to_string(), false, false).unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("app.txt")).unwrap(),
        "from-other\n"
    );
    assert!(temp.path().join("only_other.txt").exists());

    ironvcs::commands::branch::execute(Some("tx-temp-branch".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("tx-temp-branch".to_string(), false, false).unwrap();
    fs::write(temp.path().join("app.txt"), "tx-v2\n").unwrap();
    ironvcs::commands::add::execute(vec!["app.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("tx commit".to_string(), None).unwrap();

    // Rollback must restore HEAD, branch, refs, index, and working-tree files.
    let resp = ironvcs::commands::transaction::execute_rollback().unwrap();
    assert!(
        resp.restored.unwrap_or(0) > 0,
        "rollback must report restored paths, got {:?}",
        resp
    );
    assert!(
        resp.message.contains("Transaction rolled back"),
        "unexpected message: {}",
        resp.message
    );

    assert_eq!(
        ironvcs::core::get_current_branch(temp.path()).unwrap(),
        branch_before
    );
    assert_eq!(ironvcs::core::read_head(temp.path()).unwrap(), head_before);
    assert!(
        ironvcs::core::read_ref(temp.path(), "heads/tx-temp-branch").is_err(),
        "branch created during rolled-back transaction must be removed"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("app.txt")).unwrap(),
        "v1\n",
        "working-tree file modified during transaction must be restored"
    );
    assert!(
        !temp.path().join("only_other.txt").exists(),
        "working-tree file created by checkout during transaction must be removed"
    );
    let idx = ironvcs::storage::Index::load(temp.path()).unwrap();
    assert!(idx.entries.contains_key("app.txt"));
    assert!(!idx.entries.contains_key("only_other.txt"));
}

#[test]
fn test_transaction_rollback_undoes_hard_reset() {
    let temp = init_test_repo();
    create_commit(temp.path(), "keep.txt", "v1", "c1");
    {
        let _cwd = super::test_helpers::CwdGuard::new(temp.path());
        fs::create_dir_all(temp.path().join("nested")).unwrap();
        fs::write(temp.path().join("nested/file.txt"), "deep-v2").unwrap();
        fs::write(temp.path().join("keep.txt"), "v2").unwrap();
        ironvcs::commands::add::execute(vec![
            "keep.txt".to_string(),
            "nested/file.txt".to_string(),
        ])
        .unwrap();
        ironvcs::commands::commit::execute("c2".to_string(), None).unwrap();
    }
    let head_c2 = ironvcs::core::read_head(temp.path()).unwrap();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    ironvcs::commands::transaction::execute_begin().unwrap();
    ironvcs::commands::reset::execute("HEAD~1".to_string(), false, true).unwrap();

    assert_ne!(ironvcs::core::read_head(temp.path()).unwrap(), head_c2);
    assert!(!temp.path().join("nested/file.txt").exists());
    assert_eq!(
        fs::read_to_string(temp.path().join("keep.txt")).unwrap(),
        "v1"
    );

    let resp = ironvcs::commands::transaction::execute_rollback().unwrap();
    assert!(resp.restored.unwrap_or(0) > 0);
    assert_eq!(ironvcs::core::read_head(temp.path()).unwrap(), head_c2);
    assert_eq!(
        fs::read_to_string(temp.path().join("keep.txt")).unwrap(),
        "v2"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("nested/file.txt")).unwrap(),
        "deep-v2",
        "deleted nested file must be recreated along with its parent directory"
    );
}

#[test]
fn test_transaction_wal_first_touch_wins_across_multiple_writes() {
    let temp = init_test_repo();
    create_commit(temp.path(), "note.txt", "original", "c1");

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    let file_path = temp.path().join("note.txt");

    ironvcs::commands::transaction::execute_begin().unwrap();

    // First write records "original"
    ironvcs::commands::transaction::record_path_before_write(temp.path(), &file_path).unwrap();
    fs::write(&file_path, "intermediate-1").unwrap();

    // Second write must NOT overwrite the WAL before-image with "intermediate-1"
    ironvcs::commands::transaction::record_path_before_write(temp.path(), &file_path).unwrap();
    fs::write(&file_path, "intermediate-2").unwrap();

    ironvcs::commands::transaction::execute_rollback().unwrap();
    assert_eq!(fs::read_to_string(&file_path).unwrap(), "original");
}

#[test]
fn test_transaction_wal_is_encrypted_at_rest_in_encrypted_repo() {
    let temp = init_test_repo();
    let key_file = temp.path().join("tx-test.key");
    let config = ironvcs::crypto::encryption::EncryptionConfig {
        enabled: true,
        key_file: key_file.to_string_lossy().to_string(),
        fips_mode: true,
        cache_timeout_secs: 300,
    };
    config.save(temp.path()).unwrap();

    // Guard environment passphrase
    let prev_pass = std::env::var_os("IRONVCS_PASSPHRASE");
    std::env::set_var("IRONVCS_PASSPHRASE", "tx-wal-strong-passphrase-2026!");

    let outcome = std::panic::catch_unwind(|| {
        let _cwd = super::test_helpers::CwdGuard::new(temp.path());
        ironvcs::commands::migrate_encryption::execute().unwrap();

        fs::write(temp.path().join("secret.txt"), "TOP-SECRET-BEFORE-TX").unwrap();
        ironvcs::commands::add::execute(vec!["secret.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("initial encrypted".to_string(), None).unwrap();
        let head_before = ironvcs::core::read_head(temp.path()).unwrap();

        ironvcs::commands::transaction::execute_begin().unwrap();

        // Record a worktree write + new commit inside the encrypted transaction
        ironvcs::commands::transaction::record_path_before_write(
            temp.path(),
            &temp.path().join("secret.txt"),
        )
        .unwrap();
        fs::write(temp.path().join("secret.txt"), "MUTATED-IN-TX").unwrap();
        ironvcs::commands::add::execute(vec!["secret.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("tx encrypted commit".to_string(), None).unwrap();

        // Verify transaction.json on disk is encrypted ciphertext (not plaintext JSON)
        let raw_wal = fs::read(temp.path().join(".ironvcs/transaction.json")).unwrap();
        assert!(
            ironvcs::crypto::encryption::EncryptionManager::is_encrypted_payload(&raw_wal),
            "transaction.json must be encrypted when repository encryption is enabled"
        );
        let raw_lossy = String::from_utf8_lossy(&raw_wal);
        assert!(
            !raw_lossy.contains("TOP-SECRET-BEFORE-TX") && !raw_lossy.contains("secret.txt"),
            "encrypted WAL must not leak file paths or contents in plaintext"
        );

        // Rollback restores encrypted refs, index, and working tree cleanly
        let rb = ironvcs::commands::transaction::execute_rollback().unwrap();
        assert!(rb.restored.unwrap_or(0) > 0);
        assert_eq!(ironvcs::core::read_head(temp.path()).unwrap(), head_before);
        assert_eq!(
            fs::read_to_string(temp.path().join("secret.txt")).unwrap(),
            "TOP-SECRET-BEFORE-TX"
        );
    });

    match prev_pass {
        Some(v) => std::env::set_var("IRONVCS_PASSPHRASE", v),
        None => std::env::remove_var("IRONVCS_PASSPHRASE"),
    }
    if let Err(e) = outcome {
        std::panic::resume_unwind(e);
    }
}
