//! `config show`, `config get` and `config set` over the whole configuration.
//!
//! There are two configuration stores behind this one command surface:
//!
//! * the airgap and network settings, in `~/.ironvcs/airgap.toml` and
//!   `~/.ironvcsconfig`, read and written through [`AirgapConfig`] and
//!   [`NetworkConfig`];
//! * everything in [`LitConfig`] -- core, agent, merge, security, performance
//!   and LFS -- layered from the user-global file, the repository's
//!   `config.toml` and the environment.
//!
//! Until this commit only the first was reachable. `LitConfig` had fifteen
//! documented keys, a key table, a getter and a setter, and no way to call
//! any of it: `config get core.default_branch` answered
//! `{"code":"GENERAL_ERROR"}`, because this command served a disjoint
//! eleven-key space and had never heard of it. Two configuration systems, one
//! of them invisible, is worse than one: an agent that reads the
//! documentation, sets a key and is told the key does not exist has no way to
//! tell a typo from an unwired feature.
//!
//! So both spaces are served here, from their own single sources -- [`KEYS`]
//! for this file's space and [`LitConfig::KEYS`] for the other. Neither list
//! is retyped. A test asserts they are disjoint, because a key in both would
//! be read from whichever store this file consulted first and written to the
//! other, which is the most confusing failure available.

use crate::config::LitConfig;
use crate::network::{AirgapConfig, NetworkConfig};
use crate::response::{ConfigEntry, ConfigResponse};

pub fn execute(
    command: Option<crate::ConfigCommands>,
) -> Result<ConfigResponse, crate::errors::LitError> {
    match command {
        Some(crate::ConfigCommands::Show) | None => show_config(),
        Some(crate::ConfigCommands::Get { key }) => get_config(&key),
        Some(crate::ConfigCommands::Set { key, value, global }) => set_config(&key, &value, global),
    }
}

/// Every airgap and network key `config show` reports and `config get` reads.
///
/// One list, consulted by both. They used to be two independently written
/// match arms, and they had drifted: `show` reported
/// `security.network_audit_log_path`, while `get` accepted only
/// `security.audit_log_path`. So an agent that used the documented discovery
/// command to find a key, then read it the documented way, got
/// `{"code":"GENERAL_ERROR","message":"Operation failed"}` -- and `get`'s own
/// suggestion text named two keys `show` never prints while omitting the four
/// it does. Discoverability is a stated goal of this tool; a discovery surface
/// that lists unreadable keys is worse than none, because the agent believes
/// it has learned something.
///
/// This is the third instance of the same seam this release, after the MCP
/// tool schema and the `ai` fallback: **two pieces of code deriving the same
/// contract separately will disagree, and nothing notices until something
/// drives both.** The fix is not a test that compares them, it is one source
/// they both read.
pub(crate) const KEYS: [&str; 11] = [
    "airgap.enabled",
    "airgap.strict_mode",
    "airgap.allowed_transports",
    "airgap.allowed_media",
    "airgap.allowed_shares",
    "network.allowed_networks",
    "network.allowed_hosts",
    "security.network_audit_log",
    "security.network_audit_log_path",
    "security.airgap_audit_log",
    "security.airgap_audit_log_path",
];

/// The airgap and network keys `config set` can write.
///
/// The rest are read-only from the command line, and the error for them names
/// the file to edit. They are allowlists and transport whitelists; putting
/// them behind a command-line parser is a change that deserves its own
/// validation tests rather than a ride-along in a commit about reachability.
/// Recorded as a known gap rather than papered over: `show` and `get` cover
/// eleven keys here and `set` covers two.
const WRITABLE_KEYS: [&str; 2] = ["airgap.enabled", "airgap.strict_mode"];

/// The spellings `config get` accepted before [`KEYS`] existed.
///
/// Kept, because an agent or script written against the old `get` would
/// otherwise break on a release whose point was to stop breaking contracts
/// quietly.
const ALIASES: [(&str, &str); 2] = [
    ("security.audit_log", "security.network_audit_log"),
    ("security.audit_log_path", "security.network_audit_log_path"),
];

