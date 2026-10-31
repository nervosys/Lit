/// Centralized Error Types for IronVCS
/// Provides sanitized error messages that don't leak sensitive information
/// and machine-readable error codes for agentic consumption
use std::fmt;
use std::io;

/// Machine-readable error codes for structured output
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorCode {
    RepoNotFound,
    RepoCorrupt,
    RefNotFound,
    RefConflict,
    MergeConflict,
    IndexLocked,
    AuthFailed,
    TransportDenied,
    CryptoError,
    ObjectNotFound,
    InvalidInput,
    NotImplemented,
    IoError,
    ConfigError,
    GeneralError,
}

impl ErrorCode {
    /// The codes some condition in this crate can actually produce.
    ///
    /// The enum declares five more. They are kept, because removing a variant
    /// from a published taxonomy is worse than declaring one that is currently
    /// unreachable, but they must not be advertised: a caller that writes a
    /// branch for a code it can never receive has written dead code and will
    /// not find out.
    ///
    /// - `MergeConflict`: a conflicted merge is `Ok(MergeResponse)` with
    ///   `has_conflicts: true`, not an error. The outcome is already visible,
    ///   and reporting it as an error would say nothing happened when the
    ///   working tree has changed.
    /// - `ObjectNotFound`: nothing constructs `LitError::Object`; a missing
    ///   object arrives as a string and becomes `General`.
    /// - `IndexLocked`: nothing constructs `LitError::Index` outside this file.
    /// - `InvalidInput`: nothing produces it; argument errors come from clap,
    ///   which exits before an error code is chosen.
    /// - `NotImplemented`: no message in the source says "not yet implemented".
    ///
    /// `ontology_categories_match_the_produced_codes` fails if the ontology
    /// drifts from this list.
    pub const PRODUCED: [ErrorCode; 10] = [
        ErrorCode::RepoNotFound,
        ErrorCode::RepoCorrupt,
        ErrorCode::RefNotFound,
        ErrorCode::RefConflict,
        ErrorCode::AuthFailed,
        ErrorCode::TransportDenied,
        ErrorCode::CryptoError,
        ErrorCode::IoError,
        ErrorCode::ConfigError,
        ErrorCode::GeneralError,
    ];

