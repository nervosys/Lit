//! Where a repository keeps its metadata, and which spellings are accepted.
//!
//! The directory was `.lit` through 2.0.0 and is `.ironvcs` from 3.0.0. Both
//! are readable, and which one a new repository gets is a choice rather than a
//! constant, because the answer is not the same for everyone:
//!
//! - A repository that already exists keeps the directory it has. Nothing
//!   rewrites it until someone runs `ironvcs migrate-layout`, so upgrading the
//!   binary is not a migration and cannot fail halfway.
//! - A new repository gets `.ironvcs`, unless `--compat-layout` or
//!   `IRONVCS_LAYOUT=lit` asks for the old spelling. That matters because an
//!   older binary cannot read `.ironvcs` at all: a tool that creates a
//!   repository for an older consumer to read needs a way to say so, and a
//!   flag it can pass is better than telling it to rename a directory
//!   afterwards and hope nothing else cared.
//!
//! The rule is deliberately "whichever exists" rather than "try the new one
//! and fall back": a repository holding both directories is ambiguous, and
//! guessing would pick one and silently ignore the other's refs. That case is
//! an error ([`Ambiguous`]), because it is almost always a half-finished
//! migration and writing to one of the two would finish destroying it.

use std::path::{Path, PathBuf};

/// The metadata directory a new repository gets.
pub const CURRENT: &str = ".ironvcs";

/// The metadata directory used through 2.0.0, still read.
pub const LEGACY: &str = ".lit";

/// Which spelling a repository uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `.ironvcs`, the default from 3.0.0.
    Current,
    /// `.lit`, readable for compatibility.
    Legacy,
}

impl Layout {
    /// The directory name this layout uses.
    pub fn dir_name(self) -> &'static str {
        match self {
            Layout::Current => CURRENT,
            Layout::Legacy => LEGACY,
        }
    }

    /// The layout a new repository gets unless something asks otherwise.
    ///
    /// `IRONVCS_LAYOUT` is read here rather than at the call sites so that a
    /// caller cannot accidentally honour it for `init` and ignore it for
    /// `clone`. `lit` and `legacy` both select the old spelling; anything else
    /// is ignored rather than an error, since an unreadable value should not
    /// stop a repository being created.
    pub fn default_for_new() -> Self {
        match std::env::var("IRONVCS_LAYOUT").ok().as_deref() {
            Some("lit") | Some("legacy") => Layout::Legacy,
            _ => Layout::Current,
        }
    }
}

/// What a path holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// Neither directory is present: not a repository.
    None,
    /// Exactly one is present.
    One(Layout),
    /// Both are present, which no supported operation produces.
    Ambiguous,
}

/// Which metadata directories `path` actually holds.
pub fn detect(path: &Path) -> Found {
    let current = path.join(CURRENT).is_dir();
    let legacy = path.join(LEGACY).is_dir();
    match (current, legacy) {
        (true, true) => Found::Ambiguous,
        (true, false) => Found::One(Layout::Current),
        (false, true) => Found::One(Layout::Legacy),
        (false, false) => Found::None,
    }
}

/// The metadata directory of an existing repository, or where a new one would
/// put it.
///
/// This is the function nearly every caller wants, and it is deliberately
/// infallible: it is used in paths that have already established they are in a
/// repository, and threading a `Result` through all of them would add error
/// handling that cannot fire. The ambiguous case resolves to `.ironvcs` here —
/// commands that write, and so could make the confusion worse, should call
/// [`detect`] and refuse. [`require`] does that for them.
pub fn metadata_dir(repo_path: impl AsRef<Path>) -> PathBuf {
    let repo_path = repo_path.as_ref();
    match detect(repo_path) {
        Found::One(layout) => repo_path.join(layout.dir_name()),
        Found::None | Found::Ambiguous => repo_path.join(CURRENT),
    }
}

/// The metadata directory of an existing repository, refusing the two cases
/// that have no single answer.
pub fn require(repo_path: &Path) -> Result<PathBuf, String> {
    match detect(repo_path) {
        Found::One(layout) => Ok(repo_path.join(layout.dir_name())),
        Found::None => Err(format!(
            "Not an IronVCS repository: neither {} nor {} is present in {}",
            CURRENT,
            LEGACY,
            repo_path.display()
        )),
        Found::Ambiguous => Err(format!(
            "{} holds both {} and {}. IronVCS cannot tell which one is the \
             repository, and writing to either could destroy the other's \
             history. This is usually an interrupted `migrate-layout`: keep \
             the directory that has the refs you want and move the other out \
             of the way.",
            repo_path.display(),
            CURRENT,
            LEGACY
        )),
    }
}

/// Whether `path` is the root of a repository in either layout.
pub fn is_repo(path: &Path) -> bool {
    !matches!(detect(path), Found::None)
}