/// What an absent or empty value reads as.
///
/// A literal, rather than an empty string, so a caller can tell "configured
/// to nothing" from "the field came back blank".
const NONE: &str = "(none)";

/// Resolve a key's old spelling to its current one.
///
/// Applied to reads *and* writes. It used to be applied only inside
/// `read_key`, so `config get security.audit_log` worked and
/// `config set security.audit_log true` reported the key unsupported -- an
/// alias that exists in one direction is a contract that half works, which is
/// harder to discover than one that does not work at all.
fn canonical(key: &str) -> &str {
    ALIASES
        .iter()
        .find(|(old, _)| *old == key)
        .map_or(key, |(_, current)| *current)
}

/// Read one airgap or network key. Total over [`KEYS`].
fn read_key(key: &str, network: &NetworkConfig, airgap: &AirgapConfig) -> Option<String> {
    let key = canonical(key);

    let list = |values: &[String]| {
        if values.is_empty() {
            NONE.to_string()
        } else {
            values.join(", ")
        }
    };

    Some(match key {
        "airgap.enabled" => airgap.enabled.to_string(),
        "airgap.strict_mode" => airgap.strict_mode.to_string(),
        "airgap.allowed_transports" => format!("{:?}", airgap.allowed_transports),
        "airgap.allowed_media" => list(&airgap.allowed_media),
        "airgap.allowed_shares" => list(&airgap.allowed_shares),
        "network.allowed_networks" => list(&network.network.allowed_networks),
        "network.allowed_hosts" => list(&network.network.allowed_hosts),
        "security.network_audit_log" => network.security.audit_log.to_string(),
        "security.network_audit_log_path" => network
            .security
            .audit_log_path
            .clone()
            .unwrap_or_else(|| NONE.to_string()),
        "security.airgap_audit_log" => airgap.audit_log.to_string(),
        "security.airgap_audit_log_path" => airgap
            .audit_log_path
            .clone()
            .unwrap_or_else(|| NONE.to_string()),
        _ => return None,
    })
}

/// Keys `show` leaves out entirely when they hold nothing, rather than
/// printing a row that says `(none)`. `get` still reads them.
const OMIT_WHEN_UNSET: [&str; 4] = [
    "airgap.allowed_media",
    "airgap.allowed_shares",
    "security.network_audit_log_path",
    "security.airgap_audit_log_path",
];

/// The repository this process is in, if any.
///
/// `config` works outside a repository: the user-global layer and the airgap
/// and network files are not repository state.
fn repo_root() -> Option<std::path::PathBuf> {
    crate::core::find_repo_root().ok()
}

fn load_lit_config() -> LitConfig {
    // The warnings from this load are deliberately dropped *here*, because
    // `main` has already loaded the same configuration and published its
    // warnings into the response envelope. Reporting them twice would put
    // every configuration complaint in the output of `config` twice.
    LitConfig::load(repo_root().as_deref()).config
}

fn show_config() -> Result<ConfigResponse, crate::errors::LitError> {
    let network_config = NetworkConfig::load()?;
    let airgap_config = AirgapConfig::load()?;
    let lit = load_lit_config();

    // The general configuration first, then the airgap and network settings:
    // the first group is what most callers are looking for, and `show` is the
    // discovery surface.
    let mut entries: Vec<ConfigEntry> = lit
        .entries()
        .into_iter()
        .map(|(key, value)| ConfigEntry { key, value })
        .collect();

    entries.extend(KEYS.iter().filter_map(|key| {
        let value = read_key(key, &network_config, &airgap_config)?;
        if value == NONE && OMIT_WHEN_UNSET.contains(key) {
            return None;
        }
        Some(ConfigEntry {
            key: (*key).to_string(),
            value,
        })
    }));

    Ok(ConfigResponse::Show { entries })
}