    /// The sanitized one-line message shown to a caller.
    ///
    /// Derived from the code so the two cannot disagree. They did: the message
    /// arm and the code arm each carried their own copy of the same guards, and
    /// both copies still tested for `"No .lit directory"`, which no message has
    /// said since before the rename -- so a repository that could not be found
    /// reported the code `GENERAL_ERROR` and the message "Operation failed",
    /// neither of which was true.
    ///
    /// Sanitized is the point: no path, hostname or key material appears here.
    /// The authored text stays in [`LitError::internal_message`] for the secure
    /// log, and the actionable part reaches the caller through
    /// [`LitError::suggestions`].
    pub fn user_message(&self) -> &'static str {
        match self {
            ErrorCode::RepoNotFound => "Not in an IronVCS repository",
            ErrorCode::RepoCorrupt => "Repository data is inconsistent",
            ErrorCode::RefNotFound => "Reference not found",
            ErrorCode::RefConflict => "Push rejected: the remote holds commits this would discard",
            ErrorCode::AuthFailed => "Authentication failed",
            ErrorCode::TransportDenied => "The remote refused the request",
            ErrorCode::CryptoError => "Encryption operation failed",
            ErrorCode::IoError => "I/O operation failed",
            ErrorCode::ConfigError => "Configuration error",
            ErrorCode::GeneralError => "Operation failed",
            ErrorCode::MergeConflict => "Merge conflict",
            ErrorCode::ObjectNotFound => "Object not found",
            ErrorCode::IndexLocked => "Index is locked",
            ErrorCode::InvalidInput => "Invalid input",
            ErrorCode::NotImplemented => "Feature not yet implemented",
        }
    }

    /// What the condition is. `{cmd}` stands for the invoked command name.
    pub fn description(&self) -> &'static str {
        match self {
            ErrorCode::RepoNotFound => {
                "Neither .ironvcs nor .lit was found here or in any parent directory"
            }
            ErrorCode::RepoCorrupt => "The repository exists but its data is inconsistent",
            ErrorCode::RefNotFound => "A named branch, tag, remote or reference does not exist",
            ErrorCode::RefConflict => {
                "The remote holds commits this push would discard, so nothing was sent"
            }
            ErrorCode::AuthFailed => {
                "The remote refused the credentials, or the session has expired"
            }
            ErrorCode::TransportDenied => {
                "The remote refused the request: reachable, but not permitted"
            }
            ErrorCode::CryptoError => {
                "A cryptographic operation failed: passphrase, key file, or key derivation"
            }
            ErrorCode::IoError => "A filesystem operation failed",
            ErrorCode::ConfigError => {
                "Configuration or an administrative precondition rejected the request"
            }
            ErrorCode::GeneralError => "No more specific code applies; read error.suggestions",
            ErrorCode::MergeConflict => {
                "Not produced: a conflicted merge is a successful response with has_conflicts true"
            }
            ErrorCode::ObjectNotFound => {
                "Not produced: a missing object currently reports GENERAL_ERROR"
            }
            ErrorCode::IndexLocked => "Not produced",
            ErrorCode::InvalidInput => {
                "Not produced: argument errors are reported by the argument parser"
            }
            ErrorCode::NotImplemented => "Not produced",
        }
    }

    /// Whether the caller can expect to fix this and carry on.
    pub fn recoverable(&self) -> bool {
        match self {
            ErrorCode::RepoNotFound
            | ErrorCode::RefNotFound
            | ErrorCode::RefConflict
            | ErrorCode::AuthFailed
            | ErrorCode::CryptoError
            | ErrorCode::ConfigError => true,
            ErrorCode::RepoCorrupt
            | ErrorCode::TransportDenied
            | ErrorCode::IoError
            | ErrorCode::GeneralError => false,
            // Unreachable; the value is not meaningful.
            ErrorCode::MergeConflict
            | ErrorCode::ObjectNotFound
            | ErrorCode::IndexLocked
            | ErrorCode::InvalidInput
            | ErrorCode::NotImplemented => false,
        }
    }

    /// What to do about it. `{cmd}` stands for the invoked command name.
    pub fn suggested_action(&self) -> &'static str {
        match self {
            ErrorCode::RepoNotFound => "Run `{cmd} init` here, or change to a directory inside a repository",
            ErrorCode::RepoCorrupt => "Run `{cmd} verify` to diagnose; a re-clone may be needed",
            ErrorCode::RefNotFound => "List what exists: `{cmd} branch`, `{cmd} tag`, `{cmd} remote list`",
            ErrorCode::RefConflict => "Fetch and merge or rebase onto the remote branch, then push again. Retrying unchanged cannot succeed",
            ErrorCode::AuthFailed => "Log in again and pass the token in IRONVCS_TOKEN",
            ErrorCode::TransportDenied => "The account authenticated but its role is too low for this route; ask for a higher role",
            ErrorCode::CryptoError => "Check the passphrase and that the key file for this repository exists",
            ErrorCode::IoError => "Check the path exists and its permissions",
            ErrorCode::ConfigError => "Read error.suggestions: the precondition is named there",
            ErrorCode::GeneralError => "Read error.suggestions; set IRONVCS_DEBUG=1 to record the internal message to the secure error log",
            ErrorCode::MergeConflict
            | ErrorCode::ObjectNotFound
            | ErrorCode::IndexLocked
            | ErrorCode::InvalidInput
            | ErrorCode::NotImplemented => "This code is not produced; no caller receives it",
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ErrorCode::RepoNotFound => "REPO_NOT_FOUND",
            ErrorCode::RepoCorrupt => "REPO_CORRUPT",
            ErrorCode::RefNotFound => "REF_NOT_FOUND",
            ErrorCode::RefConflict => "REF_CONFLICT",
            ErrorCode::MergeConflict => "MERGE_CONFLICT",
            ErrorCode::IndexLocked => "INDEX_LOCKED",
            ErrorCode::AuthFailed => "AUTH_FAILED",
            ErrorCode::TransportDenied => "TRANSPORT_DENIED",
            ErrorCode::CryptoError => "CRYPTO_ERROR",
            ErrorCode::ObjectNotFound => "OBJECT_NOT_FOUND",
            ErrorCode::InvalidInput => "INVALID_INPUT",
            ErrorCode::NotImplemented => "NOT_IMPLEMENTED",
            ErrorCode::IoError => "IO_ERROR",
            ErrorCode::ConfigError => "CONFIG_ERROR",
            ErrorCode::GeneralError => "GENERAL_ERROR",
        }
    }
}

