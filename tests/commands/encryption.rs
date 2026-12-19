/// Command tests for at-rest encryption
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1`.
use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};
use tempfile::TempDir;

static COUNTER: AtomicU32 = AtomicU32::new(0);

const PASSPHRASE: &str = "CorrectHorseBattery!99";
const SECRET: &[u8] = b"TOP-SECRET-PAYLOAD-4242";

/// A repository with at-rest encryption switched on from the start.
///
/// Returns the repo and the key-file path, which is per-test so concurrent
/// tests neither share a key nor a rate-limit counter.
fn encrypted_repo() -> (TempDir, std::path::PathBuf) {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();

    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let key = std::env::temp_dir().join(format!("lit_enc_test_{}_{}.key", std::process::id(), n));
    let _ = fs::remove_file(&key);

    fs::write(
        temp.path().join(".ironvcs").join("encryption.toml"),
        format!(
            "enabled = true\nkey_file = \"{}\"\nfips_mode = false\ncache_timeout_secs = 0\n",
            key.to_string_lossy().replace(char::from(92u8), "/")
        ),
    )
    .unwrap();

    // `init` wrote a plaintext index before encryption was configured. Drop it
    // so the repository starts encrypted rather than half-converted.
    let _ = fs::remove_file(temp.path().join(".ironvcs").join("index"));

    (temp, key)
}

/// A repository with encryption on and no `key_file` named, so it takes the
/// per-repository default.
fn encrypted_repo_with_default_key() -> TempDir {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();

    fs::write(
        temp.path().join(".ironvcs").join("encryption.toml"),
        "enabled = true\nfips_mode = false\ncache_timeout_secs = 0\n",
    )
    .unwrap();
    let _ = fs::remove_file(temp.path().join(".ironvcs").join("index"));

    temp
}

/// Where a repository's default key file actually lands on disk.
fn resolved_key_file(repo: &std::path::Path) -> std::path::PathBuf {
    let configured = ironvcs::crypto::encryption::default_key_file(repo);
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .expect("no home directory");
    std::path::PathBuf::from(configured.replacen('~', &home, 1))
}

/// Every file under `.ironvcs` that contains the secret in the clear.
fn plaintext_leaks(repo: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in walkdir::WalkDir::new(repo.join(".ironvcs"))
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_file() {
            if let Ok(bytes) = fs::read(entry.path()) {
                if bytes.windows(SECRET.len()).any(|w| w == SECRET) {
                    found.push(entry.path().to_path_buf());
                }
            }
        }
    }
    found
}

#[test]
fn test_encrypted_repository_never_writes_plaintext() {
    let (temp, key) = encrypted_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    fs::write(temp.path().join("s.txt"), SECRET).unwrap();
    ironvcs::commands::add::execute(vec!["s.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("encrypted".to_string(), None).unwrap();

    assert!(
        plaintext_leaks(temp.path()).is_empty(),
        "loose objects leaked plaintext: {:?}",
        plaintext_leaks(temp.path())
    );

    // Packing must not undo the encryption. write_pack goes through the same
    // manager the loose objects did, so the pack is ciphertext too.
    ironvcs::commands::gc::execute().unwrap();
    assert!(
        plaintext_leaks(temp.path()).is_empty(),
        "gc leaked plaintext into the pack: {:?}",
        plaintext_leaks(temp.path())
    );

    // And it is all still readable through the pack.
    assert!(
        ironvcs::commands::status::execute().is_ok(),
        "status after gc"
    );
    assert!(
        ironvcs::commands::show::execute("HEAD".to_string()).is_ok(),
        "show HEAD after gc"
    );

    // Encryption is only worth anything if the data is unreachable without the
    // passphrase. With no source available `new_auto` leaves the manager locked.
    std::env::remove_var("IRONVCS_PASSPHRASE");
    assert!(
        ironvcs::commands::status::execute().is_err(),
        "an encrypted repository must not be readable without the passphrase"
    );

    let _ = fs::remove_file(&key);
}

#[test]
fn test_two_repositories_do_not_share_one_key_file() {
    // The documented `key_file = "~/.lit/encryption.key"` was one file for
    // every repository on the machine, so the second repository to be
    // initialised had to reuse the first one's passphrase or fail. With no
    // key_file configured each repository resolves its own.
    let first = encrypted_repo_with_default_key();
    let second = encrypted_repo_with_default_key();

    let key_first = resolved_key_file(first.path());
    let key_second = resolved_key_file(second.path());
    assert_ne!(
        key_first, key_second,
        "two repositories resolved to the same key file"
    );
    let _ = fs::remove_file(&key_first);
    let _ = fs::remove_file(&key_second);

    let other_passphrase = "DifferentHorse!77";

    {
        let _cwd = super::test_helpers::CwdGuard::new(first.path());
        std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);
        fs::write(first.path().join("a.txt"), SECRET).unwrap();
        ironvcs::commands::add::execute(vec!["a.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("first".to_string(), None).unwrap();
    }

    // A different passphrase in the second repository. Against a shared key
    // file this failed with "Invalid passphrase".
    {
        let _cwd = super::test_helpers::CwdGuard::new(second.path());
        std::env::set_var("IRONVCS_PASSPHRASE", other_passphrase);
        fs::write(second.path().join("b.txt"), SECRET).unwrap();
        ironvcs::commands::add::execute(vec!["b.txt".to_string()]).unwrap();
        ironvcs::commands::commit::execute("second".to_string(), None).unwrap();
        assert!(
            ironvcs::commands::status::execute().is_ok(),
            "second repository"
        );
    }

    assert!(key_first.exists(), "the first key file was not created");
    assert!(key_second.exists(), "the second key file was not created");

    // Each opens with its own passphrase and not with the other's.
    {
        let _cwd = super::test_helpers::CwdGuard::new(first.path());
        std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);
        assert!(
            ironvcs::commands::status::execute().is_ok(),
            "first reopened"
        );
        std::env::set_var("IRONVCS_PASSPHRASE", other_passphrase);
        assert!(
            ironvcs::commands::status::execute().is_err(),
            "the other repository's passphrase must not open this one"
        );
    }

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key_first);
    let _ = fs::remove_file(&key_second);
    let _ = fs::remove_file(key_first.with_extension("key.throttle"));
    let _ = fs::remove_file(key_second.with_extension("key.throttle"));
}

#[test]
fn test_the_resolved_key_file_is_recorded_so_a_move_does_not_lose_it() {
    // The default path is derived from the repository's location, so it has to
    // be written down the first time it is resolved — otherwise moving the
    // repository silently points it at a key that does not exist.
    let repo = encrypted_repo_with_default_key();
    let key = resolved_key_file(repo.path());
    let _ = fs::remove_file(&key);

    let config = ironvcs::crypto::encryption::EncryptionConfig::load(repo.path()).unwrap();
    assert!(!config.key_file.is_empty(), "key_file was left unresolved");

    let written = fs::read_to_string(repo.path().join(".ironvcs").join("encryption.toml")).unwrap();
    assert!(
        written.contains(&config.key_file),
        "the resolved key file was not recorded in encryption.toml, got: {}",
        written
    );

    let _ = fs::remove_file(&key);
}

#[test]
fn test_a_missing_key_file_is_not_quietly_replaced() {
    // Deleting the key file used to make the next command create a new one,
    // which then failed to decrypt anything with a message about headers.
    let repo = encrypted_repo_with_default_key();
    let key = resolved_key_file(repo.path());
    let _ = fs::remove_file(&key);

    let _cwd = super::test_helpers::CwdGuard::new(repo.path());
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    fs::write(repo.path().join("f.txt"), SECRET).unwrap();
    ironvcs::commands::add::execute(vec!["f.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("encrypted".to_string(), None).unwrap();
    assert!(key.exists(), "the key file should have been created");

    fs::remove_file(&key).unwrap();

    // A real second command would be a new process. In-process the key is
    // already derived and cached, and the cache is consulted before the file.
    ironvcs::crypto::encryption::clear_derived_key_cache();

    let err = ironvcs::commands::status::execute().unwrap_err();
    let rendered = format!("{} {}", err, err.suggestions().join(" "));
    assert!(
        rendered.contains("key file is gone"),
        "a lost key file should say so, got: {}",
        rendered
    );
    assert!(
        !key.exists(),
        "a new key file was created over an encrypted repository"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key);
}

#[test]
fn test_enabling_encryption_on_an_existing_repository_explains_itself() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Commit first, unencrypted.
    fs::write(temp.path().join("f.txt"), b"plain").unwrap();
    ironvcs::commands::add::execute(vec!["f.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("plain".to_string(), None).unwrap();

    // Then switch encryption on, which cannot work: the existing index and
    // objects carry no header of ours.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let key = std::env::temp_dir().join(format!("lit_mig_{}_{}.key", std::process::id(), n));
    let _ = fs::remove_file(&key);
    fs::write(
        temp.path().join(".ironvcs").join("encryption.toml"),
        format!(
            "enabled = true\nkey_file = \"{}\"\nfips_mode = false\ncache_timeout_secs = 0\n",
            key.to_string_lossy().replace(char::from(92u8), "/")
        ),
    )
    .unwrap();
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    let err = ironvcs::commands::status::execute().unwrap_err();

    // The rendered message is sanitized, so the suggestions are the only thing
    // the user sees. Previously this surfaced as "Unsupported encryption
    // version: 123" internally and a bare "Operation failed" outside.
    let hints = err.suggestions().join(" ");
    assert!(
        hints.contains("already has commits"),
        "the failure should explain that encryption cannot be switched on later, got: {}",
        hints
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key);
}

/// Turn encryption on for a repository that already has plaintext commits.
fn enable_encryption_late(repo: &std::path::Path) -> std::path::PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let key = std::env::temp_dir().join(format!("lit_mig_{}_{}.key", std::process::id(), n));
    let _ = fs::remove_file(&key);
    fs::write(
        repo.join(".ironvcs").join("encryption.toml"),
        format!(
            "enabled = true\nkey_file = \"{}\"\nfips_mode = false\ncache_timeout_secs = 0\n",
            key.to_string_lossy().replace(char::from(92u8), "/")
        ),
    )
    .unwrap();
    key
}

#[test]
fn test_migrate_encryption_rescues_a_plaintext_repository() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Commit in the clear, then pack, so migration has to handle both a pack
    // and the loose objects `gc` leaves behind.
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(temp.path().join("src").join("a.txt"), SECRET).unwrap();
    fs::write(temp.path().join("b.txt"), b"plain").unwrap();
    ironvcs::commands::add::execute(vec!["src/a.txt".to_string(), "b.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("plaintext".to_string(), None).unwrap();
    ironvcs::commands::gc::execute().unwrap();

    let key = enable_encryption_late(temp.path());
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    // Before migrating, the repository is unusable: its content carries no
    // encryption header and every command that reads the index fails.
    assert!(
        ironvcs::commands::status::execute().is_err(),
        "the repository should be unreadable before migration"
    );

    let response = ironvcs::commands::migrate_encryption::execute().unwrap();
    assert!(
        response.objects_unpacked > 0,
        "the pack should have been expanded, got {:?}",
        response
    );

    // Now it works, and nothing is left in the clear.
    assert!(
        ironvcs::commands::status::execute().is_ok(),
        "status after migration"
    );
    assert!(
        ironvcs::commands::show::execute("HEAD".to_string()).is_ok(),
        "show HEAD after migration"
    );
    assert!(
        plaintext_leaks(temp.path()).is_empty(),
        "migration left plaintext behind: {:?}",
        plaintext_leaks(temp.path())
    );

    // Running it again must be a no-op rather than double-encrypting.
    let again = ironvcs::commands::migrate_encryption::execute().unwrap();
    assert_eq!(
        again.objects_encrypted, 0,
        "second run should encrypt nothing"
    );
    assert_eq!(again.objects_unpacked, 0, "second run should find no packs");
    assert!(
        again.already_encrypted > 0,
        "second run should find work done"
    );
    assert!(
        ironvcs::commands::status::execute().is_ok(),
        "the repository must survive a second migration"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key);
}

#[test]
fn test_refs_expose_neither_hash_nor_name_on_disk() {
    let (temp, key) = encrypted_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    fs::write(temp.path().join("f.txt"), SECRET).unwrap();
    ironvcs::commands::add::execute(vec!["f.txt".to_string()]).unwrap();
    ironvcs::commands::commit::execute("encrypted".to_string(), None).unwrap();
    ironvcs::commands::branch::execute(Some("feature-x".to_string()), false, false).unwrap();

    // Neither the hash a ref points at nor the ref's own name may be readable
    // off disk. Refs were once written in the clear, exposing the whole commit
    // graph; encrypting the contents then still left every branch and tag name
    // visible, because a name is a filename.
    let head = ironvcs::core::read_ref(temp.path(), "heads/main").unwrap();
    let lit_dir = temp.path().join(".ironvcs");

    assert!(
        lit_dir.join("refs.enc").exists(),
        "an encrypted repository should keep its refs in one encrypted index"
    );

    let mut loose = Vec::new();
    let mut exposes_name = Vec::new();
    let mut exposes_hash = Vec::new();
    for entry in walkdir::WalkDir::new(&lit_dir).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        if entry.path().starts_with(lit_dir.join("refs")) {
            loose.push(entry.path().to_path_buf());
        }
        if entry.path().to_string_lossy().contains("feature-x") {
            exposes_name.push(entry.path().to_path_buf());
        }
        if let Ok(bytes) = fs::read(entry.path()) {
            if bytes.windows(9).any(|w| w == b"feature-x") {
                exposes_name.push(entry.path().to_path_buf());
            }
            if bytes.windows(head.len()).any(|w| w == head.as_bytes()) {
                exposes_hash.push(entry.path().to_path_buf());
            }
        }
    }

    assert!(loose.is_empty(), "refs left loose on disk: {:?}", loose);
    assert!(
        exposes_name.is_empty(),
        "the branch name is readable on disk: {:?}",
        exposes_name
    );
    assert!(
        exposes_hash.is_empty(),
        "the commit hash is readable on disk: {:?}",
        exposes_hash
    );

    // And it all still reads back.
    assert!(ironvcs::commands::status::execute().is_ok(), "status");
    assert!(
        ironvcs::commands::branch::execute(None, false, false).is_ok(),
        "branch"
    );
    assert!(
        ironvcs::commands::show::execute("HEAD".to_string()).is_ok(),
        "show HEAD"
    );
    assert!(
        ironvcs::core::list_refs(temp.path(), "heads")
            .unwrap()
            .iter()
            .any(|r| r.name == "feature-x"),
        "the branch must still be listed even though its name is not on disk"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key);
}

// ---------------------------------------------------------------------------
// The identity's private key
//
// `did.json` holds `private_key` as plaintext hex, which made it the one
// secret-bearing file that at-rest encryption did not cover: a repository
// could report itself fully encrypted while its signing key sat in the clear.
// ---------------------------------------------------------------------------

use ironvcs::identity::did::{
    load_identity, migrate_identity_encryption, save_identity, DidKeyPair, DidMethod,
    IdentityStorage,
};

/// One key file shared by the identity tests below.
///
/// Key derivation is PBKDF2 at 600,000 iterations, which a debug build pays in
/// minutes where a release build pays a fraction of a second. The derived-key
/// cache is keyed on the key file and the passphrase, so pointing these tests
/// at a single key file costs one derivation for the group instead of one per
/// test. They still share no repository: every one gets its own `TempDir`, and
/// the key file is the only thing in common. It is deliberately not deleted
/// between them, because deleting it is what would force the derivation again.
fn shared_identity_key() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("lit_identity_test_{}.key", std::process::id()))
}

/// Write an `encryption.toml` naming the shared key file.
fn point_at_shared_key(repo: &std::path::Path) {
    fs::write(
        repo.join(".ironvcs").join("encryption.toml"),
        format!(
            "enabled = true\nkey_file = \"{}\"\nfips_mode = false\ncache_timeout_secs = 0\n",
            shared_identity_key()
                .to_string_lossy()
                .replace(char::from(92u8), "/")
        ),
    )
    .unwrap();
}

/// A repository with encryption on from the start, on the shared key.
fn identity_repo_encrypted() -> TempDir {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    point_at_shared_key(temp.path());
    // `init` wrote a plaintext index before encryption was configured.
    let _ = fs::remove_file(temp.path().join(".ironvcs").join("index"));
    temp
}

/// Whether `did.json` is ciphertext, whether the private key's field name is
/// readable in it, and its raw bytes.
fn identity_is_sealed(repo: &std::path::Path) -> (bool, bool, Vec<u8>) {
    let raw = fs::read(ironvcs::identity::did::identity_path(repo)).unwrap();
    let sealed = ironvcs::crypto::encryption::EncryptionManager::is_encrypted_payload(&raw);
    let marker = b"private_key";
    let leaks = raw.windows(marker.len()).any(|w| w == marker);
    (sealed, leaks, raw)
}

#[test]
fn an_identity_in_an_unencrypted_repository_says_it_is_plaintext() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();

    let keypair = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    let storage = save_identity(temp.path(), &keypair).unwrap();

    // The caller has to be able to tell, because this is what the `did
    // generate` warning is derived from. Reporting Encrypted here would make
    // the command claim protection the file does not have.
    assert_eq!(
        storage,
        IdentityStorage::Plaintext,
        "encryption is off, so the key cannot have been encrypted"
    );

    let (sealed, _leaks, raw) = identity_is_sealed(temp.path());
    assert!(
        !sealed,
        "with encryption off the file should be plain JSON, first byte {:#04x}",
        raw.first().copied().unwrap_or(0)
    );
    assert_eq!(
        load_identity(temp.path()).unwrap().did,
        keypair.did,
        "a plaintext identity must read back"
    );
}

