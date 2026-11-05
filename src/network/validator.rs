use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};

use super::audit::AuditLog;

/// Network configuration for LAN restrictions.
///
/// Two sections, matching the file every document in this repository tells an
/// operator to write, and matching the dotted keys `config get` already
/// accepts (`network.allowed_hosts`, `security.network_audit_log`). These
/// fields used to sit at the top level, which meant `.ironvcsconfig.example` --
/// the file four documents say to copy into place -- could not be parsed by
/// the struct that reads it.
///
/// `deny_unknown_fields` is load-bearing here, not tidiness. Without it a
/// file in the OLD flat layout parses successfully: `allowed_networks`
/// becomes an unknown top-level key that serde discards, both sections are
/// then missing, and `#[serde(default)]` supplies the permissive defaults. An
/// operator who had narrowed `allowed_networks`, or listed only specific
/// internal hosts, would silently be running the default three RFC1918
/// ranges -- with the file on disk still saying what they intended, and
/// nothing reported. Refusing an unknown key keeps that loud, and
/// [`NetworkConfig::parse`] turns the refusal into a message naming the two
/// headings.
///
/// The same reasoning puts it on the sections themselves: in a network POLICY
/// file a key this version does not understand has to be refused rather than
/// ignored, because ignoring it means an operator believes something is
/// restricted that is not.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkConfig {
    /// Who may be reached.
    #[serde(default)]
    pub network: NetworkSection,

    /// What is recorded about reaching them.
    #[serde(default)]
    pub security: SecuritySection,
}

/// The `[network]` section: the allowlist itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkSection {
    /// Allowed IP networks in CIDR notation
    pub allowed_networks: Vec<String>,

    /// Allowed hostnames/domains
    pub allowed_hosts: Vec<String>,
}

/// The `[security]` section: what is recorded about network operations.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecuritySection {
    /// Enable audit logging
    pub audit_log: bool,

    /// Audit log path
    pub audit_log_path: Option<String>,
}

impl Default for NetworkSection {
    fn default() -> Self {
        NetworkSection {
            allowed_networks: vec![
                "10.0.0.0/8".to_string(),
                "172.16.0.0/12".to_string(),
                "192.168.0.0/16".to_string(),
            ],
            allowed_hosts: vec![],
        }
    }
}

impl Default for SecuritySection {
    fn default() -> Self {
        SecuritySection {
            audit_log: true,
            audit_log_path: Some(format!(
                "{}/audit.log",
                crate::core::layout::user_dir_tilde()
            )),
        }
    }
}

/// The LAN policy file, new name first. See [`NetworkConfig::config_path`].
pub const CONFIG_FILES: [&str; 2] = [".ironvcsconfig", ".litconfig"];

impl NetworkConfig {
    /// Load the policy from wherever [`Self::config_path`] finds it.
    ///
    /// This is a thin wrapper on purpose: everything worth testing lives in
    /// [`Self::load_from`] and [`Self::parse`]. `config_path` builds on
    /// `dirs::home_dir()`, which on Windows resolves the Profile known folder
    /// and ignores both `HOME` and `USERPROFILE`, so a test cannot redirect
    /// it. Anything reachable ONLY through this function is therefore
    /// untestable without writing into the real user's home directory.
    ///
    /// That is not a hypothetical cost. `.ironvcsconfig.example` -- the file four
    /// documents tell a new user to copy into place -- could not be parsed by
    /// this struct at all, and shipped that way, because there was no way to
    /// write a test that fed a file to the parser.
    pub fn load() -> Result<Self, String> {
        Self::load_from(&Self::config_path()?)
    }

    /// Load the policy from an explicit path.
    ///
    /// A missing file is not an error: no policy file means the defaults
    /// apply, which is what a machine with no LAN restrictions configured
    /// should get.
    pub(crate) fn load_from(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(NetworkConfig::default());
        }

        let content = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;