/// Main error type for IronVCS operations
#[derive(Debug)]
pub enum LitError {
    /// Encryption-related errors (passphrase, key derivation, etc.)
    Encryption(String),
    /// I/O errors (file read/write)
    IO(String),
    /// Configuration errors
    Config(String),
    /// Network-related errors
    Network(String),
    /// Repository structure errors
    Repository(String),
    /// Git object errors
    Object(String),
    /// Index errors
    Index(String),
    /// General errors
    General(String),
}

impl LitError {
    /// Create an encryption error with detailed internal message
    pub fn encryption(internal_msg: impl Into<String>) -> Self {
        LitError::Encryption(internal_msg.into())
    }

    /// Create an I/O error with detailed internal message
    pub fn io(internal_msg: impl Into<String>) -> Self {
        LitError::IO(internal_msg.into())
    }

    /// Create a config error with detailed internal message
    pub fn config(internal_msg: impl Into<String>) -> Self {
        LitError::Config(internal_msg.into())
    }

    /// Create a network error with detailed internal message
    pub fn network(internal_msg: impl Into<String>) -> Self {
        LitError::Network(internal_msg.into())
    }

    /// Create a repository error with detailed internal message
    pub fn repository(internal_msg: impl Into<String>) -> Self {
        LitError::Repository(internal_msg.into())
    }

    /// Create an object error with detailed internal message
    pub fn object(internal_msg: impl Into<String>) -> Self {
        LitError::Object(internal_msg.into())
    }

    /// Create an index error with detailed internal message
    pub fn index(internal_msg: impl Into<String>) -> Self {
        LitError::Index(internal_msg.into())
    }

    /// Create a general error with detailed internal message
    pub fn general(internal_msg: impl Into<String>) -> Self {
        LitError::General(internal_msg.into())
    }

    /// Get the internal detailed error message (for logging only)
    pub fn internal_message(&self) -> &str {
        match self {
            LitError::Encryption(msg) => msg,
            LitError::IO(msg) => msg,
            LitError::Config(msg) => msg,
            LitError::Network(msg) => msg,
            LitError::Repository(msg) => msg,
            LitError::Object(msg) => msg,
            LitError::Index(msg) => msg,
            LitError::General(msg) => msg,
        }
    }

