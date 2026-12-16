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
use std::path::{Path, PathBuf};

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
    /// Accepted, warned about on load, and deliberately not implemented.
    ///
    /// `docs/DESIGN.md` described this as "attempt auto-resolution before
    /// reporting conflicts", and that is already what a recursive merge does
    /// unconditionally: `core::merge::handle_content_conflict` runs
    /// `three_way_merge` on every conflicting file and reports
    /// `AutoResolved` whenever the result has no overlapping edits.
    ///
    /// So there is no behaviour left for this key to select, and the two
    /// readings available are both wrong. Honouring it literally would make
    /// `auto_resolve = false` *disable* line-level three-way merging, turning
    /// every cleanly mergeable file into a conflict -- and since the stored
    /// default is `false`, connecting it would have broken merges for
    /// everyone who never set it. Reading it as "pick a side on conflict"
    /// silently discards one side's changes, which is what
    /// `merge.default_strategy = ours|theirs` already says explicitly, for a
    /// caller who means it.
    ///
    /// This is the sharpest case this release of **an inert setting carries
    /// no evidence that its default is right**. The key stays parseable
    /// because `deny_unknown_fields` would otherwise reject a whole existing
    /// file over it; it warns so nobody relies on it, and so nobody later
    /// "finishes the wiring".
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
    /// Validated, stored, and read by nothing.
    ///
    /// There is no parallel I/O to switch on. `rayon` is declared in
    /// `Cargo.toml` and used in no source file in this crate, so status,
    /// hashing and pack operations are all sequential. Connecting this
    /// setting means *writing* parallel I/O, which is a feature with its own
    /// correctness and ordering questions, not a value to pass along.
    ///
    /// Left in place rather than removed because the setting is the right
    /// one to have once that work is done, and because `IRONVCS_PARALLEL`
    /// already layers onto it. Reported honestly instead: see the
    /// `[performance]` note in the README.
    pub parallel_io: bool,
    /// Number of threads (0 = auto-detect). Read by nothing; see
    /// [`PerformanceConfig::parallel_io`] for why.
    pub threads: usize,
    /// Validated, stored, and read by nothing.
    ///
    /// There is no automatic packing anywhere to trigger. `gc` packs when
    /// asked and nothing calls it on a threshold, and counting loose objects
    /// to compare against this number is not possible as the store stands:
    /// `ObjectStore::list` has no loose-only counterpart. So both the
    /// trigger and its input would have to be built, on top of a `gc` that
    /// is a compactor rather than a collector -- no lock, no reachability
    /// analysis. Shipping this as a live knob would promise a behaviour that
    /// does not exist.
    pub auto_pack_threshold: usize,
    /// Large file threshold in bytes for LFS (default: 10 MiB).
    ///
    /// Read by `lfs migrate`, which `--threshold` still overrides.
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
    /// Validated, stored, and read by nothing.
    ///
    /// It looks like the cheapest setting in the file to connect, and it is
    /// not connectable at all, for a reason worth writing down: there is no
    /// automatic large-file path for it to gate. `add`, `commit` and all of
    /// `core` never mention LFS; files become LFS pointers only when `lfs
    /// track` or `lfs migrate` is run explicitly.
    ///
    /// And gating *those* on this flag would be backwards. A caller who
    /// types `lfs migrate` has asked for it directly; refusing because a
    /// setting they never wrote defaults to `false` would make an explicit
    /// instruction lose to an implicit one. A flag that gates nothing is
    /// better than a flag that countermands the command line.
    pub enabled: bool,
    /// Glob patterns for files to track as LFS.
    ///
    /// Read by nothing yet, and the open question is precedence rather than
    /// plumbing: `lfs track` writes `.ironvcsattributes`, which is committed and
    /// so applies to everyone who clones the repository, while this list can
    /// come from a user-global file. Nothing synchronises the two.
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

    /// How this value is written back into a configuration file.
    ///
    /// `None` means "this value is the absence of the key", so the writer
    /// removes the line rather than storing a representation of nothing.
    /// Only `Option` returns it; every other type always has something to
    /// write.
    fn to_toml(&self) -> Option<toml_edit::Value>;
}

