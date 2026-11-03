/// Command tests for `lit config`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
use tempfile::TempDir;

// Helper to initialize a test repository
fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

#[test]
fn test_config_show() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Show));
    assert!(result.is_ok(), "Config show should succeed");
}

#[test]
fn test_config_show_no_command() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Calling with None should default to show
    let result = ironvcs::commands::config::execute(None);
    assert!(
        result.is_ok(),
        "Config with no command should default to show"
    );
}

#[test]
fn test_config_get_airgap_enabled() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Get {
        key: "airgap.enabled".to_string(),
    }));
    assert!(result.is_ok(), "Config get airgap.enabled should succeed");
}

#[test]
fn test_config_get_airgap_strict_mode() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Get {
        key: "airgap.strict_mode".to_string(),
    }));
    assert!(
        result.is_ok(),
        "Config get airgap.strict_mode should succeed"
    );
}

#[test]
fn test_config_get_unknown_key() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Get {
        key: "unknown.key".to_string(),
    }));
    assert!(result.is_err(), "Config get with unknown key should fail");
    let error = result.unwrap_err();
    let error = error.internal_message();
    assert!(
        error.contains("Unknown configuration key"),
        "Error should mention unknown key"
    );
}

#[test]
fn test_config_set_airgap_enabled_true() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: "airgap.enabled".to_string(),
        value: "true".to_string(),
        global: false,
    }));
    assert!(
        result.is_ok(),
        "Config set airgap.enabled to true should succeed"
    );

    // Verify it was set
    let get_result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Get {
        key: "airgap.enabled".to_string(),
    }));
    assert!(
        get_result.is_ok(),
        "Should be able to get the value after setting"
    );

    // Clean up: disable airgap mode AND restore config file to avoid affecting other tests
    ironvcs::network::AirgapConfig::disable_airgap_mode();
    ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: "airgap.enabled".to_string(),
        value: "false".to_string(),
        global: false,
    }))
    .ok();
}

#[test]
fn test_config_set_airgap_enabled_false() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: "airgap.enabled".to_string(),
        value: "false".to_string(),
        global: false,
    }));
    assert!(
        result.is_ok(),
        "Config set airgap.enabled to false should succeed"
    );
}

#[test]
fn test_config_set_airgap_strict_mode() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: "airgap.strict_mode".to_string(),
        value: "true".to_string(),
        global: false,
    }));
    assert!(
        result.is_ok(),
        "Config set airgap.strict_mode should succeed"
    );

    // Clean up: disable airgap mode AND restore config file to avoid affecting other tests
    ironvcs::network::AirgapConfig::disable_airgap_mode();
    ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: "airgap.strict_mode".to_string(),
        value: "false".to_string(),
        global: false,
    }))
    .ok();
}

#[test]
fn test_config_set_invalid_boolean() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: "airgap.enabled".to_string(),
        value: "invalid".to_string(),
        global: false,
    }));
    assert!(
        result.is_err(),
        "Config set with invalid boolean should fail"
    );
    let error = result.unwrap_err();
    let error = error.internal_message();
    assert!(
        error.contains("is not a boolean"),
        "Error should say the value is not a boolean, and name it: {error}"
    );
}

#[test]
fn test_config_set_unsupported_key() {
    let temp = init_test_repo();

    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let result = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: "unsupported.key".to_string(),
        value: "value".to_string(),
        global: false,
    }));
    assert!(
        result.is_err(),
        "Config set with unsupported key should fail"
    );
    let error = result.unwrap_err();
    let error = error.internal_message();
    assert!(
        error.contains("Unknown configuration key"),
        "A key in neither store should read as unknown, not as unsupported: {error}"
    );
}

// ---------------------------------------------------------------------------
// The LitConfig key space, which this command could not reach at all before.
//
// Every test here passes `global: false` and runs inside a temporary
// repository, so the writes land in that repository's own config file. A test
// with `global: true` would edit the real `~/.ironvcsconfig.toml` of whoever
// ran the suite.
// ---------------------------------------------------------------------------

fn get(key: &str) -> Result<ironvcs::response::ConfigResponse, ironvcs::errors::LitError> {
    ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Get {
        key: key.to_string(),
    }))
}

fn set(
    key: &str,
    value: &str,
) -> Result<ironvcs::response::ConfigResponse, ironvcs::errors::LitError> {
    ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Set {
        key: key.to_string(),
        value: value.to_string(),
        global: false,
    }))
}

fn value_of(resp: ironvcs::response::ConfigResponse) -> String {
    match resp {
        ironvcs::response::ConfigResponse::Get { value, .. } => value,
        ironvcs::response::ConfigResponse::Set { value, .. } => value,
        other => panic!("expected a get or set response, got {other:?}"),
    }
}

/// Before this commit every one of these answered GENERAL_ERROR: the keys
/// were documented, implemented and unreachable from the command that is
/// supposed to serve them.
#[test]
fn every_lit_config_key_can_be_read_through_the_command() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    for key in ironvcs::config::LitConfig::KEYS {
        assert!(
            get(key).is_ok(),
            "`config get {key}` failed, but it is a documented key"
        );
    }
}