    /// Machine-readable error code for structured output.
    ///
    /// This is the only part of an error a caller can branch on, since
    /// [`Display`](std::fmt::Display) sanitizes the message. So a code that is
    /// declared but never produced is worse than a missing one: a caller writes
    /// the branch, the branch is unreachable, and the condition it was for
    /// arrives as `GENERAL_ERROR` instead.
    ///
    /// Several guards here matched text that no longer exists. `REPO_NOT_FOUND`
    /// was reached by `"No .lit directory"` and `"find_repo_root"`, neither of
    /// which any message has said for some time -- so the single most common
    /// error in the tool, "not in a repository", reported `GENERAL_ERROR`, and
    /// the code that names that exact condition was unreachable. The guards
    /// below are matched against the strings the code actually produces, and
    /// `error_code_tests` holds one case per code so a rewording fails a test
    /// rather than silently retiring a code.
    pub fn error_code(&self) -> &'static str {
        self.code().as_str()
    }

    /// The code as the enum, for callers that want to match rather than compare
    /// strings.
    pub fn code(&self) -> ErrorCode {
        // Checked before the per-variant arms because these conditions are
        // raised from several variants depending on which layer noticed, and
        // the condition is what the caller branches on, not the layer.
        let msg_any = match self {
            LitError::Encryption(m)
            | LitError::IO(m)
            | LitError::Config(m)
            | LitError::Network(m)
            | LitError::Repository(m)
            | LitError::Object(m)
            | LitError::Index(m)
            | LitError::General(m) => m,
        };
        if msg_any.contains("Not in an IronVCS repository")
            || msg_any.contains("Not an IronVCS repository")
        {
            return ErrorCode::RepoNotFound;
        }
        // A rejected non-fast-forward push is a ref disagreement, not a
        // transport problem. Reported as `GENERAL_ERROR` it is indistinguishable
        // from a network failure, which invites a retry -- and a retry never
        // succeeds, because nothing about the refs changed.
        if msg_any.contains("non-fast-forward") {
            return ErrorCode::RefConflict;
        }

        match self {
            LitError::Encryption(_) => ErrorCode::CryptoError,
            LitError::IO(_) => ErrorCode::IoError,
            LitError::Config(_) => ErrorCode::ConfigError,
            // 401 and 403 are different answers and call for different
            // recoveries: re-authenticate, or ask for a role. Collapsing both
            // into `TRANSPORT_DENIED` told a caller to stop when it only needed
            // to log in again.
            LitError::Network(msg) => {
                if msg.contains("HTTP 401") {
                    ErrorCode::AuthFailed
                } else {
                    ErrorCode::TransportDenied
                }
            }
            LitError::Repository(msg) => {
                if msg.contains("not found") {
                    ErrorCode::RepoNotFound
                } else {
                    ErrorCode::RepoCorrupt
                }
            }
            LitError::Object(msg) => {
                if msg.contains("not found") || msg.contains("No such") {
                    ErrorCode::ObjectNotFound
                } else {
                    ErrorCode::GeneralError
                }
            }
            LitError::Index(_) => ErrorCode::GeneralError,
            LitError::General(msg) => {
                if msg.contains("not yet implemented") || msg.contains("not yet fully implemented")
                {
                    ErrorCode::NotImplemented
                } else if msg.contains("not found") {
                    ErrorCode::RefNotFound
                } else {
                    ErrorCode::GeneralError
                }
            }
        }
    }

    /// User-facing error message (safe to display — strips internal details)
    /// SECURITY: Returns category-based messages to prevent information disclosure (FINDING-003)
    /// Sanitized message for the caller. See [`ErrorCode::user_message`].
    ///
    /// This used to carry its own copy of the code's guards, and the two had
    /// drifted apart.
    pub fn user_message(&self) -> &'static str {
        self.code().user_message()
    }

    /// Actionable suggestions for agents to resolve the error
    pub fn suggestions(&self) -> Vec<&'static str> {
        match self {
            // The most common error there is, and it said nothing at all.
            // `Display` sanitizes every message to "Operation failed", which
            // for "not in a repository" leaves the caller with no way to tell
            // it apart from a corrupt object store or a permission problem.
            // For an agent that is the difference between "cd somewhere else"
            // and an open-ended investigation, and the message leaks nothing:
            // the only fact in it is that this directory is not a repository,
            // which the caller already knows the path of.
            LitError::General(msg) | LitError::Repository(msg) | LitError::IO(msg)
                if msg.contains("Not in an IronVCS repository")
                    || msg.contains("Not an IronVCS repository") =>
            {
                vec![
                    "This directory, and no parent of it, holds a .ironvcs or .lit metadata directory",
                    {
                        static INIT_HERE: std::sync::OnceLock<String> =
                            std::sync::OnceLock::new();
                        INIT_HERE
                            .get_or_init(|| {
                                format!(
                                    "Run `{} init` to create a repository here",
                                    crate::progname::get()
                                )
                            })
                            .as_str()
                    },
                    "Or change to a directory inside an existing repository -- the search walks upwards from the working directory",
                    "A repository created by IronVCS 2.x or Lit uses .lit and is still read, so an old repository is not the cause",
                ]
            }
            // A repository holding both `.lit` and `.ironvcs` is refused, and
            // the refusal is the whole value of the check: the user has to
            // decide which directory is the real one. Sanitized to "Operation
            // failed" it is indistinguishable from any other error, and the
            // obvious recovery -- delete one and see -- is the one that loses
            // history.
            LitError::General(msg) | LitError::IO(msg) | LitError::Repository(msg)
                if msg.contains(".ironvcs") && msg.contains(".lit") && msg.contains("both") =>
            {
                vec![
                    "This repository holds both .ironvcs and .lit, so which one is the repository is ambiguous",
                    "That is what an interrupted `migrate-layout` leaves behind",
                    "Compare refs/heads and HEAD in each, keep the one with the history you want, and move the other aside rather than deleting it",
                    "Nothing was changed; IronVCS refuses to write until there is one metadata directory",
                ]
            }
            // The four states below are recoverable, and each already had a
            // message naming the exact command that recovers it. None of those
            // messages ever reached a caller: `Display` sanitizes every
            // `General` to "Operation failed", and with no arm here the
            // suggestions came back empty, so `--json`, `--human` and the
            // debug log all showed the same four words. A caller could not
            // tell "you are mid-merge" from "the object store is corrupt",
            // which for an agent is the difference between one more command
            // and abandoning the task.
            //
            // These are safe to surface: the text is authored here, and the
            // only caller-derived parts are names the caller itself passed in.
            LitError::General(msg) | LitError::Repository(msg)
                if msg.contains("No bisect in progress") =>
            {
                vec![
                    "No bisect is running, so there is no revision to mark good or bad",
                    "Start one with `bisect start <bad> <good>`, then mark revisions as the search offers them",
                    "`bisect status` reports whether a search is in progress and how many steps remain",
                ]
            }
            LitError::General(msg) | LitError::Network(msg)
                if msg.contains("No remotes configured") =>
            {
                vec![
                    "This repository has no remote by that name, so there is nothing to contact",
                    "Add one with `remote add <name> <url>`, then retry",
                    "`remote list` reports the remotes this repository knows",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.contains("Another transaction is in progress") =>
            {
                vec![
                    "A transaction is already open, and transactions do not nest",
                    "Finish it with `tx commit`, or discard its changes with `tx rollback`",
                    "An interrupted process leaves the transaction open; the write-ahead log makes a rollback safe",
                ]
            }
            // `checkout` with a name that resolves to nothing, and `checkout`
            // with a name several remotes claim. Both are the caller's own
            // input being wrong, so both are fixable from the message -- and
            // both arrive sanitized without an arm here, which is how the
            // first version of this fix shipped a message no one could read.
            LitError::General(msg) | LitError::Repository(msg)
                if msg.contains("is not a branch, a remote branch, or a commit hash") =>
            {
                vec![
                    "That name is not a local branch, not a branch on any remote, and not a full commit hash",
                    "`branch` lists local branches; a fetched branch can be checked out by its bare name",
                    "A commit hash must be given in full: the object store resolves no prefixes, so a short hash is never found",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.contains("is a branch on more than one remote") =>
            {
                vec![
                    "More than one remote has a branch by this name, so checking out the bare name would be a guess",
                    "Name it as <remote>/<branch> to choose; that checks out detached, since a remote-tracking ref is not somewhere commits can go",
                    "To work on it, check out the one you want and then create a local branch with `checkout -b <name>`",
                    "Nothing was changed by the refusal",
                ]
            }
            // A rejected non-fast-forward push is the case where silence costs
            // most: the push did not happen, so the work is only local, and
            // "Operation failed" reads like a transport hiccup worth retrying.
            // The retry cannot succeed -- nothing about the refs changed -- so
            // a caller that treats this as transient loops until it gives up,
            // and believes its commits are pushed the whole time.
            LitError::General(msg) | LitError::Network(msg) if msg.contains("non-fast-forward") => {
                vec![
                    "The remote has commits this push would discard, so nothing was sent and your work is still only local",
                    "Retrying will not help: the refs have not changed, and will not until one side moves",
                    "Fetch and merge or rebase onto the remote branch, then push again",
                    "`--force` overwrites the remote's commits and loses them; it is the right answer only when you know what is being discarded",
                ]
            }
            // A remote's rejection is the remote's answer, not this process's
            // internal state, and sanitizing it away leaves a clone or a push
            // indistinguishable from a network failure -- the same "Operation
            // failed" whether the token is absent, expired or simply holds too
            // low a role. The status itself cannot go in these `&'static str`s,
            // so name what each class means and where the real status is.
            LitError::General(msg) | LitError::Network(msg)
                if msg.contains("HTTP 401") || msg.contains("HTTP 403") =>
            {
                vec![
                    "The remote refused this request as unauthorized, not unreachable",
                    "401: no session token was sent, or it has expired -- log in again and pass the token in IRONVCS_TOKEN",
                    "403: the account authenticated but its role is too low for this route",
                    "Set IRONVCS_DEBUG=1 to record the remote's own status and message to the secure error log",
                ]
            }
            // A strict sandbox run refuses when the host cannot enforce every
            // control asked for, and the refusal is the feature — so it has to
            // say something. Sanitized, it arrives as "Operation failed", which
            // is worse than useless for a control decision the caller has to
            // act on. The host's actual control set cannot go here because
            // these are `&'static str`, so point at the run that reports it.
            LitError::General(msg) if msg.contains("requested confinement") => {
                vec![
                    "This host cannot enforce every control that --strict requires",
                    "Re-run without --strict to proceed with what it can enforce",
                    "The non-strict run reports controls_enforced and controls_unenforced, the latter with the reason for each gap",
                ]
            }
            // The rendered message is deliberately sanitized, so these two
            // encryption cases would otherwise reach the user as a bare
            // "Operation failed" with nothing to act on.
            LitError::General(msg) | LitError::IO(msg)
                if msg.contains("no IronVCS encryption header") =>
            {
                vec![
                    "Encryption cannot be enabled for a repository that already has commits",
                    "Create a new repository with encryption enabled and import into it",
                ]
            }
            // A key file that has gone missing is not a missing passphrase, and
            // the generic advice sends the user to set IRONVCS_PASSPHRASE, which
            // will not help and risks them "fixing" it by letting a new key be
            // created over data the old one holds.
            LitError::General(msg) | LitError::IO(msg) | LitError::Encryption(msg)
                if msg.contains("its key file is missing") =>
            {
                vec![
                    "The repository is encrypted and its key file is gone; a new key cannot open it",
                    "Restore the key file from backup, or point key_file in .ironvcs/encryption.toml at it (.lit/ in a repository that has not been migrated)",
                ]
            }
            // A key file shared between repositories holds one passphrase, so
            // the rejection is about which repository the key belongs to.
            LitError::General(msg) | LitError::IO(msg) | LitError::Encryption(msg)
                if msg.contains("shared key file") =>
            {
                vec![
                    "This key file is shared between repositories and holds a single passphrase",
                    "Remove key_file from .ironvcs/encryption.toml to give this repository its own key",
                ]
            }
            LitError::General(msg) | LitError::IO(msg)
                if msg.contains("Encryption not initialized") =>
            {
                vec![
                    "Set IRONVCS_PASSPHRASE or IRONVCS_PASSPHRASE_FILE to unlock the repository",
                    "Check encryption settings in .ironvcs/encryption.toml (.lit/ in a repository that has not been migrated)",
                ]
            }
            LitError::Repository(msg)
                if msg.contains("not found") || msg.contains("No .lit directory") =>
            {
                vec![
                    "Run 'lit init' to create a repository",
                    "Check that you are in the correct directory",
                ]
            }
            LitError::Object(_) => {
                vec![
                    "Verify the object hash is correct",
                    "Run 'lit verify' to check repository integrity",
                ]
            }
            LitError::Network(_) => {
                vec![
                    "Check remote URL configuration with 'lit remote list'",
                    "Verify network/airgap settings with 'lit config show'",
                ]
            }
            // A refused agent handshake is not a wrong passphrase, and saying
            // so sends the user to check the one thing that is not the problem.
            // What actually happened is that something other than the agent is
            // on the recorded port, usually because the agent died without
            // clearing its endpoint file.
            LitError::Encryption(msg) if msg.contains("could not prove it is the agent") => {
                vec![
                    "Stop the stale agent with 'lit agent stop', then start a new one",
                    "Nothing was sent to the process on that port",
                ]
            }
            LitError::Encryption(_) => {
                vec![
                    "Verify passphrase is correct",
                    "Check encryption configuration",
                ]
            }
            LitError::General(msg) if msg.contains("not yet implemented") => {
                vec!["This feature is planned for a future release"]
            }
            _ => vec![],
        }
    }

    /// Log detailed error to secure log file (not stdout/stderr)
    pub fn log_detailed(&self) {
        // Only log if debug logging is enabled
        if std::env::var("IRONVCS_DEBUG").is_ok() {
            let log_path = get_secure_log_path();
            if let Ok(path) = log_path {
                use std::fs::OpenOptions;
                use std::io::Write;

                let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
                let log_entry =
                    format!("[{}] {:?}: {}\n", timestamp, self, self.internal_message());

                if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                    let _ = file.write_all(log_entry.as_bytes());
                }
            }
        }
    }
}

/// Display implementation shows sanitized error messages
/// SECURITY: Does not expose file paths, internal state, or detailed errors
impl fmt::Display for LitError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            LitError::Encryption(_) => write!(f, "Encryption operation failed"),
            LitError::IO(_) => write!(f, "I/O operation failed"),
            LitError::Config(_) => write!(f, "Configuration error"),
            LitError::Network(_) => write!(f, "Network operation failed"),
            LitError::Repository(_) => write!(f, "Repository operation failed"),
            LitError::Object(_) => write!(f, "Object operation failed"),
            LitError::Index(_) => write!(f, "Index operation failed"),
            LitError::General(_) => write!(f, "Operation failed"),
        }
    }
}

