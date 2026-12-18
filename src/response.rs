//! The types every command returns, and the JSON an agent reads.
//!
//! ## Why every struct here is `#[non_exhaustive]`
//!
//! These are output types: IronVCS constructs them, callers read them. Adding a
//! field is the ordinary way this file changes, and for a struct whose fields
//! are all public that breaks struct-literal construction in any other crate —
//! which strictly makes every new field a major version. 1.8.0 shipped exactly
//! that break, disclosed in the changelog, and the changelog said marking these
//! was the fix and belonged in a major. 2.0.0 is that major.
//!
//! `#[non_exhaustive]` does not restrict this crate, so nothing inside IronVCS
//! changes. What it does is make the restriction explicit at the boundary: an
//! external crate cannot build one of these with a literal, and so cannot be
//! broken by a field arriving later. Reading every field, matching with `..`,
//! and deserializing all still work, which is what these types are for.

use serde::{Deserialize, Serialize};

/// Output format for command responses
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Json,
    Human,
}

impl OutputFormat {
    /// Determine output format from CLI flags and environment
    pub fn resolve(json: bool, human: bool) -> Self {
        if human {
            return OutputFormat::Human;
        }
        if json {
            return OutputFormat::Json;
        }
        // Check environment variable
        match std::env::var("IRONVCS_OUTPUT").as_deref() {
            Ok("human") => OutputFormat::Human,
            _ => OutputFormat::Json, // Default: JSON (agent-first)
        }
    }
}

/// Warnings raised before any command ran.
///
/// Configuration is loaded once at process start, and its failures belong to
/// no single command -- there is no response to attach them to at the moment
/// they happen. They used to be discarded for exactly that reason, which left
/// a caller whose configuration file was unreadable, unparseable or ignored
/// with no way to find out: the same "stderr reaches no agent" problem one
/// step earlier, where even stderr was not used.
///
/// So they are held here and merged into whichever response the process does
/// emit, by [`CommandResponse::all_warnings`]. Set once, from `main`.
static STARTUP_WARNINGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Publish the warnings raised while starting up. Called once, from `main`.
///
/// A second call is ignored rather than panicking: losing a warning is bad,
/// but aborting a command the user asked for in order to complain about
/// bookkeeping is worse.
pub fn set_startup_warnings(warnings: Vec<String>) {
    let _ = STARTUP_WARNINGS.set(warnings);
}

/// The warnings raised while starting up, empty if none or if unset.
pub fn startup_warnings() -> &'static [String] {
    STARTUP_WARNINGS.get().map_or(&[], Vec::as_slice)
}

/// Startup warnings followed by a response's own.
///
/// Split out from [`CommandResponse::all_warnings`] so it can be tested: the
/// sink above is process-global and set once, so a test that filled it would
/// add warnings to every other response built in the same test binary.
fn merge_warnings(startup: &[String], own: Vec<String>) -> Vec<String> {
    if startup.is_empty() {
        // The common case, and it must stay allocation-identical to what it
        // was: an empty vector is what keeps the key out of the JSON.
        return own;
    }
    let mut all = startup.to_vec();
    all.extend(own);
    all
}

/// Unified response wrapper for all command output
#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommandOutput {
    pub status: &'static str,
    pub command: &'static str,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Before this field, a command that could not do part of what it was
    /// asked wrote the fact to **stderr** and returned a successful response.
    /// The callers of this tool are agents reading JSON, so those warnings
    /// went to nobody: `merge` left files on disk and said nothing; `commit`
    /// reported success with `agent.auto_sign` set and no signature on the
    /// commit; the server's audit recorder printed "the event above is not in
    /// the log" and carried on.
    ///
    /// Empty is the overwhelmingly common case and `skip_serializing_if`
    /// keeps it out of the JSON entirely, so a quiet command's output is
    /// byte-identical to what it was. `default` is the other half of that
    /// round trip -- without it the type would be writable and not readable,
    /// which is the `conflicts.json` defect fixed earlier in this release.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(flatten)]
    pub data: serde_json::Value,
}

/// Trait for command responses that can be rendered in multiple formats
pub trait CommandResponse: Serialize {
    /// The command name for the response envelope
    fn command_name(&self) -> &'static str;

    /// Render as human-readable text
    fn human_readable(&self) -> String;

    /// Conditions the caller has to know about that are not failures.
    ///
    /// Defaults to empty, so a response that has nothing to report says
    /// nothing. A response that does should override this and return what it
    /// would otherwise have written to stderr -- see `CommandOutput::warnings`
    /// for why stderr was the wrong channel.
    fn warnings(&self) -> Vec<String> {
        Vec::new()
    }

    /// Everything the caller has to be told: this response's own warnings,
    /// preceded by anything raised before the command ran.
    ///
    /// Startup warnings come first because they are about the conditions the
    /// command ran under, not its outcome.
    fn all_warnings(&self) -> Vec<String> {
        merge_warnings(startup_warnings(), self.warnings())
    }

    /// Render as JSON (default implementation via serde).
    ///
    /// Output is compact (single line, no extra whitespace) by default — this
    /// is the agent-first, token-efficient representation and is also valid
    /// JSONL. Use [`CommandResponse::to_json_output_pretty`] for human-readable
    /// indented JSON.
    fn to_json_output(&self) -> String {
        let data = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        let output = CommandOutput {
            status: "ok",
            command: self.command_name(),
            warnings: self.all_warnings(),
            data,
        };
        serde_json::to_string(&output).unwrap_or_default()
    }

    /// Render as indented, human-readable JSON (opt-in via `--pretty`).
    fn to_json_output_pretty(&self) -> String {
        let data = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        let output = CommandOutput {
            status: "ok",
            command: self.command_name(),
            warnings: self.all_warnings(),
            data,
        };
        serde_json::to_string_pretty(&output).unwrap_or_default()
    }
}

/// Render a response in the specified format
pub fn render<R: CommandResponse>(response: &R, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => response.to_json_output(),
        OutputFormat::Human => response.human_readable(),
    }
}

/// Render an error in the specified format
pub fn render_error(
    error: &crate::errors::LitError,
    command: &str,
    format: OutputFormat,
) -> String {
    match format {
        OutputFormat::Json => {
            let err_obj = crate::errors::error_envelope(error, command);
            serde_json::to_string(&err_obj).unwrap_or_default()
        }
        OutputFormat::Human => crate::errors::error_human(error),
    }
}

// â”€â”€â”€ Response types â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InitResponse {
    pub path: String,
    pub bare: bool,
}