        Self::parse(&content, path)
    }

    /// Parse policy text.
    ///
    /// Split from the filesystem so the accepted shape of the file can be
    /// tested without one. `path` is carried in for the error message only --
    /// the old message was `Failed to parse config: ...` with no indication
    /// of WHICH file, and there are three similarly named config files in
    /// play (`.ironvcsconfig`, `.ironvcsconfig.toml`, and the repo-local
    /// one).
    pub(crate) fn parse(content: &str, path: &Path) -> Result<Self, String> {
        match toml::from_str::<Self>(content) {
            Ok(config) => Ok(config),
            Err(e) => Err(Self::explain_parse_failure(content, path, &e.to_string())),
        }
    }

    /// Turn a parse failure into something an operator can act on.
    ///
    /// The one case worth detecting is the older layout, with these settings
    /// at the top level rather than under `[network]` and `[security]`. Such a
    /// file worked until this struct gained its sections, so the operator did
    /// nothing wrong, and serde's own `unknown field` complaint tells them
    /// neither what changed nor what to do about it.
    ///
    /// Anything else is passed through untouched. Guessing at an unrecognised
    /// failure would be worse than serde's precise complaint about it, and
    /// mislabelling some other mistake as "the old layout" would send the
    /// operator to rearrange a file that is already arranged correctly.
    fn explain_parse_failure(content: &str, path: &Path, serde_error: &str) -> String {
        const MOVED: [(&str, &str); 4] = [
            ("allowed_networks", "network"),
            ("allowed_hosts", "network"),
            ("audit_log", "security"),
            ("audit_log_path", "security"),
        ];

        if let Ok(table) = content.parse::<toml::Table>() {
            let moves: Vec<String> = MOVED
                .iter()
                .filter(|(key, _)| table.contains_key(*key))
                .map(|(key, section)| format!("`{}` under `[{}]`", key, section))
                .collect();

            if !moves.is_empty() {
                return format!(
                    concat!(
                        "{} uses the older layout, with these settings at the top of the ",
                        "file instead of under a section heading. Move {}. Nothing has been ",
                        "read from this file, so no network policy is in force and the ",
                        "operation is refused rather than carried out against the default ",
                        "allowlist -- the defaults permit the whole of 10.0.0.0/8, ",
                        "172.16.0.0/12 and 192.168.0.0/16, which is almost certainly wider ",
                        "than what this file was written to allow."
                    ),
                    path.display(),
                    moves.join(", ")
                );
            }
        }

        format!("Failed to parse {}: {}", path.display(), serde_error)
    }

    /// Get the config file path.
    ///
    /// New name first, old name second, the same precedence
    /// `core::layout::USER_CONFIG_FILES` uses for the other user config. This
    /// file predates that list and is not in it: after the rename the LAN host
    /// allowlist -- the one place a network policy is written down -- was
    /// readable only under the pre-rename name, with no new-name path at all.
    /// Note it is `.litconfig`, with no extension, so it is a third file
    /// distinct from both entries of `USER_CONFIG_FILES`.
    pub(crate) fn config_path() -> Result<PathBuf, String> {
        let home = dirs::home_dir().ok_or("Could not find home directory")?;
        for name in CONFIG_FILES {
            let candidate = home.join(name);
            if candidate.exists() {
                return Ok(candidate);
            }
        }
        Ok(home.join(CONFIG_FILES[0]))
    }

    /// Save configuration to file
    pub fn save(&self) -> Result<(), String> {
        let config_path = Self::config_path()?;

        let content = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {}", e))?;

        fs::write(&config_path, content).map_err(|e| format!("Failed to write config: {}", e))
    }
}

/// Is `scheme` (written with its `://`) one of the native-transport spellings?
///
/// `is_lit_url` is what decides whether [`NetworkValidator::validate_url`] is
/// consulted at all, and it accepts both `ironvcs://` and `lit://`. This used
/// to be `url_parts.protocol != "lit"` inline, which refused the scheme this
/// project writes while accepting the one kept for compatibility -- the
/// rename's compatibility story exactly inverted, in the one code path that
/// exists to enforce a network policy.
fn is_native_scheme(scheme: &str) -> bool {
    crate::network::lit_protocol::SCHEMES.contains(&scheme)
}

/// Refuse a scheme this validator does not handle.
///
/// Driven before the fix: `remote add origin ironvcs://192.168.1.50/repo` was
/// refused while `lit://192.168.1.50/repo` on the same host was accepted, and
/// the refusal reached the caller as `"message":"Operation failed"` with only
/// the generic suggestions. Nothing in the response said the scheme was the
/// problem, let alone that the other spelling of the same protocol worked. The
/// message names both, and `errors.rs` has an arm for it.
fn refuse_scheme(scheme: &str) -> String {
    format!(
        "'{}' is not a native-transport scheme, so it is not a LAN operation this validator \
         can check. The accepted schemes are {} and {}, which are the same protocol under two \
         names.",
        scheme,
        crate::network::lit_protocol::SCHEMES[0],
        crate::network::lit_protocol::SCHEMES[1]
    )
}

/// URL validator for LAN-only access
pub struct NetworkValidator {
    config: NetworkConfig,
}