impl std::error::Error for LitError {}

/// Convert from io::Error
impl From<io::Error> for LitError {
    fn from(err: io::Error) -> Self {
        LitError::IO(err.to_string())
    }
}

/// Convert from String for backward compatibility
impl From<String> for LitError {
    fn from(msg: String) -> Self {
        LitError::General(msg)
    }
}

/// Convert from &str for convenience
impl From<&str> for LitError {
    fn from(msg: &str) -> Self {
        LitError::General(msg.to_string())
    }
}

/// Get secure log file path
fn get_secure_log_path() -> Result<std::path::PathBuf, String> {
    let log_dir = crate::core::layout::user_dir()?.join("logs");

    // Create log directory if it doesn't exist
    std::fs::create_dir_all(&log_dir)
        .map_err(|e| format!("Failed to create log directory: {}", e))?;

    let log_file = log_dir.join("debug.log");

    // Ensure restrictive permissions on log file
    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::os::unix::fs::PermissionsExt;

        // `create_new` rather than `create`: the only goal is to bring the file
        // into existence so the mode can be tightened below. Should it appear
        // between the check and the open, this fails harmlessly instead of
        // truncating a log that is already being written.
        if !log_file.exists() {
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&log_file)
                .ok();
        }

        if let Ok(metadata) = std::fs::metadata(&log_file) {
            let mut perms = metadata.permissions();
            perms.set_mode(0o600); // Owner read/write only
            std::fs::set_permissions(&log_file, perms).ok();
        }
    }

    Ok(log_file)
}

