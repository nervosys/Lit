//! Resolving a revision string -- `HEAD`, `HEAD~3`, a branch, a tag, a commit
//! hash -- to a commit hash.
//!
//! One function, because there were three. `reset::execute_resolve` was public
//! and already used by `revert`; `cherry_pick::resolve_rev` and
//! `rebase::resolve_rev` were byte-identical private copies of it. All three
//! carried the same defects, which is the cost of the copies: fixing the public
//! one would have left two commands still wrong.
//!
//! The defects, all driven in a five-commit repository before the fix:
//!
//! - `reset HEAD~abc` reported `"HEAD is now at ... four"`. The suffix was
//!   parsed with `target[5..].parse().unwrap_or(1)`, so an unparseable suffix
//!   and an empty one were indistinguishable and both meant one commit back. A
//!   malformed revision moved a ref to a commit the caller had not named and
//!   reported success.
//! - `reset HEAD^^` went back one commit, not two, for the same reason: `"^"`
//!   does not parse as a number.
//! - `reset HEAD^2` went back two commits. In git `HEAD^2` is the *second
//!   parent* of a merge, so the same string names a different commit here than
//!   it does in a tool this project treats interoperability with as a goal.
//! - `reset <16 hex characters>` was accepted as a hash and then failed with
//!   "Reference not found", whose suggestions point at `branch`, `tag` and
//!   `remote list`. The caller gave a commit prefix and was told to go looking
//!   at branch names. `checkout` had already fixed exactly this, with
//!   `is_object_hash`, private to `checkout.rs` -- the sixth time in this
//!   release that a correct implementation sat beside callers who wrote their
//!   own.
//!
//! The rule the empty-suffix default broke is the same one as the detached-HEAD
//! class: a default is only a default if it cannot be mistaken for a real
//! answer. `HEAD~` legitimately means one commit back, so 1 is the right value
//! for an empty suffix -- and the wrong value for a suffix that was given and
//! not understood.

use crate::core::{read_head, Object, ObjectHash};
use crate::errors::LitError;
use crate::storage::ObjectStore;
use std::path::Path;

/// Resolve `target` to a commit hash.
///
/// Accepted, in order: `HEAD`; the `HEAD~N` and `HEAD^` ancestor forms; a local
/// branch; a tag; a full commit hash. Anything else is refused by name rather
/// than guessed at.
pub fn resolve(repo_root: &Path, target: &str) -> Result<String, LitError> {
    if let Some(suffix) = ancestor_suffix(target) {
        let steps = ancestor_steps(target, suffix)?;
        return walk_back(repo_root, target, steps);
    }

    if target == "HEAD" {
        return Ok(read_head(repo_root)?);
    }

    if let Ok(hash) = crate::core::read_ref(repo_root, &format!("heads/{}", target)) {
        return Ok(hash);
    }

    if let Ok(hash) = crate::core::read_ref(repo_root, &format!("tags/{}", target)) {
        return Ok(hash);
    }

    if ObjectHash::is_valid_hex(target) {
        return Ok(target.to_string());
    }

    Err(format!(
        "Cannot resolve '{}' to a commit: it is not a branch, not a tag, and not a full \
         commit hash",
        target
    )
    .into())
}

/// The `~`/`^` part of a `HEAD`-relative revision, if this is one.
///
/// `HEAD` alone is not: it resolves without walking, and treating it as a
/// zero-step walk would make a `read_head` failure read as a history error.
fn ancestor_suffix(target: &str) -> Option<&str> {
    let rest = target.strip_prefix("HEAD")?;
    if rest.starts_with('~') || rest.starts_with('^') {
        Some(rest)
    } else {
        None
    }
}