impl NetworkValidator {
    /// Create a new validator
    pub fn new() -> Result<Self, String> {
        let config = NetworkConfig::load()?;
        Ok(NetworkValidator { config })
    }

    /// Validate a URL for LAN access
    pub fn validate_url(&self, url: &str) -> Result<(), String> {
        // Parse the URL
        let url_parts = self.parse_url(url)?;

        // Check protocol -- both spellings of it, not just the old one.
        let scheme = format!("{}://", url_parts.protocol);
        if !is_native_scheme(&scheme) {
            return Err(refuse_scheme(&scheme));
        }

        // Validate host
        self.validate_host(&url_parts.host)?;

        // Log if enabled
        if self.config.security.audit_log {
            self.log_access(url)?;
        }

        Ok(())
    }

    /// Parse a URL into components
    fn parse_url(&self, url: &str) -> Result<UrlParts, String> {
        let re =
            Regex::new(r"^([a-z]+)://([^/]+)(.*)$").map_err(|e| format!("Regex error: {}", e))?;

        let captures = re
            .captures(url)
            .ok_or_else(|| format!("Invalid URL format: {}", url))?;

        Ok(UrlParts {
            protocol: captures.get(1).unwrap().as_str().to_string(),
            host: captures.get(2).unwrap().as_str().to_string(),
            path: captures.get(3).unwrap().as_str().to_string(),
        })
    }

    /// Validate a host against the whitelist
    fn validate_host(&self, host: &str) -> Result<(), String> {
        // Check if it's an IP address
        if let Ok(ip) = host.parse::<IpAddr>() {
            return self.validate_ip(&ip);
        }

        // Check against allowed hosts
        if self.config.network.allowed_hosts.iter().any(|h| h == host) {
            return Ok(());
        }

        // Try to resolve hostname to IP
        // For now, we'll just check if it matches the allowed hosts
        // In a real implementation, you would resolve DNS here

        Err(format!(
            "Host '{}' is not in the allowed LAN hosts list. \
             Configure allowed hosts in ~/.ironvcsconfig (or ~/.litconfig)",
            host
        ))
    }

    /// Validate an IP address against allowed networks
    fn validate_ip(&self, ip: &IpAddr) -> Result<(), String> {
        match ip {
            IpAddr::V4(ipv4) => self.validate_ipv4(ipv4),
            IpAddr::V6(_) => Err("IPv6 not supported yet".to_string()),
        }
    }

    /// Validate an IPv4 address against CIDR ranges
    fn validate_ipv4(&self, ip: &Ipv4Addr) -> Result<(), String> {
        for network in &self.config.network.allowed_networks {
            if self.ip_in_cidr(ip, network)? {
                return Ok(());
            }
        }

        Err(format!(
            "IP address '{}' is not in any allowed LAN network range. \
             Configure allowed networks in ~/.ironvcsconfig (or ~/.litconfig)",
            ip
        ))
    }

    /// Check if an IP is in a CIDR range
    fn ip_in_cidr(&self, ip: &Ipv4Addr, cidr: &str) -> Result<bool, String> {
        let parts: Vec<&str> = cidr.split('/').collect();

        if parts.len() != 2 {
            return Err(format!("Invalid CIDR notation: {}", cidr));
        }

        let network_ip: Ipv4Addr = parts[0]
            .parse()
            .map_err(|e| format!("Invalid IP in CIDR: {}", e))?;

        let prefix_len: u8 = parts[1]
            .parse()
            .map_err(|e| format!("Invalid prefix length in CIDR: {}", e))?;

        if prefix_len > 32 {
            return Err("Invalid prefix length: must be 0-32".to_string());
        }

        let mask = if prefix_len == 0 {
            0u32
        } else {
            !0u32 << (32 - prefix_len)
        };

        let network_int = u32::from_be_bytes(network_ip.octets());
        let ip_int = u32::from_be_bytes(ip.octets());

        Ok((network_int & mask) == (ip_int & mask))
    }

    /// Log a network access attempt
    fn log_access(&self, url: &str) -> Result<(), String> {
        if self.config.security.audit_log {
            // Use HMAC-signed audit log
            let audit_path = self.config.security.audit_log_path.as_deref();
            let audit = AuditLog::new(audit_path)?;
            audit.log("NETWORK_ACCESS", url)?;
        }

        Ok(())
    }
}

#[allow(dead_code)]
struct UrlParts {
    protocol: String,
    host: String,
    path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cidr_matching() {
        let config = NetworkConfig::default();
        let validator = NetworkValidator { config };

        let ip: Ipv4Addr = "192.168.1.100".parse().unwrap();
        assert!(validator.ip_in_cidr(&ip, "192.168.0.0/16").unwrap());
        assert!(!validator.ip_in_cidr(&ip, "10.0.0.0/8").unwrap());
    }