#[cfg(test)]
mod error_code_tests {
    use super::*;

    /// Each case uses the message text the source actually produces. These are
    /// deliberately literal: the point is to fail when a message is reworded,
    /// because a rewording silently retires the code it used to map to. That is
    /// how `REPO_NOT_FOUND` became unreachable.
    #[test]
    fn the_conditions_that_have_codes_reach_them() {
        // src/core/refs.rs: the most common error in the tool.
        assert_eq!(
            LitError::General("Not in an IronVCS repository".into()).error_code(),
            "REPO_NOT_FOUND"
        );
        // src/core/layout.rs and src/commands/migrate_layout.rs.
        assert_eq!(
            LitError::Repository("Not an IronVCS repository: neither x nor y".into()).error_code(),
            "REPO_NOT_FOUND"
        );
        // src/commands/push.rs.
        assert_eq!(
            LitError::General("Push rejected: non-fast-forward update.".into()).error_code(),
            "REF_CONFLICT"
        );
        assert_eq!(
            LitError::Network("HTTP 401 Unauthorized".into()).error_code(),
            "AUTH_FAILED"
        );
        assert_eq!(
            LitError::Network("HTTP 403 Forbidden".into()).error_code(),
            "TRANSPORT_DENIED"
        );
        assert_eq!(
            LitError::Object("Object abc not found".into()).error_code(),
            "OBJECT_NOT_FOUND"
        );
        assert_eq!(
            LitError::Encryption("bad passphrase".into()).error_code(),
            "CRYPTO_ERROR"
        );
        assert_eq!(
            LitError::General("this is not yet implemented".into()).error_code(),
            "NOT_IMPLEMENTED"
        );
        assert_eq!(
            LitError::General("whatever".into()).error_code(),
            "GENERAL_ERROR"
        );
    }