fn get_config(key: &str) -> Result<ConfigResponse, crate::errors::LitError> {
    let network_config = NetworkConfig::load()?;
    let airgap_config = AirgapConfig::load()?;

    let value = match read_key(key, &network_config, &airgap_config) {
        Some(v) => v,
        None => load_lit_config()
            .get(canonical(key))
            .ok_or_else(|| unknown_key(key))?,
    };

    Ok(ConfigResponse::Get {
        key: key.to_string(),
        value,
    })
}

/// The error for a key that is in neither space.
///
/// It names where to look rather than only what failed: `config show` lists
/// every key, which is the answer to "then what *is* the key called".
fn unknown_key(key: &str) -> crate::errors::LitError {
    rejected(
        key,
        format!(
            "Unknown configuration key: {}. `{} config show` lists every key.",
            key,
            crate::progname::get()
        ),
    )
}

/// A refusal caused by what the caller asked for, naming the key at fault.
///
/// `InvalidInput` rather than `General`, which is what every one of these used
/// to be. The difference reaches the caller: `GENERAL_ERROR` carries
/// "Operation failed" and the suggestion to turn on debug logging, while
/// `INVALID_INPUT` carries HTTP 400 and the suggestion that
/// `error.details.names` holds the field at fault and that retrying the same
/// request cannot succeed. For a typo in a key or a value, those are the two
/// facts an agent needs and neither was being sent.
///
/// `details.names` is the one channel that does reach callers -- the authored
/// message does not, by the crate's disclosure policy -- so the key goes
/// there. There is nothing to leak: the caller typed it.
fn rejected(key: &str, internal: String) -> crate::errors::LitError {
    crate::errors::LitError::invalid_input(internal)
        .with_details(crate::errors::ErrorDetails::names([key.to_string()]))
}

fn set_config(
    key: &str,
    value: &str,
    global: bool,
) -> Result<ConfigResponse, crate::errors::LitError> {
    let key = canonical(key);

    if KEYS.contains(&key) {
        return set_network_key(key, value);
    }

    let mut lit = load_lit_config();
    // Parsed and stored through the same `ConfigValue` impl the file writer
    // uses, so the value reported back is the value that was written, not the
    // string that was typed: `lfs.track_patterns "a, b"` reports `a,b`.
    lit.set(key, value).map_err(|e| {
        if lit.get(key).is_none() {
            unknown_key(key)
        } else {
            rejected(key, e)
        }
    })?;
    let stored = lit.get(key).unwrap_or_default();

    let file = if global {
        lit.set_global(key, value)?
    } else {
        let repo = repo_root().ok_or_else(|| {
            rejected(
                key,
                format!(
                    "Not in a repository, so there is no repository configuration to write. \
                     Use `--global` to set {} for this user.",
                    key
                ),
            )
        })?;
        lit.set_local(&repo, key, value)?
    };

    Ok(ConfigResponse::Set {
        key: key.to_string(),
        value: stored,
        file: Some(file.display().to_string()),
    })
}

fn set_network_key(key: &str, value: &str) -> Result<ConfigResponse, crate::errors::LitError> {
    let parse_bool = || -> Result<bool, crate::errors::LitError> {
        // Matches the boolean grammar `LitConfig` accepts, so one command does
        // not take `yes` for one key and refuse it for another.
        crate::config::ConfigValue::parse_value(value).map_err(|e| rejected(key, e))
    };

    let (mut airgap, file) = (AirgapConfig::load()?, AirgapConfig::config_path().ok());

    match key {
        "airgap.enabled" => airgap.enabled = parse_bool()?,
        "airgap.strict_mode" => airgap.strict_mode = parse_bool()?,
        _ => {
            return Err(rejected(
                key,
                format!(
                    "`{}` is read-only from the command line. Settable keys here: {}. \
                     The rest are allowlists; edit {} or {} directly.",
                    key,
                    WRITABLE_KEYS.join(", "),
                    AirgapConfig::config_path()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|_| "the airgap config".to_string()),
                    NetworkConfig::config_path()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|_| "the network config".to_string()),
                ),
            ))
        }
    }

    airgap.save()?;

    Ok(ConfigResponse::Set {
        key: key.to_string(),
        // Re-read rather than echoed, so the response reports the stored
        // value and not the spelling that produced it.
        value: read_key(key, &NetworkConfig::load()?, &airgap).unwrap_or_else(|| value.to_string()),
        file: file.map(|p| p.display().to_string()),
    })
}