impl CommandResponse for InitResponse {
    fn command_name(&self) -> &'static str {
        "init"
    }
    fn human_readable(&self) -> String {
        if self.bare {
            format!("Initialized empty bare IronVCS repository in {}", self.path)
        } else {
            format!("Initialized empty IronVCS repository in {}", self.path)
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AddResponse {
    pub files_added: usize,
}

impl CommandResponse for AddResponse {
    fn command_name(&self) -> &'static str {
        "add"
    }
    fn human_readable(&self) -> String {
        format!("Added {} file(s) to staging area", self.files_added)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommitResponse {
    pub hash: String,
    pub short_hash: String,
    pub tree: String,
    pub parent: Option<String>,
    pub author: String,
    pub message: String,
    pub timestamp: i64,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for CommitResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "commit"
    }
    fn human_readable(&self) -> String {
        format!("[{}] {}", self.short_hash, self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StatusResponse {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub staged: Vec<String>,
    /// Paths HEAD has that the index does not, so the next commit would
    /// remove them.
    ///
    /// There is no `rm`, so nothing a caller does takes a path out of the
    /// index. A non-empty list here therefore means something moved HEAD
    /// *forward* without updating the index -- and until this field existed,
    /// that state reported `clean: true` while the repository sat on a commit
    /// whose files were on neither the disk nor the index. The next commit
    /// then dropped them from history.
    ///
    /// Reachable with ordinary commands: `reset --hard <old>` followed by
    /// `reset --soft <new>`. It was also the state left by `merge`, `rebase`
    /// and `resolve --finish` before those were fixed, and the reason all
    /// three were silent rather than merely wrong.
    #[serde(default)]
    pub staged_deletions: Vec<String>,
    pub modified: Vec<String>,
    pub untracked: Vec<String>,
    pub clean: bool,
}

impl CommandResponse for StatusResponse {
    fn command_name(&self) -> &'static str {
        "status"
    }
    fn human_readable(&self) -> String {
        // ANSI color codes (matches git's palette)
        const GREEN: &str = "\x1b[32m";
        const ORANGE: &str = "\x1b[33m";
        const RED: &str = "\x1b[31m";
        const BOLD: &str = "\x1b[1m";
        const RESET: &str = "\x1b[0m";

        let mut out = String::new();
        if let Some(branch) = &self.branch {
            out.push_str(&format!("On branch {BOLD}{branch}{RESET}\n"));
        } else {
            out.push_str(&format!("{BOLD}HEAD detached{RESET}\n"));
        }

        if self.clean {
            out.push_str("nothing to commit, working tree clean\n");
            return out;
        }

        if !self.staged.is_empty() {
            out.push_str(&format!("\n{BOLD}Changes to be committed:{RESET}\n"));
            for f in &self.staged {
                out.push_str(&format!("{GREEN}  new file:   {f}{RESET}\n"));
            }
        }
        if !self.staged_deletions.is_empty() {
            out.push_str(&format!("\n{BOLD}Changes to be committed:{RESET}\n"));
            for f in &self.staged_deletions {
                out.push_str(&format!("{GREEN}  deleted:    {f}{RESET}\n"));
            }
        }
        if !self.modified.is_empty() {
            out.push_str(&format!("\n{BOLD}Changes not staged for commit:{RESET}\n"));
            for f in &self.modified {
                out.push_str(&format!("{ORANGE}  modified:   {f}{RESET}\n"));
            }
        }
        if !self.untracked.is_empty() {
            out.push_str(&format!("\n{BOLD}Untracked files:{RESET}\n"));
            for f in &self.untracked {
                out.push_str(&format!("{RED}  {f}{RESET}\n"));
            }
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommitEntry {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub timestamp: i64,
    pub message: String,
    pub is_head: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LogResponse {
    pub branch: Option<String>,
    pub commits: Vec<CommitEntry>,
    /// Whether the caller asked for one line per commit.
    ///
    /// `--oneline` was accepted by the CLI, passed through the MCP handler and
    /// then discarded inside `execute` as `_oneline`, so the flag changed
    /// nothing and the command reported success. The JSON form is unaffected
    /// -- it always carries the whole entry -- so this selects only the human
    /// format, which is what the flag was always about.
    #[serde(default)]
    pub oneline: bool,
    /// Why the history stops short, when it does.
    ///
    /// The walk ended in `Err(_) => break`, so an object it could not read
    /// truncated the log and the short list was returned as the history. A
    /// caller asking for history and getting three commits has no way to tell
    /// a three-commit repository from one whose fourth commit is unreadable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

impl CommandResponse for LogResponse {
    fn command_name(&self) -> &'static str {
        "log"
    }
    fn human_readable(&self) -> String {
        // A truncated history must say so in every form. "No commits yet" for
        // a repository whose first commit is merely unreadable is the same
        // false claim the JSON field exists to prevent.
        let note = match &self.truncated {
            Some(why) => format!("\nwarning: this history is incomplete -- {}\n", why),
            None => String::new(),
        };
        if self.commits.is_empty() {
            return if self.truncated.is_some() {
                format!("No commits could be read\n{}", note)
            } else {
                "No commits yet\n".to_string()
            };
        }
        if self.oneline {
            let mut out = String::new();
            for entry in &self.commits {
                out.push_str(&format!(
                    "{} {}\n",
                    entry.short_hash,
                    entry.message.lines().next().unwrap_or("")
                ));
            }
            out.push_str(&note);
            return out;
        }
        let mut out = String::new();
        for entry in &self.commits {
            out.push_str(&format!("commit {}\n", entry.hash));
            if entry.is_head {
                if let Some(branch) = &self.branch {
                    out.push_str(&format!("  (HEAD -> {})\n", branch));
                }
            }
            out.push_str(&format!("Author: {}\n", entry.author));
            if let Some(dt) = chrono::DateTime::<chrono::Utc>::from_timestamp(entry.timestamp, 0) {
                out.push_str(&format!(
                    "Date:   {}\n",
                    dt.format("%a %b %d %H:%M:%S %Y %z")
                ));
            }
            out.push('\n');
            for line in entry.message.lines() {
                out.push_str(&format!("    {}\n", line));
            }
            out.push('\n');
        }
        out.push_str(&note);
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BranchEntry {
    pub name: String,
    pub is_current: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum BranchResponse {
    #[serde(rename = "list")]
    List { branches: Vec<BranchEntry> },
    #[serde(rename = "create")]
    Create { name: String },
    #[serde(rename = "delete")]
    Delete { name: String },
}

impl CommandResponse for BranchResponse {
    fn command_name(&self) -> &'static str {
        "branch"
    }
    fn human_readable(&self) -> String {
        match self {
            BranchResponse::List { branches } => {
                if branches.is_empty() {
                    return "No branches yet\n".to_string();
                }
                let mut out = String::new();
                for b in branches {
                    let marker = if b.is_current { "* " } else { "  " };
                    out.push_str(&format!("{}{}\n", marker, b.name));
                }
                out
            }
            BranchResponse::Create { name } => format!("Created branch '{}'\n", name),
            BranchResponse::Delete { name } => format!("Deleted branch '{}'\n", name),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CheckoutResponse {
    pub target: String,
    pub is_new_branch: bool,
    pub is_detached: bool,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for CheckoutResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "checkout"
    }
    fn human_readable(&self) -> String {
        if self.is_new_branch {
            format!("Switched to a new branch '{}'\n", self.target)
        } else if self.is_detached {
            format!(
                "HEAD is now at {} (detached)\n",
                &self.target[..16.min(self.target.len())]
            )
        } else {
            format!("Switched to branch '{}'\n", self.target)
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "object_type")]
pub enum ShowResponse {
    #[serde(rename = "commit")]
    Commit {
        hash: String,
        author: String,
        timestamp: i64,
        message: String,
    },
    #[serde(rename = "tree")]
    Tree {
        hash: String,
        entries: Vec<TreeEntryInfo>,
    },
    #[serde(rename = "blob")]
    Blob {
        hash: String,
        size: usize,
        content: Option<String>,
        is_binary: bool,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TreeEntryInfo {
    pub mode: String,
    pub object_type: String,
    pub hash: String,
    pub name: String,
}

impl CommandResponse for ShowResponse {
    fn command_name(&self) -> &'static str {
        "show"
    }
    fn human_readable(&self) -> String {
        match self {
            ShowResponse::Commit {
                hash,
                author,
                timestamp,
                message,
            } => {
                let mut out = format!("commit {}\nAuthor: {}\n", hash, author);
                if let Some(dt) = chrono::DateTime::<chrono::Utc>::from_timestamp(*timestamp, 0) {
                    out.push_str(&format!(
                        "Date:   {}\n",
                        dt.format("%a %b %d %H:%M:%S %Y %z")
                    ));
                }
                out.push_str(&format!("\n{}\n", message));
                out
            }
            ShowResponse::Tree { hash, entries } => {
                let mut out = format!("tree {}\n\n", hash);
                for e in entries {
                    out.push_str(&format!(
                        "{} {} {}\t{}\n",
                        e.mode,
                        e.object_type,
                        &e.hash[..16.min(e.hash.len())],
                        e.name
                    ));
                }
                out
            }
            ShowResponse::Blob {
                hash,
                size,
                content,
                is_binary,
            } => {
                let mut out = format!("blob {}\n\n", hash);
                if *is_binary {
                    out.push_str(&format!("(binary content, {} bytes)\n", size));
                } else if let Some(text) = content {
                    out.push_str(text);
                    out.push('\n');
                }
                out
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RemoteEntry {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum RemoteResponse {
    #[serde(rename = "list")]
    List { remotes: Vec<RemoteEntry> },
    #[serde(rename = "add")]
    Add { name: String, url: String },
    #[serde(rename = "remove")]
    Remove { name: String },
}

impl CommandResponse for RemoteResponse {
    fn command_name(&self) -> &'static str {
        "remote"
    }
    fn human_readable(&self) -> String {
        match self {
            RemoteResponse::List { remotes } => {
                if remotes.is_empty() {
                    return "No remotes configured\n".to_string();
                }
                let mut out = String::new();
                for r in remotes {
                    out.push_str(&format!("{}\t{}\n", r.name, r.url));
                }
                out
            }
            RemoteResponse::Add { name, .. } => format!("Added remote '{}'\n", name),
            RemoteResponse::Remove { name } => format!("Removed remote '{}'\n", name),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ConfigEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum ConfigResponse {
    #[serde(rename = "show")]
    Show { entries: Vec<ConfigEntry> },
    #[serde(rename = "get")]
    Get { key: String, value: String },
    #[serde(rename = "set")]
    Set {
        key: String,
        value: String,
        /// The file that was written.
        ///
        /// A caller that sets a key needs to know where it landed: the same
        /// key can be written to this repository or to the user-global file,
        /// and "it worked" without naming the file leaves an agent unable to
        /// tell which one it just changed, or to undo it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
}

impl CommandResponse for ConfigResponse {
    fn command_name(&self) -> &'static str {
        "config"
    }
    fn human_readable(&self) -> String {
        match self {
            ConfigResponse::Show { entries } => {
                let mut out = String::from("IronVCS Configuration\n==================\n\n");
                for e in entries {
                    out.push_str(&format!("{} = {}\n", e.key, e.value));
                }
                out
            }
            ConfigResponse::Get { key, value } => format!("{} = {}\n", key, value),
            ConfigResponse::Set { key, value, file } => match file {
                Some(f) => format!("Set {} = {} in {}\n", key, value, f),
                None => format!("Set {} = {}\n", key, value),
            },
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MergeResponse {
    pub merged: bool,
    pub fast_forward: bool,
    pub commit_hash: Option<String>,
    pub message: String,
    pub has_conflicts: bool,
    pub file_results: Vec<FileMergeInfo>,
    pub strategy: String,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FileMergeInfo {
    pub path: String,
    pub status: String,
    pub conflict_count: usize,
}

impl CommandResponse for MergeResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "merge"
    }
    fn human_readable(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.message);
        out.push('\n');

        if !self.file_results.is_empty() {
            for f in &self.file_results {
                let icon = match f.status.as_str() {
                    "conflict" => "C",
                    "added" => "A",
                    "deleted" => "D",
                    "autoresolved" => "M",
                    _ => " ",
                };
                out.push_str(&format!("  {} {}\n", icon, f.path));
            }
        }

        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ResolveResponse {
    pub resolved_files: Vec<String>,
    pub remaining_conflicts: usize,
    pub merge_complete: bool,
    pub message: String,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for ResolveResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "resolve"
    }
    fn human_readable(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.message);
        out.push('\n');

        for f in &self.resolved_files {
            out.push_str(&format!("  Resolved: {}\n", f));
        }

        if self.remaining_conflicts > 0 {
            out.push_str(&format!(
                "  {} conflict(s) remaining\n",
                self.remaining_conflicts
            ));
        }

        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PushResponse {
    pub remote: String,
    pub branch: String,
    pub objects_transferred: usize,
    pub updated: bool,
    pub message: String,
}

impl CommandResponse for PushResponse {
    fn command_name(&self) -> &'static str {
        "push"
    }
    fn human_readable(&self) -> String {
        format!("{}\n", self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PullResponse {
    pub remote: String,
    pub branch: String,
    pub objects_fetched: usize,
    pub fast_forward: bool,
    pub has_conflicts: bool,
    pub merge_message: String,
    pub message: String,
}

impl CommandResponse for PullResponse {
    fn command_name(&self) -> &'static str {
        "pull"
    }
    fn human_readable(&self) -> String {
        format!("{}\n", self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CloneResponse {
    pub url: String,
    pub directory: String,
    pub branches_cloned: Vec<String>,
    pub objects_transferred: usize,
    /// The branch `HEAD` was left on, and the commit it resolves to.
    ///
    /// Both are `None` when the remote's default branch was not among the
    /// branches it offered, which leaves the clone with no checkout -- so a
    /// caller recording what it cloned can tell that case from a successful
    /// one instead of reading `.lit/HEAD` itself.
    pub head_branch: Option<String>,
    pub head_commit: Option<String>,
    pub message: String,
}

impl CommandResponse for CloneResponse {
    fn command_name(&self) -> &'static str {
        "clone"
    }
    fn human_readable(&self) -> String {
        format!("{}\n", self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FetchResponse {
    pub remote: String,
    pub branches_updated: Vec<String>,
    pub objects_transferred: usize,
    pub message: String,
}

impl CommandResponse for FetchResponse {
    fn command_name(&self) -> &'static str {
        "fetch"
    }
    fn human_readable(&self) -> String {
        format!("{}\n", self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DiffResponse {
    pub files: Vec<crate::core::diff::FileDiff>,
    pub stats: Vec<crate::core::diff::DiffStat>,
    pub stat_only: bool,
    pub word_diff: bool,
    pub files_changed: usize,
    pub total_additions: usize,
    pub total_deletions: usize,
}

impl CommandResponse for DiffResponse {
    fn command_name(&self) -> &'static str {
        "diff"
    }
    fn human_readable(&self) -> String {
        use crate::core::diff::{annotate_hunk_word_diff, DiffLineKind, FileStatus};

        if self.files.is_empty() {
            return String::new(); // No output for no changes (like git)
        }

        let mut out = String::new();

        if self.stat_only {
            // --stat mode: compact summary
            for stat in &self.stats {
                let changes = stat.additions + stat.deletions;
                let bar: String = std::iter::repeat_n('+', stat.additions.min(40))
                    .chain(std::iter::repeat_n('-', stat.deletions.min(40)))
                    .collect();
                out.push_str(&format!(" {:<40} | {:>4} {}\n", stat.path, changes, bar));
            }
            out.push_str(&format!(
                " {} file(s) changed, {} insertions(+), {} deletions(-)\n",
                self.files_changed, self.total_additions, self.total_deletions
            ));
            return out;
        }

        for file in &self.files {
            let header = match file.status {
                FileStatus::Added => format!("--- /dev/null\n+++ b/{}\n", file.path),
                FileStatus::Deleted => format!("--- a/{}\n+++ /dev/null\n", file.path),
                FileStatus::Modified => {
                    format!("--- a/{}\n+++ b/{}\n", file.path, file.path)
                }
            };
            out.push_str(&header);

            if let Some(model) = &file.model {
                let mut label = String::from("Model");
                match (model.format.as_deref(), model.chunking) {
                    (Some(fmt), Some(mode)) => {
                        let mode_name = match mode {
                            crate::storage::model::ChunkingMode::Fixed => "fixed",
                            crate::storage::model::ChunkingMode::FastCdc => "fastcdc",
                        };
                        label.push_str(&format!(" ({}, {})", fmt, mode_name));
                    }
                    (Some(fmt), None) => label.push_str(&format!(" ({})", fmt)),
                    (None, Some(mode)) => {
                        let mode_name = match mode {
                            crate::storage::model::ChunkingMode::Fixed => "fixed",
                            crate::storage::model::ChunkingMode::FastCdc => "fastcdc",
                        };
                        label.push_str(&format!(" ({})", mode_name));
                    }
                    (None, None) => {}
                }
                out.push_str(&format!(
                    "{}: {} -> {} bytes, {} changed chunk(s) ({} reused, +{}/-{})\n",
                    label,
                    model.old_size.unwrap_or(0),
                    model.new_size.unwrap_or(0),
                    model.changed_chunks,
                    model.reused_chunks,
                    model.added_chunks,
                    model.removed_chunks
                ));
                if model.old_tensor_count.is_some() || model.new_tensor_count.is_some() {
                    let old_t = model.old_tensor_count.unwrap_or(0);
                    let new_t = model.new_tensor_count.unwrap_or(0);
                    if old_t != new_t {
                        out.push_str(&format!("  tensors: {} -> {}\n", old_t, new_t));
                    }
                }
                for mc in model.metadata_changes.iter().take(10) {
                    match mc.status {
                        FileStatus::Added => out.push_str(&format!(
                            "  meta + {}: {}\n",
                            mc.key,
                            mc.new_value.as_deref().unwrap_or("")
                        )),
                        FileStatus::Deleted => out.push_str(&format!(
                            "  meta - {}: {}\n",
                            mc.key,
                            mc.old_value.as_deref().unwrap_or("")
                        )),
                        FileStatus::Modified => out.push_str(&format!(
                            "  meta ~ {}: {} -> {}\n",
                            mc.key,
                            mc.old_value.as_deref().unwrap_or(""),
                            mc.new_value.as_deref().unwrap_or("")
                        )),
                    }
                }
                if model.metadata_changes.len() > 10 {
                    out.push_str(&format!(
                        "  ... and {} more metadata change(s)\n",
                        model.metadata_changes.len() - 10
                    ));
                }
                for tc in model.tensor_changes.iter().take(10) {
                    match tc.status {
                        FileStatus::Added => out.push_str(&format!(
                            "  tensor + {}: {} {:?}\n",
                            tc.name,
                            tc.new_dtype.as_deref().unwrap_or("?"),
                            tc.new_shape.as_deref().unwrap_or(&[])
                        )),
                        FileStatus::Deleted => out.push_str(&format!(
                            "  tensor - {}: {} {:?}\n",
                            tc.name,
                            tc.old_dtype.as_deref().unwrap_or("?"),
                            tc.old_shape.as_deref().unwrap_or(&[])
                        )),
                        FileStatus::Modified => out.push_str(&format!(
                            "  tensor ~ {}: {} {:?} -> {} {:?}\n",
                            tc.name,
                            tc.old_dtype.as_deref().unwrap_or("?"),
                            tc.old_shape.as_deref().unwrap_or(&[]),
                            tc.new_dtype.as_deref().unwrap_or("?"),
                            tc.new_shape.as_deref().unwrap_or(&[])
                        )),
                    }
                }
                if model.tensor_changes.len() > 10 {
                    out.push_str(&format!(
                        "  ... and {} more tensor change(s)\n",
                        model.tensor_changes.len() - 10
                    ));
                }
                continue;
            }
            if file.is_binary {
                out.push_str("Binary files differ\n");
                continue;
            }

            for hunk in &file.hunks {
                out.push_str(&format!(
                    "@@ -{},{} +{},{} @@\n",
                    hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
                ));
                if self.word_diff {
                    let annotated = annotate_hunk_word_diff(hunk);
                    for (line, word_segs) in &annotated {
                        if let Some(segs) = word_segs {
                            let prefix = match line.kind {
                                DiffLineKind::Add => '+',
                                DiffLineKind::Remove => '-',
                                _ => ' ',
                            };
                            out.push(prefix);
                            for seg in segs {
                                match seg.kind {
                                    DiffLineKind::Remove => {
                                        out.push_str(&format!("[-{}-]", seg.text));
                                    }
                                    DiffLineKind::Add => {
                                        out.push_str(&format!("{{+{}+}}", seg.text));
                                    }
                                    DiffLineKind::Context => {
                                        out.push_str(&seg.text);
                                    }
                                }
                            }
                            out.push('\n');
                        } else {
                            let prefix = match line.kind {
                                DiffLineKind::Context => ' ',
                                DiffLineKind::Add => '+',
                                DiffLineKind::Remove => '-',
                            };
                            out.push_str(&format!("{}{}\n", prefix, line.content));
                        }
                    }
                } else {
                    for line in &hunk.lines {
                        let prefix = match line.kind {
                            DiffLineKind::Context => ' ',
                            DiffLineKind::Add => '+',
                            DiffLineKind::Remove => '-',
                        };
                        out.push_str(&format!("{}{}\n", prefix, line.content));
                    }
                }
            }
        }

        // Summary line
        out.push_str(&format!(
            "\n{} file(s) changed, {} insertions(+), {} deletions(-)\n",
            self.files_changed, self.total_additions, self.total_deletions
        ));

        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum TagResponse {
    #[serde(rename = "create")]
    Create {
        name: String,
        hash: String,
        annotated: bool,
        signed: bool,
        message: String,
    },
    #[serde(rename = "list")]
    List { tags: Vec<String> },
    #[serde(rename = "delete")]
    Delete { name: String, message: String },
    #[serde(rename = "verify")]
    Verify {
        name: String,
        valid: bool,
        algorithm: String,
        message: String,
    },
}

impl CommandResponse for TagResponse {
    fn command_name(&self) -> &'static str {
        "tag"
    }
    fn human_readable(&self) -> String {
        match self {
            TagResponse::Create { message, .. } => format!("{}\n", message),
            TagResponse::List { tags } => {
                if tags.is_empty() {
                    return String::new();
                }
                tags.iter().map(|t| format!("{}\n", t)).collect()
            }
            TagResponse::Delete { message, .. } => format!("{}\n", message),
            TagResponse::Verify { message, .. } => format!("{}\n", message),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MigrateLayoutResponse {
    /// The repository root, or the home directory for `--user`.
    pub path: String,
    /// The metadata directory name before this ran.
    pub from: String,
    /// The metadata directory name after.
    pub to: String,
    /// Whether anything was actually renamed. False for a dry run and for a
    /// repository that already uses the current layout.
    pub migrated: bool,
    pub dry_run: bool,
    pub message: String,
}

impl CommandResponse for MigrateLayoutResponse {
    fn command_name(&self) -> &'static str {
        "migrate-layout"
    }
    fn human_readable(&self) -> String {
        format!(
            "{}
",
            self.message
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MigrateEncryptionResponse {
    /// Whether the identity's private key was encrypted by this migration.
    pub identity_encrypted: bool,
    pub objects_encrypted: usize,
    pub objects_unpacked: usize,
    pub refs_encrypted: usize,
    pub index_encrypted: bool,
    pub packs_expanded: usize,
    pub already_encrypted: usize,
    pub message: String,
}

impl CommandResponse for MigrateEncryptionResponse {
    fn command_name(&self) -> &'static str {
        "migrate-encryption"
    }
    fn human_readable(&self) -> String {
        format!("{}\n", self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RotateKeyResponse {
    pub objects_rotated: usize,
    pub refs_rotated: usize,
}

impl CommandResponse for RotateKeyResponse {
    fn command_name(&self) -> &'static str {
        "rotate-key"
    }
    fn human_readable(&self) -> String {
        format!(
            "Passphrase rotation complete!\n  {} objects re-encrypted\n  {} refs re-encrypted\n  Old passphrase is no longer valid.\n",
            self.objects_rotated, self.refs_rotated
        )
    }
}

// ============================================================================
// Phase 1.5-1.8 Response Types
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StashEntryInfo {
    pub index: usize,
    pub message: String,
    pub branch: Option<String>,
    pub timestamp: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum StashResponse {
    #[serde(rename = "push")]
    Push {
        index: usize,
        message: String,
        /// Handed to `CommandOutput::warnings`, which is where it appears
        /// on the wire. Only `push` can report one: it is the variant that
        /// moves the working tree.
        #[serde(skip)]
        warnings: Vec<String>,
    },
    #[serde(rename = "pop")]
    Pop { index: usize, message: String },
    #[serde(rename = "apply")]
    Apply { index: usize, message: String },
    #[serde(rename = "list")]
    List { entries: Vec<StashEntryInfo> },
    #[serde(rename = "drop")]
    Drop { index: usize, message: String },
}

impl CommandResponse for StashResponse {
    fn warnings(&self) -> Vec<String> {
        match self {
            StashResponse::Push { warnings, .. } => warnings.clone(),
            _ => Vec::new(),
        }
    }
    fn command_name(&self) -> &'static str {
        "stash"
    }
    fn human_readable(&self) -> String {
        match self {
            StashResponse::Push { index, message, .. } => {
                format!(
                    "Saved working directory to stash@{{{}}}: {}",
                    index, message
                )
            }
            StashResponse::Pop { index, message } => {
                format!("Applied and dropped stash@{{{}}}: {}", index, message)
            }
            StashResponse::Apply { index, message } => {
                format!("Applied stash@{{{}}}: {}", index, message)
            }
            StashResponse::List { entries } => {
                if entries.is_empty() {
                    "No stash entries".to_string()
                } else {
                    entries
                        .iter()
                        .map(|e| format!("stash@{{{}}}: {}", e.index, e.message))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            StashResponse::Drop { index, message } => {
                format!("Dropped stash@{{{}}}: {}", index, message)
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ResetResponse {
    pub target: String,
    pub mode: String,
    pub message: String,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for ResetResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "reset"
    }
    fn human_readable(&self) -> String {
        // `message` already begins "HEAD is now at <target> ...", so
        // prefixing a second copy printed the sentence twice.
        format!("{} ({})", self.message, self.mode)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RevertResponse {
    pub reverted_commit: String,
    pub new_commit: String,
    pub files_changed: usize,
    pub message: String,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for RevertResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "revert"
    }
    fn human_readable(&self) -> String {
        format!(
            "Reverted {}\nNew commit: {}\n{} file(s) changed\n{}",
            self.reverted_commit, self.new_commit, self.files_changed, self.message
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CherryPickResponse {
    pub source_commit: String,
    pub new_commit: String,
    pub files_changed: usize,
    pub message: String,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for CherryPickResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "cherry-pick"
    }
    fn human_readable(&self) -> String {
        format!(
            "Cherry-picked {}\nNew commit: {}\n{} file(s) changed\n{}",
            self.source_commit, self.new_commit, self.files_changed, self.message
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RebaseResponse {
    pub rebased_commits: usize,
    pub onto: String,
    pub branch: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo: Option<serde_json::Value>,
    /// True when the rebase paused because a replayed commit conflicted with
    /// the new base and awaits `resolve` / `add` + `rebase --continue` (or `--abort`).
    #[serde(default)]
    pub has_conflicts: bool,
    /// Conflicting paths when `has_conflicts` is true.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<FileMergeInfo>,
    /// Short hash of the commit where the rebase paused on conflicts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_commit: Option<String>,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for RebaseResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "rebase"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if self.has_conflicts {
            for c in &self.conflicts {
                let icon = match c.status.as_str() {
                    "conflict" => "C",
                    "added" => "A",
                    "deleted" => "D",
                    "autoresolved" => "M",
                    _ => " ",
                };
                out.push_str(&format!("  {} {}\n", icon, c.path));
            }
        } else if self.rebased_commits > 0 {
            out.push_str(&format!(
                "Rebased {} commit(s) onto {}\n",
                self.rebased_commits, self.onto
            ));
        }
        if let Some(ref todo) = self.todo {
            out.push_str(&format!(
                "Todo: {}\n",
                serde_json::to_string_pretty(todo).unwrap_or_default()
            ));
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BlameLineInfo {
    pub line_number: usize,
    pub content: String,
    pub commit_hash: String,
    pub author: String,
    pub timestamp: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BlameResponse {
    pub file: String,
    pub lines: Vec<BlameLineInfo>,
    /// Why the blame walk stopped short, when an ancestor commit could not be
    /// read. Absent when the history was walked completely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

impl CommandResponse for BlameResponse {
    fn command_name(&self) -> &'static str {
        "blame"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("Blame for {}:\n", self.file);
        for line in &self.lines {
            out.push_str(&format!(
                "{} ({} {}) {}\n",
                &line.commit_hash[..8.min(line.commit_hash.len())],
                line.author,
                line.line_number,
                line.content
            ));
        }
        if let Some(ref why) = self.truncated {
            out.push_str(&format!("\nwarning: this blame is incomplete -- {}\n", why));
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BisectResponse {
    pub action: String,
    pub current: Option<String>,
    pub remaining: usize,
    pub steps: usize,
    pub message: String,
}

impl CommandResponse for BisectResponse {
    fn command_name(&self) -> &'static str {
        "bisect"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref commit) = self.current {
            out.push_str(&format!("Current: {}\n", commit));
        }
        if self.remaining > 0 {
            out.push_str(&format!("~{} steps remaining\n", self.steps));
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReflogEntry {
    pub index: usize,
    pub old_hash: String,
    pub new_hash: String,
    pub action: String,
    pub message: String,
    pub timestamp: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReflogResponse {
    pub ref_name: String,
    pub entries: Vec<ReflogEntry>,
}

impl CommandResponse for ReflogResponse {
    fn command_name(&self) -> &'static str {
        "reflog"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("Reflog for {}:\n", self.ref_name);
        for entry in &self.entries {
            out.push_str(&format!(
                "{}@{{{}}} {} -> {} {}: {}\n",
                self.ref_name,
                entry.index,
                &entry.old_hash[..8.min(entry.old_hash.len())],
                &entry.new_hash[..8.min(entry.new_hash.len())],
                entry.action,
                entry.message
            ));
        }
        out
    }
}

// ============================================================================
// Phase 2 Response Types
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BatchOperationResult {
    pub index: usize,
    pub command: String,
    pub status: String,
    pub result: Option<serde_json::Value>,
    /// The sanitized message, as every other caller-facing path renders it.
    ///
    /// This used to hold `internal_message()` -- the authored text that
    /// `user_message` exists to withhold -- so `batch` was the one path that
    /// returned absolute paths to its caller. Driven: a read-denied file gave
    /// `"Failed to read file E:\\...\\locked.txt: Access is denied."`.
    pub error: Option<String>,
    /// The full sanitized error object: `{code, message, suggestions,
    /// details?}`, the same shape every other path sends.
    ///
    /// Without this, sanitizing `error` above would have cost the caller the
    /// information it needed rather than relocating it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_detail: Option<serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BatchResponse {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub atomic: bool,
    pub dry_run: bool,
    pub results: Vec<BatchOperationResult>,
}

impl CommandResponse for BatchResponse {
    fn command_name(&self) -> &'static str {
        "batch"
    }
    fn human_readable(&self) -> String {
        format!(
            "Batch complete: {}/{} succeeded, {} failed{}{}",
            self.succeeded,
            self.total,
            self.failed,
            if self.atomic { " (atomic)" } else { "" },
            if self.dry_run { " (dry-run)" } else { "" },
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TransactionResponse {
    pub action: String,
    pub tx_id: Option<String>,
    pub message: String,
    /// How many write-ahead log entries the rollback actually replayed.
    ///
    /// This exists because the field was missing and the message was wrong.
    /// `tx rollback` returned "Transaction rolled back" whether it restored a
    /// hundred paths or none, and because nothing in the tool records a WAL
    /// entry, the honest answer is always none -- so the one command whose
    /// purpose is to undo work reported success for undoing nothing. A caller
    /// cannot tell those two cases apart from prose, so it is a count, and it
    /// is zero when there was nothing to restore.
    ///
    /// `None` for actions where replay does not apply (`begin`, `commit`).
    pub restored: Option<usize>,
}

impl CommandResponse for TransactionResponse {
    fn command_name(&self) -> &'static str {
        "transaction"
    }
    fn human_readable(&self) -> String {
        if let Some(ref id) = self.tx_id {
            format!(
                "Transaction {}: {} [{}]",
                self.action,
                self.message,
                &id[..8.min(id.len())]
            )
        } else {
            format!("Transaction {}: {}", self.action, self.message)
        }
    }
}

#[cfg(test)]
mod transaction_response_tests {
    use super::*;

    /// A rollback that restored nothing must not read like one that worked.
    ///
    /// The text is the point of this test: a caller deciding whether its
    /// working tree is back to a known state reads this line, and "Transaction
    /// rolled back" told it yes when the answer was no.
    #[test]
    fn a_rollback_that_restored_nothing_says_so() {
        let r = TransactionResponse {
            action: "rollback".to_string(),
            tx_id: Some("0123456789abcdef".to_string()),
            message: "Transaction marker cleared. No changes were recorded under it, so \
                      nothing was restored and the working tree is unchanged."
                .to_string(),
            restored: Some(0),
        };
        assert_eq!(r.restored, Some(0));
        let line = r.human_readable();
        assert!(
            line.contains("nothing was restored"),
            "the human line has to carry the same caveat as the JSON: {}",
            line
        );
        assert!(
            !line.contains("rolled back"),
            "'rolled back' is the claim that was false: {}",
            line
        );
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SnapshotResponse {
    pub hash: String,
    pub short_hash: String,
    pub tree: String,
    pub parent: Option<String>,
    pub author: String,
    pub message: String,
    pub timestamp: i64,
    pub files_added: usize,
}

impl CommandResponse for SnapshotResponse {
    fn command_name(&self) -> &'static str {
        "snapshot"
    }
    fn human_readable(&self) -> String {
        format!(
            "[{}] Snapshot: {}\n  {} file(s) captured\n  Author: {}",
            self.short_hash, self.message, self.files_added, self.author,
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SearchMatch {
    pub file: String,
    pub line_number: usize,
    pub content: String,
    pub commit: Option<String>,
    pub match_type: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SearchResponse {
    pub query: String,
    pub match_type: String,
    pub matches: Vec<SearchMatch>,
    pub total: usize,
    /// Why a history search stopped short, when a commit object could not be
    /// read. Absent when the search completed cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

impl CommandResponse for SearchResponse {
    fn command_name(&self) -> &'static str {
        "search"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("Search '{}': {} result(s)\n", self.query, self.total);
        for m in &self.matches {
            match m.match_type.as_str() {
                "content" => {
                    out.push_str(&format!(
                        "  {}:{}: {}\n",
                        m.file,
                        m.line_number,
                        m.content.trim()
                    ));
                }
                "message" => {
                    out.push_str(&format!(
                        "  commit {}: {}\n",
                        m.commit.as_deref().unwrap_or("?"),
                        m.content.trim()
                    ));
                }
                _ => {
                    out.push_str(&format!("  {}\n", m.content.trim()));
                }
            }
        }
        if let Some(ref why) = self.truncated {
            out.push_str(&format!(
                "\nwarning: these search results are incomplete -- {}\n",
                why
            ));
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WatchEvent {
    pub event_type: String,
    pub path: String,
    pub timestamp: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WatchResponse {
    pub events_emitted: usize,
    pub message: String,
}

impl CommandResponse for WatchResponse {
    fn command_name(&self) -> &'static str {
        "watch"
    }
    fn human_readable(&self) -> String {
        self.message.clone()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct VerifyResult {
    pub check: String,
    pub status: String,
    pub details: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct VerifyResponse {
    pub valid: bool,
    pub checks: Vec<VerifyResult>,
    pub objects_checked: usize,
    pub refs_checked: usize,
    pub message: String,
}

impl CommandResponse for VerifyResponse {
    fn command_name(&self) -> &'static str {
        "verify"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        for check in &self.checks {
            let icon = if check.status == "ok" { "+" } else { "!" };
            out.push_str(&format!("  [{}] {}", icon, check.check));
            if let Some(ref details) = check.details {
                out.push_str(&format!(": {}", details));
            }
            out.push('\n');
        }
        out.push_str(&format!(
            "  {} objects, {} refs checked\n",
            self.objects_checked, self.refs_checked
        ));
        out
    }
}

// ============================================================================
// Phase 3 Response Types
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ServerAdminResponse {
    /// The administrative action performed, e.g. "user-add".
    pub action: String,
    pub message: String,
    /// Account listing, present for the list action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub users: Option<serde_json::Value>,
}

impl CommandResponse for ServerAdminResponse {
    fn command_name(&self) -> &'static str {
        "server"
    }
    fn human_readable(&self) -> String {
        match &self.users {
            None => self.message.clone(),
            Some(users) => {
                let mut out = String::new();
                if let Some(rows) = users.as_array() {
                    out.push_str(&format!(
                        "{:<20} {:<12} {:<8} {}
",
                        "USERNAME", "ROLE", "STATUS", "LAST LOGIN"
                    ));
                    for row in rows {
                        let get = |k: &str| {
                            row.get(k)
                                .and_then(|v| v.as_str())
                                .unwrap_or("-")
                                .to_string()
                        };
                        let status = if row.get("disabled").and_then(|v| v.as_bool()) == Some(true)
                        {
                            "disabled"
                        } else if row.get("locked").and_then(|v| v.as_bool()) == Some(true) {
                            "locked"
                        } else {
                            "active"
                        };
                        out.push_str(&format!(
                            "{:<20} {:<12} {:<8} {}
",
                            get("username"),
                            get("role"),
                            status,
                            get("last_login")
                        ));
                    }
                }
                out.push_str(&self.message);
                out
            }
        }
    }
}

/// Response for `ironvcs server token` administration commands.
#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ServerTokenResponse {
    /// Action performed: `token-create`, `token-list`, or `token-revoke`.
    pub action: String,
    pub message: String,
    /// Plaintext bearer secret (`ivcs_tok_...`), returned ONCE on creation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Single token summary (`token-create`, `token-revoke`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<serde_json::Value>,
    /// Token listing (`token-list`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<serde_json::Value>,
}

impl CommandResponse for ServerTokenResponse {
    fn command_name(&self) -> &'static str {
        "server"
    }
    fn human_readable(&self) -> String {
        if let Some(ref secret) = self.token {
            return format!(
                "{}\nToken (shown once — save it now):\n  {}\n",
                self.message, secret
            );
        }
        if let Some(ref tokens) = self.tokens {
            let mut out = String::new();
            if let Some(rows) = tokens.as_array() {
                if rows.is_empty() {
                    return self.message.clone();
                }
                out.push_str(&format!(
                    "{:<22} {:<18} {:<14} {:<12} {:<8} {}\n",
                    "ID", "LABEL", "OWNER", "ROLE", "STATUS", "EXPIRES"
                ));
                for row in rows {
                    let get = |k: &str| {
                        row.get(k)
                            .and_then(|v| v.as_str())
                            .unwrap_or("-")
                            .to_string()
                    };
                    let status = if row
                        .get("revoked")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        "revoked"
                    } else {
                        "active"
                    };
                    let expires = row
                        .get("expires_at")
                        .and_then(|v| v.as_str())
                        .unwrap_or("never");
                    out.push_str(&format!(
                        "{:<22} {:<18} {:<14} {:<12} {:<8} {}\n",
                        get("id"),
                        get("label"),
                        get("owner"),
                        get("role"),
                        status,
                        expires,
                    ));
                }
            }
            return out.trim_end_matches('\n').to_string();
        }
        self.message.clone()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ServeResponse {
    pub message: String,
}

impl CommandResponse for ServeResponse {
    fn command_name(&self) -> &'static str {
        "serve"
    }
    fn human_readable(&self) -> String {
        self.message.clone()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct McpServeResponse {
    pub transport: String,
    pub message: String,
}

impl CommandResponse for McpServeResponse {
    fn command_name(&self) -> &'static str {
        "mcp-serve"
    }
    fn human_readable(&self) -> String {
        format!("[{}] {}", self.transport, self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SwarmResponse {
    pub action: String,
    pub agent_id: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for SwarmResponse {
    fn command_name(&self) -> &'static str {
        "swarm"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("Swarm {}: {}\n", self.action, self.message);
        if let Some(ref details) = self.details {
            out.push_str(&serde_json::to_string_pretty(details).unwrap_or_default());
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OntologyResponse {
    pub ontology: serde_json::Value,
}

impl CommandResponse for OntologyResponse {
    fn command_name(&self) -> &'static str {
        "ontology"
    }
    fn human_readable(&self) -> String {
        serde_json::to_string_pretty(&self.ontology).unwrap_or_else(|_| "{}".to_string())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SchemaResponse {
    pub schema: serde_json::Value,
}

impl CommandResponse for SchemaResponse {
    fn command_name(&self) -> &'static str {
        "schema"
    }
    fn human_readable(&self) -> String {
        serde_json::to_string_pretty(&self.schema).unwrap_or_else(|_| "{}".to_string())
    }
}

// ============================================================================
// Phase 4 Response Types (Git Interop)
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ImportGitResponse {
    pub source: String,
    pub objects_imported: u64,
    pub refs_imported: u64,
    pub hash_mapping_count: usize,
    pub message: String,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for ImportGitResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "import-git"
    }
    fn human_readable(&self) -> String {
        format!(
            "{}\n  Objects imported: {}\n  Refs imported: {}\n  Hash mappings: {}",
            self.message, self.objects_imported, self.refs_imported, self.hash_mapping_count
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ExportGitResponse {
    pub destination: String,
    pub objects_exported: u64,
    pub refs_exported: u64,
    pub message: String,
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl CommandResponse for ExportGitResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "export-git"
    }
    fn human_readable(&self) -> String {
        format!(
            "{}\n  Objects exported: {}\n  Refs exported: {}",
            self.message, self.objects_exported, self.refs_exported
        )
    }
}

// ============================================================================
// Phase 5 Response Types (Performance)
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GcResponse {
    pub objects_packed: u64,
    pub packs_created: u64,
    #[serde(default)]
    pub packs_retired: u64,
    pub loose_removed: u64,
    pub bytes_saved: u64,
    pub message: String,
}

impl CommandResponse for GcResponse {
    fn command_name(&self) -> &'static str {
        "gc"
    }
    fn human_readable(&self) -> String {
        let mut out = format!(
            "{}\n  Objects packed: {}\n  Packs created: {}\n  Loose removed: {}\n  Bytes saved: {}",
            self.message,
            self.objects_packed,
            self.packs_created,
            self.loose_removed,
            self.bytes_saved
        );
        if self.packs_retired > 0 {
            out.push_str(&format!("\n  Packs retired: {}", self.packs_retired));
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LfsTrackResponse {
    pub patterns: Vec<String>,
    pub message: String,
}

impl CommandResponse for LfsTrackResponse {
    fn command_name(&self) -> &'static str {
        "lfs-track"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n  Tracked patterns:\n", self.message);
        for pat in &self.patterns {
            out.push_str(&format!("    {}\n", pat));
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LfsMigrateResponse {
    pub files_migrated: u64,
    pub bytes_saved: u64,
    pub message: String,
}

impl CommandResponse for LfsMigrateResponse {
    fn command_name(&self) -> &'static str {
        "lfs-migrate"
    }
    fn human_readable(&self) -> String {
        format!(
            "{}\n  Files migrated: {}\n  Bytes saved: {}",
            self.message, self.files_migrated, self.bytes_saved
        )
    }
}

// ============================================================================
// Sandbox Response
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SandboxResponse {
    pub action: String,
    pub name: String,
    pub path: String,
    pub message: String,
    pub output: Option<String>,
    pub exit_code: Option<i32>,
    /// Confinement controls this host actually enforced for a `run`.
    ///
    /// Reported rather than promised. What a host can enforce differs between
    /// Linux, Windows and macOS, and on Linux between a privileged and an
    /// unprivileged user — an unprivileged Linux user typically has no writable
    /// cgroup v2 hierarchy and so gets no memory or process-count cap. A caller
    /// that needs to know what it got has to be told, not reassured.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls_enforced: Vec<String>,
    /// Controls that were asked for and not enforced, with the reason.
    ///
    /// Only ever non-empty for a best-effort run. A strict run refuses instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls_unenforced: Vec<String>,
}

impl CommandResponse for SandboxResponse {
    fn command_name(&self) -> &'static str {
        "sandbox"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref text) = self.output {
            if !text.is_empty() {
                out.push_str(text);
                if !text.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        // Say what was actually enforced. A caller reading only "command
        // completed successfully" has no way to know whether it ran confined or
        // merely ran, and that gap is the whole defect this feature had.
        if !self.controls_enforced.is_empty() {
            out.push_str("enforced: ");
            out.push_str(&self.controls_enforced.join(", "));
            out.push('\n');
        }
        for gap in &self.controls_unenforced {
            out.push_str("NOT enforced: ");
            out.push_str(gap);
            out.push('\n');
        }
        out
    }
}
// ============================================================================
// Phase 6 Response Types (Decentralized Features)
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DidResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub did: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for DidResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "did"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref did) = self.did {
            out.push_str(&format!("  DID: {}\n", did));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TrustResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub did: Option<String>,
    pub score: Option<f64>,
    pub level: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for TrustResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "trust"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref did) = self.did {
            out.push_str(&format!("  Agent: {}\n", did));
        }
        if let Some(score) = self.score {
            out.push_str(&format!("  Score: {:.1}\n", score));
        }
        if let Some(ref level) = self.level {
            out.push_str(&format!("  Level: {}\n", level));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct IssueResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub id: Option<u64>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for IssueResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "issue"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(id) = self.id {
            out.push_str(&format!("  Issue #{}\n", id));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PrResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub id: Option<u64>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for PrResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "pr"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(id) = self.id {
            out.push_str(&format!("  PR #{}\n", id));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SubscribeResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub subscription_id: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for SubscribeResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "subscribe"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref id) = self.subscription_id {
            out.push_str(&format!("  Subscription: {}\n", id));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DelegateResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub task_id: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for DelegateResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "delegate"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref id) = self.task_id {
            out.push_str(&format!("  Task: {}\n", id));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FederationResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for FederationResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "federation"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UcanResponse {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub action: String,
    pub token_cid: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for UcanResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "ucan"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref cid) = self.token_cid {
            out.push_str(&format!("  Token CID: {}\n", cid));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

// ── Intent / Converge response types ────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct IntentResponse {
    pub action: String,
    pub intent_id: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for IntentResponse {
    fn command_name(&self) -> &'static str {
        "intent"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref id) = self.intent_id {
            out.push_str(&format!("  Intent: {}\n", id));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ConvergeResponse {
    /// Conditions the caller has to know about that are not failures.
    ///
    /// Handed to `CommandOutput::warnings`, which is the one place this
    /// appears on the wire. Skipped here because the envelope flattens the
    /// response into the same JSON object, so serializing it twice would put
    /// the key in that object twice.
    #[serde(skip)]
    pub warnings: Vec<String>,
    pub converged: bool,
    pub strategy: String,
    pub intent_id: String,
    pub intent_title: String,
    pub commit_hash: Option<String>,
    pub commits_converged: usize,
    pub fast_forward: bool,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for ConvergeResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "converge"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref h) = self.commit_hash {
            out.push_str(&format!("  Commit: {}\n", h));
        }
        out.push_str(&format!("  Strategy: {}\n", self.strategy));
        out.push_str(&format!("  Fast-forward: {}\n", self.fast_forward));
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

// ── Content Type Response ───────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContentTypeResponse {
    pub action: String,
    pub content_type_id: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for ContentTypeResponse {
    fn command_name(&self) -> &'static str {
        "content-type"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref id) = self.content_type_id {
            out.push_str(&format!("  Content-Type: {}\n", id));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

// ── Datacenter Response ─────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DatacenterResponse {
    pub action: String,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for DatacenterResponse {
    fn command_name(&self) -> &'static str {
        "datacenter"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

// ── Agent Profile Response ──────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AgentProfileResponse {
    pub action: String,
    pub profile_id: Option<String>,
    pub message: String,
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for AgentProfileResponse {
    fn command_name(&self) -> &'static str {
        "agent-profile"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        if let Some(ref id) = self.profile_id {
            out.push_str(&format!("  Profile: {}\n", id));
        }
        if let Some(ref d) = self.details {
            out.push_str(&serde_json::to_string_pretty(d).unwrap_or_default());
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AgentResponse {
    pub action: String,
    /// How many passphrases the agent holds. `None` when no agent is running,
    /// which is different from an agent holding nothing.
    pub entries: Option<usize>,
    pub idle_timeout_secs: Option<u64>,
    pub message: String,
}

impl CommandResponse for AgentResponse {
    fn command_name(&self) -> &'static str {
        "agent"
    }
    fn human_readable(&self) -> String {
        format!("{}\n", self.message)
    }
}

// ─── Constructors for the Phase 6 response types ────────────────────────────
//
// These ten types are `#[non_exhaustive]` like the rest, and `src/main.rs` is a
// separate crate from the library, so the binary cannot build them with a
// struct literal — it used to, in 36 places. These constructors are the
// supported way, and they are also the better one: `action` and `message` are
// always present and every other field is optional, which a literal had to
// restate as `None` at each site.
macro_rules! action_response {
    ($t:ident $(, $field:ident : $ty:ty)*) => {
        impl $t {
            /// A response naming the action taken and the message to show.
            ///
            /// `String` rather than `impl Into<String>` on purpose: every call
            /// site already has an owned string, and the generic form makes
            /// `"literal".into()` ambiguous at each of them for no gain.
            pub fn new(action: String, message: String) -> Self {
                $t {
                    warnings: Vec::new(),
                    action,
                    message,
                    details: None,
                    $($field: None,)*
                }
            }

            /// Attach everything the caller has to be told.
            ///
            /// These responses reach an agent as JSON, so a caveat printed to
            /// stderr would not arrive. `warnings` is the channel that does.
            pub fn with_warnings(mut self, warnings: Vec<String>) -> Self {
                self.warnings = warnings;
                self
            }

            /// Attach the structured payload an agent reads.
            pub fn with_details(mut self, details: serde_json::Value) -> Self {
                self.details = Some(details);
                self
            }

            $(
                /// Attach this response's identifying field.
                pub fn $field(mut self, $field: impl Into<$ty>) -> Self {
                    self.$field = Some($field.into());
                    self
                }
            )*
        }
    };
}

action_response!(DidResponse, did: String);
action_response!(UcanResponse, token_cid: String);
action_response!(TrustResponse, did: String, score: f64, level: String);
action_response!(IssueResponse, id: u64);
action_response!(PrResponse, id: u64);
action_response!(SubscribeResponse, subscription_id: String);
action_response!(DelegateResponse, task_id: String);
action_response!(FederationResponse);

/// Response from `ironvcs cad` (validate, compare, review, comment).
#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CadResponse {
    pub action: String,
    pub status: String,
    pub message: String,
    pub changed_solids: usize,
    pub changed_components: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unexpected_components: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl CommandResponse for CadResponse {
    fn command_name(&self) -> &'static str {
        "cad"
    }
    fn human_readable(&self) -> String {
        if let Some(ref md) = self.comment_markdown {
            format!("{}\n\n{}\n", self.message, md)
        } else {
            format!("{}\n", self.message)
        }
    }
}

impl OntologyResponse {
    /// Wrap a serialized ontology.
    pub fn new(ontology: serde_json::Value) -> Self {
        OntologyResponse { ontology }
    }
}

impl SchemaResponse {
    /// Wrap a serialized schema.
    pub fn new(schema: serde_json::Value) -> Self {
        SchemaResponse { schema }
    }
}

#[cfg(test)]
mod startup_warning_tests {
    use super::*;

    /// A command that has nothing of its own to say still carries the
    /// configuration's complaints, because that is the only channel the
    /// caller reads.
    #[test]
    fn a_startup_warning_reaches_a_response_that_has_none_of_its_own() {
        let startup = vec!["the config file could not be parsed".to_string()];
        assert_eq!(merge_warnings(&startup, Vec::new()), startup);
    }

    /// Startup first: it describes the conditions the command ran under, not
    /// its outcome.
    #[test]
    fn startup_warnings_come_before_the_commands_own() {
        let merged = merge_warnings(
            &["config".to_string()],
            vec!["files left on disk".to_string()],
        );
        assert_eq!(
            merged,
            vec!["config".to_string(), "files left on disk".to_string()]
        );
    }

    /// The quiet case has to stay exactly empty, because an empty vector is
    /// what keeps the `warnings` key out of the JSON entirely.
    #[test]
    fn nothing_to_report_stays_empty() {
        assert!(merge_warnings(&[], Vec::new()).is_empty());
        assert_eq!(
            merge_warnings(&[], vec!["own".to_string()]),
            vec!["own".to_string()]
        );
    }
}
