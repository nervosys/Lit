//! Repository and user configuration.
//!
//! # A file that mentions one key says nothing about the others
//!
//! This is the whole design, and getting it wrong is what made the previous
//! version of this module unusable. There are two distinct types here:
//!
//! - [`PartialConfig`] is what a *file* can say. Every field is `Option`,
//!   because a configuration file is a set of statements, not a complete
//!   value. A file that sets `fips_mode` is silent about `encryption`.
//! - [`LitConfig`] is the *resolved* value, with no options in it. Every
//!   field has an answer because something had to decide it.
//!
//! Layering is then [`LitConfig::apply`]: each `Some` in the partial wins,
//! each `None` leaves the lower layer alone. The previous version used one
//! concrete struct for both jobs and paid for it twice. Deserializing a file
//! into it required *every* field, so a file naming one key failed to parse
//! and was then discarded by an `if let Ok(..)` -- three of four realistic
//! partial files were silently ignored in their entirety. And merging had to
//! guess which fields the file had mentioned, using "differs from the default"
//! as the proxy, which for a `bool` can only ever express the non-default
//! value: with `fips_mode` defaulting to `true`, no file could turn it off.
//!
//! # One table, not four
//!
//! `get`, `set`, `entries` and the merge were four hand-written lists of the
//! same key set, and they had already drifted: the merge covered 11 of 15
//! fields, so four keys were ignored even when the file parsed, and two
//! fields appeared in no list at all. They are now generated from the single
//! [`config_table!`] invocation below. Adding a key means adding one line.
//!
//! This is the fourth instance of the same seam this release, after the MCP
//! tool schema, the `ai` fallback and `config show`/`config get`: **two
//! pieces of code deriving the same contract separately will disagree, and
//! nothing notices until something drives both.**

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Unified configuration with repo-local, user-global, and system hierarchy.
///
/// Priority: env vars > repo-local > user-global > defaults.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LitConfig {
    pub core: CoreConfig,
    pub agent: AgentConfig,
    pub merge: MergeConfig,
    pub security: SecurityConfig,
    pub performance: PerformanceConfig,
    pub lfs: LfsConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CoreConfig {
    pub default_branch: String,
    pub default_output: String,
}