    #[test]
    fn both_spellings_of_the_native_scheme_are_accepted() {
        // `ironvcs://` was refused and `lit://` accepted, which is the
        // compatibility contract backwards.
        assert!(is_native_scheme("ironvcs://"));
        assert!(is_native_scheme("lit://"));
    }

    #[test]
    fn other_schemes_are_refused_and_the_refusal_names_both() {
        for scheme in ["http://", "https://", "ssh://", "file://", "ironvc://"] {
            assert!(!is_native_scheme(scheme), "{} is not native", scheme);
        }
        let msg = refuse_scheme("http://");
        assert!(
            msg.contains("ironvcs://") && msg.contains("lit://"),
            "the refusal must name both accepted spellings, got: {}",
            msg
        );
    }

    #[test]
    fn the_lan_policy_file_is_looked_for_under_the_new_name_first() {
        assert_eq!(CONFIG_FILES[0], ".ironvcsconfig");
        assert_eq!(CONFIG_FILES[1], ".litconfig");
    }

    #[test]
    fn a_missing_policy_file_yields_the_defaults_rather_than_an_error() {
        // No policy file configured is not a failure -- it means no LAN
        // restriction was asked for. Pin the default values too, so a change
        // to them has to be deliberate: these are what a machine with no
        // config file enforces, and loosening them silently is the whole
        // hazard this file exists to manage.
        let dir = tempfile::TempDir::new().unwrap();
        let absent = dir.path().join(".ironvcsconfig");
        let config = NetworkConfig::load_from(&absent).expect("a missing file is not an error");
        assert_eq!(
            config.network.allowed_networks,
            vec![
                "10.0.0.0/8".to_string(),
                "172.16.0.0/12".to_string(),
                "192.168.0.0/16".to_string(),
            ]
        );
        assert!(config.network.allowed_hosts.is_empty());
        assert!(config.security.audit_log);
    }

    #[test]
    fn a_policy_file_is_read_from_the_path_it_is_given() {
        // The point of this test is less the assertion than the fact that it
        // can exist at all: before `load_from`, the only entry point built
        // its path from `dirs::home_dir()`, so no test could hand the parser
        // a file.
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(".ironvcsconfig");
        // `concat!` of whole lines, not a `\`-continuation. A continuation
        // inside a string literal is the one construct `cargo fmt` can
        // rejoin without re-applying the backslash, which silently turns
        // source indentation into literal spaces in the string -- it has
        // voided a gate in this repo before.
        // Sectioned, because that is the shape this struct takes. This test
        // was written against the flat layout one commit earlier and the
        // suite caught it the moment the sections landed, which is the
        // behaviour the flat-file test below exists to guarantee.
        let content = concat!(
            "[network]
",
            "allowed_networks = [\"10.1.2.0/24\"]
",
            "allowed_hosts = [\"git.internal.example\"]
",
            "
",
            "[security]
",
            "audit_log = false
",
        );
        fs::write(&path, content).unwrap();

        let config = NetworkConfig::load_from(&path).expect("this is the shape the struct takes");
        assert_eq!(
            config.network.allowed_networks,
            vec!["10.1.2.0/24".to_string()]
        );
        assert_eq!(
            config.network.allowed_hosts,
            vec!["git.internal.example".to_string()]
        );
        assert!(!config.security.audit_log);
    }

    #[test]
    fn an_unparseable_policy_file_is_refused_and_the_refusal_names_the_file() {
        // It must NOT fall back to the defaults. A policy file that cannot be
        // read is not the same as no policy file: the first means someone
        // wrote restrictions that are not in force, and defaulting there
        // would substitute the permissive RFC1918 ranges for whatever they
        // actually intended, with nothing said about it.
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(".ironvcsconfig");
        fs::write(&path, "this is not { valid toml").unwrap();

        let err = NetworkConfig::load_from(&path)
            .expect_err("a policy file that cannot be parsed must not be treated as absent");
        assert!(
            err.contains(".ironvcsconfig"),
            "the refusal must name the file it could not read, got: {}",
            err
        );
    }