/// Parse `s` as whatever type `witness` is.
///
/// The key table knows each key's field but cannot name its type, and the
/// write path has to parse into exactly the type `set` would store or the two
/// could accept different strings for the same key. Passing the field itself
/// as a type witness makes the compiler pick the impl, so there is no second
/// list of types to keep in step.
fn parse_like<T: ConfigValue>(_witness: &T, s: &str) -> Result<T, String> {
    T::parse_value(s)
}

impl ConfigValue for String {
    fn render(&self) -> String {
        self.clone()
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        Ok(s.to_string())
    }
    fn to_toml(&self) -> Option<toml_edit::Value> {
        Some(self.clone().into())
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
    fn to_toml(&self) -> Option<toml_edit::Value> {
        Some((*self).into())
    }
}

/// The largest whole number a TOML file can hold.
///
/// TOML integers are signed 64-bit, so a `usize` or `u64` above this has no
/// representation in a configuration file. Rejecting it at parse time keeps
/// [`ConfigValue::to_toml`] total: a value that cannot be written is never
/// accepted in the first place, rather than being accepted and then silently
/// clamped on the way to disk.
const TOML_INT_MAX: u64 = i64::MAX as u64;

fn parse_whole(s: &str) -> Result<u64, String> {
    let n: u64 = s
        .parse()
        .map_err(|_| format!("`{}` is not a non-negative whole number", s))?;
    if n > TOML_INT_MAX {
        return Err(format!(
            "`{}` is too large to store in a configuration file; the maximum is {}",
            s, TOML_INT_MAX
        ));
    }
    Ok(n)
}

impl ConfigValue for usize {
    fn render(&self) -> String {
        self.to_string()
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        // `usize` is 32-bit on some targets, so narrow after the shared
        // TOML-range check rather than instead of it.
        parse_whole(s)?
            .try_into()
            .map_err(|_| format!("`{}` is too large for this platform", s))
    }
    fn to_toml(&self) -> Option<toml_edit::Value> {
        // Total: `parse_value` refuses anything above `TOML_INT_MAX`.
        Some((*self as i64).into())
    }
}

impl ConfigValue for u64 {
    fn render(&self) -> String {
        self.to_string()
    }
    fn parse_value(s: &str) -> Result<Self, String> {
        parse_whole(s)
    }
    fn to_toml(&self) -> Option<toml_edit::Value> {
        Some((*self as i64).into())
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
    fn to_toml(&self) -> Option<toml_edit::Value> {
        Some(self.iter().collect::<toml_edit::Array>().into())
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
        let parsed: serde_json::Value =
            serde_json::from_str(s).map_err(|e| format!("`{}` is not valid JSON: {}", s, e))?;
        // Refused here rather than mangled on the way to disk. The file holds
        // this as TOML structure, and TOML has no null, so a value containing
        // one cannot be stored and read back. Accepting it would mean `config
        // set` reporting success for a value the next `config get` could not
        // return.
        if json_has_null(&parsed) {
            return Err(format!(
                "`{}` contains a JSON null, which a TOML configuration file cannot \
                 store; omit the key instead of setting it to null",
                s
            ));
        }
        Ok(Some(parsed))
    }
    /// Written as TOML structure, because that is what the file format reads.
    ///
    /// Writing the JSON text as a TOML string instead would be accepted by the
    /// writer and misread by the loader: `serde_json::Value` deserializes a
    /// TOML string into `Value::String`, so `{"a":1}` would come back as the
    /// five-character text rather than the object, and `set` then `get` would
    /// disagree.
    fn to_toml(&self) -> Option<toml_edit::Value> {
        self.as_ref().and_then(json_to_toml)
    }
}

/// Whether `v` contains a JSON null anywhere.
fn json_has_null(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Null => true,
        serde_json::Value::Array(items) => items.iter().any(json_has_null),
        serde_json::Value::Object(map) => map.values().any(json_has_null),
        _ => false,
    }
}

/// JSON as the equivalent TOML value.
///
/// Total for any value [`json_has_null`] rejects: null is the only JSON kind
/// TOML has no counterpart for. Returns `None` rather than panicking so that a
/// value reaching here by some other route degrades to "key not written"
/// instead of aborting the process.
fn json_to_toml(v: &serde_json::Value) -> Option<toml_edit::Value> {
    Some(match v {
        serde_json::Value::Null => return None,
        serde_json::Value::Bool(b) => (*b).into(),
        serde_json::Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.into(),
            (None, Some(f)) => f.into(),
            // A number that is neither: not reachable from `serde_json`'s own
            // parser, but it is not this function's place to assert that.
            (None, None) => return None,
        },
        serde_json::Value::String(s) => s.clone().into(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(json_to_toml)
            .collect::<Option<toml_edit::Array>>()?
            .into(),
        serde_json::Value::Object(map) => {
            let mut table = toml_edit::InlineTable::new();
            for (k, val) in map {
                table.insert(k, json_to_toml(val)?);
            }
            table.into()
        }
    })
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
                        // Two checks, because being of the right *type* and
                        // being a value some command can act on are different
                        // questions. `merge.default_strategy` is a `String`,
                        // so `octopus` parses; nothing can merge with it.
                        validate_value($key, value)?;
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

            /// Write one value into a configuration document, in place.
            ///
            /// The string is validated through the same [`ConfigValue`] impl
            /// [`LitConfig::set`] uses, so what the in-memory setter and the
            /// file writer accept cannot drift. Only the one key is touched:
            /// every other line of the document, comments included, is left
            /// exactly as it was.
            pub fn write_key(
                &self,
                doc: &mut toml_edit::DocumentMut,
                key: &str,
                value: &str,
            ) -> Result<(), String> {
                match key {
                    $( $key => {
                        // The same pair of checks `set` makes, in the same
                        // order. A value the in-memory setter refuses must
                        // not be reachable by writing it to the file instead.
                        validate_value($key, value)?;
                        let parsed = parse_like(&self.$section.$field, value)?;
                        let section = stringify!($section);
                        let field = stringify!($field);
                        match ConfigValue::to_toml(&parsed) {
                            Some(v) => {
                                // A real `[section]` table, created explicitly.
                                // Indexing a missing key produces an inline
                                // table instead, so the file came out as
                                // `lfs = { enabled = true }` on one line --
                                // valid TOML that reloads correctly, but not
                                // something to hand back to someone who edits
                                // this file by hand, and a duplicate-key error
                                // waiting to happen the first time they add a
                                // `[lfs]` header themselves.
                                let table = doc
                                    .entry(section)
                                    .or_insert_with(toml_edit::table)
                                    .as_table_like_mut()
                                    .ok_or_else(|| {
                                        format!(
                                            "`{}` is not a table in this configuration file, \
                                             so `{}` cannot be set in it",
                                            section, key
                                        )
                                    })?;
                                table.insert(field, toml_edit::value(v));
                            }
                            // The value is the absence of the key, so the key
                            // goes away. Storing a representation of nothing
                            // would make "never set" and "set to nothing"
                            // different states in the file for one state in
                            // the type.
                            None => {
                                if let Some(table) =
                                    doc.get_mut(section).and_then(|i| i.as_table_like_mut())
                                {
                                    table.remove(field);
                                }
                            }
                        }
                        Ok(())
                    } )*
                    _ => Err(format!("Unknown config key: {}", key)),
                }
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
// The configuration this process is running under
// ---------------------------------------------------------------------------

/// The configuration resolved once, at startup.
static ACTIVE: std::sync::OnceLock<LitConfig> = std::sync::OnceLock::new();

/// Publish the configuration every command in this process will see.
///
/// Called from `main` with the same [`LoadedConfig`] whose warnings go into
/// the response envelope, before any command runs.
pub fn set_active(config: LitConfig) {
    let _ = ACTIVE.set(config);
}

/// The configuration this process is running under.
///
/// Commands reach the configuration through here rather than through a
/// parameter threaded onto sixty `execute` signatures. That is a deliberate
/// trade: a process-global is normally the wrong answer, but a command-line
/// process resolves its configuration exactly once and never changes it, so
/// there is only one value to see and no window in which two callers could
/// disagree about it.
///
/// If nothing published one, this is the default configuration -- which is
/// the honest answer rather than a fallback, because "no file was loaded"
/// and "a file that states nothing" resolve to the same value. Unit tests
/// therefore see defaults, so the functions that act on these settings take
/// the value as an argument and let their caller read it from here; that
/// keeps the precedence rules testable without a process-global in the test.
///
/// Note for `mcp serve` and the HTTP server: both resolve this at startup
/// and hold it for the life of the process, so a `config set` performed
/// through a long-lived server does not change that server's own behaviour
/// until it restarts. One-shot CLI invocations are unaffected.
pub fn active() -> &'static LitConfig {
    ACTIVE.get_or_init(LitConfig::default)
}

/// Keys whose value must be one of a fixed set.
///
/// Checked on load, so a file holding an unusable word says so once at
/// startup instead of failing the command that eventually reads it.
const VALIDATED_KEYS: &[&str] = &["merge.default_strategy"];

/// Reject a value no command could honour.
///
/// Every arm delegates to the parser that will actually act on the value
/// rather than restating its vocabulary here. A second list of the same
/// words is the seam this release has already closed five times: two pieces
/// of code deriving one contract separately will disagree, and nothing
/// notices until something drives both. So `merge.default_strategy` is
/// validated by [`crate::core::merge::MergeStrategy`] itself, and adding a
/// strategy there cannot leave this check behind.
fn validate_value(key: &str, value: &str) -> Result<(), String> {
    match key {
        "merge.default_strategy" => {
            <crate::core::merge::MergeStrategy as std::str::FromStr>::from_str(value).map(|_| ())
        }
        _ => Ok(()),
    }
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

        // Set, and selecting nothing. Unlike `auto_sign`, which names a
        // feature that does not exist yet, this one names behaviour that is
        // already unconditional -- so a caller who set it to `true` has what
        // they asked for, and a caller who set it to `false` is asking for
        // three-way merging to be switched off, which is not on offer.
        if config.merge.auto_resolve {
            warnings.push(
                "merge.auto_resolve has no effect: a recursive merge always attempts \
                 line-level three-way resolution before reporting a conflict. Remove the \
                 key to silence this. To pick a side instead of merging, set \
                 merge.default_strategy to `ours` or `theirs`."
                    .to_string(),
            );
        }

        // A file can hold a word no command can honour. `set` refuses one,
        // but a file written by hand never went through `set`, and the
        // resulting failure would surface on an unrelated `merge` with an
        // error that never mentions the configuration. Say it once, here,
        // and fall back to the default rather than carrying a value forward
        // that is certain to fail later. Falling back silently would be the
        // wrong half of this: the warning is what makes it honest, and it
        // now reaches the caller in the response envelope.
        let defaults = LitConfig::default();
        for key in VALIDATED_KEYS {
            let current = match config.get(key) {
                Some(v) => v,
                None => continue,
            };
            if let Err(e) = validate_value(key, &current) {
                let fallback = defaults.get(key).unwrap_or_default();
                warnings.push(format!(
                    "{} is set to `{}`, which no command can act on, so `{}` is used \
                     instead: {}",
                    key, current, fallback, e
                ));
                let _ = config.set(key, &fallback);
            }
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

    /// The repo-local configuration file.
    pub fn local_config_path(repo_path: &Path) -> PathBuf {
        crate::core::layout::metadata_dir(repo_path).join("config.toml")
    }

    /// The user-global configuration file to write.
    ///
    /// Whichever accepted name already exists wins, so a machine still
    /// carrying `.litconfig.toml` is edited in place. The previous
    /// `save_global` always wrote `.litconfig.toml` while `load` reads the
    /// first existing of `[".ironvcsconfig.toml", ".litconfig.toml"]` -- so on
    /// a machine with the current name, the write landed in a file the loader
    /// never reaches: it reported success and had no effect. Nothing called it
    /// yet, which is the only reason that was not a live bug.
    pub fn global_config_path() -> Result<PathBuf, String> {
        let home = dirs::home_dir().ok_or("Could not determine home directory")?;
        Ok(
            crate::core::layout::first_existing(&home, &crate::core::layout::USER_CONFIG_FILES)
                .unwrap_or_else(|| home.join(crate::core::layout::USER_CONFIG_FILES[0])),
        )
    }

    /// Set one key in the repo-local file, returning the file written.
    pub fn set_local(&self, repo_path: &Path, key: &str, value: &str) -> Result<PathBuf, String> {
        let path = Self::local_config_path(repo_path);
        self.edit_file(&path, key, value)?;
        Ok(path)
    }

    /// Set one key in the user-global file, returning the file written.
    pub fn set_global(&self, key: &str, value: &str) -> Result<PathBuf, String> {
        let path = Self::global_config_path()?;
        self.edit_file(&path, key, value)?;
        Ok(path)
    }

    /// Change one key in one file, leaving everything else byte-identical.
    ///
    /// This writes what the file *says*, not the resolved configuration. The
    /// previous `save_local`/`save_global` serialized the whole `LitConfig`,
    /// so setting one key would have written all fourteen as explicit values
    /// -- turning a file that stated one thing into a file that states
    /// everything, and freezing that release's defaults for that user
    /// permanently. A later change to a default, including a security default
    /// like `security.fips_mode`, could never reach anyone who had ever run
    /// `config set`.
    fn edit_file(&self, path: &Path, key: &str, value: &str) -> Result<(), String> {
        let existing = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                return Err(format!(
                    "The configuration file {} could not be read, so it was not changed: {}",
                    path.display(),
                    e
                ))
            }
        };

        // Refused rather than overwritten. A file with a syntax error is a
        // file whose contents the user still wants; replacing it with one
        // valid key would discard the rest of their settings to fix a typo
        // they did not ask us to fix.
        let mut doc: toml_edit::DocumentMut = existing.parse().map_err(|e| {
            format!(
                "{} is not valid TOML, so it was left untouched rather than rewritten: {}",
                path.display(),
                e
            )
        })?;

        self.write_key(&mut doc, key, value)?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {}", parent.display(), e))?;
        }

        // Written beside the target and renamed over it, so an interrupted
        // write cannot leave a truncated configuration file behind.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, doc.to_string())
            .map_err(|e| format!("Failed to write {}: {}", tmp.display(), e))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed to replace {}: {}", path.display(), e)
        })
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

    /// TOML has no null, so a value containing one cannot be stored and read
    /// back. Refused at parse time rather than mangled on the way to disk.
    #[test]
    fn a_json_null_is_refused_rather_than_written_and_lost() {
        let mut config = LitConfig::default();
        let err = config
            .set("agent.default_metadata", r#"{"a": null}"#)
            .expect_err("a null should be refused");
        assert!(err.contains("null"), "unexpected message: {err}");
        assert!(
            config.get("agent.default_metadata").unwrap().is_empty(),
            "the refused value was stored anyway"
        );
    }

    #[test]
    fn metadata_survives_the_round_trip_as_structure_not_text() {
        let mut config = LitConfig::default();
        config
            .set("agent.default_metadata", r#"{"team":"infra","n":2}"#)
            .unwrap();

        let mut doc = toml_edit::DocumentMut::new();
        config
            .write_key(
                &mut doc,
                "agent.default_metadata",
                r#"{"team":"infra","n":2}"#,
            )
            .unwrap();

        let reloaded: PartialConfig = toml::from_str(&doc.to_string()).expect("should parse back");
        let value = reloaded
            .agent
            .default_metadata
            .expect("the file mentions the key")
            .expect("and gives it a value");
        assert!(
            value.is_object(),
            "metadata came back as {value:?}, not an object -- it was written as text"
        );
        assert_eq!(value["team"], "infra");
        assert_eq!(value["n"], 2);
    }

    /// A number a configuration file cannot hold must not be accepted, or
    /// `config set` would report success for a value no later read returns.
    #[test]
    fn a_number_too_large_for_a_toml_file_is_refused() {
        let mut config = LitConfig::default();
        let too_big = (i64::MAX as u64 + 1).to_string();
        let err = config
            .set("performance.lfs_threshold", &too_big)
            .expect_err("should not be accepted");
        assert!(err.contains("too large"), "unexpected message: {err}");

        // The boundary itself is fine.
        config
            .set("performance.lfs_threshold", &i64::MAX.to_string())
            .expect("the largest storable value should be accepted");
    }

    /// The writer must produce a real `[section]` header. Indexing a missing
    /// key in `toml_edit` yields an inline table, which reloads correctly but
    /// writes `lfs = { enabled = true }` into a file people edit by hand.
    #[test]
    fn a_new_section_is_written_as_a_table_not_an_inline_table() {
        let config = LitConfig::default();
        let mut doc = toml_edit::DocumentMut::new();
        config.write_key(&mut doc, "lfs.enabled", "true").unwrap();

        let text = doc.to_string();
        assert!(
            text.contains("[lfs]"),
            "expected a [lfs] section header, got:\n{text}"
        );
        assert!(
            !text.contains("{"),
            "expected a table, got an inline table:\n{text}"
        );
    }

    /// Setting a key must not disturb anything else in the document.
    #[test]
    fn writing_one_key_leaves_the_rest_of_the_document_alone() {
        let config = LitConfig::default();
        let original = "# keep me\n[core]\ndefault_branch = \"trunk\"\n";
        let mut doc: toml_edit::DocumentMut = original.parse().unwrap();

        config.write_key(&mut doc, "lfs.enabled", "true").unwrap();

        let text = doc.to_string();
        assert!(text.contains("# keep me"), "comment lost:\n{text}");
        assert!(text.contains("trunk"), "unrelated value lost:\n{text}");
    }

    /// Clearing a key removes it, rather than storing a representation of
    /// nothing: "never set" and "set to nothing" are one state in the type.
    #[test]
    fn clearing_an_optional_key_removes_the_line() {
        let config = LitConfig::default();
        let mut doc: toml_edit::DocumentMut =
            "[agent]\ndefault_metadata = { a = 1 }\n".parse().unwrap();

        config
            .write_key(&mut doc, "agent.default_metadata", "")
            .unwrap();

        let text = doc.to_string();
        assert!(
            !text.contains("default_metadata"),
            "the key should be gone, got:\n{text}"
        );
    }

    /// Every key must be writable into a document, not just settable in
    /// memory. A key the table can `set` and cannot write would be accepted
    /// by `config set` and then silently absent from the file.
    #[test]
    fn every_key_can_be_written_to_a_document() {
        let config = LitConfig::default();
        for key in LitConfig::KEYS {
            let rendered = config.get(key).expect("every key reads");
            let mut doc = toml_edit::DocumentMut::new();
            config
                .write_key(&mut doc, key, &rendered)
                .unwrap_or_else(|e| panic!("`{key}` cannot be written: {e}"));
        }
    }
}

#[cfg(test)]
mod wiring_tests {
    use super::*;

    #[test]
    fn a_strategy_no_command_can_honour_is_refused_by_set() {
        let mut c = LitConfig::default();
        let err = c.set("merge.default_strategy", "octopus").unwrap_err();
        assert!(
            err.contains("octopus"),
            "the refusal must name the value: {err}"
        );
        assert_eq!(
            c.merge.default_strategy, "recursive",
            "a refused set must not have changed the value"
        );
    }

    #[test]
    fn every_strategy_the_merge_code_accepts_is_accepted_here() {
        // The point of delegating: this cannot fall behind `MergeStrategy`.
        for s in ["recursive", "ours", "theirs"] {
            let mut c = LitConfig::default();
            c.set("merge.default_strategy", s)
                .unwrap_or_else(|e| panic!("`{s}` is a real strategy and was refused: {e}"));
            assert_eq!(c.merge.default_strategy, s);
        }
    }

    #[test]
    fn the_file_writer_refuses_what_the_setter_refuses() {
        // Otherwise a value unreachable through `set` would be reachable by
        // writing it to the file instead.
        let c = LitConfig::default();
        let mut doc: toml_edit::DocumentMut = "".parse().unwrap();
        assert!(c
            .write_key(&mut doc, "merge.default_strategy", "octopus")
            .is_err());
        assert_eq!(
            doc.to_string(),
            "",
            "a refused write must leave the document alone"
        );
    }

    #[test]
    fn a_hand_written_file_with_an_unusable_strategy_warns_and_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let meta = crate::core::layout::metadata_dir(dir.path());
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("config.toml"),
            "[merge]\ndefault_strategy = \"octopus\"\n",
        )
        .unwrap();

        let loaded = LitConfig::load(Some(dir.path()));

        assert_eq!(
            loaded.config.merge.default_strategy, "recursive",
            "a value no command can act on must not be carried forward"
        );
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("merge.default_strategy") && w.contains("octopus")),
            "the fallback must be reported, not silent: {:?}",
            loaded.warnings
        );
    }

    #[test]
    fn a_usable_strategy_in_a_file_is_left_alone_and_warns_about_nothing() {
        // The control for the test above: the fallback pass must not fire on
        // a file that is fine.
        let dir = tempfile::tempdir().unwrap();
        let meta = crate::core::layout::metadata_dir(dir.path());
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("config.toml"),
            "[merge]\ndefault_strategy = \"theirs\"\n",
        )
        .unwrap();

        let loaded = LitConfig::load(Some(dir.path()));

        assert_eq!(loaded.config.merge.default_strategy, "theirs");
        assert!(
            !loaded
                .warnings
                .iter()
                .any(|w| w.contains("merge.default_strategy")),
            "nothing is wrong with this file: {:?}",
            loaded.warnings
        );
    }

    #[test]
    fn an_unset_process_sees_the_defaults() {
        // `active()` has no fallback semantics to get wrong: "nothing was
        // published" and "a file that states nothing" are the same value.
        let a = active();
        let d = LitConfig::default();
        assert_eq!(a.merge.default_strategy, d.merge.default_strategy);
        assert_eq!(a.performance.lfs_threshold, d.performance.lfs_threshold);
    }
}

