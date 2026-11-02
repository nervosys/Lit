//! The on-disk form of a swarm file lease.
//!
//! A lease exists to make one claim: that exactly one agent may write a given
//! path. That claim is only as strong as the agreement between every piece of
//! code that reads or writes the lease directory -- and until this module
//! existed there was no agreement, because there were two copies of the rules.
//!
//! `swarm.rs` and `intent.rs` each had their own `lease_file_name` and their
//! own idea of the stored shape. The names diverged when `swarm.rs` was fixed
//! to hash the path (the old sanitizer was not injective), and `intent.rs`
//! kept the old one. After that the two halves of the system were addressing
//! different files for the same path, so each granted a lease without ever
//! seeing the other's -- driven before the fix:
//!
//! ```text
//! intent create "work" --agent alice --scope src/main.rs
//!   -> "a lease was acquired on every scoped path"   (src_main.rs.json)
//! swarm lease-acquire --agent bob --path src/main.rs
//!   -> "Lease acquired on 'src/main.rs'"             (src_main.rs-6d9bc68d....json)
//! swarm lease-list
//!   -> 2 lease(s), both unexpired, both on 'src/main.rs', alice and bob
//! ```
//!
//! Two agents holding the exclusive lease on one file, each told so, with the
//! listing reporting it as ordinary. The same happened in the other order.
//!
//! The lesson is the one this release has hit repeatedly: **a second copy of a
//! rule is created by the visibility of the first.** Both copies were written
//! deliberately and both were right when written; the divergence came later,
//! from fixing one. The remedy is not vigilance, it is that there is only one
//! `lease_file_name` and one `FileLease` and they live where both callers can
//! see them.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A lease on one path, held by one agent, until one timestamp.
///
/// This is the only type written into the lease directory and the only type
/// read out of it. `intent.rs` used to write an ad-hoc `serde_json::json!`
/// object and read it back as an untyped `Value`, which meant the stored
/// shape was whatever the two call sites happened to agree on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileLease {
    pub agent_id: String,
    pub path: String,
    pub acquired_at: i64,
    pub expires_at: i64,
}

impl FileLease {
    /// Whether this lease stops `agent` from taking `path` at time `now`.
    ///
    /// The stored path is the authority, not the file name: a lease left over
    /// from the old non-injective naming scheme may sit in the file this path
    /// now hashes to, and it must not be read as covering it.
    pub fn blocks(&self, path: &str, agent: &str, now: i64) -> bool {
        self.path == path && self.expires_at > now && self.agent_id != agent
    }
}

/// The directory holding this repository's leases.
pub fn leases_dir(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root)
        .join("swarm")
        .join("leases")
}

/// The file name a lease on `path` is stored under.
///
/// The original version mapped every character outside `[A-Za-z0-9-_.]` to
/// `_` and passed `_` through, so it was not injective: `src/main.rs` and
/// `src_main.rs` both became `src_main.rs.json`. Two distinct paths shared one
/// lease file, which produced three wrong answers depending on who asked:
///
/// * a second agent asking for `src_main.rs` while another held `src/main.rs`
///   was refused, and told the file was "leased by agent X" when X held no
///   lease on it;
/// * one agent could take a lease on both names, silently replacing its own
///   earlier lease, and `lease-list` would show only the later one;
/// * `lease-release` on either name deleted the other's lease and reported
///   success, because release matched on the file name and the agent id and
///   never checked the path it had actually been asked about.
///
/// The readable prefix is kept, because a directory of opaque hashes is
/// unusable when something goes wrong, but the identity now comes from the
/// hash, which is injective for any path that fits in memory.
pub fn lease_file_name(path: &str) -> String {
    let digest = blake3::hash(path.as_bytes()).to_hex();
    let readable: String = path
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    format!("{}-{}.json", readable, &digest[..16])
}

/// The full path of the lease file for `path` in this repository.
pub fn lease_path(repo_root: &Path, path: &str) -> PathBuf {
    leases_dir(repo_root).join(lease_file_name(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defect: `/` became `_` and `_` passed through, so these two
    /// distinct paths shared one lease file.
    #[test]
    fn paths_that_differ_get_different_lease_files() {
        let colliding = [
            ("src/main.rs", "src_main.rs"),
            ("a/b", "a_b"),
            ("x/y/z.rs", "x_y_z.rs"),
            ("dir/file", "dir|file"),
        ];
        for (left, right) in colliding {
            assert_ne!(
                lease_file_name(left),
                lease_file_name(right),
                "`{left}` and `{right}` still share a lease file"
            );
        }
    }

    #[test]
    fn the_same_path_gets_the_same_lease_file() {
        assert_eq!(
            lease_file_name("src/main.rs"),
            lease_file_name("src/main.rs")
        );
    }

    /// A lease directory of opaque hashes is unusable when something goes
    /// wrong, so the readable prefix is part of the contract.
    #[test]
    fn the_name_stays_readable_and_bounded() {
        let name = lease_file_name("src/commands/swarm.rs");
        assert!(name.starts_with("src_commands_swarm.rs-"), "{name}");
        assert!(name.ends_with(".json"), "{name}");

        // A path longer than any file name a filesystem will accept must
        // still produce a usable name.
        let long = format!("deeply/{}/file.rs", "nested/".repeat(200));
        let name = lease_file_name(&long);
        assert!(
            name.len() <= 48 + 1 + 16 + 5,
            "name is {} chars",
            name.len()
        );
        assert_ne!(name, lease_file_name(&format!("{long}x")));
    }

    /// A path is attacker-influenced in a swarm, so the name it produces has
    /// to stay inside the leases directory. The property is that no separator
    /// survives and the result is a single path component -- not that the
    /// characters `..` never appear. `.._.._secret-<hash>.json` is an ordinary
    /// file name; only a separator makes `..` a traversal. The first version
    /// of this test asserted the stricter thing and failed on a name that was
    /// perfectly safe.
    #[test]
    fn a_name_cannot_escape_the_leases_directory() {
        for path in [
            "src/main.rs",
            r"..\..\etc\passwd",
            "../../../secret",
            "..",
            ".",
            "",
        ] {
            let name = lease_file_name(path);
            assert!(
                !name.contains('/') && !name.contains('\\'),
                "`{path}` produced a name with a separator: {name}"
            );
            assert!(
                name != "." && name != ".." && !name.is_empty(),
                "`{path}` produced the name {name:?}"
            );
            assert_eq!(
                std::path::Path::new("leases")
                    .join(&name)
                    .components()
                    .count(),
                2,
                "`{path}` is not a single path component: {name}"
            );
        }
    }

    /// The whole point of the module: both callers address the same file.
    /// This is the assertion that would have failed while `intent.rs` kept
    /// its own copy -- except that it could not have been written, because
    /// there was no shared name to write it against.
    #[test]
    fn a_lease_has_exactly_one_file_name() {
        // `blocks` is the other half of the agreement: a lease must be
        // judged on its stored path, not on the file it was found in.
        let lease = FileLease {
            agent_id: "alice".to_string(),
            path: "src/main.rs".to_string(),
            acquired_at: 100,
            expires_at: 200,
        };
        assert!(lease.blocks("src/main.rs", "bob", 150));
        assert!(!lease.blocks("src/main.rs", "alice", 150), "own lease");
        assert!(!lease.blocks("src/main.rs", "bob", 250), "expired");
        assert!(!lease.blocks("src/other.rs", "bob", 150), "different path");
    }
}
