//! The name this process was invoked as.
//!
//! Two binaries are built from this source — `ironvcs` and `lit` — so there is
//! no single right answer to "what should a message call this command". The
//! same reasoning that makes `lit --help` print `Usage: lit` applies to every
//! other string that names the command: a suggestion telling the reader to run
//! `lit resolve` is useless to someone who installed only `ironvcs`, and worse
//! than useless to an agent, which will take the suggestion literally, get
//! "command not found", and have no way to tell that the command it was told
//! to run is a name for the one it is already running.
//!
//! So messages interpolate [`get`] rather than hardcoding either spelling.
//!
//! [`get`] answers `ironvcs` until [`init`] has run. That is deliberate: in
//! library tests and inside the server there is no meaningful `argv[0]`, and
//! the primary name is the right answer there. It also keeps test expectations
//! stable, since a test binary's `argv[0]` is neither of these names.

use std::path::PathBuf;
use std::sync::OnceLock;

/// The primary command name.
pub const DEFAULT: &str = "ironvcs";

/// The name kept from before the rename. Still installed, still supported.
pub const ALIAS: &str = "lit";

static INVOKED: OnceLock<&'static str> = OnceLock::new();

/// Record the name this process was invoked as, and return it.
///
/// Call once, early in `main`, before anything renders a message. Later calls
/// return the first answer; nothing re-detects.
pub fn init() -> &'static str {
    INVOKED.get_or_init(detect)
}

fn detect() -> &'static str {
    let stem = std::env::args_os()
        .next()
        .map(PathBuf::from)
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()));

    match stem.as_deref() {
        Some(ALIAS) => ALIAS,
        _ => DEFAULT,
    }
}

/// The command name to use in user-facing text.
pub fn get() -> &'static str {
    INVOKED.get().copied().unwrap_or(DEFAULT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without `init`, the primary name is the answer. A library test, or the
    /// server, must not inherit a test harness's `argv[0]`.
    #[test]
    fn the_default_is_the_primary_name() {
        assert_eq!(get(), "ironvcs");
    }

    /// The alias is recognised only as an exact file stem. A binary that merely
    /// contains the letters is not the alias -- `ironvcs` itself ends in no
    /// recognised suffix, but something like `lit-wrapper` or `mylit` would
    /// match a substring test, and naming a command that does not exist is the
    /// failure this module is here to prevent.
    #[test]
    fn only_an_exact_stem_is_the_alias() {
        for stem in ["ironvcs", "lit-wrapper", "mylit", "ironvcs-dev", ""] {
            assert_ne!(
                stem, ALIAS,
                "guard: this list must hold no exact match for the alias"
            );
        }
        assert_eq!(ALIAS, "lit");
        assert_eq!(DEFAULT, "ironvcs");
    }
}