/// How many commits back `suffix` asks to go.
///
/// Refuses rather than defaulting. The accepted forms, all of which agree with
/// git: `~` and `^` alone mean one; `~N` means N; `^` repeated k times means k;
/// `^1` means one.
///
/// `^N` for N above 1 is refused instead of being read as N commits back, which
/// is what the three copies did. git reads it as the Nth parent of a merge
/// commit -- a different commit whenever the two differ -- so silently picking
/// one of the two meanings is the one thing that must not happen to a string a
/// caller may have copied out of git documentation.
fn ancestor_steps(target: &str, suffix: &str) -> Result<usize, LitError> {
    debug_assert!(suffix.starts_with('~') || suffix.starts_with('^'));

    if !suffix.is_empty() && suffix.chars().all(|c| c == '^') {
        return Ok(suffix.len());
    }

    let marker = suffix.chars().next().unwrap_or('~');
    let digits = &suffix[1..];

    if digits.is_empty() {
        return Ok(1);
    }

    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!(
            "'{}' is not a revision: the part after `HEAD{}` must be a number of commits to \
             go back, and '{}' is not a number. Nothing was changed.",
            target, marker, digits
        )
        .into());
    }

    let count: usize = digits.parse().map_err(|_| {
        LitError::from(format!(
            "'{}' is not a revision: '{}' is too large a number of commits. Nothing was \
             changed.",
            target, digits
        ))
    })?;

    if marker == '^' && count > 1 {
        return Err(format!(
            "'{}' is refused because it means two different things: here it would be {} \
             commits back, while in git `HEAD^{}` names parent number {} of a merge commit. \
             Write `HEAD~{}` for {} commits back. Nothing was changed.",
            target, count, count, count, count, count
        )
        .into());
    }

    Ok(count)
}

/// Walk `steps` first parents back from HEAD.
fn walk_back(repo_root: &Path, target: &str, steps: usize) -> Result<String, LitError> {
    let mut current = read_head(repo_root)?;
    let store = ObjectStore::new(repo_root);

    for walked in 0..steps {
        let hash = ObjectHash::from_hex(current.clone());
        let commit = match store.read(&hash)? {
            Object::Commit(c) => c,
            _ => {
                return Err(format!(
                    "'{}' cannot be resolved: {} is in history but is not a commit, so the \
                     repository cannot be read back that far",
                    target, current
                )
                .into())
            }
        };
        current = match commit.parents.first() {
            Some(p) => p.to_string(),
            None => {
                return Err(format!(
                    "'{}' asks for {} commits back, but history ends after {}: {} is the \
                     first commit in this repository. Nothing was changed.",
                    target, steps, walked, current
                )
                .into())
            }
        };
    }

    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(target: &str) -> Result<usize, LitError> {
        let suffix = ancestor_suffix(target).expect("not an ancestor form");
        ancestor_steps(target, suffix)
    }

    #[test]
    fn an_empty_suffix_means_one_commit_back() {
        assert_eq!(steps("HEAD~").unwrap(), 1);
        assert_eq!(steps("HEAD^").unwrap(), 1);
        assert_eq!(steps("HEAD^1").unwrap(), 1);
    }

    #[test]
    fn a_number_means_that_many() {
        assert_eq!(steps("HEAD~0").unwrap(), 0);
        assert_eq!(steps("HEAD~1").unwrap(), 1);
        assert_eq!(steps("HEAD~3").unwrap(), 3);
    }

    #[test]
    fn repeated_carets_count() {
        // `HEAD^^` resolved to one commit back before this, because "^" does
        // not parse as a number and the parser defaulted to 1.
        assert_eq!(steps("HEAD^^").unwrap(), 2);
        assert_eq!(steps("HEAD^^^").unwrap(), 3);
    }

    #[test]
    fn an_unparseable_suffix_is_refused_rather_than_defaulted() {
        // The defect this module exists for: `reset HEAD~abc` reported
        // "HEAD is now at ... four" -- it moved a ref to a commit the caller
        // never named, and said it succeeded.
        let err = steps("HEAD~abc").expect_err("HEAD~abc must not resolve");
        let msg = err.internal_message();
        assert!(
            msg.contains("'abc' is not a number"),
            "the refusal must name the part it could not read, got: {}",
            msg
        );
    }

    #[test]
    fn mixed_forms_are_refused_rather_than_half_read() {
        assert!(steps("HEAD~2^").is_err());
        assert!(steps("HEAD~-1").is_err());
        assert!(steps("HEAD~1a").is_err());
    }

    #[test]
    fn a_caret_above_one_is_refused_because_git_reads_it_differently() {
        let err = steps("HEAD^2").expect_err("HEAD^2 must not silently mean HEAD~2");
        let msg = err.internal_message();
        assert!(
            msg.contains("parent number 2"),
            "the refusal must say what git means by it, got: {}",
            msg
        );
        assert!(
            msg.contains("HEAD~2"),
            "and must name the form that does what the caller probably meant, got: {}",
            msg
        );
    }

    #[test]
    fn head_alone_is_not_an_ancestor_form() {
        assert!(ancestor_suffix("HEAD").is_none());
        assert!(ancestor_suffix("HEADS").is_none());
        assert!(ancestor_suffix("main").is_none());
    }
}