#[cfg(test)]
mod key_surface_tests {
    use super::*;

    /// `show` is how an agent discovers keys and `get` is how it reads them.
    /// They disagreed before `KEYS` existed. This pins the property rather
    /// than the list, so adding a key cannot reintroduce the split.
    #[test]
    fn every_key_show_reports_can_be_read_by_get() {
        let network = NetworkConfig::default();
        let airgap = AirgapConfig::default();
        for key in KEYS {
            assert!(
                read_key(key, &network, &airgap).is_some(),
                "`config show` can emit `{key}` but `config get` cannot read it"
            );
        }
    }

    #[test]
    fn the_previous_get_spellings_still_read() {
        let network = NetworkConfig::default();
        let airgap = AirgapConfig::default();
        for (old, current) in ALIASES {
            assert_eq!(
                read_key(old, &network, &airgap),
                read_key(current, &network, &airgap),
                "the alias `{old}` no longer reads the same value as `{current}`"
            );
        }
    }

    #[test]
    fn an_unknown_key_is_refused() {
        assert!(read_key(
            "security.nonsense",
            &NetworkConfig::default(),
            &AirgapConfig::default()
        )
        .is_none());
    }

    #[test]
    fn keys_are_unique() {
        let mut seen = KEYS.to_vec();
        seen.sort_unstable();
        let before = seen.len();
        seen.dedup();
        assert_eq!(before, seen.len(), "KEYS has a duplicate: {seen:?}");
    }

    /// A key `show` omits when unset must still be a key `show` could emit,
    /// or the omission list has gone stale against `KEYS`.
    #[test]
    fn the_omission_list_names_real_keys() {
        for key in OMIT_WHEN_UNSET {
            assert!(
                KEYS.contains(&key),
                "`{key}` is omitted when unset but is not a key at all"
            );
        }
    }

    /// The two stores must not both claim a key.
    ///
    /// A shared key would be read from this file's space (checked first) and
    /// written to whichever store `set` reached, so `set` then `get` would
    /// return the old value with no error anywhere.
    #[test]
    fn the_two_key_spaces_are_disjoint() {
        for key in KEYS {
            assert!(
                !LitConfig::KEYS.contains(&key),
                "`{key}` is claimed by both the airgap/network store and LitConfig"
            );
        }
        for (old, _) in ALIASES {
            assert!(
                !LitConfig::KEYS.contains(&old),
                "the alias `{old}` collides with a LitConfig key"
            );
        }
    }

    /// Every key `set` claims to accept must be a key that exists.
    #[test]
    fn the_writable_list_names_real_keys() {
        for key in WRITABLE_KEYS {
            assert!(
                KEYS.contains(&key),
                "`{key}` is listed as settable but is not a key at all"
            );
        }
    }

    /// Every LitConfig key is reachable through this command, in both
    /// directions. This is the defect the commit fixes: all fourteen were
    /// documented, implemented, and unreachable.
    #[test]
    fn every_lit_config_key_is_readable_and_writable() {
        let config = LitConfig::default();
        for key in LitConfig::KEYS {
            assert!(
                config.get(key).is_some(),
                "`{key}` is in LitConfig::KEYS but `config get` cannot read it"
            );
            let mut probe = LitConfig::default();
            let rendered = config.get(key).unwrap();
            assert!(
                probe.set(key, &rendered).is_ok(),
                "`{key}` cannot be set to its own current value `{rendered}`"
            );
        }
    }
}