/// Whether a directory entry name is a repository metadata directory, in
/// either spelling.
///
/// Used by everything that walks a working tree and must not descend into the
/// repository's own storage: the stash, the sandbox's tree copy, the LFS scan.
/// Those sites each had `name == ".lit"` written out, which is exactly the
/// kind of check that gets a second spelling added to it everywhere but one
/// place -- and the failure is silent and bad: metadata copied into a sandbox
/// as if it were the user's content, or stashed as working-tree files.
pub fn is_metadata_dir_name(name: &str) -> bool {
    name == CURRENT || name == LEGACY
}

/// Both metadata directory names, for the skip lists that hold a set of names
/// alongside `.git` and `node_modules`.
pub const DIR_NAMES: [&str; 2] = [CURRENT, LEGACY];

/// The user-level directory as a `~/`-prefixed string, for config defaults
/// and messages that are read by people.
///
/// Follows the same rule as [`user_dir`]: a machine that already has `~/.lit`
/// keeps it. Several config defaults had `"~/.lit/..."` written out as a
/// literal, which meant they wrote to the legacy directory on a new install
/// and to the legacy directory on an old one -- consistent, but not the
/// directory everything else had moved to, and for key paths that is the
/// difference between finding a key and creating a second one.
pub fn user_dir_tilde() -> String {
    match user_dir() {
        Ok(dir) => {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| CURRENT.to_string());
            format!("~/{}", name)
        }
        // No home directory: the tilde form cannot be resolved later either,
        // so the current name is as good an answer as there is.
        Err(_) => format!("~/{}", CURRENT),
    }
}

/// The per-repository ignore file, new name first.
pub const IGNORE_FILES: [&str; 2] = [".ironvcsignore", ".litignore"];

/// The user-level config file, new name first.
pub const USER_CONFIG_FILES: [&str; 2] = [".ironvcsconfig.toml", ".litconfig.toml"];

/// The per-repository attributes file, new name first.
///
/// Unlike the other entries here, this is a file the tool WRITES: `lfs track`
/// creates it. So the write side has to pick a name too, and it must not
/// simply prefer the new one -- see `save_track_patterns` in
/// `commands/lfs.rs`, which writes back to whichever name is already there.
/// Creating `.ironvcsattributes` beside an existing `.litattributes` would
/// leave two files with [`first_existing`] preferring the new one, so the
/// patterns the user had written would stop applying while the old file sat
/// there still listing them.
pub const ATTRIBUTE_FILES: [&str; 2] = [".ironvcsattributes", ".litattributes"];

/// The first of `candidates` that exists under `dir`, for a file that was
/// renamed and whose old name is still honoured.
///
/// Returns `None` when none of them is there, which callers treat as "no such
/// configuration" rather than as an error -- these are all optional files.
/// Order matters: the new name wins, so a repository carrying both is
/// configured by the new one and the old is dead weight rather than a
/// surprise.
pub fn first_existing(dir: &Path, candidates: &[&str]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

/// The user-level directory: `~/.ironvcs`, or `~/.lit` when that is what this
/// machine already has.
///
/// This is not the same decision as [`metadata_dir`] and it is the more
/// dangerous one. The user directory holds `encryption.key`, the audit signing
/// key and the server's account store, so preferring the new name
/// unconditionally would hand a machine a fresh empty directory and leave the
/// keys that decrypt its repositories sitting in the old one -- data loss that
/// looks like a passphrase problem. So an existing `~/.lit` wins, and nothing
/// moves until someone runs `migrate-layout --user`.
///
/// A machine holding both is not an error here, unlike a repository holding
/// both: `~/.ironvcs` is then the live one, which is what a completed
/// migration leaves behind. `migrate-layout` is responsible for not leaving a
/// half-copied pair.
pub fn user_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or("Could not determine home directory")?;
    let current = home.join(CURRENT);
    if current.is_dir() {
        return Ok(current);
    }
    let legacy = home.join(LEGACY);
    if legacy.is_dir() {
        return Ok(legacy);
    }
    // Neither exists yet: a new install gets the new name.
    Ok(current)
}

/// The user-level directory as it would be named on a fresh install, ignoring
/// what is already there. `migrate-layout --user` needs the destination.
pub fn user_dir_current() -> Result<PathBuf, String> {
    Ok(dirs::home_dir()
        .ok_or("Could not determine home directory")?
        .join(CURRENT))
}

/// The legacy user-level directory, whether or not it exists.
pub fn user_dir_legacy() -> Result<PathBuf, String> {
    Ok(dirs::home_dir()
        .ok_or("Could not determine home directory")?
        .join(LEGACY))
}

/// Expand a leading `~` using the user's home directory, refusing to silently
/// leave a literal `~` component behind when no home directory is available.
///
/// `shellexpand::tilde` returns the original string unchanged when `dirs::home_dir()`
/// returns `None` (for example in a restricted container where the profile
/// known-folder lookup fails). Passing the unexpanded path straight to
/// `create_dir_all` or `OpenOptions` then silently creates a literal `./~/`
/// directory inside the current working directory.
pub fn expand_tilde(path: &str) -> Result<PathBuf, String> {
    expand_tilde_with(path, || {
        dirs::home_dir()
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
    })
}