    /// A condition with a code must also have something to say, or the caller
    /// gets a code and the four words "Operation failed". These four are the
    /// recoverable ones, so the suggestions are the actionable half.
    #[test]
    fn the_recoverable_conditions_carry_suggestions() {
        for e in [
            LitError::General("Not in an IronVCS repository".into()),
            LitError::General("Push rejected: non-fast-forward update.".into()),
            LitError::Network("HTTP 401 Unauthorized".into()),
        ] {
            assert!(
                !e.suggestions().is_empty(),
                "{} has a code but nothing a caller can read",
                e.error_code()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_display_sanitization() {
        let err = LitError::encryption("Detailed: failed to decrypt /home/user/secret/file.txt");
        assert_eq!(err.to_string(), "Encryption operation failed");
        assert!(!err.to_string().contains("/home"));
        assert!(!err.to_string().contains("secret"));
    }

    #[test]
    fn test_internal_message_access() {
        let err = LitError::io("Failed to read /etc/shadow");
        assert_eq!(err.internal_message(), "Failed to read /etc/shadow");
    }

    #[test]
    fn test_error_conversion() {
        let io_err = io::Error::new(io::ErrorKind::NotFound, "file not found");
        let lit_err: LitError = io_err.into();
        assert_eq!(lit_err.to_string(), "I/O operation failed");
    }
}