#[test]
fn an_identity_in_an_encrypted_repository_is_ciphertext_on_disk() {
    let temp = identity_repo_encrypted();
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    let keypair = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    let storage = save_identity(temp.path(), &keypair).unwrap();
    assert_eq!(storage, IdentityStorage::Encrypted);

    let (sealed, leaks, raw) = identity_is_sealed(temp.path());
    assert!(
        sealed,
        "the identity was written unencrypted, first byte {:#04x}",
        raw.first().copied().unwrap_or(0)
    );
    assert!(
        !leaks,
        "the field name `private_key` is still readable on disk"
    );

    let read_back = load_identity(temp.path()).unwrap();
    assert_eq!(read_back.did, keypair.did, "the DID did not round-trip");
    assert_eq!(
        read_back.private_key, keypair.private_key,
        "the private key did not round-trip"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
}

#[test]
fn an_identity_is_not_written_at_all_when_the_key_cannot_be_used() {
    // Fail closed. Encryption is on and there is no passphrase, so the manager
    // is locked; the alternative to refusing is writing the signing key in the
    // clear in a repository whose whole configuration says not to.
    let temp = identity_repo_encrypted();
    std::env::remove_var("IRONVCS_PASSPHRASE");

    let keypair = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    let err = save_identity(temp.path(), &keypair)
        .expect_err("a locked repository must refuse to store an identity");
    // `Display` sanitizes every `General` to "Operation failed", so the
    // suggestions are the only part of a refusal the caller ever sees. A
    // carefully worded internal message with no arm in `suggestions()` is a
    // message written for a log nobody reads.
    let hints = err.suggestions().join(" ");
    assert!(
        hints.contains("nothing was written"),
        "the refusal should tell the caller nothing was written, got: {}",
        hints
    );
    assert!(
        hints.contains("IRONVCS_PASSPHRASE"),
        "the refusal should name the thing that fixes it, got: {}",
        hints
    );
    assert!(
        !ironvcs::identity::did::identity_path(temp.path()).exists(),
        "nothing may be left behind at the identity's final path"
    );
    assert!(
        !ironvcs::identity::did::identity_dir(temp.path())
            .join("did.json.tmp")
            .exists(),
        "the temporary file was left behind"
    );
    // Not even the directory. An empty `identity/` holds no key, so this is
    // not a leak -- it is a false signal, which for an agent reading the
    // repository is its own kind of defect: the directory existing is the
    // evidence that `did generate` has been run, so an empty one invites the
    // reading that an identity was created and then lost. A refusal leaves
    // the repository indistinguishable from one where nobody ran the command.
    assert!(
        !ironvcs::identity::did::identity_dir(temp.path()).exists(),
        "a refused write left an empty identity directory behind"
    );
}

#[test]
fn turning_encryption_on_later_encrypts_the_identity_too() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();

    // Generated before encryption was configured, so plaintext on disk.
    let keypair = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    assert_eq!(
        save_identity(temp.path(), &keypair).unwrap(),
        IdentityStorage::Plaintext
    );
    assert!(
        !identity_is_sealed(temp.path()).0,
        "control: the identity starts as plaintext"
    );

    point_at_shared_key(temp.path());
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    assert!(
        migrate_identity_encryption(temp.path()).unwrap(),
        "the plaintext identity should have been encrypted"
    );
    let (sealed, leaks, _) = identity_is_sealed(temp.path());
    assert!(sealed, "the identity is still plaintext after migrating");
    assert!(!leaks, "`private_key` is still readable on disk");

    let read_back = load_identity(temp.path()).unwrap();
    assert_eq!(
        read_back.did, keypair.did,
        "migration changed the identity rather than re-encoding it"
    );
    assert_eq!(read_back.private_key, keypair.private_key);

    // Idempotent: a second run has to find nothing to do rather than encrypt
    // the ciphertext again, which would leave a file nothing can read.
    assert!(
        !migrate_identity_encryption(temp.path()).unwrap(),
        "the second run should report no work"
    );
    assert_eq!(
        load_identity(temp.path()).unwrap().did,
        keypair.did,
        "the identity must survive a second migration"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
}

#[test]
fn migrating_a_repository_with_no_identity_is_not_an_error() {
    // `migrate-encryption` runs on repositories that never ran `did generate`,
    // which is most of them. A missing identity is nothing to report.
    let temp = identity_repo_encrypted();
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    assert!(
        !migrate_identity_encryption(temp.path()).unwrap(),
        "no identity means no migration"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
}

#[test]
fn migrating_an_identity_without_encryption_says_what_to_turn_on() {
    // Reached by calling `migrate_identity_encryption` directly; the command
    // refuses earlier. The point is that the refusal names the config key,
    // because "Operation failed" leaves a caller with a plaintext key and no
    // idea which of the two subsystems to look at.
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    std::env::remove_var("IRONVCS_PASSPHRASE");

    let keypair = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    save_identity(temp.path(), &keypair).unwrap();

    let err = migrate_identity_encryption(temp.path())
        .expect_err("there is no key to encrypt the identity with");
    let hints = err.suggestions().join(" ");
    assert!(
        hints.contains("encryption.toml"),
        "the refusal should name the file that turns encryption on, got: {}",
        hints
    );

    // And it left the identity readable rather than half-converting it.
    assert!(!identity_is_sealed(temp.path()).0);
    assert_eq!(load_identity(temp.path()).unwrap().did, keypair.did);
}

#[test]
fn migration_refuses_to_encrypt_an_identity_it_cannot_parse() {
    // Encrypting bytes that are not a keypair would produce a file that
    // decrypts to garbage, so the damage would only surface at the next
    // `did show`. Leave it alone and say so.
    let temp = identity_repo_encrypted();
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    let dir = ironvcs::identity::did::identity_dir(temp.path());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("did.json"), b"{ not json").unwrap();

    let err = migrate_identity_encryption(temp.path())
        .expect_err("an unparseable identity must not be encrypted");
    let hints = err.suggestions().join(" ");
    assert!(
        hints.contains("left exactly as it was"),
        "the refusal should say the file was left alone, got: {}",
        hints
    );
    assert_eq!(
        fs::read(dir.join("did.json")).unwrap(),
        b"{ not json",
        "the file was modified despite the refusal"
    );

    std::env::remove_var("IRONVCS_PASSPHRASE");
}

#[test]
fn test_encrypted_refs_concurrent_writes_never_lose_branches() {
    use std::sync::{Arc, Barrier};
    use std::thread;

    let (temp, key) = encrypted_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());
    std::env::set_var("IRONVCS_PASSPHRASE", PASSPHRASE);

    // Initialize key & initial commit once before spawning concurrent writers.
    fs::write(temp.path().join("seed.txt"), "seed\n").unwrap();
    ironvcs::commands::add::execute(vec!["seed.txt".to_string()]).unwrap();
    let seed_hash = ironvcs::commands::commit::execute("seed".to_string(), None)
        .unwrap()
        .hash;

    let barrier = Arc::new(Barrier::new(6));
    let mut handles = Vec::new();
    for i in 0..6 {
        let repo_path = temp.path().to_path_buf();
        let b = Arc::clone(&barrier);
        let h = seed_hash.clone();
        handles.push(thread::spawn(move || {
            b.wait();
            ironvcs::core::write_ref(&repo_path, &format!("heads/worker-{i}"), &h).unwrap();
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let refs = ironvcs::core::list_refs(temp.path(), "heads").unwrap();
    let names: Vec<String> = refs.into_iter().map(|r| r.name).collect();
    for i in 0..6 {
        assert!(
            names.contains(&format!("worker-{i}")),
            "concurrent encrypted ref write lost worker-{i}: {:?}",
            names
        );
    }

    std::env::remove_var("IRONVCS_PASSPHRASE");
    let _ = fs::remove_file(&key);
}
