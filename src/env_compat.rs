//! Reading the `LIT_*` environment variables under their new `IRONVCS_*`
//! names.
//!
//! Every variable was renamed with the project. Rather than teach each reader
//! two names, one function runs before anything reads the environment and
//! copies a legacy variable into its new name when the new name is unset.
//! After that the rest of the program only knows `IRONVCS_*`.
//!
//! This exists as a bridge rather than as two lookups at each site for a
//! reason worth keeping: several of these are read through clap's `env`
//! attribute, which takes exactly one name, and the others are read in a
//! dozen scattered places. Two names per site is the arrangement where one
//! site gets missed, and for `IRONVCS_PASSPHRASE` -- read in twenty places --
//! a missed site is a repository that cannot be opened non-interactively with
//! no indication why.
//!
//! The new name always wins when both are set. Nothing is ever written back to
//! `LIT_*`, and a child process inherits both, which is deliberate: a script
//! that sets `LIT_PASSPHRASE` and shells out to another tool still works.

/// The variables that were renamed, without their prefix.
///
/// Adding a variable to the CLI means adding it here too. The test below
/// checks this list against the `IRONVCS_` names that actually appear in the
/// source, so a forgotten entry fails rather than silently dropping the
/// compatibility for one flag.
const RENAMED: &[&str] = &[
    "AIRGAPPED",
    "AI_API_KEY",
    "API_TOKEN",
    "CONTEXT",
    "DEBUG",
    "DEFAULT_BRANCH",
    "FIPS_MODE",
    "LAYOUT",
    "NEW_PASSPHRASE",
    "NEW_PASSPHRASE_FILE",
    "OUTPUT",
    "PARALLEL",
    "PASSPHRASE",
    "PASSPHRASE_FILE",
    "PRETTY",
    "SERVER_PASSWORD",
    "TLS_CA_FILE",
    "TOKEN",
    "UCAN",
];

/// Copy any `LIT_*` variable into its `IRONVCS_*` name, unless that is already
/// set.
///
/// Call this once, before anything reads the environment. It is idempotent, so
/// calling it again costs a few lookups and changes nothing.
///
/// A library consumer that does not go through the CLI -- the GUI, or anything
/// embedding the crate -- should call this at startup if it wants the old
/// names honoured. Nothing calls it implicitly, because a library that mutates
/// its host process's environment on import would be a worse surprise than an
/// unread variable.
pub fn bridge_legacy_vars() {
    for suffix in RENAMED {
        let new_name = format!("IRONVCS_{}", suffix);
        if std::env::var_os(&new_name).is_some() {
            continue;
        }
        let old_name = format!("LIT_{}", suffix);
        if let Some(value) = std::env::var_os(&old_name) {
            // SAFETY-adjacent note: this runs before any threads are spawned
            // (see `cli::main`, which calls it first), which is the condition
            // `set_var` asks for.
            std::env::set_var(&new_name, value);
        }
    }
}

/// The legacy name for an `IRONVCS_*` variable, for messages that want to
/// mention both.
pub fn legacy_name(new_name: &str) -> Option<String> {
    new_name
        .strip_prefix("IRONVCS_")
        .filter(|suffix| RENAMED.contains(suffix))
        .map(|suffix| format!("LIT_{}", suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_legacy_name_is_the_same_variable_with_the_old_prefix() {
        assert_eq!(
            legacy_name("IRONVCS_PASSPHRASE").as_deref(),
            Some("LIT_PASSPHRASE")
        );
        assert_eq!(legacy_name("IRONVCS_TOKEN").as_deref(), Some("LIT_TOKEN"));
        // Not a renamed variable, so there is no old name to offer.
        assert_eq!(legacy_name("IRONVCS_SOMETHING_NEW"), None);
        assert_eq!(legacy_name("PATH"), None);
    }

    /// The list must cover every `IRONVCS_` variable the source actually
    /// reads. A variable added to the CLI but not to `RENAMED` would silently
    /// lose its `LIT_*` compatibility, and nothing else would notice.
    #[test]
    fn every_ironvcs_variable_in_the_source_is_listed() {
        use std::collections::BTreeSet;

        let mut found: BTreeSet<String> = BTreeSet::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        collect(&root, &mut found);

        let listed: BTreeSet<String> = RENAMED.iter().map(|s| s.to_string()).collect();
        let missing: Vec<_> = found.difference(&listed).collect();
        assert!(
            missing.is_empty(),
            "these IRONVCS_* variables are read in src/ but are not in RENAMED, \
             so their LIT_* names are not honoured: {:?}",
            missing
        );
    }

    fn collect(dir: &std::path::Path, out: &mut std::collections::BTreeSet<String>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                // This file names them in prose and in the list itself.
                if path.file_name().is_some_and(|f| f == "env_compat.rs") {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&path) {
                    for (idx, _) in text.match_indices("IRONVCS_") {
                        let rest = &text[idx + "IRONVCS_".len()..];
                        let name: String = rest
                            .chars()
                            .take_while(|c| c.is_ascii_uppercase() || *c == '_')
                            .collect();
                        if !name.is_empty() {
                            out.insert(name);
                        }
                    }
                }
            }
        }
    }
}
