use crate::core::find_repo_root;
use crate::errors::LitError;
use crate::response::CommandResponse;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AbsorbResponse {
    pub absorbed: Vec<AbsorbEntry>,
    pub unmatched: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AbsorbEntry {
    pub file: String,
    pub target_commit: String,
    pub target_message: String,
    pub hunks: usize,
}

impl CommandResponse for AbsorbResponse {
    fn command_name(&self) -> &'static str {
        "absorb"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        for entry in &self.absorbed {
            out.push_str(&format!(
                "  {} ({} hunk{}) -> {} ({})\n",
                entry.file,
                entry.hunks,
                if entry.hunks == 1 { "" } else { "s" },
                &entry.target_commit[..8.min(entry.target_commit.len())],
                entry.target_message,
            ));
        }
        if !self.unmatched.is_empty() {
            out.push_str("\n  Unmatched files (kept in working tree):\n");
            for f in &self.unmatched {
                out.push_str(&format!("    {}\n", f));
            }
        }
        out
    }
}

/// Refuse: `absorb` does not absorb anything.
///
/// The name, and the doc comment this replaces, described amending the commit
/// that last touched each modified file. The body did none of it. The two arms
/// of its `if dry_run` were byte-identical -- both pushed an `AbsorbEntry` onto
/// a vector -- and nothing in the function wrote a tree, a commit or a ref.
/// The non-dry-run path then reported "Absorbed N file(s)", so a caller was
/// told its uncommitted changes had been folded into named commits while they
/// sat untouched in the working tree. An agent that believes that is one step
/// from discarding them, which makes a cheerful no-op a data-loss path.
///
/// The dry run could not be kept as the honest half, because the targeting was
/// not real either: `let _tree_hash = &commit.tree;` discarded the tree
/// without reading it and the loop broke on its first iteration, so every file
/// was attributed to the newest commit in the walk rather than the one that
/// last touched it. "Would absorb a.txt into <HEAD>" was a guess presented as
/// a plan.
///
/// Refusing is the entire fix available here. Real absorb needs a diff of
/// adjacent trees to find the owning commit and a commit rewrite to fold the
/// hunks in; that is a feature, not a repair, and it should not be built
/// behind a function that already claims to have done it. This follows
/// `stack restack`, which reported every stacked branch as restacked without
/// touching one and was given the same treatment, for the reason recorded
/// there: a code path that reads as though it handles a case and handles it by
/// doing nothing is worse than its absence.
///
/// The walk is deleted rather than kept. It computed nothing a caller could
/// use, and leaving it would preserve the appearance of an implementation.
/// `base` and `dry_run` stay in the signature because the CLI and the MCP
/// server pass them, and the answer is the same either way.
pub fn execute(_base: Option<String>, _dry_run: bool) -> Result<AbsorbResponse, LitError> {
    let repo_root = find_repo_root()?;
    let modified = crate::commands::status::execute()?.modified;

    Err(LitError::not_implemented(format!(
        "`absorb` is not implemented: it amends nothing. It previously reported \
         \"Absorbed N file(s)\" without writing a tree, a commit or a ref, and named the \
         most recent commit as the target rather than the one that last touched the file. \
         {} file(s) are modified; commit or stash them instead.",
        modified.len()
    ))
    .with_details(crate::errors::ErrorDetails::paths(&repo_root, &modified)))
}
