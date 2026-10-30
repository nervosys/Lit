//! Rename a repository's metadata directory from `.lit` to `.ironvcs`.
//!
//! Upgrading the binary does not migrate anything: both spellings are read, so
//! an existing repository keeps working untouched. This command exists for
//! people who want the new name on disk, and it is deliberately the only thing
//! that moves the directory.
//!
//! ## Why this is a rename and not a copy
//!
//! `fs::rename` within one directory is atomic on every filesystem IronVCS
//! supports: either the directory is `.lit` or it is `.ironvcs`, and no
//! observer sees a half-named repository or two copies of the refs. A
//! copy-then-delete would be interruptible in the middle, and the interrupted
//! state — both directories present, each holding some of the truth — is
//! exactly the one that cannot be resolved automatically, because there is no
//! way to tell which copy is newer without reading every ref.
//!
//! That is also why [`crate::core::layout::require`] treats both-present as an
//! error rather than picking one.
//!
//! ## What it does not do
//!
//! It does not rewrite history, re-encrypt anything, or touch a single object.
//! The directory's name is not recorded inside any object, commit, ref or
//! signature, so there is nothing else to change — which is the reason this
//! migration can be a single rename at all.

use crate::core::layout::{self, Found, Layout};
use crate::response::MigrateLayoutResponse;
use std::fs;
use std::path::{Path, PathBuf};

/// Migrate a repository, a user directory, or report what would happen.
///
/// `dry_run` reports the plan and changes nothing. `user` migrates `~/.lit` to
/// `~/.ironvcs` instead of a repository.
pub fn execute(
    dry_run: bool,
    user: bool,
    path: Option<String>,
) -> Result<MigrateLayoutResponse, crate::errors::LitError> {
    if user {
        return migrate_user_dir(dry_run);
    }

    // Deliberately NOT `find_repo_root`, which walks upwards. Every other
    // command does walk upwards, and that is right for them: running `status`
    // from a subdirectory should describe the repository you are in. This
    // command renames a directory, and the upward walk means running it in a
    // directory that is not a repository silently acts on whichever ancestor
    // is -- which, from a temporary directory or a home subdirectory, can be
    // a repository the caller has never thought about.
    //
    // That is not hypothetical: it happened during this command's own
    // development. A test that meant to assert "a non-repository is refused"
    // called this function from a temp directory, the walk reached the user's
    // home directory, and it renamed the `.lit` there. Nothing was lost,
    // because a rename loses nothing -- but the command had acted a long way
    // from where it was invoked, and that is the property worth removing
    // rather than documenting.
    //
    // So: the target is the given path, or the working directory, and it must
    // be a repository root itself.
    let target = match path {
        Some(p) => PathBuf::from(p),
        None => std::env::current_dir()
            .map_err(|e| format!("Failed to get current directory: {}", e))?,
    };

    if !layout::is_repo(&target) {
        // Say whether an ancestor is one, since "wrong directory" is the
        // likely mistake and the caller should not have to search by hand.
        let ancestor = target
            .ancestors()
            .skip(1)
            .find(|p| layout::is_repo(p))
            .map(|p| format!(" The nearest repository above it is {}.", p.display()))
            .unwrap_or_default();

        return Err(format!(
            "{} is not a repository root.{} migrate-layout acts only on the              directory it is given, never on a parent, because it renames a              directory and acting at a distance is how the wrong repository              gets migrated. Pass the path explicitly or change into it.",
            target.display(),
            ancestor
        )
        .into());
    }

    migrate_repo(&target, dry_run)
}

/// Like [`execute`] for a repository, but against an explicit root rather than
/// searching up from the process's working directory.
///
/// The working directory is process-global, so a function that reads it cannot
/// be tested without serializing against every other test that also sets it.
/// `checkout` already carries this split for the server's sake; the same split
/// here is what lets the tests below assert on a real rename without racing.
pub fn execute_at(
    repo_root: &Path,
    dry_run: bool,
) -> Result<MigrateLayoutResponse, crate::errors::LitError> {
    migrate_repo(repo_root, dry_run)
}