#[cfg(test)]
mod deprecation_tests {
    use super::*;

    #[test]
    fn auto_resolve_set_warns_and_is_still_accepted() {
        // Removing the field outright would make `deny_unknown_fields` reject
        // the whole file over one dead key, taking every other setting in it
        // down too. So it parses, and says so.
        let dir = tempfile::tempdir().unwrap();
        let meta = crate::core::layout::metadata_dir(dir.path());
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("config.toml"),
            "[merge]\ndefault_strategy = \"theirs\"\nauto_resolve = true\n",
        )
        .unwrap();

        let loaded = LitConfig::load(Some(dir.path()));

        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("merge.auto_resolve") && w.contains("no effect")),
            "a set auto_resolve must say it does nothing: {:?}",
            loaded.warnings
        );
        assert_eq!(
            loaded.config.merge.default_strategy, "theirs",
            "the rest of the file must still take effect"
        );
    }

    #[test]
    fn auto_resolve_unset_warns_about_nothing() {
        // The control. The default is `false`, so the warning must not fire
        // for the overwhelming majority of users who never set it.
        let dir = tempfile::tempdir().unwrap();
        let meta = crate::core::layout::metadata_dir(dir.path());
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("config.toml"),
            "[merge]\ndefault_strategy = \"ours\"\n",
        )
        .unwrap();

        let loaded = LitConfig::load(Some(dir.path()));

        assert!(
            !loaded.warnings.iter().any(|w| w.contains("auto_resolve")),
            "unset must be silent: {:?}",
            loaded.warnings
        );
    }
}