#[test]
fn a_lit_config_key_set_then_read_returns_the_new_value() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    assert_eq!(value_of(get("lfs.enabled").unwrap()), "false");
    set("lfs.enabled", "true").expect("`config set lfs.enabled true` should succeed");
    assert_eq!(
        value_of(get("lfs.enabled").unwrap()),
        "true",
        "the value did not survive the round trip through the file"
    );
}

/// The point of writing partially rather than serializing the resolved
/// config: a file that states one thing must not become a file that states
/// everything, or a later change to any default can never reach this user.
#[test]
fn setting_one_key_does_not_write_the_other_keys() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    set("lfs.enabled", "true").unwrap();

    let path = ironvcs::config::LitConfig::local_config_path(temp.path());
    let written = std::fs::read_to_string(&path).expect("config file should exist after a set");

    assert!(
        written.contains("enabled"),
        "the key that was set is missing"
    );
    for key in ironvcs::config::LitConfig::KEYS {
        if *key == "lfs.enabled" {
            continue;
        }
        let field = key.split('.').nth(1).unwrap();
        assert!(
            !written.contains(field),
            "setting lfs.enabled also wrote `{field}`; the file now pins {key} \
             against future default changes.\n{written}"
        );
    }
}

/// The payoff of editing the document rather than rewriting it.
#[test]
fn setting_a_key_keeps_the_rest_of_the_file_including_comments() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let path = ironvcs::config::LitConfig::local_config_path(temp.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "# why this repository pins the branch name\n[core]\ndefault_branch = \"trunk\"\n",
    )
    .unwrap();

    set("lfs.enabled", "true").unwrap();

    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("# why this repository pins the branch name"),
        "the comment was destroyed by a set:\n{written}"
    );
    assert!(
        written.contains("trunk"),
        "an unrelated setting was lost by a set:\n{written}"
    );
    assert_eq!(value_of(get("core.default_branch").unwrap()), "trunk");
}

#[test]
fn a_typo_in_a_boolean_is_refused_and_changes_nothing() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let before = value_of(get("security.fips_mode").unwrap());
    assert_eq!(before, "true", "fips_mode should default on");

    let err = set("security.fips_mode", "flase").expect_err("a typo must not be accepted");
    assert!(
        err.internal_message().contains("is not a boolean"),
        "unexpected message: {}",
        err.internal_message()
    );
    assert_eq!(
        value_of(get("security.fips_mode").unwrap()),
        "true",
        "a refused set still changed the value"
    );
}

/// A key that exists but cannot be written from the command line says so and
/// names the file, instead of reading as a key that does not exist.
#[test]
fn a_read_only_network_key_is_refused_by_name() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let err = set("network.allowed_hosts", "example.com").expect_err("should be read-only");
    let msg = err.internal_message();
    assert!(
        msg.contains("read-only"),
        "a settable-looking key should be refused as read-only: {msg}"
    );
    assert!(
        get("network.allowed_hosts").is_ok(),
        "the key is still readable"
    );
}

/// The alias used to work for reads and not for writes.
#[test]
fn an_alias_resolves_on_the_write_path_too() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let err = set("security.audit_log", "true").expect_err("this key is read-only");
    let msg = err.internal_message();
    assert!(
        msg.contains("security.network_audit_log"),
        "the alias was not resolved before the write was refused: {msg}"
    );
    assert!(
        !msg.contains("Unknown configuration key"),
        "an alias that reads must not write as unknown: {msg}"
    );
}

#[test]
fn show_lists_both_key_spaces() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let resp = ironvcs::commands::config::execute(Some(ironvcs::ConfigCommands::Show)).unwrap();
    let keys: Vec<String> = match resp {
        ironvcs::response::ConfigResponse::Show { entries } => {
            entries.into_iter().map(|e| e.key).collect()
        }
        other => panic!("expected show, got {other:?}"),
    };

    assert!(
        keys.iter().any(|k| k == "core.default_branch"),
        "show omits the LitConfig space: {keys:?}"
    );
    assert!(
        keys.iter().any(|k| k == "airgap.enabled"),
        "show omits the airgap space: {keys:?}"
    );
}

/// `set` reports where it wrote, because the same key can live in two files.
#[test]
fn a_set_names_the_file_it_wrote() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let resp = set("core.default_branch", "trunk").unwrap();
    match resp {
        ironvcs::response::ConfigResponse::Set { file, .. } => {
            let file = file.expect("a set should report its file");
            assert!(
                file.ends_with("config.toml"),
                "unexpected file reported: {file}"
            );
        }
        other => panic!("expected set, got {other:?}"),
    }
}

/// A file with a syntax error is left alone rather than replaced, because the
/// settings it still contains belong to whoever wrote them.
#[test]
fn a_set_refuses_to_overwrite_an_unparseable_file() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let path = ironvcs::config::LitConfig::local_config_path(temp.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let broken = "[core\ndefault_branch = \"trunk\"\n";
    std::fs::write(&path, broken).unwrap();

    let err = set("lfs.enabled", "true").expect_err("an unparseable file should stop the write");
    assert!(
        err.internal_message().contains("left untouched"),
        "unexpected message: {}",
        err.internal_message()
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        broken,
        "the file was modified despite the refusal"
    );
}