fn migrate_repo(
    repo_root: &Path,
    dry_run: bool,
) -> Result<MigrateLayoutResponse, crate::errors::LitError> {
    match layout::detect(repo_root) {
        Found::None => Err(format!(
            "Not an IronVCS repository: {} holds neither {} nor {}",
            repo_root.display(),
            layout::CURRENT,
            layout::LEGACY
        )
        .into()),

        Found::Ambiguous => Err(format!(
            "{} holds both {} and {}, so there is no single repository to \
             migrate. This is what an interrupted migration looks like. Decide \
             which directory has the refs you want — compare their refs/heads \
             and their HEAD — keep that one, and move the other out of the way \
             before running this again.",
            repo_root.display(),
            layout::CURRENT,
            layout::LEGACY
        )
        .into()),

        Found::One(Layout::Current) => Ok(MigrateLayoutResponse {
            path: repo_root.display().to_string(),
            from: layout::CURRENT.to_string(),
            to: layout::CURRENT.to_string(),
            migrated: false,
            dry_run,
            message: format!(
                "Nothing to do: {} already uses {}.",
                repo_root.display(),
                layout::CURRENT
            ),
        }),

        Found::One(Layout::Legacy) => {
            let from = repo_root.join(layout::LEGACY);
            let to = repo_root.join(layout::CURRENT);
            rename(repo_root, &from, &to, dry_run, "repository")
        }
    }
}

fn migrate_user_dir(dry_run: bool) -> Result<MigrateLayoutResponse, crate::errors::LitError> {
    let legacy = layout::user_dir_legacy()?;
    let current = layout::user_dir_current()?;

    let home = current
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    if !legacy.is_dir() {
        return Ok(MigrateLayoutResponse {
            path: home,
            from: layout::CURRENT.to_string(),
            to: layout::CURRENT.to_string(),
            migrated: false,
            dry_run,
            message: format!("Nothing to do: there is no {}.", legacy.display()),
        });
    }

    if current.is_dir() {
        // Both present. Unlike a repository, the live one is already
        // `~/.ironvcs` — `user_dir` prefers it — so this is not silently
        // broken, but merging two key stores is not something to guess at.
        return Err(format!(
            "Both {} and {} exist. {} is the one in use. The other may hold \
             keys, an audit log or a server account store that nothing is \
             reading now: compare them and move what you want to keep by hand, \
             because merging two key stores is not a safe guess.",
            legacy.display(),
            current.display(),
            current.display()
        )
        .into());
    }

    rename(
        &PathBuf::from(&home),
        &legacy,
        &current,
        dry_run,
        "user directory",
    )
}

