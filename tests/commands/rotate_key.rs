/// Command tests for `lit rotate-key`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use std::fs;
use tempfile::TempDir;

const OLD_PASSPHRASE: &str = "CorrectHorseBattery!99";
const NEW_PASSPHRASE: &str = "AnotherHorseEntirely!42";
const SECRET: &[u8] = b"ROTATION-TEST-PAYLOAD-909";

fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

#[test]
fn test_rotate_key_without_encryption() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::rotate_key::rotate_key();
    assert!(
        result.is_err(),
        "Rotate key should fail when encryption is not enabled"
    );
}

/// An encrypted repository holding one commit, packed.
///
/// Packing matters: rotation used to ignore `.ironvcs/packs` entirely, so packed
/// objects stayed encrypted under a key that no longer existed anywhere.
fn packed_encrypted_repo() -> (TempDir, std::path::PathBuf) {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();

    fs::write(
        temp.path().join(".ironvcs").join("encryption.toml"),
        "enabled = true\nfips_mode = false\ncache_timeout_secs = 0\n",
    )
    .unwrap();
    let _ = fs::remove_file(temp.path().join(".ironvcs").join("index"));

    let configured = ironvcs::crypto::encryption::default_key_file(temp.path());
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .expect("no home directory");
    let key = std::path::PathBuf::from(configured.replacen('~', &home, 1));
    let _ = fs::remove_file(&key);

    (temp, key)
}

/// The undo log is one of the blobs the repository encrypts, so rotation has
/// to re-encrypt it.
///
/// It was not in `encrypted_blobs`, so it stayed under the retired passphrase.
/// The symptom is quiet: `undo`'s `load_oplog` maps a decrypt failure to an
/// empty log, so `undo list` reported "Showing 0 operation(s)" for a repository
/// whose history was intact -- and the next commit would have overwritten the
/// file with a single entry.
#[test]
fn test_rotation_keeps_the_undo_log_readable() {
    let (temp, key) = packed_encrypted_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    std::env::set_var("IRONVCS_PASSPHRASE", OLD_PASSPHRASE);

    fs::write(temp.path().join("s.txt"), SECRET).unwrap();
    ironvcs::commands::add::execute(vec!["s.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("recorded in the oplog".to_string(), None).unwrap();

    // The premise: the commit recorded an operation, and the log is encrypted.
    let before = ironvcs::commands::undo::execute_list(10).unwrap();
    let recorded = before.entries.as_ref().map(|e| e.len()).unwrap_or(0);
    assert!(
        recorded > 0,
        "nothing was recorded in the oplog, so this test cannot show anything: {:?}",
        before.message
    );
    let oplog = temp.path().join(".ironvcs").join("oplog.json");
    assert!(oplog.exists(), "no oplog.json was written");
    assert!(
        ironvcs::crypto::encryption::EncryptionManager::is_encrypted_payload(
            &fs::read(&oplog).unwrap()
        ),
        "the oplog is not encrypted, so rotation would not need to touch it"
    );

    ironvcs::commands::rotate_key::rotate_with_passphrases(OLD_PASSPHRASE, NEW_PASSPHRASE)
        .expect("rotation failed");

    std::env::set_var("IRONVCS_PASSPHRASE", NEW_PASSPHRASE);
    ironvcs::crypto::encryption::clear_derived_key_cache();

    // Both failure modes are covered, because the two fixes interlock. With the
    // `encrypted_blobs` half removed, `load_oplog` refuses by name rather than
    // reporting an empty history; before the `undo` half it was a silent zero.
    // Either way the log has not survived.
    let after = ironvcs::commands::undo::execute_list(10).unwrap_or_else(|e| {
        panic!(
            "the undo log did not survive rotation -- `undo list` refused: {}",
            e.internal_message()
        )
    });
    assert_eq!(
        after.entries.as_ref().map(|e| e.len()).unwrap_or(0),
        recorded,
        "the undo log did not survive rotation: {} entries before, and afterwards \
         `undo list` said {:?}",
        recorded,
        after.message
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key);
    let _ = fs::remove_file(key.with_extension("key.throttle"));
}

#[test]
fn test_rotate_key_re_encrypts_the_whole_repository() {
    let (temp, key) = packed_encrypted_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    std::env::set_var("IRONVCS_PASSPHRASE", OLD_PASSPHRASE);

    fs::write(temp.path().join("s.txt"), SECRET).unwrap();
    ironvcs::commands::add::execute(vec!["s.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("before rotation".to_string(), None).unwrap();
    ironvcs::commands::branch::execute(Some("feature-x".to_string()), false, false).unwrap();
    ironvcs::commands::gc::execute().unwrap();

    let head_before = ironvcs::core::read_ref(temp.path(), "heads/main").unwrap();

    // The rotation itself. Every part of this had never been executed: the one
    // existing test covered only the encryption-disabled early return.
    let response =
        ironvcs::commands::rotate_key::rotate_with_passphrases(OLD_PASSPHRASE, NEW_PASSPHRASE)
            .expect("rotation failed");
    assert!(
        response.objects_rotated > 0,
        "nothing was rotated: {:?}",
        response
    );

    // The repository opens with the new passphrase, all of it — including the
    // refs, which live in the encrypted ref index, and the objects that were
    // inside the pack.
    std::env::set_var("IRONVCS_PASSPHRASE", NEW_PASSPHRASE);
    ironvcs::crypto::encryption::clear_derived_key_cache();

    assert!(
        ironvcs::commands::status::execute().is_ok(),
        "status after rotation"
    );
    assert_eq!(
        ironvcs::core::read_ref(temp.path(), "heads/main").unwrap(),
        head_before,
        "the ref index did not survive rotation"
    );
    assert!(
        ironvcs::core::list_refs(temp.path(), "heads")
            .unwrap()
            .iter()
            .any(|r| r.name == "feature-x"),
        "branches did not survive rotation"
    );
    assert!(
        ironvcs::commands::show::execute("HEAD".to_string()).is_ok(),
        "the commit did not survive rotation"
    );

    // And the old passphrase no longer opens it.
    std::env::set_var("IRONVCS_PASSPHRASE", OLD_PASSPHRASE);
    ironvcs::crypto::encryption::clear_derived_key_cache();
    assert!(
        ironvcs::commands::status::execute().is_err(),
        "the old passphrase still opens the repository"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key);
    let _ = fs::remove_file(key.with_extension("key.throttle"));
}
