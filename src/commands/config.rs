use crate::network::{AirgapConfig, NetworkConfig};
use crate::response::{ConfigEntry, ConfigResponse};

pub fn execute(
    command: Option<crate::ConfigCommands>,
) -> Result<ConfigResponse, crate::errors::LitError> {
    match command {
        Some(crate::ConfigCommands::Show) | None => show_config(),
        Some(crate::ConfigCommands::Get { key }) => get_config(&key),
        Some(crate::ConfigCommands::Set { key, value }) => set_config(&key, &value),
    }
}

/// Every key `config show` reports and `config get` reads.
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

/// Read one key. Total over [`KEYS`]: every key in that list has a value.
fn read_key(key: &str, network: &NetworkConfig, airgap: &AirgapConfig) -> Option<String> {
    let key = ALIASES
        .iter()
        .find(|(old, _)| *old == key)
        .map_or(key, |(_, current)| *current);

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
        "network.allowed_networks" => list(&network.allowed_networks),
        "network.allowed_hosts" => list(&network.allowed_hosts),
        "security.network_audit_log" => network.audit_log.to_string(),
        "security.network_audit_log_path" => network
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

fn show_config() -> Result<ConfigResponse, crate::errors::LitError> {
    let network_config = NetworkConfig::load()?;
    let airgap_config = AirgapConfig::load()?;

    let entries = KEYS
        .iter()
        .filter_map(|key| {
            let value = read_key(key, &network_config, &airgap_config)?;
            if value == NONE && OMIT_WHEN_UNSET.contains(key) {
                return None;
            }
            Some(ConfigEntry {
                key: (*key).to_string(),
                value,
            })
        })
        .collect();

    Ok(ConfigResponse::Show { entries })
}

fn get_config(key: &str) -> Result<ConfigResponse, crate::errors::LitError> {
    let network_config = NetworkConfig::load()?;
    let airgap_config = AirgapConfig::load()?;

    let value = read_key(key, &network_config, &airgap_config)
        .ok_or_else(|| format!("Unknown configuration key: {}", key))?;

    Ok(ConfigResponse::Get {
        key: key.to_string(),
        value,
    })
}

fn set_config(key: &str, value: &str) -> Result<ConfigResponse, crate::errors::LitError> {
    match key {
        "airgap.enabled" => {
            let mut config = AirgapConfig::load()?;
            config.enabled = value
                .parse::<bool>()
                .map_err(|_| "Invalid boolean value (use 'true' or 'false')".to_string())?;
            config.save()?;
            Ok(ConfigResponse::Set {
                key: key.to_string(),
                value: value.to_string(),
            })
        }
        "airgap.strict_mode" => {
            let mut config = AirgapConfig::load()?;
            config.strict_mode = value
                .parse::<bool>()
                .map_err(|_| "Invalid boolean value (use 'true' or 'false')".to_string())?;
            config.save()?;
            Ok(ConfigResponse::Set {
                key: key.to_string(),
                value: value.to_string(),
            })
        }
        _ => Err(format!(
            "Setting '{}' is not supported via command line.\n\
                 Supported keys: airgap.enabled, airgap.strict_mode\n\
                 For other settings, edit ~/.ironvcs/airgap.toml or ~/.ironvcsconfig.toml directly.",
            key
        )
        .into()),
    }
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
}