/// The rename itself, plus the checks worth making before one.
fn rename(
    root: &Path,
    from: &Path,
    to: &Path,
    dry_run: bool,
    what: &str,
) -> Result<MigrateLayoutResponse, crate::errors::LitError> {
    let response = MigrateLayoutResponse {
        path: root.display().to_string(),
        from: layout::LEGACY.to_string(),
        to: layout::CURRENT.to_string(),
        migrated: !dry_run,
        dry_run,
        message: if dry_run {
            format!(
                "Would rename {} to {} ({} unchanged otherwise). Re-run \
                 without --dry-run to do it.",
                from.display(),
                to.display(),
                what
            )
        } else {
            format!("Renamed {} to {}.", from.display(), to.display())
        },
    };

    if dry_run {
        return Ok(response);
    }

    // `to` not existing was established by `detect`, but between that call and
    // this one another process could have created it. `fs::rename` on Windows
    // fails in that case, while on Unix it would replace a directory if empty;
    // checking again makes the refusal the same on both.
    if to.exists() {
        return Err(format!(
            "{} appeared while this was running. Nothing was changed.",
            to.display()
        )
        .into());
    }

    fs::rename(from, to).map_err(|e| {
        format!(
            "Failed to rename {} to {}: {}. Nothing was changed — a rename \
             either happens or does not. If this is a permission error, check \
             that no process is holding a file open inside {}; on Windows an \
             editor or a file watcher is enough.",
            from.display(),
            to.display(),
            e,
            from.display()
        )
    })?;

    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn repo_with(name: &str) -> TempDir {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::create_dir_all(dir.path().join(name).join("refs").join("heads")).unwrap();
        fs::write(
            dir.path().join(name).join("HEAD"),
            b"ref: refs/heads/main
",
        )
        .unwrap();
        dir
    }

    #[test]
    fn a_legacy_repository_is_renamed_and_its_contents_survive() {
        let dir = repo_with(layout::LEGACY);

        let resp = execute_at(dir.path(), false).unwrap();
        assert!(resp.migrated);
        assert_eq!(resp.from, ".lit");
        assert_eq!(resp.to, ".ironvcs");

        assert!(!dir.path().join(".lit").exists());
        assert!(dir.path().join(".ironvcs").is_dir());
        assert_eq!(
            fs::read_to_string(dir.path().join(".ironvcs").join("HEAD")).unwrap(),
            "ref: refs/heads/main
"
        );
        assert!(dir
            .path()
            .join(".ironvcs")
            .join("refs")
            .join("heads")
            .is_dir());
    }

    /// A dry run must report the plan and change nothing. A "safe" flag that
    /// still writes is worse than no flag.
    #[test]
    fn a_dry_run_changes_nothing() {
        let dir = repo_with(layout::LEGACY);

        let resp = execute_at(dir.path(), true).unwrap();
        assert!(resp.dry_run);
        assert!(!resp.migrated);
        assert!(resp.message.contains("Would rename"));

        assert!(dir.path().join(".lit").is_dir());
        assert!(!dir.path().join(".ironvcs").exists());
    }

    #[test]
    fn an_already_migrated_repository_is_a_no_op_rather_than_an_error() {
        let dir = repo_with(layout::CURRENT);

        let resp = execute_at(dir.path(), false).unwrap();
        assert!(!resp.migrated);
        assert!(resp.message.contains("Nothing to do"));
        assert!(dir.path().join(".ironvcs").is_dir());
    }

    /// The interrupted-migration shape. Picking one would silently discard the
    /// other's refs, so this refuses and says how to decide.
    #[test]
    fn holding_both_directories_refuses_and_touches_neither() {
        let dir = repo_with(layout::LEGACY);
        fs::create_dir(dir.path().join(layout::CURRENT)).unwrap();

        let err = execute_at(dir.path(), false).unwrap_err();
        let msg = err.internal_message().to_string();
        assert!(msg.contains("both"), "{}", msg);
        assert!(
            msg.contains("refs/heads"),
            "should say how to decide: {}",
            msg
        );

        assert!(dir.path().join(".lit").join("HEAD").exists());
        assert!(dir.path().join(".ironvcs").is_dir());
    }

    #[test]
    fn a_directory_that_is_not_a_repository_is_refused() {
        let dir = TempDir::new().unwrap();
        let err = execute_at(dir.path(), false).unwrap_err();
        assert!(err.internal_message().contains("Not an IronVCS repository"));
    }
}

#[cfg(test)]
mod no_action_at_a_distance_tests {
    use super::*;
    use tempfile::TempDir;

    /// The regression that cost a real directory: run from somewhere that is
    /// not a repository, with a repository above it, and nothing must be
    /// touched. Before the fix this renamed the ancestor.
    #[test]
    fn a_repository_above_the_target_is_never_migrated() {
        let outer = TempDir::new().unwrap();
        fs::create_dir(outer.path().join(layout::LEGACY)).unwrap();
        let inner = outer.path().join("not-a-repo");
        fs::create_dir(&inner).unwrap();

        let err = execute(false, false, Some(inner.display().to_string())).unwrap_err();
        let msg = err.internal_message().to_string();
        assert!(
            msg.contains("not a repository root"),
            "should refuse: {}",
            msg
        );
        assert!(
            msg.contains("nearest repository above"),
            "and should point at the ancestor rather than acting on it: {}",
            msg
        );

        // The ancestor is untouched, under its original name.
        assert!(outer.path().join(layout::LEGACY).is_dir());
        assert!(!outer.path().join(layout::CURRENT).exists());
    }

    /// An explicit path still works, so removing the upward walk did not make
    /// the command unusable from elsewhere.
    #[test]
    fn an_explicit_path_is_migrated() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join(layout::LEGACY)).unwrap();

        let resp = execute(false, false, Some(dir.path().display().to_string())).unwrap();
        assert!(resp.migrated);
        assert!(dir.path().join(layout::CURRENT).is_dir());
        assert!(!dir.path().join(layout::LEGACY).exists());
    }
}