fn expand_tilde_with<F>(path: &str, home_dir: F) -> Result<PathBuf, String>
where
    F: Fn() -> Option<PathBuf>,
{
    if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        let home = home_dir()
            .ok_or_else(|| format!("Could not determine home directory to expand '{}'", path))?;
        let rest = path.strip_prefix('~').unwrap_or("");
        let rest = rest.trim_start_matches(['/', '\\']);
        if rest.is_empty() {
            return Ok(home);
        }
        return Ok(home.join(rest));
    }
    Ok(PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn dir() -> TempDir {
        TempDir::new().unwrap()
    }

    #[test]
    fn an_empty_directory_is_not_a_repository() {
        let d = dir();
        assert_eq!(detect(d.path()), Found::None);
        assert!(!is_repo(d.path()));
        assert!(require(d.path()).is_err());
    }

    #[test]
    fn either_spelling_is_a_repository() {
        for name in [CURRENT, LEGACY] {
            let d = dir();
            std::fs::create_dir(d.path().join(name)).unwrap();
            assert!(is_repo(d.path()), "{} should be a repository", name);
            assert_eq!(metadata_dir(d.path()), d.path().join(name));
            assert_eq!(require(d.path()).unwrap(), d.path().join(name));
        }
    }

    /// The case that would otherwise be resolved by guessing. Picking one
    /// would silently ignore the other's refs, so a writer has to be told.
    #[test]
    fn holding_both_is_an_error_rather_than_a_guess() {
        let d = dir();
        std::fs::create_dir(d.path().join(CURRENT)).unwrap();
        std::fs::create_dir(d.path().join(LEGACY)).unwrap();
        assert_eq!(detect(d.path()), Found::Ambiguous);

        let err = require(d.path()).unwrap_err();
        assert!(err.contains("both"), "the error should say so: {}", err);
        assert!(
            err.contains("migrate-layout"),
            "and name the likely cause: {}",
            err
        );
    }

    /// A file named `.lit` is not a metadata directory. The old check used
    /// `exists()`, which would have accepted one.
    #[test]
    fn a_file_with_the_right_name_is_not_a_repository() {
        let d = dir();
        std::fs::write(d.path().join(LEGACY), b"not a directory").unwrap();
        assert_eq!(detect(d.path()), Found::None);
        assert!(!is_repo(d.path()));
    }

    /// Both spellings must be skipped by every tree walk. A walk that
    /// descended into one would copy repository metadata into a sandbox, or
    /// stash it as if it were the user's own files.
    #[test]
    fn the_attributes_file_is_looked_for_under_the_new_name_first() {
        // Order is the contract: `first_existing` returns the first match, so
        // a repository carrying both is configured by the new one. This
        // constant differs from the others here in that the tool WRITES the
        // file, so `save_track_patterns` deliberately does not just take
        // index 0 -- see its doc comment.
        assert_eq!(ATTRIBUTE_FILES[0], ".ironvcsattributes");
        assert_eq!(ATTRIBUTE_FILES[1], ".litattributes");
    }

    #[test]
    fn both_metadata_names_are_recognised_for_skipping() {
        assert!(is_metadata_dir_name(".ironvcs"));
        assert!(is_metadata_dir_name(".lit"));
        assert!(!is_metadata_dir_name(".git"));
        assert!(!is_metadata_dir_name("src"));
        assert!(!is_metadata_dir_name(".ironvcs.bak"));
        assert_eq!(DIR_NAMES.len(), 2);
        assert!(DIR_NAMES.iter().all(|n| is_metadata_dir_name(n)));
    }

    #[test]
    fn a_new_repository_gets_the_current_layout_unless_asked() {
        assert_eq!(Layout::Current.dir_name(), ".ironvcs");
        assert_eq!(Layout::Legacy.dir_name(), ".lit");
        // `default_for_new` reads a process-wide variable, so it is not
        // exercised here -- `tests/commands/layout.rs` drives it through the
        // CLI, where the environment belongs to one child process.
    }

    #[test]
    fn expand_tilde_refuses_missing_home_instead_of_creating_literal_tilde() {
        let err = expand_tilde_with("~/.ironvcs/airgap_audit.log", || None).unwrap_err();
        assert!(err.contains("home directory"), "unexpected error: {err}");
        assert!(expand_tilde_with("~", || None).is_err());
        assert!(expand_tilde_with("~\\.ironvcs\\key", || None).is_err());

        let expanded = expand_tilde_with("~/.ironvcs/airgap_audit.log", || {
            Some(PathBuf::from("/fake/home"))
        })
        .unwrap();
        assert_eq!(
            expanded,
            PathBuf::from("/fake/home").join(".ironvcs/airgap_audit.log")
        );

        let plain = expand_tilde_with("/var/tmp/audit.log", || None).unwrap();
        assert_eq!(plain, PathBuf::from("/var/tmp/audit.log"));
    }
}