    #[test]
    fn the_sectioned_layout_is_what_parses() {
        // This is the shape `.ironvcsconfig.example` ships and every document in
        // the repository tells an operator to write. It could not be parsed
        // at all until the struct gained its sections.
        let content = concat!(
            "[network]\n",
            "allowed_networks = [\"10.1.2.0/24\"]\n",
            "allowed_hosts = [\"git.internal.example\"]\n",
            "\n",
            "[security]\n",
            "audit_log = false\n",
        );
        let config = NetworkConfig::parse(content, Path::new(".ironvcsconfig"))
            .expect("the documented layout must parse");

        assert_eq!(
            config.network.allowed_networks,
            vec!["10.1.2.0/24".to_string()]
        );
        assert_eq!(
            config.network.allowed_hosts,
            vec!["git.internal.example".to_string()]
        );
        assert!(!config.security.audit_log);
    }

    #[test]
    fn a_flat_file_is_refused_and_never_silently_becomes_the_defaults() {
        // THE test in this module. The flat layout is the only shape that can
        // be working in service today, because a sectioned file could not
        // parse before this change. The danger in sectioning is not that such
        // a file stops working loudly -- it is that it keeps "working"
        // quietly: top-level keys are unknown to the sectioned struct, serde
        // discards unknown keys by default, both sections then go missing,
        // and `#[serde(default)]` hands back the permissive RFC1918
        // allowlist. The operator's narrowed policy would be replaced by a
        // wider one with nothing said.
        //
        // `deny_unknown_fields` is what prevents that, so this test is
        // pinning that attribute, not the error text.
        let content = concat!(
            "allowed_networks = [\"10.9.9.0/24\"]\n",
            "allowed_hosts = [\"only.this.host\"]\n",
            "audit_log = true\n",
        );
        let result = NetworkConfig::parse(content, Path::new("/home/op/.ironvcsconfig"));

        let err = match result {
            Ok(config) => panic!(
                "a flat policy file must not parse. It came back as {:?}, and if those are \
                 the default networks then an operator's allowlist has just been silently \
                 widened",
                config.network.allowed_networks
            ),
            Err(e) => e,
        };

        // The refusal has to be actionable: this file worked yesterday and the
        // operator did nothing wrong, so it must name the headings to move
        // the settings under, not just report an unknown field.
        assert!(
            err.contains("[network]") && err.contains("[security]"),
            "the refusal must name both section headings, got: {}",
            err
        );
        assert!(
            err.contains("allowed_networks") && err.contains("allowed_hosts"),
            "the refusal must name the settings that have to move, got: {}",
            err
        );
        assert!(
            err.contains("/home/op/.ironvcsconfig"),
            "the refusal must name the file, got: {}",
            err
        );
        assert!(
            err.contains("Nothing has been read"),
            "the refusal must say the file was not applied, got: {}",
            err
        );
    }

    #[test]
    fn a_file_with_only_one_section_takes_the_defaults_for_the_other() {
        // A missing section is unambiguous -- nothing was said about auditing
        // -- which is why `#[serde(default)]` on the section fields is safe
        // where relying on it for a missing top-level key was not.
        let content = concat!(
            "[network]\n",
            "allowed_networks = []\n",
            "allowed_hosts = []\n",
        );
        let config = NetworkConfig::parse(content, Path::new(".ironvcsconfig"))
            .expect("a file that configures only the allowlist is complete");

        assert!(config.network.allowed_networks.is_empty());
        assert!(
            config.security.audit_log,
            "auditing defaults to on when the file says nothing about it"
        );
    }

    #[test]
    fn an_unrecognised_key_is_refused_rather_than_ignored() {
        // In a policy file, discarding a key an operator wrote means they
        // believe something is restricted that is not. Note this must NOT be
        // reported as the old flat layout: it is a different mistake and
        // telling them to move it under a heading would be wrong.
        let content = concat!(
            "[network]\n",
            "allowed_networks = []\n",
            "allowed_hosts = []\n",
            "allowed_ports = [22]\n",
        );
        let err = NetworkConfig::parse(content, Path::new(".ironvcsconfig"))
            .expect_err("a key this version does not understand must be refused");

        assert!(
            !err.contains("older layout"),
            "an unknown key inside a correct section is not the flat-layout case: {}",
            err
        );
        assert!(
            err.contains("allowed_ports"),
            "the refusal should name the key it does not recognise, got: {}",
            err
        );
    }

    #[test]
    fn test_url_parsing() {
        let config = NetworkConfig::default();
        let validator = NetworkValidator { config };

        let url = "lit://192.168.1.100/repo.lit";
        let parts = validator.parse_url(url).unwrap();

        assert_eq!(parts.protocol, "lit");
        assert_eq!(parts.host, "192.168.1.100");
        assert_eq!(parts.path, "/repo.lit");
    }
}