impl Default for CoreConfig {
    fn default() -> Self {
        CoreConfig {
            default_branch: "main".to_string(),
            default_output: "json".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    /// Accepted, warned about on load, and implemented nowhere.
    ///
    /// Nothing outside this file reads it. Commit signing does not exist:
    /// `crypto::signatures` is called only from `tag` and from object
    /// storage. Implementing it changes the commit object format, so it is
    /// a deliberate decision rather than a patch -- until it is made, the
    /// honest behaviour is to tell the user their commits are unsigned.
    pub auto_sign: bool,
    pub default_metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MergeConfig {
    pub default_strategy: String,
    pub auto_resolve: bool,
}

impl Default for MergeConfig {
    fn default() -> Self {
        MergeConfig {
            default_strategy: "recursive".to_string(),
            auto_resolve: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SecurityConfig {
    pub encryption: String,
    /// Whether to restrict cryptography to FIPS-approved algorithms.
    ///
    /// `true`, because that is what the code acting on it already does:
    /// `crypto::CryptoConfig` and `crypto::encryption::EncryptionConfig`
    /// both default it on. This field defaulted to `false` while never
    /// being read, so wiring it up without correcting the default would
    /// have silently turned FIPS mode *off* for every user who has no
    /// config file -- a security control weakened by a change whose point
    /// was to make the control reachable.
    pub fips_mode: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        SecurityConfig {
            encryption: "aes-256-gcm".to_string(),
            fips_mode: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceConfig {
    /// Use parallel I/O for status, hashing, pack operations
    pub parallel_io: bool,
    /// Number of threads (0 = auto-detect)
    pub threads: usize,
    /// Pack objects when loose object count exceeds this threshold
    pub auto_pack_threshold: usize,
    /// Large file threshold in bytes for LFS (default: 10 MB)
    pub lfs_threshold: u64,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        PerformanceConfig {
            parallel_io: true,
            threads: 0,
            auto_pack_threshold: 1000,
            lfs_threshold: 10 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LfsConfig {
    /// Enable large file storage
    pub enabled: bool,
    /// Glob patterns for files to track as LFS
    pub track_patterns: Vec<String>,
}

// ---------------------------------------------------------------------------
// What a file can say
// ---------------------------------------------------------------------------

/// A configuration *file*: a set of statements, each one optional.
///
/// `deny_unknown_fields` on every table, so a misspelled key is an error
/// rather than a line that quietly does nothing. That was the other half of
/// the old module's silence: a typo and a correct key were indistinguishable
/// from the outside.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartialConfig {
    pub core: PartialCore,
    pub agent: PartialAgent,
    pub merge: PartialMerge,
    pub security: PartialSecurity,
    pub performance: PartialPerformance,
    pub lfs: PartialLfs,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartialCore {
    pub default_branch: Option<String>,
    pub default_output: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartialAgent {
    pub auto_sign: Option<bool>,
    /// Two layers of `Option`, and both of them mean something.
    ///
    /// Every field here is `Option<T>` where `T` is the resolved field's own
    /// type, so that the key table's `apply` can be written once for all of
    /// them. The resolved type is already `Option<Value>` -- "no metadata" is
    /// a value this setting can hold -- so the partial's type is
    /// `Option<Option<Value>>`: the outer layer is whether the file mentioned
    /// the key at all, the inner is what it said.
    pub default_metadata: Option<Option<serde_json::Value>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartialMerge {
    pub default_strategy: Option<String>,
    pub auto_resolve: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartialSecurity {
    pub encryption: Option<String>,
    pub fips_mode: Option<bool>,
    /// Accepted and ignored, with a warning naming the key that works.
    ///
    /// `LitConfig` used to carry `security.audit_log`, read by nothing, while
    /// `NetworkConfig::audit_log` -- reachable as `security.network_audit_log`
    /// and aliased as `security.audit_log` by `lit config` -- is the one that
    /// is actually wired. Two keys for one concept, and the inert one had the
    /// shorter name. It is kept here only so that an existing file holding it
    /// still parses: removing it outright would turn a working config into a
    /// hard error, which is a worse outcome than a key that does nothing and
    /// says so.
    pub audit_log: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartialPerformance {
    pub parallel_io: Option<bool>,
    pub threads: Option<usize>,
    pub auto_pack_threshold: Option<usize>,
    pub lfs_threshold: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartialLfs {
    pub enabled: Option<bool>,
    pub track_patterns: Option<Vec<String>>,
}

// ---------------------------------------------------------------------------
// Typed values behind a dotted key
// ---------------------------------------------------------------------------

/// How a config value renders as text and parses back from it.
///
/// Implemented per type so that the key table below can be written once and
/// stay type-agnostic: no `paste!`, no per-kind arm, no list to keep in step.
pub trait ConfigValue: Sized {
    fn render(&self) -> String;
    fn parse_value(s: &str) -> Result<Self, String>;
}

impl ConfigValue for String {
    fn render(&self) -> String {
        self.clone()
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        Ok(s.to_string())
    }
}

impl ConfigValue for bool {
    fn render(&self) -> String {
        self.to_string()
    }
    /// Deliberately narrow. The old `set` used `value == "true" || value ==
    /// "1"`, so `config set security.fips_mode flase` stored `false` and
    /// reported success -- a typo that turns a security control off and says
    /// "ok" is the worst available behaviour.
    fn parse_value(s: &str) -> Result<Self, String> {
        match s {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(format!(
                "`{}` is not a boolean; use true/false (1/0, yes/no and on/off \
                 are also accepted)",
                s
            )),
        }
    }
}

impl ConfigValue for usize {
    fn render(&self) -> String {
        self.to_string()
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        s.parse()
            .map_err(|_| format!("`{}` is not a non-negative whole number", s))
    }
}

impl ConfigValue for u64 {
    fn render(&self) -> String {
        self.to_string()
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        s.parse()
            .map_err(|_| format!("`{}` is not a non-negative whole number", s))
    }
}

impl ConfigValue for Vec<String> {
    fn render(&self) -> String {
        self.join(",")
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        if s.is_empty() {
            return Ok(Vec::new());
        }
        Ok(s.split(',').map(|p| p.trim().to_string()).collect())
    }
}

impl ConfigValue for Option<serde_json::Value> {
    fn render(&self) -> String {
        match self {
            Some(v) => v.to_string(),
            None => String::new(),
        }
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        if s.is_empty() {
            return Ok(None);
        }
        serde_json::from_str(s)
            .map(Some)
            .map_err(|e| format!("`{}` is not valid JSON: {}", s, e))
    }
}

// ---------------------------------------------------------------------------
// The one table
// ---------------------------------------------------------------------------

/// Generate `KEYS`, `get`, `set`, `entries` and `apply` from one key list.
///
/// Each line is `"dotted.key" => section.field`. `apply` reads
/// `partial.section.field`, so a field present in the table and missing from
/// the matching `Partial*` struct is a compile error rather than a key that
/// silently stops layering.
macro_rules! config_table {
    ( $( $key:literal => $section:ident . $field:ident ),* $(,)? ) => {
        impl LitConfig {
            /// Every key this configuration format has, in display order.
            pub const KEYS: &'static [&'static str] = &[ $($key),* ];

            /// Read one value by dotted key path.
            pub fn get(&self, key: &str) -> Option<String> {
                match key {
                    $( $key => Some(ConfigValue::render(&self.$section.$field)), )*
                    _ => None,
                }
            }

            /// Write one value by dotted key path.
            pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
                match key {
                    $( $key => {
                        self.$section.$field = ConfigValue::parse_value(value)?;
                        Ok(())
                    } )*
                    _ => Err(format!("Unknown config key: {}", key)),
                }
            }

            /// Every key and its current value.
            pub fn entries(&self) -> Vec<(String, String)> {
                Self::KEYS
                    .iter()
                    .map(|k| {
                        // `get` answers for every key in `KEYS` by
                        // construction: both arms come from this one list.
                        let v = self.get(k).unwrap_or_default();
                        ((*k).to_string(), v)
                    })
                    .collect()
            }

            /// Lay a file's statements over this value: each `Some` wins.
            fn apply(&mut self, partial: PartialConfig) {
                $(
                    if let Some(v) = partial.$section.$field.clone() {
                        self.$section.$field = v;
                    }
                )*
            }
        }
    };
}

config_table! {
    "core.default_branch" => core.default_branch,
    "core.default_output" => core.default_output,
    "agent.auto_sign" => agent.auto_sign,
    "agent.default_metadata" => agent.default_metadata,
    "merge.default_strategy" => merge.default_strategy,
    "merge.auto_resolve" => merge.auto_resolve,
    "security.encryption" => security.encryption,
    "security.fips_mode" => security.fips_mode,
    "performance.parallel_io" => performance.parallel_io,
    "performance.threads" => performance.threads,
    "performance.auto_pack_threshold" => performance.auto_pack_threshold,
    "performance.lfs_threshold" => performance.lfs_threshold,
    "lfs.enabled" => lfs.enabled,
    "lfs.track_patterns" => lfs.track_patterns,
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// A resolved configuration and everything that went wrong reaching it.
///
/// The warnings are not decoration. The previous `load` returned the config
/// alone and dropped every failure on the floor -- `if let Ok(global) = ..`,
/// `if let Ok(local) = ..` -- so a file with a syntax error, a misspelled key
/// or a wrong type was indistinguishable from no file at all. A caller that
/// is told nothing cannot know its configuration was discarded.
pub struct LoadedConfig {
    pub config: LitConfig,
    pub warnings: Vec<String>,
}

impl LitConfig {
    /// Load configuration with the full hierarchy:
    /// env vars > repo-local `<metadata dir>/config.toml` >
    /// user `~/.ironvcsconfig.toml` (or `~/.litconfig.toml`) > defaults.
    pub fn load(repo_path: Option<&Path>) -> LoadedConfig {
        let mut config = LitConfig::default();
        let mut warnings: Vec<String> = Vec::new();

        // Layer 1: user-global.
        if let Some(home) = dirs::home_dir() {
            if let Some(path) =
                crate::core::layout::first_existing(&home, &crate::core::layout::USER_CONFIG_FILES)
            {
                read_layer(&path, &mut config, &mut warnings);
            }
        }

        // Layer 2: repo-local, over the top of global.
        if let Some(repo) = repo_path {
            let local = crate::core::layout::metadata_dir(repo).join("config.toml");
            if local.exists() {
                read_layer(&local, &mut config, &mut warnings);
            }
        }

        // `agent.auto_sign` is accepted by the config format and implemented
        // nowhere: no code outside this file reads it, and a commit made with
        // it set carries no signature. It is documented as "sign all commits
        // with PQ signatures", so a user who sets it and is not told believes
        // their history is signed when it is not.
        //
        // This used to be an `eprintln!` at load time, which was wrong twice
        // over: the callers of this tool read JSON responses, and a warning
        // about an unmet guarantee belongs on the command that failed to
        // provide it rather than on process startup.
        if config.agent.auto_sign {
            warnings.push(
                "agent.auto_sign is set, and commit signing is not implemented -- your \
                 commits are NOT signed. Only tags can be signed, with `tag --sign`. \
                 Remove the key to silence this."
                    .to_string(),
            );
        }

        // Layer 3: environment, over everything.
        for (var, key) in [
            ("IRONVCS_DEFAULT_BRANCH", "core.default_branch"),
            ("IRONVCS_OUTPUT", "core.default_output"),
            ("IRONVCS_FIPS_MODE", "security.fips_mode"),
            ("IRONVCS_PARALLEL", "performance.parallel_io"),
        ] {
            if let Ok(v) = std::env::var(var) {
                if let Err(e) = config.set(key, &v) {
                    warnings.push(format!("{} was ignored: {}", var, e));
                }
            }
        }

        LoadedConfig { config, warnings }
    }

    /// Save repo-local configuration
    pub fn save_local(&self, repo_path: &Path) -> Result<(), String> {
        let config_path = crate::core::layout::metadata_dir(repo_path).join("config.toml");
        let content = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {}", e))?;
        std::fs::write(&config_path, content).map_err(|e| format!("Failed to write config: {}", e))
    }

    /// Save user-global configuration
    pub fn save_global(&self) -> Result<(), String> {
        let home = dirs::home_dir().ok_or("Could not determine home directory")?;
        let config_path = home.join(".litconfig.toml");
        let content = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {}", e))?;
        std::fs::write(&config_path, content).map_err(|e| format!("Failed to write config: {}", e))
    }
}

/// Read one layer over `config`, reporting rather than discarding failures.
fn read_layer(path: &Path, config: &mut LitConfig, warnings: &mut Vec<String>) {
    let content = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) => {
            warnings.push(format!(
                "The configuration file {} could not be read, so none of its settings \
                 are in effect: {}",
                path.display(),
                e
            ));
            return;
        }
    };
    let partial: PartialConfig = match toml::from_str(&content) {
        Ok(p) => p,
        Err(e) => {
            // The whole file, not one key: a TOML parse failure has no
            // partial result, so saying which key is at fault is not
            // available here. The message says what was lost.
            warnings.push(format!(
                "The configuration file {} could not be parsed, so none of its settings \
                 are in effect: {}",
                path.display(),
                e
            ));
            return;
        }
    };
    if partial.security.audit_log.is_some() {
        warnings.push(format!(
            "security.audit_log in {} does nothing and is ignored. Audit logging is \
             controlled by security.network_audit_log, which `config get` also accepts \
             as security.audit_log.",
            path.display()
        ));
    }
    config.apply(partial);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defect that made this format unusable: a file naming one key
    /// failed to parse, and the failure was then discarded, so the file had
    /// no effect and nothing said so.
    #[test]
    fn a_file_that_sets_one_key_is_not_rejected_for_the_others() {
        for text in [
            "[security]\nfips_mode = false\n",
            "[performance]\nthreads = 4\n",
            "[core]\ndefault_branch = \"trunk\"\n",
            "[lfs]\nenabled = true\n",
        ] {
            let parsed = toml::from_str::<PartialConfig>(text);
            assert!(parsed.is_ok(), "{:?} must parse: {:?}", text, parsed.err());
        }
    }

    /// `fips_mode` defaults on, matching the two crypto structs that act on
    /// it. A `false` here would have disabled a security control for every
    /// user without a config file, at the moment the key became readable.
    #[test]
    fn fips_mode_defaults_on() {
        assert!(LitConfig::default().security.fips_mode);
    }

    /// The merge used to read "differs from the default" as "was set", which
    /// for a bool defaulting to `true` cannot express `false` at all.
    #[test]
    fn a_file_can_turn_off_a_setting_that_defaults_on() {
        let mut config = LitConfig::default();
        assert!(config.security.fips_mode);
        config.apply(toml::from_str("[security]\nfips_mode = false\n").unwrap());
        assert!(
            !config.security.fips_mode,
            "a file that says false has to be able to mean false"
        );
    }

    /// And silence still has to mean silence, or every unmentioned key would
    /// be reset to its default by any file that exists.
    #[test]
    fn a_file_that_is_silent_about_a_key_leaves_it_alone() {
        let mut config = LitConfig::default();
        config.set("core.default_branch", "trunk").unwrap();
        config.apply(toml::from_str("[security]\nfips_mode = false\n").unwrap());
        assert_eq!(
            config.core.default_branch, "trunk",
            "a file saying nothing about a key must not reset it"
        );
    }

    /// Four fields were absent from the hand-written merge, so they could
    /// not be overridden even by a file that parsed.
    #[test]
    fn every_key_in_the_table_actually_layers() {
        let cases: [(&str, &str, &str); 14] = [
            (
                "core.default_branch",
                "trunk",
                "[core]\ndefault_branch = \"trunk\"\n",
            ),
            (
                "core.default_output",
                "human",
                "[core]\ndefault_output = \"human\"\n",
            ),
            ("agent.auto_sign", "true", "[agent]\nauto_sign = true\n"),
            (
                "agent.default_metadata",
                "{\"a\":1}",
                "[agent]\ndefault_metadata = { a = 1 }\n",
            ),
            (
                "merge.default_strategy",
                "ours",
                "[merge]\ndefault_strategy = \"ours\"\n",
            ),
            (
                "merge.auto_resolve",
                "true",
                "[merge]\nauto_resolve = true\n",
            ),
            (
                "security.encryption",
                "none",
                "[security]\nencryption = \"none\"\n",
            ),
            (
                "security.fips_mode",
                "false",
                "[security]\nfips_mode = false\n",
            ),
            (
                "performance.parallel_io",
                "false",
                "[performance]\nparallel_io = false\n",
            ),
            ("performance.threads", "7", "[performance]\nthreads = 7\n"),
            (
                "performance.auto_pack_threshold",
                "42",
                "[performance]\nauto_pack_threshold = 42\n",
            ),
            (
                "performance.lfs_threshold",
                "99",
                "[performance]\nlfs_threshold = 99\n",
            ),
            ("lfs.enabled", "true", "[lfs]\nenabled = true\n"),
            (
                "lfs.track_patterns",
                "*.bin",
                "[lfs]\ntrack_patterns = [\"*.bin\"]\n",
            ),
        ];
        assert_eq!(
            cases.len(),
            LitConfig::KEYS.len(),
            "every key in the table needs a layering case here"
        );
        for (key, expected, text) in cases {
            let mut config = LitConfig::default();
            let partial: PartialConfig = toml::from_str(text)
                .unwrap_or_else(|e| panic!("{} fixture does not parse: {}", key, e));
            config.apply(partial);
            assert_eq!(
                config.get(key).as_deref(),
                Some(expected),
                "{} did not take effect from {:?}",
                key,
                text
            );
        }
    }

    /// `get` and `set` come from the same list as `KEYS`, so neither can
    /// know a key the other does not.
    #[test]
    fn get_and_set_cover_exactly_the_declared_keys() {
        let config = LitConfig::default();
        for key in LitConfig::KEYS {
            assert!(config.get(key).is_some(), "{} is not readable", key);
        }
        assert_eq!(config.entries().len(), LitConfig::KEYS.len());
        assert!(config.get("security.no_such_key").is_none());
        assert!(LitConfig::default()
            .set("security.no_such_key", "x")
            .is_err());
    }

    /// A misspelled key used to be a line that did nothing. It is now an
    /// error, and `read_layer` reports it.
    #[test]
    fn a_misspelled_key_is_an_error_not_a_line_that_does_nothing() {
        let parsed = toml::from_str::<PartialConfig>("[security]\nfips_moed = true\n");
        assert!(parsed.is_err(), "a typo must not parse as valid config");
    }

    /// `config set security.fips_mode flase` used to store `false` and
    /// report success, because the parser was `value == "true"`.
    #[test]
    fn a_typo_in_a_boolean_is_refused_rather_than_read_as_false() {
        let mut config = LitConfig::default();
        let err = config.set("security.fips_mode", "flase");
        assert!(err.is_err(), "`flase` must not be accepted");
        assert!(
            config.security.fips_mode,
            "a refused write must not have changed the value"
        );
        // And the spellings that are accepted still work, both ways.
        for (text, expected) in [("off", false), ("on", true), ("0", false), ("1", true)] {
            config.set("security.fips_mode", text).unwrap();
            assert_eq!(config.security.fips_mode, expected, "{}", text);
        }
    }

    /// The round trip has to hold, or `config set` followed by a reload
    /// would lose the value it just wrote.
    #[test]
    fn a_saved_config_reloads_to_the_same_values() {
        let mut config = LitConfig::default();
        config.set("core.default_branch", "trunk").unwrap();
        config.set("security.fips_mode", "false").unwrap();
        config.set("performance.threads", "7").unwrap();
        config.set("lfs.track_patterns", "*.bin,*.iso").unwrap();

        let text = toml::to_string_pretty(&config).unwrap();
        let partial: PartialConfig = toml::from_str(&text)
            .unwrap_or_else(|e| panic!("what we write has to be what we read: {}\n{}", e, text));
        let mut reloaded = LitConfig::default();
        reloaded.apply(partial);
        for key in LitConfig::KEYS {
            assert_eq!(
                reloaded.get(key),
                config.get(key),
                "{} did not survive the round trip",
                key
            );
        }
    }
}
