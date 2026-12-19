/// Centralized Error Types for IronVCS
/// Provides sanitized error messages that don't leak sensitive information
/// and machine-readable error codes for agentic consumption
use std::fmt;
use std::io;

/// A suggestion line that names the binary as it was actually invoked.
///
/// `suggestions()` returns `Vec<&'static str>`, so the text cannot be built
/// per call -- which is why most of these lines said `lit` even when the caller
/// had run `ironvcs`. An agent told to run a command under a name it was not
/// given has to work out whether that is the same tool.
///
/// Each use gets its own `OnceLock`, filled the first time the arm fires and
/// reused after. `Box::leak` would also typecheck and would leak a fresh
/// allocation on every call, which matters in a server that stays up for
/// weeks.
macro_rules! hint {
    ($tpl:literal) => {{
        static HINT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        HINT.get_or_init(|| format!($tpl, crate::progname::get()))
            .as_str()
    }};
}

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
    ///
    /// `NotImplemented` was on that list too, and the reasoning was the same
    /// shape as `InvalidInput`'s: no message in the source said "not yet
    /// implemented". Two commands did say it, in prose, through `General` --
    /// `stack restack` and `absorb` -- and a caller branching on the code saw
    /// `GENERAL_ERROR`, which invites the retry that can never work.
    ///
    /// `InvalidInput` used to be on that list, on the reasoning that argument
    /// errors come from clap, which exits before a code is chosen. That was
    /// true of the CLI and false of the servers, which parse a request body
    /// themselves -- and because they had no way to say "your request is
    /// malformed", a missing field became `General` and went out as HTTP 500.
    ///
    /// `ontology_categories_match_the_produced_codes` fails if the ontology
    /// drifts from this list.
    pub const PRODUCED: [ErrorCode; 12] = [
        ErrorCode::InvalidInput,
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
        ErrorCode::NotImplemented,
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
                "The request itself is malformed: a field is missing, or a value is not of \
                 the expected shape"
            }
            ErrorCode::NotImplemented => {
                "The command exists and does not carry out what its name says"
            }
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
            | ErrorCode::ConfigError
            // The most recoverable condition there is: the caller holds
            // everything needed to fix it, and no retry of the same request
            // will ever succeed.
            | ErrorCode::InvalidInput => true,
            ErrorCode::RepoCorrupt
            | ErrorCode::TransportDenied
            | ErrorCode::IoError
            | ErrorCode::GeneralError => false,
            // Unreachable; the value is not meaningful.
            ErrorCode::MergeConflict
            | ErrorCode::ObjectNotFound
            | ErrorCode::IndexLocked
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
            ErrorCode::InvalidInput => "error.details.names holds the field or parameter at fault, where the route can name it. Retrying the same request unchanged cannot succeed",
            ErrorCode::NotImplemented => "Do not retry and do not work around it: this is permanent until the feature is written. error.message names the command and what it does instead",
            ErrorCode::MergeConflict
            | ErrorCode::ObjectNotFound
            | ErrorCode::IndexLocked => "This code is not produced; no caller receives it",
        }
    }

    /// [`Self::description`] and [`Self::suggested_action`] with `{cmd}`
    /// resolved, for use as the last-resort content of
    /// [`LitError::suggestions`].
    ///
    /// Both halves are chosen by code rather than authored at a call site, so
    /// no path, hostname or key material can reach a caller through them --
    /// the property [`Self::user_message`] exists to preserve.
    ///
    /// The strings are cached in a `static`, which is what makes returning
    /// `&'static str` possible after substituting the program name.
    pub fn caller_guidance(&self) -> Vec<&'static str> {
        static TABLE: std::sync::OnceLock<Vec<(ErrorCode, String, String)>> =
            std::sync::OnceLock::new();
        let table = TABLE.get_or_init(|| {
            let cmd = crate::progname::get();
            Self::PRODUCED
                .iter()
                .map(|c| {
                    (
                        c.clone(),
                        c.description().replace("{cmd}", cmd),
                        c.suggested_action().replace("{cmd}", cmd),
                    )
                })
                .collect()
        });
        match table.iter().find(|(c, _, _)| c == self) {
            Some((_, description, action)) => vec![description.as_str(), action.as_str()],
            // A code outside `PRODUCED`. Saying that is more use to a caller
            // than saying nothing, and `PRODUCED` is kept honest by
            // `ontology_categories_match_the_produced_codes`.
            None => vec![
                "This error code is not produced by any condition in this build, so \
                 receiving it means the taxonomy and the code have drifted apart",
            ],
        }
    }

    /// The HTTP status a server should send for this code.
    ///
    /// Derived from the code for the same reason the message is: the status is
    /// the *first* thing a caller branches on, and it was previously authored
    /// at each call site. Every route in `serve.rs` sent 500 for every error,
    /// because every `?` on a `String` becomes `General` -- so "Missing
    /// 'message' field" and "the object store is corrupt" were one answer.
    ///
    /// For an agent that distinction is the whole signal. 5xx means the server
    /// failed and the request may be worth retrying unchanged; 4xx means the
    /// request was wrong and retrying it unchanged cannot work. Reporting a
    /// malformed body as 500 tells a retrying client to keep trying forever.
    pub fn http_status(&self) -> u16 {
        match self {
            ErrorCode::InvalidInput => 400,
            ErrorCode::AuthFailed => 401,
            ErrorCode::TransportDenied => 403,
            ErrorCode::RepoNotFound | ErrorCode::RefNotFound | ErrorCode::ObjectNotFound => 404,
            ErrorCode::RefConflict | ErrorCode::MergeConflict => 409,
            ErrorCode::IndexLocked => 423,
            ErrorCode::NotImplemented => 501,
            // Genuinely the server's problem, and genuinely worth a retry in
            // the `IoError` case.
            ErrorCode::RepoCorrupt
            | ErrorCode::CryptoError
            | ErrorCode::IoError
            | ErrorCode::ConfigError
            | ErrorCode::GeneralError => 500,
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

/// The sanitized structured payload a refusal can carry to its caller.
///
/// `user_message` reduces an error to a fixed phrase per code and
/// `suggestions` returns `Vec<&'static str>`, so neither can carry a runtime
/// list. That left refusals whose actionable content *is* a list -- which
/// files would be overwritten, which branches were not released -- able only
/// to gesture at another command.
///
/// The fields are deliberately not a free `serde_json::Value`, unlike the
/// `with_details` on the success responses in `response.rs`. The reason
/// `user_message` exists is that authored text leaks absolute paths,
/// hostnames and key material; handing an error an arbitrary JSON blob would
/// reopen exactly that. These are narrow, named, and sanitized by their
/// constructors.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct ErrorDetails {
    /// Repository-relative paths, `/`-separated. Never absolute.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Ref, branch, tag or agent names. Caller-supplied identifiers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
}

impl ErrorDetails {
    /// Paths relative to `repo_root`, with anything outside it dropped.
    ///
    /// Dropped rather than truncated or rendered: a path outside the
    /// repository is exactly the kind of thing this field must not carry, and
    /// silently keeping a prefix of it would be worse than omitting it.
    pub fn paths<I, P>(repo_root: &std::path::Path, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: AsRef<std::path::Path>,
    {
        use std::path::Component;

        let mut out = Vec::new();
        for p in paths {
            let p = p.as_ref();
            let rel = p.strip_prefix(repo_root).unwrap_or(p);
            // Keep only plain relative paths.
            //
            // `is_absolute()` is not the right test and an earlier version of
            // this used it: on Windows `/etc/shadow` has a root but no drive
            // prefix, so std reports it as *relative* and it went straight
            // through. Caught by `no_rendered_path_is_absolute`, which is why
            // that test exists.
            //
            // Rejecting by component covers all of it at once and on every
            // platform: `RootDir` for `/x` and `\x`, `Prefix` for `C:` and
            // for a UNC share, `ParentDir` for a `..` that would climb out.
            if rel
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            {
                continue;
            }
            let text = rel.to_string_lossy().replace('\\', "/");
            // Unix treats Windows drive prefixes and backslashes as ordinary text.
            if text.is_empty()
                || text.starts_with('/')
                || text.as_bytes().get(1) == Some(&b':')
                || text.split('/').any(|part| part == "..")
            {
                continue;
            }
            out.push(text);
        }
        out.sort();
        out.dedup();
        Self {
            paths: out,
            names: Vec::new(),
        }
    }

    /// Ref or branch names, which are identifiers the caller already holds.
    pub fn names<I: IntoIterator<Item = String>>(names: I) -> Self {
        let mut out: Vec<String> = names.into_iter().collect();
        out.sort();
        out.dedup();
        Self {
            paths: Vec::new(),
            names: out,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.names.is_empty()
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
    /// The caller's request is malformed: a missing field, or a value that is
    /// not of the shape the route requires.
    ///
    /// A variant rather than a guard on the message text, which is how the
    /// other codes are chosen. Those guards exist because the conditions they
    /// match are raised from several layers that cannot agree in advance on a
    /// phrase. This one is different: it is raised only where a request is
    /// parsed, the parser knows exactly what it is saying, and keying a `400`
    /// off a substring of an authored sentence would be one more contract
    /// derived twice.
    InvalidInput(String),
    /// The command exists and does not do what its name says.
    ///
    /// For a code path that is reachable, parses its arguments, and then has
    /// nothing to carry out. `stack restack` reported every stacked branch as
    /// restacked without rebasing any of them; `absorb` reported "Absorbed N
    /// file(s)" from a loop whose two branches were byte-identical and whose
    /// only effect was to fill in a response.
    ///
    /// Both refused via `General` before this existed, which reads to a caller
    /// as a failure that might not recur. It is the opposite: the one error in
    /// this crate that is guaranteed to happen again, for every caller, until
    /// someone writes the feature. `recoverable()` is already false for it and
    /// `http_status` is already 501; what was missing was any way to produce
    /// it, so the distinction existed in the table and never on the wire.
    ///
    /// A variant rather than a guard on the message text, for the same reason
    /// as `InvalidInput`: the site that raises it knows exactly what it is
    /// saying, and keying this off a substring of an authored sentence would
    /// be one more contract derived twice.
    NotImplemented(String),
    /// Any of the above, carrying a sanitized structured payload.
    ///
    /// A decorator rather than a field on each variant: the variants are
    /// tuple structs constructed at several hundred sites, and every method
    /// here delegates through to the inner error -- which is what keeps the
    /// `suggestions` arms, all of which match on the inner variant and its
    /// message, working unchanged.
    Detailed {
        inner: Box<LitError>,
        details: ErrorDetails,
    },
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
    /// A malformed request from the caller. Maps to `INVALID_INPUT`, and so
    /// to HTTP 400 rather than 500.
    /// The command is reachable and does not do what its name says.
    ///
    /// The message should name the command and say what it does instead, since
    /// `user_message` reduces it to a fixed phrase and the authored sentence is
    /// the only place the specifics can live.
    pub fn not_implemented(internal_msg: impl Into<String>) -> Self {
        LitError::NotImplemented(internal_msg.into())
    }

    pub fn invalid_input(internal_msg: impl Into<String>) -> Self {
        LitError::InvalidInput(internal_msg.into())
    }

    pub fn general(internal_msg: impl Into<String>) -> Self {
        LitError::General(internal_msg.into())
    }

    /// Get the internal detailed error message (for logging only)
    /// Attach a sanitized structured payload.
    ///
    /// Named to match `with_details` on the success responses, but typed
    /// rather than taking a `serde_json::Value`: see [`ErrorDetails`].
    pub fn with_details(self, details: ErrorDetails) -> Self {
        if details.is_empty() {
            return self;
        }
        match self {
            // Attaching twice replaces rather than nests.
            LitError::Detailed { inner, .. } => LitError::Detailed { inner, details },
            inner => LitError::Detailed {
                inner: Box::new(inner),
                details,
            },
        }
    }

    /// The structured payload, if one was attached.
    pub fn details(&self) -> Option<&ErrorDetails> {
        match self {
            LitError::Detailed { details, .. } => Some(details),
            _ => None,
        }
    }

    pub fn internal_message(&self) -> &str {
        match self {
            LitError::Detailed { inner, .. } => inner.internal_message(),
            LitError::Encryption(msg) => msg,
            LitError::IO(msg) => msg,
            LitError::Config(msg) => msg,
            LitError::Network(msg) => msg,
            LitError::Repository(msg) => msg,
            LitError::Object(msg) => msg,
            LitError::Index(msg) => msg,
            LitError::InvalidInput(msg) => msg,
            LitError::NotImplemented(msg) => msg,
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
        // `internal_message` already delegates through `Detailed`, which is
        // what this needs and what an eight-way `|` match over the variants
        // could not express without a ninth unreachable arm.
        let msg_any = self.internal_message();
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
        if msg_any.contains("Invalid reference name") {
            return ErrorCode::InvalidInput;
        }
        if msg_any.contains("UCAN authorization denied") {
            return ErrorCode::AuthFailed;
        }

        match self {
            LitError::Detailed { inner, .. } => inner.code(),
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
            LitError::InvalidInput(_) => ErrorCode::InvalidInput,
            LitError::NotImplemented(_) => ErrorCode::NotImplemented,
            LitError::General(msg) => {
                if msg.contains("not found") {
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
            // Before everything else. The catch-all at the bottom of this
            // match would otherwise send a decorated error to
            // `caller_guidance()` and discard the arm it actually matches.
            LitError::Detailed { inner, .. } => inner.suggestions(),
            // The most common error there is, and it said nothing at all.
            // `Display` sanitizes every message to "Operation failed", which
            // for "not in a repository" leaves the caller with no way to tell
            // it apart from a corrupt object store or a permission problem.
            // For an agent that is the difference between "cd somewhere else"
            // and an open-ended investigation, and the message leaks nothing:
            // the only fact in it is that this directory is not a repository,
            // which the caller already knows the path of.
            LitError::General(msg) | LitError::Repository(msg) | LitError::IO(msg)
                if msg.contains("SHA-1 collision") =>
            {
                vec![
                    "A Git object triggered SHA-1 collision detection (SHAttered / SHA-mbles)",
                    "The operation was aborted rather than accepting a colliding SHA-1 digest",
                    "Inspect the source repository and remove or replace the colliding object before retrying",
                ]
            }
            LitError::General(msg) | LitError::InvalidInput(msg)
                if msg.contains("Invalid reference name") =>
            {
                vec![
                    "Reference names must use only ASCII letters, digits, '-', '_', '.', and '/'",
                    "Path traversal segments ('.', '..'), '//', backslashes, drive letters, and leading or trailing '/' are rejected",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg) | LitError::IO(msg)
                if msg.contains("Not in an IronVCS repository")
                    || msg.contains("Not an IronVCS repository") =>
            {
                vec![
                    "This directory, and no parent of it, holds a .ironvcs or .lit metadata directory",
                    {
                        hint!("Run `{} init` to create a repository here")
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
                    "Start one with `bisect start`, which takes no revisions, then mark \
                     them with `bisect bad <commit>` and `bisect good <commit>`",
                    "`bisect` with no subcommand reports whether a search is in progress \
                     and how many commits are left to test",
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
                    "Clear the marker with `tx commit` or `tx rollback`; both only remove it",
                    "Neither one undoes work: no command records an undo log, so `tx rollback` \
                     restores nothing and reports `restored: 0`",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.contains("rebase conflict on") =>
            {
                vec![
                    "Unresolved conflicts remain from the paused rebase commit, so `--continue` \
                     refused rather than committing unresolved markers",
                    "Settle each conflicted path with `resolve <file> --strategy=ours` or \
                     `--strategy=theirs` (or `resolve --all --strategy=ours`), or edit the file \
                     to remove conflict markers and stage it with `add <file>`",
                    "Once every conflict is settled, resume with `rebase --continue` (or \
                     `resolve --continue`), or cancel and restore the branch with `rebase --abort`",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.contains("A rebase is already in progress") =>
            {
                vec![
                    "An earlier rebase is paused and still holds state under the repository \
                     metadata directory, so starting another would overwrite it",
                    "Finish it by settling any remaining conflicts with `resolve` or `add` and \
                     running `rebase --continue`, or cancel and restore the original branch with \
                     `rebase --abort`",
                ]
            }
            // `undo` with nothing in the log to act on. `commit` and `reset`
            // record entries; anything else that moves a branch does not, so a
            // repository whose history was made some other way has an empty
            // log despite holding work.
            LitError::General(msg)
                if msg.contains("No operations to undo")
                    || msg.contains("not found or already undone")
                    || msg.contains("not found or not undone") =>
            {
                vec![
                    "`undo list` shows the operations that can be undone; only `commit` and \
                     `reset` record one, so a branch moved by `merge`, `rebase` or a direct \
                     ref write leaves nothing here",
                    "`undo list` also marks entries already undone, which cannot be undone again",
                    "`revert <hash>` works regardless of the log: it adds an inverse commit \
                     rather than moving the branch",
                ]
            }
            // `undo` refusing because the state it recorded is no longer the
            // state on disk. This is the guard that makes an incomplete log
            // safe to act on, so the suggestion has to explain the refusal
            // rather than make it look like a malfunction.
            LitError::General(msg) if msg.contains("HEAD has moved since that operation") => {
                vec![
                    "Something that does not record an undo entry -- a merge, a rebase, a \
                     checkout of another commit -- has moved the branch since then",
                    "Undoing anyway would discard that work with no record of it, so it is \
                     refused rather than guessed at",
                    "`log` shows where the branch is now; `reset --hard <hash>` moves it \
                     deliberately if that is really what you want",
                ]
            }
            LitError::General(msg)
                if msg.contains("and the current branch is")
                    || msg.contains("does not record which branch it moved") =>
            {
                vec![
                    "An undo entry belongs to the branch it moved, and replaying it on another \
                     branch would move a branch it never touched",
                    "`checkout <branch>` to the branch named in the entry, then `undo revert`",
                    "`undo list` shows the entries and the branch each one moved",
                ]
            }
            // An MCP argument that named no subcommand, or a subcommand that
            // does not exist. Without an arm these arrived at the agent as
            // `{"code":"GENERAL_ERROR","message":"Operation failed"}` -- the
            // MCP envelope sanitizes the authored text, so the list of
            // accepted values in the message never reached the caller. For an
            // agent-facing surface that is worse than useless: it cannot even
            // tell a bad argument from a repository failure.
            LitError::General(msg)
                if msg.starts_with("ironvcs_stash") && msg.contains("is not a subcommand") =>
            {
                vec![
                    "`ironvcs_stash` takes `command`, one of: push, pop, apply, list, drop",
                    "`apply` and `drop` also take `index`; leaving it out means the most \
                     recent entry",
                    "`tools/list` returns the schema for every tool, including the accepted \
                     values",
                ]
            }
            LitError::General(msg)
                if msg.starts_with("ironvcs_config") && msg.contains("is not a subcommand") =>
            {
                vec![
                    "`ironvcs_config` takes `command`, one of: show, get, set",
                    "`get` and `set` also take `key`, and `set` takes `value`",
                    "`tools/list` returns the schema for every tool, including the accepted \
                     values",
                ]
            }
            LitError::General(msg)
                if msg.starts_with("ironvcs_cad") && msg.contains("is not a subcommand") =>
            {
                vec![
                    "`ironvcs_cad` takes `command`, one of: validate, compare, review, comment",
                    "`tools/list` returns the schema for every tool, including the accepted \
                     values",
                ]
            }
            LitError::General(msg)
                if msg.starts_with("ironvcs_remote") && msg.contains("is not a subcommand") =>
            {
                vec![
                    "`ironvcs_remote` takes `command`, one of: add, remove, list",
                    "`tools/list` returns the schema for every tool, including the accepted \
                     values",
                ]
            }
            LitError::General(msg)
                if msg.starts_with("ironvcs_bisect") && msg.contains("is not a subcommand") =>
            {
                vec![
                    "`ironvcs_bisect` takes `command`, one of: start, good, bad, reset",
                    "`tools/list` returns the schema for every tool, including the accepted \
                     values",
                ]
            }
            LitError::General(msg) | LitError::Network(msg) | LitError::IO(msg)
                if msg.contains("AIRGAP MODE") =>
            {
                vec![
                    "Air-gap mode is on, and this operation wanted a network transport",
                    "Only local paths, removable media and network shares are permitted; \
                     http(s), ssh, lit:// and ftp(s) are refused before any connection \
                     opens",
                    "`config show` reports whether airgap.enabled is set; the --airgapped \
                     flag turns it on for a single invocation",
                ]
            }
            // Any other tool with a subcommand selector. Without this, a
            // tool added later has no arm and its refusals arrive as
            // "Operation failed" -- which is how `ironvcs_undo` would have
            // behaved the day it was added.
            LitError::General(msg) if msg.contains("is not a subcommand") => {
                vec![
                    "The message lists the subcommands this tool accepts; `command` has to be \
                     one of them",
                    "`tools/list` returns the schema for every tool, including the accepted \
                     values",
                ]
            }
            LitError::General(msg) if msg.contains("needs `command`, one of") => {
                vec![
                    "The tool needs a `command` argument naming the subcommand to run",
                    "`tools/list` returns the schema for every tool, including which \
                     arguments are required and what values they accept",
                ]
            }
            // A wrongly typed MCP argument. Without an arm these refusals
            // reached the agent as `{"code":"GENERAL_ERROR","message":
            // "Operation failed","suggestions":[]}` -- which is how the
            // air-gap gate came to be unverifiable from outside the binary
            // earlier in this release. Making the server strict without
            // making the refusal legible would have traded a silent wrong
            // action for an unexplained failure, and an agent cannot act on
            // either.
            LitError::General(msg)
                if msg.contains("A wrongly typed argument is refused rather than ignored") =>
            {
                vec![
                    "Send JSON types, not strings that look like them: `true`, not `\"true\"`; \
                     `2`, not `\"2\"`",
                    "The argument was refused rather than defaulted, because defaulting it \
                     would run a different operation than the one asked for and report \
                     success",
                    "`tools/list` gives each tool's schema, including the type of every \
                     argument",
                ]
            }
            // `--token` is checked only by the HTTP form of `serve`. Under
            // `--stdio` or `--daemon` it used to be dropped, so an operator
            // who passed it -- or merely exported IRONVCS_API_TOKEN, which
            // the flag also reads -- got an unauthenticated endpoint and no
            // warning. The refusal is only useful if it says which
            // transports do check it.
            LitError::General(msg) if msg.contains("does not check a bearer token") => {
                vec![
                    "Only the default HTTP transport checks `--token`; `--stdio` and \
                     `--daemon` have no authentication of their own",
                    "`--stdio` is meant to be wrapped by SSH, which authenticates the \
                     connection before the process starts",
                    "`--daemon` binds loopback only; to expose it, put a reverse proxy in \
                     front and authenticate there",
                    "`--token` also reads IRONVCS_API_TOKEN, so a token in the environment \
                     is enough to trigger this",
                ]
            }
            LitError::General(msg) if msg.contains("name different transports; pass one") => {
                vec![
                    "`--stdio` is the default, so pass neither flag for stdio, or `--port` \
                     alone for HTTP",
                    "The two were not refused before: `--stdio --port 8080` served HTTP and \
                     reported success, ignoring one of the two flags it was given",
                ]
            }
            // A batch line that cannot be parsed now refuses the whole
            // batch, so this is the one message a caller gets -- and the
            // documented-but-wrong `op` spelling made it the likely one.
            // Without these it was "Operation failed" and an empty
            // suggestions array.
            LitError::General(msg) | LitError::IO(msg)
                if msg.contains("is not a readable operation") =>
            {
                vec![
                    "Each line is one JSON object with a `command` field and an `args` object: \
                     {\"command\": \"add\", \"args\": {\"files\": [\"a.txt\"]}}",
                    "The field is `command`, not `op` -- README.md and docs/DESIGN.md showed \
                     `op` until 3.0.0, and a line spelled that way has no command at all",
                    "A line that cannot be read refuses the whole batch rather than being \
                     skipped, because a skipped line used to leave the summary reporting \
                     success for a batch that had silently lost an operation",
                ]
            }
            LitError::General(msg) if msg.contains("is not a batch command") => {
                vec![
                    "The message lists every accepted command; `batch --dry-run` checks a \
                     whole stream of them without running any",
                    "A batch command is not the same set as the CLI subcommands: only add, \
                     commit, status, branch, checkout, log and snapshot can appear in a batch",
                ]
            }
            LitError::General(msg) | LitError::IO(msg)
                if msg.contains("longer than the") && msg.contains("byte limit") =>
            {
                vec![
                    "One operation per line, and each line is read under a fixed cap so a \
                     single unbounded line cannot exhaust memory",
                    "An oversized line refuses the batch rather than being skipped, for the \
                     same reason an unparseable one does",
                ]
            }
            // A lease conflict calls for a different response than any
            // other failure -- wait, or pick another path -- and it arrived
            // as "Operation failed" with no suggestions, so an agent could
            // not tell which it was.
            LitError::General(msg) if msg.contains("is leased by agent") => {
                vec![
                    "Another agent holds this path until the timestamp in the message; \
                     `swarm lease-list` shows every lease and whether it has expired",
                    "An expired lease does not block: acquiring the same path after its \
                     `expires_at` succeeds without a release",
                    "The lease is advisory -- no write path consults it -- so this refusal is \
                     a convention between agents, not enforcement",
                ]
            }
            LitError::General(msg) if msg.contains("could not be read on the remote") => {
                vec![
                    "The remote branch could not be read, so whether the remote already \
                     has it is unknown and the push is refused rather than treated as a \
                     new branch",
                    "`ironvcs peer list` or `ironvcs fetch <remote>` will show whether the \
                     remote is reachable at all",
                    "`--force` overrides the fast-forward check; it does not make the \
                     remote ref readable, and on a file:// remote nothing else protects \
                     remote history",
                ]
            }
            LitError::General(msg) if msg.contains("branch(es) could not be deleted") => {
                vec![
                    "The message names the branches that were deleted; `clean` does not \
                     restore them, so re-create any that were wanted",
                    "`ironvcs clean --dry-run` lists what would be removed without \
                     removing anything",
                ]
            }
            LitError::General(msg) if msg.contains("carried no text in either the OpenAI") => {
                vec![
                    "The provider answered, but in neither the OpenAI nor the Anthropic \
                     response shape, so there is no generated text to return",
                    "Check `provider` and `endpoint` in the repository's AI config against \
                     the service being called; a wrong provider still gets a well-formed \
                     answer, of the wrong shape",
                    "Unsetting the API key environment variable (IRONVCS_AI_API_KEY by \
                     default) makes `ai commit-message` compose locally, with no provider \
                     call at all",
                ]
            }
            LitError::General(msg) if msg.contains("Cherry-pick conflict in") => {
                vec![
                    "The cherry-picked commit overlaps with changes already on HEAD, so nothing \
                     was committed and HEAD and the working tree were left unchanged",
                    hint!(
                        "Inspect the target commit with `{0} show <hash>` or `{0} diff` and apply \
                         the conflicting hunks manually"
                    ),
                ]
            }
            LitError::General(msg) if msg.contains("Revert conflict in") => {
                vec![
                    "Later commits on HEAD overlap with the commit being reverted, so nothing \
                     was committed and HEAD and the working tree were left unchanged",
                    hint!(
                        "Inspect the target commit with `{0} show <hash>` and revert the \
                         conflicting lines manually before committing"
                    ),
                ]
            }
            LitError::General(msg) if msg.contains("Cannot restack with uncommitted changes") => {
                vec![
                    "Restacking switches across stacked branches, so the working tree and index \
                     must be clean before starting",
                    hint!(
                        "Commit your changes with `{0} snapshot -m \"...\"` or shelve them with \
                         `{0} stash push`, then re-run `{0} stack restack`"
                    ),
                ]
            }
            LitError::General(msg) if msg.contains("Stack metadata contains a cycle") => {
                vec![
                    "One or more entries in `stack.json` form a circular base relationship, so \
                     parent-before-child ordering is impossible",
                    "Repair the `bases` map in `.ironvcs/stack.json` (or `.lit/stack.json`) so \
                     every stack terminates at a non-stacked root branch",
                ]
            }
            LitError::General(msg) if msg.contains("because its base branch") => {
                vec![
                    "A stacked branch still points to a base branch ref that no longer exists, \
                     so restacking aborted before moving any branch",
                    hint!(
                        "Run `{0} branch --all` and update `.ironvcs/stack.json` (or recreate the \
                         missing base branch) before running `{0} stack restack` again"
                    ),
                ]
            }
            LitError::General(msg) if msg.contains("whether any conflicts remain is unknown") => {
                vec![
                    "The merge conflict list cannot be parsed, so finalizing would commit \
                     the merge as resolved without having checked a single conflict",
                    "`status` shows the working tree; the merge state lives under the \
                     repository metadata directory and the conflict list can be inspected \
                     by hand",
                    "To abandon the merge instead, delete the merge state directory; the \
                     branch has not moved, so nothing is committed",
                ]
            }
            LitError::General(msg) if msg.contains("so the commit history is unknown") => {
                vec![
                    "HEAD exists but could not be read, so an empty log would claim this \
                     repository has no history rather than that its history is unreadable",
                    "`verify` reports which of the objects, refs, DAG and index can be \
                     read; an unreadable HEAD usually means the ref store or the \
                     encryption settings, not the commits",
                    "In an encrypted repository, check that the passphrase is available \
                     (--passphrase or IRONVCS_PASSPHRASE) and that the encryption config \
                     still parses",
                ]
            }
            LitError::General(msg)
                if msg.contains("encryption config of this repository cannot be read") =>
            {
                vec![
                    "The encryption settings are present but unparseable, so whether this \
                     repository's contents are encrypted is unknown; it is refused rather \
                     than treated as unencrypted, which would write plaintext",
                    "The config is `encryption.toml` in the repository metadata \
                     directory; restore it from backup or repair the TOML by hand",
                    "`enabled`, `key_file`, `fips_mode` and `cache_timeout_secs` are the \
                     only keys it holds, and an absent file means encryption is off -- a \
                     present but broken one does not",
                ]
            }
            LitError::General(msg)
                if msg.contains("holding changes that are not in any commit") =>
            {
                vec![
                    "Nothing was changed -- the branch was not switched and no file \
                     was written",
                    // The authored message names the files, and `user_message`
                    // sanitizes it away; a suggestion is `&'static str` and
                    // cannot carry them either. Point at the command that
                    // already publishes exactly these paths rather than
                    // leaving the caller to guess which files are meant.
                    hint!(
                        "`{} status` lists the files this refers to, across its \
                         `staged`, `modified` and `untracked` fields"
                    ),
                    hint!(
                        "`{} stash` puts the changes aside and makes the checkout \
                         safe; committing them works too"
                    ),
                    "Staging alone is not enough and does not lift this refusal: a \
                     checkout rebuilds the index, which destroys the only reference to \
                     the staged blob",
                    "`--force` discards the changes. They are in no commit, so after \
                     that there is nothing to recover them from",
                ]
            }
            // Both `load_workspace` refusals share this phrase.
            LitError::General(msg) if msg.contains("virtual branches are defined is unknown") => {
                vec![
                    "Nothing was changed. `workspace create` rewrites the whole \
                     workspace file, so an unreadable one is refused rather than \
                     replaced by a file holding only the new branch",
                    hint!(
                        "The underlying branch refs are untouched by this refusal -- \
                         `{} branch` still lists them"
                    ),
                    "Repair or delete the workspace file; deleting it loses the virtual \
                     branch grouping and the per-branch file assignments, but no commit \
                     and no ref",
                ]
            }
            // All three `load_oplog` refusals share this phrase.
            LitError::General(msg) if msg.contains("so the undo history is unknown") => {
                vec![
                    "Nothing was changed: an unreadable log is refused rather than \
                     overwritten, because recording an operation rewrites the whole \
                     file",
                    "`commit` and `reset` still succeed with an unreadable log -- \
                     they warn on stderr and leave it alone, so no work is blocked \
                     by this",
                    "Removing the operation log loses the undo history but nothing \
                     else; it is a record of operations, not a copy of any data",
                ]
            }
            LitError::General(msg)
                if msg.contains("so which files still need encrypting is unknown") =>
            {
                vec![
                    "Nothing was changed -- migration refuses rather than encrypting \
                     part of the repository and reporting all of it",
                    "A directory under the repository metadata could not be listed; the \
                     message names it, and it is usually a permissions problem",
                    "Objects left in plaintext by a partial migration would not be \
                     reported anywhere, which is why this cannot skip them",
                ]
            }
            LitError::General(msg)
                if msg.contains("so which branches and tags need migrating is unknown") =>
            {
                vec![
                    "Nothing was changed. This refusal exists because the step after it \
                     deletes the loose ref files, so an empty list here used to mean \
                     every branch and tag was deleted without being migrated",
                    hint!("`{} verify` reports whether the ref store can be read"),
                    "Fix the underlying read error before migrating; the refs are still \
                     where they were",
                ]
            }
            LitError::General(msg)
                if msg.contains("they were not written into the encrypted index") =>
            {
                vec![
                    "No ref has been deleted -- migration stopped at that point",
                    "Only heads/, tags/ and remotes/ are migrated into the encrypted \
                     index; a loose ref anywhere else under refs/ would be deleted \
                     without a copy existing",
                    "Move those refs under one of the three migrated prefixes, or delete \
                     them if they are stale, then run the command again",
                ]
            }
            LitError::General(msg)
                if msg.contains("so which patterns are tracked by LFS is unknown") =>
            {
                vec![
                    "The attributes file is present but unreadable, which is not the \
                     same as no patterns being tracked. The error names the file; it is \
                     `.ironvcsattributes`, or `.litattributes` in a repository that \
                     still has the older name",
                    "The usual cause on Windows is a UTF-16 file: PowerShell's `>` and \
                     `Out-File` write UTF-16 by default. Re-save it as UTF-8",
                ]
            }
            LitError::General(msg) if msg.contains("would discard every line already in it") => {
                vec![
                    "Nothing was written -- the attributes file is unchanged",
                    "This command rewrites that file whole, so it cannot proceed without \
                     reading what is already there; your non-LFS lines would be lost",
                    "The usual cause on Windows is a UTF-16 file: PowerShell's `>` and \
                     `Out-File` write UTF-16 by default. Re-save it as UTF-8",
                ]
            }
            LitError::General(msg)
                if msg.contains("permitted paths of that profile are unknown") =>
            {
                vec![
                    "A registered profile overrides the built-in with the same id, so \
                     skipping an unparseable one would report the built-in's trust level \
                     as this profile's",
                    "Repair that JSON file, or remove it to fall back to the built-in \
                     profile deliberately rather than silently",
                    hint!(
                        "`{} agent-profile list` is refused for the same reason: the \
                         list it returned would not be the set of profiles in effect"
                    ),
                ]
            }
            LitError::General(msg)
                if msg.contains("so which files still need re-encrypting is unknown") =>
            {
                vec![
                    "Nothing was changed -- the rotation refused before deriving the new \
                     key, so the old passphrase still works",
                    "A directory under the repository metadata could not be listed, \
                     usually a permissions problem; the message names it",
                    "This has to refuse rather than skip: rotation deletes the old key \
                     file when it finishes, so anything it fails to re-encrypt would be \
                     left under a passphrase that no longer exists",
                ]
            }
            // Both of the refusals raised after the key file has been written.
            // The message itself names what is on disk, because what that is
            // differs between them; what is common is that the new passphrase
            // is already the repository's key.
            LitError::General(msg) if msg.contains("while finishing rotation") => {
                vec![
                    "The key file already holds the new passphrase, so the old one is \
                     no longer the repository's key -- do not run `rotate-key` again \
                     with it",
                    "Rotation cannot be unwound from here; what recovers the repository \
                     is finishing it, and the message names exactly what is left on \
                     disk and what to do with each piece",
                    "Until that is done the repository is part-rotated: reads of the \
                     files still holding old-passphrase content will fail to decrypt",
                ]
            }
            LitError::General(msg)
                if msg.contains("whether this repository is already encrypted is unknown") =>
            {
                vec![
                    "The key file is missing and the index cannot be read, so it is not \
                     known whether a new key would be a first key or would strand \
                     existing data",
                    "Restore the key file from backup, or point `key_file` in \
                     `encryption.toml` at wherever it now lives",
                    "A repository that still holds plaintext is allowed to create a key; \
                     this refusal means the index could not be read either way",
                ]
            }
            LitError::General(msg) if msg.contains("Passphrase must include at least") => {
                vec![
                    "The passphrase was rejected by the complexity policy before any \
                     repository data was touched; nothing was encrypted or changed",
                    "Use at least three of: uppercase, lowercase, digits, special \
                     characters",
                    "Pass it with --passphrase, or set IRONVCS_PASSPHRASE to keep it out \
                     of the shell history",
                ]
            }
            LitError::General(msg) if msg.contains("No new passphrase supplied") => {
                vec![
                    "Non-interactive rotation never reuses IRONVCS_PASSPHRASE as the new passphrase",
                    "Provide the replacement passphrase via --new-passphrase-file <path>, \
                     IRONVCS_NEW_PASSPHRASE, or IRONVCS_NEW_PASSPHRASE_FILE",
                ]
            }
            LitError::General(msg) if msg.contains("while a transaction is in progress") => {
                vec![
                    "Commit or roll back the active transaction (`tx commit` or `tx rollback`) \
                     before changing repository encryption keys",
                ]
            }
            LitError::General(msg) if msg.contains("lease file for") => {
                vec![
                    "The lease file is unreadable, so whether another agent holds the path \
                     is unknown and the acquire is refused rather than granted",
                    "`swarm lease-list` reports the leases that can be read; delete the \
                     unreadable file only if you know no agent is working on that path",
                ]
            }
            LitError::General(msg) if msg.contains("is required and was not sent") => {
                vec![
                    "A required argument was missing; the message names which one",
                    "`tools/list` reports which arguments each tool requires and what types \
                     they take",
                ]
            }
            LitError::General(msg) if msg.contains("`index` must be a non-negative integer") => {
                vec![
                    "`index` must be a JSON number, not a string: `2`, not `\"2\"`",
                    "A wrongly typed `index` is refused rather than ignored, because ignoring \
                     it would act on the most recent entry instead of the one asked for",
                ]
            }
            // The accepted keys are a closed set in config.rs, so an unknown
            // one can simply be answered with the list. Without this the
            // caller got "Operation failed" and no way to discover them.
            LitError::General(msg) | LitError::Config(msg)
                if msg.contains("Unknown configuration key") =>
            {
                vec![
                    "`config show` lists every readable key; `config get` reads exactly \
                     the keys it lists, and nothing else",
                    "Only airgap.enabled and airgap.strict_mode can be set; the rest are \
                     read-only here",
                ]
            }
            LitError::General(msg) if msg.contains("has no prior state to return to") => {
                vec![
                    "This is the first commit on the branch, so there is no earlier commit for \
                     the branch to point at",
                    "To discard it, delete the branch; to replace its content, commit again on \
                     top and `undo` that instead",
                ]
            }
            // A git export that cannot name a HEAD.
            LitError::General(msg) | LitError::Repository(msg)
                if msg.contains("which is not a git repository") =>
            {
                vec![
                    "A git repository needs a HEAD naming either a branch ref or a commit, and the export could not produce one",
                    "This used to be skipped silently, leaving a destination with no HEAD at all and a response saying the export succeeded",
                    "Export from a branch that is itself being exported, or check that the commit HEAD is on reached the destination",
                ]
            }
            // An AI provider with no client. `Config` is sanitized to
            // "Configuration error" without an arm here.
            LitError::Config(msg) | LitError::General(msg)
                if msg.contains("which this tool has no client for") =>
            {
                vec![
                    "The configured AI provider is not one this tool can talk to; the message names the ones it can",
                    "It is refused rather than defaulted: the default was OpenAI's endpoint and bearer-token header whatever the provider said, so a typo sent the API key and the prompt to a third party",
                    "For an OpenAI-compatible service, set `provider` to openai and `endpoint` to its URL",
                    "Nothing was sent by the refusal",
                ]
            }
            // A remote URL whose scheme has no transport.
            LitError::General(msg) | LitError::Network(msg)
                if msg.contains("which this tool has no transport for") =>
            {
                vec![
                    "The scheme in that URL is not one this tool can fetch from or push to; the message lists the ones it can",
                    "`ironvcs://` and `lit://` are the same native protocol under two names; both work",
                    "A local remote needs no scheme at all -- a plain path is enough",
                    "Nothing was recorded, so there is no remote to remove",
                ]
            }
            // Commit refusing an unreadable transaction state.
            LitError::General(msg) | LitError::InvalidInput(msg)
                if msg.contains("the transaction state file is missing or cannot be parsed") =>
            {
                vec![
                    "`tx rollback` clears the transaction lock even when this file cannot be read, so it is the way out",
                    "Nothing was committed by this call; every command writes straight to the repository, so work already done is already durable",
                    "A commit is refused rather than assumed because committing asserts the transaction's work is accounted for, and an unreadable state file is not evidence of that",
                ]
            }
            // `reword --target` refusals (must precede the broader `is not an ancestor of`
            // rebase arm below so `reword` emits its own branch-history advice).
            LitError::InvalidInput(msg)
                if msg.contains(
                    "Target commit is not an ancestor of HEAD on the current first-parent history",
                ) =>
            {
                vec![
                    "`reword --target` can only rewrite HEAD or an ancestor on the current first-parent history",
                    "Run `ironvcs log --oneline` to inspect commits on the current branch; nothing was changed",
                ]
            }
            LitError::InvalidInput(msg)
                if msg.contains(
                    "Cannot reword across a merge commit between the target and HEAD",
                ) =>
            {
                vec![
                    "A merge commit lies between the target commit and HEAD, so linear replay cannot preserve the merge topology automatically",
                    "Checkout the branch before the merge or reword commits after the merge; nothing was changed",
                ]
            }
            LitError::InvalidInput(msg) if msg.contains("Target revision is not a commit") => {
                vec![
                    "`reword --target` requires a branch, tag, `HEAD~N`, or full commit hash pointing to a commit object",
                    "Run `ironvcs log --oneline` to find a valid commit hash; nothing was changed",
                ]
            }
            LitError::InvalidInput(msg) if msg.contains("Base revision is not a commit") => {
                vec![
                    "`absorb --base` requires a branch, tag, `HEAD~N`, or full commit hash pointing to a commit object",
                    "Run `ironvcs log --oneline` to find a valid base commit; nothing was changed",
                ]
            }
            // `clone --branch / --rev / --depth` refusals.
            LitError::InvalidInput(msg) | LitError::General(msg)
                if msg.contains("Clone depth must be at least 1") =>
            {
                vec![
                    "`--depth` must be a positive integer (>= 1), representing the number of commits to fetch",
                    "Omit `--depth` to fetch full history, or pass `--depth 1` for a single-commit shallow clone",
                ]
            }
            LitError::InvalidInput(msg)
                if msg.contains("Cannot specify both --branch and --rev on clone") =>
            {
                vec![
                    "Pass either `--branch <name>` (checks out a local tracking branch) or `--rev <rev>` (detached HEAD at a specific commit or tag), not both",
                ]
            }
            LitError::General(msg) if msg.contains("Remote branch '") => {
                vec![
                    "The requested `--branch` name does not exist on the remote repository",
                    "Omit `--branch` to clone the remote's default branch, or verify the branch name on the remote",
                ]
            }
            LitError::InvalidInput(msg) if msg.contains("Remote revision '") => {
                vec![
                    "`clone --rev` accepts a remote branch name, a remote tag name, or a full hexadecimal commit hash",
                    "Verify the revision exists on the remote; nothing was left behind on disk",
                ]
            }
            LitError::InvalidInput(msg) if msg.contains("Clone --rev target is not a commit") => {
                vec![
                    "The hash named by `--rev` exists on the remote, but is not a commit or tag pointing to a commit",
                    "Pass a commit hash, branch, or tag name to `ironvcs clone --rev`",
                ]
            }
            // Machine token (`ironvcs server token`) refusals.
            LitError::Config(msg)
                if msg.contains("Machine tokens cannot hold the admin role")
                    || msg.contains("Cannot mint a '") =>
            {
                vec![
                    "Machine tokens default to `reader` and may hold at most `maintainer` (never `admin`), and cannot exceed their owner account's role",
                    "Mint the token with `--role reader`, `--role contributor`, or `--role maintainer` matching or below the owner's role",
                ]
            }
            LitError::Config(msg)
                if msg.contains("Token expiration must be at least 1 day")
                    || msg.contains("Token expiration must be at most ") =>
            {
                vec![
                    "Omit `--expires-days` for a non-expiring revocable token, or pass a positive integer between 1 and 3650 days",
                ]
            }
            LitError::Config(msg)
                if msg.contains("Token label must be 1 to ")
                    || msg.contains("Token label may contain only ASCII letters") =>
            {
                vec![
                    "Pass a 1-64 character `--label` containing only ASCII letters, digits, and `- _ . @ /`",
                ]
            }
            LitError::Config(msg) if msg.contains("Unknown machine token '") => {
                vec![
                    "No machine token with that ID exists in the token store",
                    "Run `ironvcs server token list` to view active and revoked token IDs",
                ]
            }
            // UCAN capability authorization refusals.
            LitError::General(msg) | LitError::InvalidInput(msg)
                if msg.contains("UCAN authorization denied") =>
            {
                vec![
                    "This repository requires a cryptographically verified ML-DSA-87 UCAN token granting the requested `(resource, action)` capability",
                    "Issue or delegate a token (`ironvcs ucan issue` / `ironvcs ucan delegate`), verify it with `ironvcs ucan verify`, and pass it via `IRONVCS_UCAN` or store it in `.ironvcs/ucan/`",
                    "Check enforcement roots and registered issuer public keys with `ironvcs ucan policy show`",
                ]
            }
            LitError::InvalidInput(msg) if msg.contains("Public key does not match DID") => {
                vec![
                    "The supplied ML-DSA-87 public key hex does not hash to the given DID identifier",
                    "Inspect the identity's DID and public key with `ironvcs did show`",
                ]
            }
            // The two rebase history refusals.
            LitError::General(msg) | LitError::InvalidInput(msg)
                if msg.contains("is not an ancestor of") =>
            {
                vec![
                    "The commits to replay could not be determined, so nothing was replayed and the branch has not moved",
                    "This is refused rather than guessed: replaying from the wrong point duplicates every shared commit under a new hash, and the duplicate history looks like real history",
                    "`log` on both the branch and its upstream shows where they actually diverge",
                ]
            }
            // `rebase`, `merge` and `converge` all reach this, and the guard
            // phrase is shared on purpose. The last line used to assert that
            // `merge` is refused here too, which was written while only
            // `rebase` refused: `merge` and `converge` took `None` for a
            // merge base and merged without one, which reverts every deletion
            // on either side and reports a clean merge. The claim is true as
            // of the commit that made it true, and the arm is now neutral
            // about which command the caller ran.
            //
            // That neutrality is exactly what made the next line wrong once.
            // It said "no ref has moved", which holds for `merge`, `rebase`
            // and `converge` — and not for `pull`, which runs `fetch` first
            // (`pull.rs:9`) and so reaches this refusal with the objects
            // already stored and the remote-tracking ref already moved. An
            // arm that is neutral about the command cannot be neutral about
            // what the commands did before they got here: `pull` is two
            // operations, and the first one succeeded. Say what is true of
            // every path, which is that the caller's own branch is untouched.
            LitError::General(msg) | LitError::InvalidInput(msg)
                if msg.contains("share no common commit") =>
            {
                vec![
                    "Both merging and rebasing need a point where the two histories meet: a merge to know what each side changed from, a rebase to know which commits are this branch's to replay",
                    "These two have none, so one of them is probably an unrelated repository that was fetched or imported into this one",
                    "No commit was created and the branch you are on has not moved. If you ran `pull`, its fetch half finished before this refusal: those objects are in the store and the remote-tracking ref has moved",
                    "This is refused rather than guessed, and there is no `--allow-unrelated` equivalent. Merging with no base reads a file deleted on one side as a file added on the other, so it would put back every deletion and report no conflict",
                    "`log` on both sides shows whether they have any commit in common",
                ]
            }
            // An explicitly named metadata path handed to `add`.
            LitError::InvalidInput(msg) | LitError::General(msg)
                if msg.contains("is inside a repository metadata directory") =>
            {
                vec![
                    "`.ironvcs/` and `.lit/` hold the repository's own objects, refs and index; they are not content and committing them would put a repository inside a repository",
                    "Nothing was staged, and the rest of the same `add` was not run",
                    "A walk such as `add .` skips these paths without refusing: this refusal is for a path named outright, where a silent skip reported as success is the thing worth avoiding",
                    "The check reads the path relative to the repository, so a repository that merely lives under a directory of that name stages normally",
                ]
            }
            // The strict query-parameter refusals. `InvalidInput` has no
            // arm of its own anywhere in this match, so without this one the
            // authored text is replaced by the generic input message and the
            // caller never learns which parameter was wrong.
            LitError::InvalidInput(msg) | LitError::General(msg)
                if msg.contains("A query parameter that is not understood is refused") =>
            {
                vec![
                    "A GET parameter was sent with a value the route could not read; the message names it and what it accepts",
                    "Booleans accept true/false, 1/0, yes/no and on/off; an absent boolean is false",
                    "It is refused rather than replaced by a default, because a default answers a different question and would be reported as success",
                    "`GET /api/v1` lists the endpoints and their parameters",
                ]
            }
            LitError::InvalidInput(msg) | LitError::General(msg)
                if msg.contains("A one-sided comparison is refused") =>
            {
                vec![
                    "`ref2` needs `ref1`: a comparison has two sides and only one was given",
                    "Send both to compare two commits, or neither to diff the working tree",
                    "This used to diff the working tree and report success, so a request naming one commit was answered with a different comparison entirely",
                ]
            }
            // CAD assembly review & validation refusals (`ironvcs cad`).
            LitError::InvalidInput(msg)
                if msg.contains("native and STEP exchange were not reconciled")
                    || msg.contains("exchange bounds disagree")
                    || msg.contains("exchanges must be an object") =>
            {
                vec![
                    "The CAD bundle's `exchanges` block failed reconciliation (`reconciled` must be true and `worst_bbox_mm` must be in `0..=0.05` mm)",
                    "Fix any STEP/native geometry discrepancy, re-export the bundle, and re-run `ironvcs cad validate <bundle>`",
                ]
            }
            LitError::InvalidInput(msg)
                if msg.contains("mesh bounds differ from the report")
                    || msg.contains("mesh differs from solid list")
                    || msg.contains("GLB is missing a named solid")
                    || msg.contains("unexpected GLB scene")
                    || msg.contains("unexpected body transform")
                    || msg.contains("bad GLB array")
                    || msg.contains("short GLB")
                    || msg.contains("empty mesh") =>
            {
                vec![
                    "Each named solid in `review.json` must match a Z-up millimetre mesh in `model.glb` (root scale 0.001, X-rotation -90 deg, no extra child transforms) with per-axis bounds reconciled within 0.33 mm",
                    "Re-export `model.glb` and `review.json` together from the same CAD revision and verify with `ironvcs cad validate <bundle>`",
                ]
            }
            LitError::InvalidInput(msg)
                if msg.contains("duplicate JSON field")
                    || msg.contains("Invalid JSON:")
                    || msg.contains("Trailing JSON data:")
                    || msg.contains("unsupported bundle")
                    || msg.contains("owners do not match solids")
                    || msg.contains("Bundle missing")
                    || msg.contains("expected a regular file")
                    || msg.contains("bad wall")
                    || msg.contains(" has unexpected fields ")
                    || msg.contains(" is missing ") =>
            {
                vec![
                    "A CAD bundle must contain regular, non-symlink `review.json` (version 1, strict JSON with no duplicate keys or unexpected fields) and `model.glb` files",
                    "Run `ironvcs cad validate <bundle>` to verify the bundle structure before comparing or reviewing",
                ]
            }
            LitError::InvalidInput(msg)
                if msg.contains("invalid attachment URL")
                    || msg.contains("incomplete attachments")
                    || msg.contains("invalid run link")
                    || msg.contains("invalid commit revision")
                    || msg.contains("unsupported manifest version")
                    || msg.contains("Invalid review manifest:")
                    || msg.contains("Invalid attachments JSON:")
                    || msg.contains("oversize review") =>
            {
                vec![
                    "PR review comments are rebuilt strictly from a validated `manifest.json`; attachment URLs must use `https://github.com/user-attachments/assets/<uuid>` and cover every rendered frame",
                    "Check `manifest.json` and the attachments map, or pass `--missing-secret` for a text-only fallback comment",
                ]
            }
            LitError::InvalidInput(msg) if msg.contains("Head commit has no parent; specify") => {
                vec![
                    "The head revision is a root commit with no parent to compare against",
                    "Pass `--base <ref>` to name an explicit base revision for `ironvcs cad review`",
                ]
            }
            // The native-transport scheme refusal. Before this arm the
            // caller got "Operation failed" and the two generic suggestions,
            // so a refusal of `ironvcs://` -- the scheme this project writes --
            // looked identical to any other failure.
            LitError::General(msg) | LitError::InvalidInput(msg)
                if msg.contains("is not a native-transport scheme") =>
            {
                vec![
                    "LAN operations accept `ironvcs://` and `lit://`, which are the same protocol under two names",
                    "`http://`, `https://`, `ssh://` and `file://` remotes are not checked by the LAN host allowlist and are added without it",
                    "The host allowlist itself is in ~/.ironvcsconfig (or ~/.litconfig)",
                    "Nothing was recorded by the refusal",
                ]
            }
            // The revision parser's refusals. `core::revision` replaced three
            // copies of a parser that resolved `HEAD~abc` to `HEAD~1` and
            // reported success; the refusals that replaced that default are
            // only worth anything if the caller can read them, and `Display`
            // sanitizes every `General` without an arm here.
            LitError::General(msg) if msg.contains("is not a number. Nothing was changed") => {
                vec![
                    "The text after `HEAD~` must be a number of commits to go back",
                    "`HEAD~` and `HEAD^` alone mean one commit back; `HEAD~3` means three",
                    "This used to resolve to one commit back and report success, so a typo moved a ref to a commit that was never named",
                    "Nothing was changed by the refusal",
                ]
            }
            LitError::General(msg) if msg.contains("names parent number") => {
                vec![
                    "`HEAD^N` means two different things: in git it is the Nth parent of a merge commit, and this tool used to read it as N commits back",
                    "Write `HEAD~N` for N commits back, which both tools agree on",
                    "Nothing was changed by the refusal",
                ]
            }
            LitError::General(msg) if msg.contains("but history ends after") => {
                vec![
                    "The revision asks for more commits back than this branch has",
                    "`log --oneline` shows how far back history goes",
                    "Nothing was changed by the refusal",
                ]
            }
            LitError::General(msg)
                if msg.contains("it is not a branch, not a tag, and not a full commit hash") =>
            {
                vec![
                    "That revision is not a branch, not a tag, and not a full commit hash",
                    "`branch` and `tag` list what exists; `log --oneline` lists commits",
                    "A commit hash must be given in full: the object store resolves no prefixes, so a short hash is never found",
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
            // The identity's private key fails closed: encryption is on and
            // the key cannot be used, so nothing was written. Without an arm
            // here the whole refusal arrives as "Operation failed", and the
            // obvious reading of that -- try again, or generate a different
            // identity -- is wrong in both directions. The caller needs to
            // know there is no half-written identity to clean up, and that
            // the fix is a passphrase rather than anything about `did`.
            LitError::General(msg)
                if msg.contains("rather than stored unencrypted")
                    || msg.contains("Failed to encrypt the identity")
                    || msg.contains("did not come back encrypted") =>
            {
                vec![
                    "This repository has encryption enabled, so an identity's private key is \
                     encrypted at rest -- and the key could not be used, so nothing was written",
                    "No identity file was created and nothing was left half-written; the \
                     refusal is deliberate, because a signing key in the clear in a repository \
                     configured against it is worse than no identity",
                    "Set IRONVCS_PASSPHRASE or IRONVCS_PASSPHRASE_FILE and run the command \
                     again",
                    "To store the key in the clear instead, set enabled = false in \
                     .ironvcs/encryption.toml; `did generate` then warns that the key is \
                     unencrypted rather than refusing",
                ]
            }
            // `migrate-encryption` found a `did.json` it could not parse.
            // Encrypting it anyway would produce a file that decrypts to
            // garbage, so the damage would only surface at the next
            // `did show` -- long after the command reported success.
            LitError::General(msg) if msg.contains("left unchanged rather than encrypted") => {
                vec![
                    ".ironvcs/identity/did.json is not a keypair this version can read, so it \
                     was left exactly as it was rather than encrypted",
                    "Everything else in the repository was migrated; only the identity was \
                     skipped",
                    "Move the file aside and run `did generate` for a new identity, or restore \
                     it from backup and run `migrate-encryption` again",
                ]
            }
            // Asking to encrypt an identity in a repository that does not
            // encrypt anything. The fix is a config key, which the sanitized
            // phrase cannot name.
            LitError::General(msg) if msg.contains("so the identity cannot be encrypted") => {
                vec![
                    "Encryption is not enabled for this repository, so there is no key to \
                     encrypt the identity with",
                    "Set enabled = true in .ironvcs/encryption.toml, then run \
                     `migrate-encryption`, which encrypts the identity along with the objects, \
                     refs and index",
                    "Until then the key is protected by owner-only file permissions and \
                     nothing else",
                ]
            }
            // Below the three identity arms, not above them, and that order is
            // load-bearing: the identity refusals carry the inner failure's
            // text, so "... the identity was not written rather than stored
            // unencrypted: Encryption not initialized" matches this guard too.
            // Placed first it won, and a `did generate` that wrote nothing
            // came back advising the caller to set a passphrase and check
            // encryption.toml -- true, and silent about the only fact that
            // distinguishes this failure from every other locked-repository
            // one. A test asserting on the text is what caught it; one
            // asserting `is_err()` would not have.
            LitError::General(msg) | LitError::IO(msg)
                if msg.contains("Encryption not initialized") =>
            {
                vec![
                    "Set IRONVCS_PASSPHRASE or IRONVCS_PASSPHRASE_FILE to unlock the repository",
                    "Check encryption settings in .ironvcs/encryption.toml (.lit/ in a repository that has not been migrated)",
                ]
            }
            // ---------------------------------------------------------------
            // Names the caller got wrong. These are the most recoverable
            // errors in the tool -- the caller typed something, and the fix is
            // to type a different thing -- and every one of them arrived as a
            // bare sanitized phrase. Each suggestion names the command that
            // lists the available names, so one call gets the caller unstuck.
            //
            // The guards are anchored rather than `contains`, because a
            // substring like "not found" matches half the errors in the
            // codebase and would answer an object-store failure with advice
            // about remotes.
            // ---------------------------------------------------------------
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("Remote '") && msg.ends_with("' not found") =>
            {
                vec![
                    "No remote by that name is configured in this repository",
                    "`remote list` shows every configured remote and its URL",
                    "Add it with `remote add <name> <url>` if it should exist",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("Remote '") && msg.ends_with("' already exists") =>
            {
                vec![
                    "A remote by that name is already configured, so it was not added again",
                    "`remote list` shows its current URL",
                    "To point it elsewhere, `remote remove <name>` then `remote add <name> <url>`",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("Reference '") && msg.ends_with("' not found") =>
            {
                vec![
                    "No branch, tag or remote-tracking ref by that name exists here",
                    "`branch` lists local branches, `branch --all` includes remote ones, \
                     `tag --list` lists tags",
                    "`log` prints full commit hashes, which may be given in place of a ref name",
                ]
            }
            // Exact, because "Remote HEAD not found" is a different condition
            // with a different fix and a suffix guard would capture it.
            LitError::General(msg) | LitError::Repository(msg) if msg == "HEAD not found" => {
                vec![
                    "This repository's HEAD is missing, so it has no current branch or commit",
                    "`verify` reports which of the objects, refs, DAG, index and pack checksums can be read, which is how to tell a missing HEAD from a damaged store",
                    "Do not run `init` over it -- HEAD is data, not configuration; restore from \
                     a backup",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg == "Remote HEAD not found" =>
            {
                vec![
                    "The remote at this URL has no HEAD, so it is not an IronVCS repository, \
                     or the URL points somewhere else",
                    "`remote list` shows the URL recorded for each remote",
                    "Check that the URL names the repository itself and not a parent directory",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("Branch '") && msg.ends_with("' not found locally") =>
            {
                vec![
                    "There is no local branch by that name, so there is no tip to push",
                    "`branch` lists local branches",
                    "Create it with `branch <name>` or `checkout -b <name>`, then push again",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("Branch '") && msg.ends_with("' already exists") =>
            {
                vec![
                    "A branch by that name exists, and creating one does not move it",
                    "`branch` lists the local branches",
                    "To move it deliberately, `checkout <name>` and then `reset --hard <commit>`",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("tag '") && msg.ends_with("' already exists") =>
            {
                vec![
                    "A tag by that name exists, and creating a tag does not move an existing one",
                    "`tag --list` shows the tags and the commit each one names",
                    "Choose another name",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("Repository already exists at ") =>
            {
                vec![
                    "A repository is already at this path, so nothing was created or changed",
                    "`status` reports that repository's branch and state",
                    "To start a new one, run `init` in a different, empty directory",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("sandbox '") && msg.contains("' already exists at ") =>
            {
                vec![
                    "A sandbox with that name exists, and it was not replaced",
                    "`sandbox list` shows the sandboxes this repository holds",
                    "Pass a different name to `sandbox init <name>`",
                ]
            }
            LitError::General(msg) | LitError::Repository(msg)
                if msg.starts_with("sandbox '") && msg.contains("' not found (expected at ") =>
            {
                vec![
                    "No sandbox by that name exists in this repository",
                    "`sandbox list` shows the ones that do",
                    "`sandbox init <name>` creates one from the current repository",
                ]
            }
            LitError::General(msg) if msg.starts_with("no command specified") => {
                vec![
                    "`sandbox run` needs the command to run, and none was given after the name",
                    "Use `sandbox run <name> -- <command> [args...]`",
                    "`sandbox list` shows the sandboxes you can run it in",
                ]
            }

            // ---------------------------------------------------------------
            // Multi-step operations caught mid-flight. These matter more than
            // the naming errors above, because the caller is not merely wrong
            // about a name -- it is stuck in a state it did not choose, and
            // "Operation failed" gives it nothing to act on. What each of
            // these says about how to get unstuck was read out of the code,
            // not assumed from how git behaves.
            // ---------------------------------------------------------------
            LitError::General(msg) if msg.contains("No rebase in progress") => {
                vec![
                    "No rebase is running, so `--continue` and `--abort` have nothing to act on",
                    "Start one with `rebase <base> -i`, then edit the todo under the rebase \
                     state directory before continuing",
                    "A rebase that finished or aborted removes its state directory, so the \
                     absence of one is the normal case",
                ]
            }
            LitError::General(msg)
                if msg.contains("Failed to read rebase todo")
                    || msg.contains("Failed to parse rebase todo")
                    || msg.contains("Failed to read rebase state") =>
            {
                vec![
                    "The rebase state directory is missing a file or holds invalid JSON, so \
                     `--continue` cannot replay anything",
                    "The branch ref only moves at the very end of `--continue`, so it still \
                     points where it did before the rebase started -- nothing is lost yet",
                    "Repair the file and retry, or delete the rebase state directory to abandon \
                     the rebase",
                ]
            }
            LitError::General(msg) if msg.contains("Unknown rebase action") => {
                vec![
                    "An action in the rebase todo is not one `--continue` replays: only pick \
                     (p), reword (r) and drop (d) are supported -- there is no `edit`",
                    "Change that entry and run `rebase <base> --continue`",
                    "This fails before the branch ref is written, so retrying is safe",
                ]
            }
            LitError::General(msg)
                if msg.contains("a merge is already in progress and is waiting on conflicts") =>
            {
                vec![
                    "The conflicts from the earlier merge are still unresolved, and starting \
                     another merge would discard them",
                    "Finish it: settle each file with `resolve <file> --strategy=ours` or \
                     `--strategy=theirs`, then `resolve --continue`",
                    "There is no `merge --abort`. To abandon the merge, delete the merge state \
                     directory under the repository metadata directory; the branch has not \
                     moved, so nothing is committed",
                ]
            }
            LitError::General(msg) if msg.contains("No merge in progress") => {
                vec![
                    "No merge or paused rebase is waiting on conflicts, so `resolve` has nothing \
                     to settle",
                    "Start one with `merge <branch>` or `rebase <base>`; when conflicts arise, \
                     settle them with `resolve <file> --strategy=ours` or `--strategy=theirs` and \
                     resume with `resolve --continue` or `rebase --continue`",
                ]
            }
            LitError::General(msg) if msg.contains("--strategy is required for resolve") => {
                vec![
                    "`--strategy=ours` keeps this branch's version of a conflicted file; \
                     `--strategy=theirs` takes the merged branch's",
                    "Settle one file with `resolve <file> --strategy=ours`, or all of them with \
                     `resolve --all --strategy=ours`",
                ]
            }
            LitError::General(msg)
                if msg.contains("Cannot use 'recursive' strategy for resolve") =>
            {
                vec![
                    "`recursive` is the strategy that produced the conflict, so it cannot \
                     settle one after the fact",
                    "Use `--strategy=ours` or `--strategy=theirs` per file",
                    "Nothing was written, so the conflict is still listed and can be settled \
                     with either",
                ]
            }
            LitError::General(msg)
                if msg.contains("Failed to read conflict state")
                    || msg.contains("Failed to parse conflict state")
                    || msg.contains("Failed to read conflicts")
                    || msg.contains("Failed to read MERGE_HEAD") =>
            {
                vec![
                    "The merge state (the conflict list, or MERGE_HEAD) is missing or unreadable",
                    "Both `resolve <file> --strategy=...` and `resolve --continue` read it, so \
                     neither can finish the merge while it is unreadable",
                    "Running `merge <branch>` again rewrites both if the merge still conflicts; \
                     no command repairs them in place",
                ]
            }
            LitError::General(msg) if msg.contains("unresolved conflict(s) remain") => {
                vec![
                    "`resolve --continue` commits the merge only once every conflict is settled",
                    "Settle each remaining file with `resolve <file> --strategy=ours` or \
                     `--strategy=theirs`, or all of them with `resolve --all --strategy=ours`",
                    "Editing a conflicted file by hand does not count: only a `--strategy` run \
                     removes its entry from the conflict list",
                ]
            }
            LitError::General(msg)
                if msg.contains("No conflict found for file")
                    || msg.contains("No conflicts to resolve") =>
            {
                vec![
                    "Only a path in the active conflict list can be settled with `resolve`",
                    "Check which paths remain conflicted, or settle all remaining paths with \
                     `resolve --all --strategy=ours` or `--strategy=theirs`",
                    "If no conflicts remain, finish with `resolve --continue` or `rebase --continue`",
                ]
            }
            LitError::General(msg) if msg.contains("rebase needs a base") => {
                vec![
                    "`rebase` takes the branch or commit to rebase onto: `rebase <base>`",
                    "`--abort` and `--continue` are the two forms that need no base",
                ]
            }

            // ---------------------------------------------------------------
            // Account-store refusals from `server user ...`. These are
            // `Config`, which `Display` reduces to "Configuration error" --
            // the least informative phrase in the tool, for the one area
            // where a mistake locks an operator out of their own server.
            // `Config` had no arm at all, so every one of these said nothing.
            //
            // The CLI edits the store file directly and needs no admin
            // session, so none of this suggests logging in.
            // ---------------------------------------------------------------
            LitError::Config(msg) if msg.starts_with("Unknown role '") => {
                vec![
                    "Roles are reader, contributor, maintainer and admin",
                    "The name is matched case-insensitively",
                ]
            }
            LitError::Config(msg)
                if msg == "Username must not be empty"
                    || msg
                        == "Username may contain only letters, digits, and the characters -_.@" =>
            {
                vec![
                    "A username may use only letters, digits and the characters -_.@",
                    "Pass the username as the first argument to `server user add`",
                ]
            }
            LitError::Config(msg)
                if msg.starts_with("Account '") && msg.ends_with("' already exists") =>
            {
                vec![
                    hint!(
                        "An account with that name is already in the store; `{} server user \
                           list` shows them"
                    ),
                    hint!(
                        "To change its password instead, run `{} server user password \
                           <username>`"
                    ),
                ]
            }
            // The limits are MIN_PASSWORD_LEN and MAX_PASSWORD_LEN in
            // src/server/auth.rs, and are repeated here as literals because
            // this function cannot format. `password_policy_limits_are_quoted
            // _correctly` fails if they drift.
            LitError::Config(msg)
                if msg.starts_with("Password must be at least ")
                    || msg.starts_with("Password must be at most ") =>
            {
                vec![
                    "A password must be between 15 and 256 characters",
                    "A passphrase of several words is the easiest way to clear the lower bound",
                    "Supply it by file or stdin rather than as an argument, so it stays out of \
                     shell history and the process list",
                ]
            }
            LitError::Config(msg)
                if msg == "Password must not contain the username"
                    || msg == "Password must not be a short repeated sequence" =>
            {
                vec![
                    "The password must not contain the username, ignoring case, and must not \
                     be a short sequence repeated to reach the length",
                    "Both checks look for a password that is long enough to pass and trivial \
                     to guess",
                ]
            }
            LitError::Config(msg) if msg.starts_with("No such account '") => {
                vec![
                    hint!("`{} server user list` shows the accounts in this store"),
                    "Usernames are matched case-insensitively, so the difference is not case",
                    "If the account is in another store, pass the path to it explicitly",
                ]
            }
            LitError::Config(msg) if msg.starts_with("Refusing to ") => {
                vec![
                    "The last enabled admin account cannot be demoted, disabled or removed, \
                     because doing so would leave the server with no way to administer it",
                    hint!(
                        "Add another admin first with `{} server user add <name> --role \
                           admin`, then repeat the command"
                    ),
                    "An account that is already disabled does not count, and may be removed \
                     freely",
                ]
            }
            LitError::Config(msg) if msg.starts_with("Account store is not valid JSON") => {
                vec![
                    "The account store file is not valid JSON, and it is not repaired \
                     automatically -- a half-parsed authorization file is worse than none",
                    "Restore it from a backup, or point the server at a different store",
                ]
            }

            LitError::Repository(msg) if msg.contains("not found") => {
                vec![
                    hint!("Run `{} init` to create a repository"),
                    "Check that you are in the correct directory",
                ]
            }
            LitError::Object(_) => {
                vec![
                    "Verify the object hash is correct",
                    hint!("`{} verify` reports whether the objects, refs, DAG, index and pack checksums read back"),
                ]
            }
            LitError::Network(_) => {
                vec![
                    hint!("Check the remote URL with `{} remote list`"),
                    hint!("Check network and airgap settings with `{} config show`"),
                ]
            }
            // A refused agent handshake is not a wrong passphrase, and saying
            // so sends the user to check the one thing that is not the problem.
            // What actually happened is that something other than the agent is
            // on the recorded port, usually because the agent died without
            // clearing its endpoint file.
            LitError::Encryption(msg) if msg.contains("could not prove it is the agent") => {
                vec![
                    hint!("Stop the stale agent with `{} agent stop`, then start a new one"),
                    "Nothing was sent to the process on that port",
                ]
            }
            // The commonest encryption failure there is, and it had no arm:
            // `EncryptionKey::load` returns this bare string, so it fell past
            // every guard to the fallback and the caller got guidance derived
            // from the error code rather than anything about passphrases. The
            // third line is the one worth having -- a key file written before
            // verification hashes cannot report a wrong passphrase at all, so a
            // caller who gets unreadable DATA instead of this message is not
            // looking at corruption.
            LitError::General(msg) | LitError::IO(msg) | LitError::Encryption(msg)
                if msg.contains("Invalid passphrase") =>
            {
                vec![
                    "The passphrase did not match the one this repository's key file was created with; nothing was read or written",
                    "Pass it with --passphrase, or set IRONVCS_PASSPHRASE or IRONVCS_PASSPHRASE_FILE to keep it out of the shell history",
                    "Repeated failures are rate-limited per key file, with a lockout after five; the counter is kept beside the key file and clears on a correct passphrase",
                ]
            }
            // Two distinct messages share this prefix: "(too short)" for a file
            // smaller than a salt plus a version byte, and "(unexpected size)"
            // for one that has those but not a whole verification hash. Both
            // mean the file on disk is not a key file this version can read, and
            // neither is a wrong passphrase, which is the distinction a caller
            // needs before reaching for a backup.
            LitError::General(msg) | LitError::IO(msg) | LitError::Encryption(msg)
                if msg.contains("Invalid key file format") =>
            {
                vec![
                    "The key file is present but its contents are not a key file of a size this version can read, so the passphrase was never the question",
                    "A version 2 key file contains 81 bytes including a 64-byte SHA-512 verifier. Restore the original file from backup because a new key cannot open existing data.",
                    "Version 1 accepts 49 bytes with a SHA-256 verifier or 17 bytes without a verifier.",
                ]
            }
            LitError::Encryption(_) => {
                vec![
                    "Verify passphrase is correct",
                    "Check encryption configuration",
                ]
            }
            // No arm matched this error.
            //
            // `user_message` is sanitized to a fixed phrase per code and the
            // authored text stays in `internal_message` for the log, so
            // `suggestions` is the only channel that reaches a caller. An
            // empty list here is a refusal that tells the caller nothing at
            // all, and that shipped three times in this release -- each time
            // as a new refusal written without its arm, and each time found
            // by driving the binary rather than by a test, because the
            // dead-guard test checks the opposite direction: an arm with no
            // message, not a message with no arm.
            //
            // Deriving the fallback from the code fixes the class rather
            // than the instances. A source scan counted roughly 130 refusal
            // literals with no matching arm -- approximate, because it is a
            // regex over `src/` and the arms use three different predicates
            // -- but the order of magnitude is the point: writing an arm for
            // each would have been the wrong answer, since most of those
            // messages are internal detail that `user_message` is right to
            // withhold. What was missing was a floor on what every caller
            // gets.
            _ => self.code().caller_guidance(),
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
            LitError::Detailed { inner, .. } => inner.fmt(f),
            LitError::Encryption(_) => write!(f, "Encryption operation failed"),
            LitError::IO(_) => write!(f, "I/O operation failed"),
            LitError::Config(_) => write!(f, "Configuration error"),
            LitError::Network(_) => write!(f, "Network operation failed"),
            LitError::Repository(_) => write!(f, "Repository operation failed"),
            LitError::Object(_) => write!(f, "Object operation failed"),
            LitError::Index(_) => write!(f, "Index operation failed"),
            LitError::InvalidInput(_) => write!(f, "Invalid input"),
            LitError::NotImplemented(_) => write!(f, "Feature not yet implemented"),
            LitError::General(_) => write!(f, "Operation failed"),
        }
    }
}

/// The caller-facing error object: `{code, message, suggestions, details?}`.
///
/// There were three byte-identical copies of this `json!` -- in
/// `formatter::format_error`, in `response.rs` and in the MCP server -- which
/// is the same shape as most of the defects in this release: two pieces of
/// code deriving one contract separately, with nothing driving both. Adding
/// `details` to two of three would have been the fourth instance.
///
/// Everything in here is sanitized: `error_code` is a fixed enum string,
/// `user_message` a fixed phrase per code, `suggestions` curated `'static`
/// text, and [`ErrorDetails`] narrow named fields checked by their
/// constructors. The authored text stays in `internal_message` for the log.
pub fn error_object(error: &LitError) -> serde_json::Value {
    let mut obj = serde_json::json!({
        "code": error.error_code(),
        "message": error.user_message(),
        "suggestions": error.suggestions(),
    });
    // Absent rather than null when there is nothing to say, matching the
    // `skip_serializing_if` convention the response structs use.
    if let Some(details) = error.details() {
        if !details.is_empty() {
            obj["details"] = serde_json::to_value(details).unwrap_or_default();
        }
    }
    obj
}

/// The human-readable rendering: the message, what it is about, then hints.
///
/// There were two byte-identical copies of this too, beside the two copies of
/// the JSON. Without it, `details` would have reached JSON callers and not the
/// person reading a terminal -- who is the one the `{cmd} status` suggestion
/// was written for in the first place.
pub fn error_human(error: &LitError) -> String {
    let mut out = format!("error: {}", error.user_message());
    if let Some(details) = error.details() {
        if !details.paths.is_empty() {
            out.push_str("\n\nfiles:");
            for path in &details.paths {
                out.push_str(&format!("\n  {}", path));
            }
        }
        if !details.names.is_empty() {
            out.push_str("\n\nnames:");
            for name in &details.names {
                out.push_str(&format!("\n  {}", name));
            }
        }
    }
    let suggestions = error.suggestions();
    if !suggestions.is_empty() {
        out.push_str("\n\nhint:");
        for s in suggestions {
            out.push_str(&format!("\n  {}", s));
        }
    }
    out
}

/// The HTTP answer for a failure: the status and the body, together.
///
/// Together on purpose. Both servers authored the status beside the body at
/// each call site, and every one of them wrote `500` -- so a malformed request
/// body and a corrupt object store were one answer, and a client that retries
/// 5xx had no way to learn that retrying could not help. Deriving both from the
/// code is the only way the two cannot disagree.
///
/// The `{"status":"error","error":{...}}` envelope is the one both servers
/// already sent, and `error.message` still says what it said; this adds the
/// code, the suggestions and the details alongside it.
pub fn error_http(error: &LitError) -> (u16, String) {
    let body = serde_json::json!({
        "status": "error",
        "error": error_object(error),
    })
    .to_string();
    (error.code().http_status(), body)
}

/// The full error envelope, for the paths that send one.
pub fn error_envelope(error: &LitError, command: &str) -> serde_json::Value {
    serde_json::json!({
        "status": "error",
        "command": command,
        "error": error_object(error),
    })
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

#[cfg(test)]
mod mcp_subcommand_tests {
    /// The suggestion text repeats the accepted subcommands as literals,
    /// because `suggestions()` returns `&'static str` and cannot format. A
    /// repeated list that nothing checks is the shape that produced four stale
    /// claims in this release, so the two are pinned together.
    #[test]
    fn mcp_subcommand_lists_match_the_suggestions() {
        for (tool, accepted) in [
            (
                "ironvcs_stash",
                crate::commands::mcp_serve::STASH_SUBCOMMANDS.as_slice(),
            ),
            (
                "ironvcs_config",
                crate::commands::mcp_serve::CONFIG_SUBCOMMANDS.as_slice(),
            ),
            (
                "ironvcs_undo",
                crate::commands::mcp_serve::UNDO_SUBCOMMANDS.as_slice(),
            ),
            (
                "ironvcs_cad",
                crate::commands::mcp_serve::CAD_SUBCOMMANDS.as_slice(),
            ),
            (
                "ironvcs_remote",
                crate::commands::mcp_serve::REMOTE_SUBCOMMANDS.as_slice(),
            ),
            (
                "ironvcs_bisect",
                crate::commands::mcp_serve::BISECT_SUBCOMMANDS.as_slice(),
            ),
        ] {
            let err = crate::errors::LitError::General(format!(
                "{}: `nonsense` is not a subcommand. Use one of: {}",
                tool,
                accepted.join(", ")
            ));
            let suggestions = err.suggestions();
            assert!(
                !suggestions.is_empty(),
                "{} has no suggestions arm, so an agent gets only \"Operation failed\"",
                tool
            );
            let text = suggestions.join(" ");
            // Only the tools with a dedicated arm can name their values; the
            // generic fallback points at `tools/list` instead, because
            // `suggestions()` returns `&'static str` and cannot format.
            if !text.contains("The message lists the subcommands") {
                for value in accepted {
                    assert!(
                        text.contains(value),
                        "the suggestion for {} does not mention the accepted value `{}`, so the \
                     handler and the advice have drifted: {:?}",
                        tool,
                        value,
                        suggestions
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod password_limit_tests {
    /// The suggestion for a rejected password quotes 15 and 256 as literals,
    /// because `suggestions()` cannot format. A literal copied out of another
    /// module is the shape that has already rotted twice in this file, so it
    /// is pinned rather than trusted.
    #[test]
    fn password_policy_limits_are_quoted_correctly() {
        let err = crate::server::auth::UserStore::check_password_policy("alice", "short")
            .expect_err("five characters must be rejected");
        let suggestions = crate::errors::LitError::Config(err).suggestions();
        assert!(
            suggestions
                .iter()
                .any(|s| s.contains("between 15 and 256 characters")),
            "the password arm did not fire, so the guard no longer matches the policy's \
             wording: {:?}",
            suggestions
        );
        assert_eq!(
            crate::server::auth::MIN_PASSWORD_LEN,
            15,
            "the suggestion text says 15; update both together"
        );
        assert_eq!(
            crate::server::auth::MAX_PASSWORD_LEN,
            256,
            "the suggestion text says 256; update both together"
        );
    }
}

/// Does any user-facing string carry a run of literal spaces?
///
/// A `\` at the end of a line in a Rust string literal removes the newline
/// *and* the next line's leading whitespace. A generator that rewrites such
/// a string without re-applying the continuation leaves that indentation
/// behind, and the message reaches the caller with a twenty-space gap in the
/// middle of a sentence.
///
/// This has happened three times in this release -- twice in the suggestion
/// text in this file, once in a `swarm lease-list` message -- and a scan then
/// found four more that nobody had re-read: a password help line in
/// `cli.rs`, a `migrate-layout` refusal, and two ontology descriptions that
/// agents read. It is invisible in review because the source looks correctly
/// indented; only the output is wrong. So it is checked instead.
#[cfg(test)]
mod http_status_tests {
    use super::*;

    #[test]
    fn every_produced_code_has_a_plausible_status() {
        for code in ErrorCode::PRODUCED {
            let status = code.http_status();
            assert!(
                (400..600).contains(&status),
                "{code:?} maps to {status}, which is not an error status"
            );
        }
    }

    #[test]
    fn a_recoverable_code_is_never_a_server_failure_except_where_a_retry_helps() {
        // The two have to agree, because `recoverable` is what an agent reads
        // to decide whether to try again and the status is what a plain HTTP
        // client reads for the same decision. The exceptions are deliberate:
        // `CryptoError`, `IoError` and `ConfigError` are the server's fault and
        // so 5xx, but they are still fixable by whoever runs it.
        for code in ErrorCode::PRODUCED {
            if !code.recoverable() {
                continue;
            }
            let status = code.http_status();
            let server_side = matches!(
                code,
                ErrorCode::CryptoError | ErrorCode::IoError | ErrorCode::ConfigError
            );
            assert!(
                (400..500).contains(&status) || server_side,
                "{code:?} is recoverable but reports {status}"
            );
        }
    }

    #[test]
    fn a_malformed_request_is_a_400_and_a_broken_server_is_a_500() {
        assert_eq!(
            LitError::invalid_input("Missing 'message' field").code(),
            ErrorCode::InvalidInput
        );
        assert_eq!(ErrorCode::InvalidInput.http_status(), 400);
        assert_eq!(ErrorCode::GeneralError.http_status(), 500);
        assert_eq!(ErrorCode::AuthFailed.http_status(), 401);
        assert_eq!(ErrorCode::TransportDenied.http_status(), 403);
        assert_eq!(ErrorCode::RefConflict.http_status(), 409);
    }

    #[test]
    fn invalid_input_is_advertised_as_produced() {
        // It was listed as *not* produced, with a reason that was true of the
        // CLI and false of the servers. A caller that wrote no branch for
        // `INVALID_INPUT` on that advice would have been wrong.
        assert!(
            ErrorCode::PRODUCED.contains(&ErrorCode::InvalidInput),
            "INVALID_INPUT is produced by the request parsers and must be advertised"
        );
        assert!(
            !ErrorCode::InvalidInput
                .description()
                .contains("Not produced"),
            "the description still says it is not produced"
        );
    }

    #[test]
    fn the_http_answer_carries_the_code_the_suggestions_and_the_details() {
        let error = LitError::general("Rejected: this is a non-fast-forward update to 'main'.")
            .with_details(ErrorDetails::names(["main".to_string()]));
        let (status, body) = error_http(&error);
        // The `code` guard for a non-fast-forward is what makes this a 409
        // rather than a 500.
        assert_eq!(status, 409, "body: {body}");
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["status"], "error");
        assert_eq!(parsed["error"]["code"], "REF_CONFLICT");
        assert_eq!(parsed["error"]["details"]["names"][0], "main");
        assert!(parsed["error"]["message"].is_string());
    }
}

#[cfg(test)]
mod error_details_tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// The whole point of the field: an absolute path must not reach a caller
    /// through it.
    #[test]
    fn an_absolute_path_outside_the_repository_is_dropped() {
        let root = Path::new("/repo");
        let d = ErrorDetails::paths(
            root,
            [
                PathBuf::from("/repo/src/main.rs"),
                PathBuf::from("/etc/shadow"),
                PathBuf::from("/home/someone/.ssh/id_ed25519"),
            ],
        );
        assert_eq!(
            d.paths,
            vec!["src/main.rs".to_string()],
            "a path outside the repository reached the caller"
        );
    }

    /// `..` would let a relative path point outside the repository too.
    #[test]
    fn a_parent_traversal_is_dropped() {
        let d = ErrorDetails::paths(Path::new("/repo"), [PathBuf::from("../../etc/shadow")]);
        assert!(d.paths.is_empty(), "a `..` path was kept: {:?}", d.paths);
    }

    /// Whatever goes in, nothing that comes out looks absolute.
    #[test]
    fn no_rendered_path_is_absolute() {
        let root = Path::new("/repo");
        let d = ErrorDetails::paths(
            root,
            [
                PathBuf::from("/repo/a/b.txt"),
                PathBuf::from("rel/c.txt"),
                PathBuf::from("/elsewhere/d.txt"),
                PathBuf::from("C:/Windows/system32/config/SAM"),
            ],
        );
        for path in &d.paths {
            assert!(!Path::new(path).is_absolute(), "{path:?} is absolute");
            assert!(!path.contains(':'), "{path:?} carries a drive letter");
            assert!(!path.contains(".."), "{path:?} carries a traversal");
            assert!(!path.starts_with('/'), "{path:?} starts at the root");
        }
    }

    /// Decorating an error must not cost it its code or its suggestions.
    ///
    /// `suggestions()` matches on the inner variant and its message, and its
    /// catch-all would have sent a decorated error to `caller_guidance()`
    /// instead of the arm it really matches.
    #[test]
    fn decorating_an_error_preserves_its_code_and_suggestions() {
        let plain = LitError::general("Not in an IronVCS repository");
        let code = plain.code();
        let suggestions = plain.suggestions();
        let message = plain.user_message();
        assert!(!suggestions.is_empty(), "premise: the plain error has arms");

        let decorated = LitError::general("Not in an IronVCS repository")
            .with_details(ErrorDetails::names(vec!["main".to_string()]));

        assert_eq!(decorated.code(), code, "the code changed");
        assert_eq!(decorated.user_message(), message, "the message changed");
        assert_eq!(
            decorated.suggestions(),
            suggestions,
            "the suggestions changed"
        );
        assert_eq!(
            decorated.internal_message(),
            "Not in an IronVCS repository",
            "the internal message changed"
        );
    }

    /// Empty details are not worth a variant, and the key must not appear.
    #[test]
    fn empty_details_are_not_attached() {
        let e = LitError::general("x").with_details(ErrorDetails::default());
        assert!(e.details().is_none());
        let obj = error_object(&e);
        assert!(
            obj.get("details").is_none(),
            "an empty details object was serialized: {obj}"
        );
    }

    /// The payload carries the list when there is one.
    #[test]
    fn the_error_object_carries_details() {
        let e = LitError::general("would overwrite")
            .with_details(ErrorDetails::paths(Path::new("/repo"), ["/repo/a.txt"]));
        let obj = error_object(&e);
        assert_eq!(obj["details"]["paths"][0], "a.txt");
        // And the sanitized fields are still all there.
        assert!(obj.get("code").is_some());
        assert!(obj.get("message").is_some());
        assert!(obj.get("suggestions").is_some());
    }

    /// Attaching twice replaces rather than nesting, so `details()` cannot be
    /// shadowed by an outer empty layer.
    #[test]
    fn attaching_twice_replaces() {
        let e = LitError::general("x")
            .with_details(ErrorDetails::names(vec!["first".to_string()]))
            .with_details(ErrorDetails::names(vec!["second".to_string()]));
        assert_eq!(
            e.details().map(|d| d.names.clone()),
            Some(vec!["second".to_string()])
        );
    }
}

#[cfg(test)]
mod fallback_guidance_tests {
    use super::*;

    /// A refusal with no `suggestions()` arm must still tell the caller
    /// something.
    ///
    /// `user_message` sanitizes the authored text away, so the suggestion
    /// list is the whole of what arrives. This release shipped an empty list
    /// three times; it is a test now rather than a habit.
    #[test]
    fn an_unmatched_refusal_still_tells_the_caller_something() {
        let e = LitError::general(
            "zzqq-unmatched-sentinel: a refusal phrased so that no suggestions arm matches it",
        );
        assert_eq!(e.user_message(), "Operation failed");
        let s = e.suggestions();
        assert!(
            !s.is_empty(),
            "an unmatched refusal gave the caller nothing at all: the message is sanitized \
             to {:?} and the suggestion list was empty",
            e.user_message()
        );
        for t in &s {
            assert!(!t.contains("{cmd}"), "unresolved {{cmd}} in {t:?}");
        }
    }

    /// Every code a caller can actually receive offers guidance, with the
    /// program name resolved.
    #[test]
    fn every_produced_code_offers_resolved_guidance() {
        for code in ErrorCode::PRODUCED {
            let guidance = code.caller_guidance();
            assert!(
                guidance.len() == 2,
                "{:?} offers {} guidance line(s), expected its description and action",
                code,
                guidance.len()
            );
            for t in &guidance {
                assert!(!t.is_empty(), "{code:?} has an empty guidance line");
                assert!(
                    !t.contains("{cmd}"),
                    "{code:?} leaves {{cmd}} unresolved: {t:?}"
                );
                assert!(
                    !t.contains("not produced"),
                    "{code:?} is in PRODUCED but its action says it is not produced"
                );
            }
        }
    }
}

#[cfg(test)]
mod literal_whitespace_tests {
    /// Every Rust source file in the crate.
    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        out.push((path.display().to_string(), text));
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(std::path::Path::new("src"), &mut out);
        out
    }

    #[test]
    fn no_message_carries_a_run_of_literal_spaces() {
        let files = sources();
        // Without this the test passes vacuously if `src` cannot be found,
        // which depends on the working directory.
        assert!(
            files.len() > 30,
            "only {} source files were found, so this test is checking nothing",
            files.len()
        );

        let mut bad: Vec<String> = Vec::new();
        for (name, text) in &files {
            for (i, line) in text.lines().enumerate() {
                // Only lines that contain a literal, and never ones using a
                // `\n` escape: indentation after a newline is deliberate
                // formatting, as in the `[core]\n    bare = true` config
                // written by `init`.
                if !line.contains('"') || line.contains("\\n") {
                    continue;
                }
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                // A run of two or more spaces between two word characters
                // cannot be deliberate inside a sentence.
                let bytes: Vec<char> = line.chars().collect();
                let mut j = 0;
                while j < bytes.len() {
                    if bytes[j] == ' ' {
                        let start = j;
                        while j < bytes.len() && bytes[j] == ' ' {
                            j += 1;
                        }
                        let run = j - start;
                        let before = start.checked_sub(1).map(|k| bytes[k]);
                        let after = bytes.get(j).copied();
                        let wordish = |c: Option<char>| {
                            c.is_some_and(|c| c.is_alphanumeric() || "`',.;:)".contains(c))
                        };
                        if run >= 2 && wordish(before) && wordish(after) {
                            bad.push(format!("{}:{}: {}", name, i + 1, line.trim()));
                            break;
                        }
                    } else {
                        j += 1;
                    }
                }
            }
        }

        assert!(
            bad.is_empty(),
            "these lines carry a run of literal spaces mid-sentence, which is what a \
             `\\`-continuation leaves behind when a string is rewritten without re-applying \
             it. The source looks correctly indented and the output is not:\n  {}",
            bad.join("\n  ")
        );
    }
}

#[cfg(test)]
mod suggestion_guard_tests {
    use std::collections::BTreeSet;

    /// Every `msg.contains("...")` guard in `suggestions()` must match text the
    /// source actually produces.
    ///
    /// A guard whose literal appears nowhere is an arm that can never fire, so
    /// the message it was written for reaches the caller as a bare phrase with
    /// no suggestions -- which is the defect `suggestions()` exists to prevent,
    /// reintroduced silently. It has happened three times here: two guards
    /// still matched pre-rename wording, and I added a third for a conflicted
    /// merge without noticing that a conflicted merge is a successful response
    /// and never passes through this function at all.
    ///
    /// Scanning the source is crude, but the alternative is noticing by hand,
    /// and by hand has a track record.
    #[test]
    fn no_suggestion_guard_is_dead() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let this = src.join("errors.rs");

        let guards = guard_literals(&std::fs::read_to_string(&this).unwrap());
        assert!(
            guards.len() > 5,
            "the extractor found almost no guards, so it is broken rather than the guards being fine: {:?}",
            guards
        );

        // Every .rs file except this one: the guards themselves live here, so
        // including it would let each guard satisfy itself.
        let mut corpus = String::new();
        collect(&src, &this, &mut corpus);

        // Guards whose text never appears as a literal because the message is
        // assembled at runtime. Each needs a reason, and the reason has to be
        // checkable, or this list becomes the place dead guards hide.
        //
        // - "HTTP 401"/"HTTP 403": built by `format!("HTTP {}: {}", code, ..)`
        //   in src/network/https.rs, so the status is never written out.
        let assembled_at_runtime = ["HTTP 401", "HTTP 403"];
        assert!(
            corpus.contains("format!(\"HTTP {}: {}\""),
            "the allowlist claims HTTP statuses are assembled by this format string, \
             and it is no longer there -- recheck whether those guards still fire"
        );

        let dead: Vec<&String> = guards
            .iter()
            .filter(|g| !corpus.contains(g.as_str()))
            .filter(|g| !assembled_at_runtime.contains(&g.as_str()))
            .collect();
        assert!(
            dead.is_empty(),
            "these message guards match no text in src/, so the branches they select can \
             never be taken -- an error that should carry suggestions or a specific code \
             reaches callers with neither: {:?}",
            dead
        );
    }

    /// Pull the literals out of every `msg.<op>("...")` guard.
    ///
    /// `contains` is not the only shape: a guard anchored with `starts_with`
    /// and `ends_with` is preferable where a bare substring would swallow
    /// unrelated errors, and those literals rot exactly the same way. Checking
    /// only `contains` would have left the anchored guards unchecked, which is
    /// the gap this test exists to close.
    fn guard_literals(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for op in [
            "msg.contains(\"",
            "msg.starts_with(\"",
            "msg.ends_with(\"",
            "msg == \"",
        ] {
            let mut rest = text;
            while let Some(i) = rest.find(op) {
                rest = &rest[i + op.len()..];
                if let Some(end) = rest.find('"') {
                    let lit = &rest[..end];
                    // Guards built from constants rather than literals (the
                    // layout directory names) need no check.
                    if !lit.is_empty() {
                        out.insert(lit.to_string());
                    }
                    rest = &rest[end..];
                }
            }
        }
        out
    }

    /// Undo Rust's string-literal line continuations, the way rustc does.
    ///
    /// A `\\` at the end of a line inside a string literal removes the newline
    /// and the leading whitespace of the next line, so
    ///
    /// ```text
    /// "a wrongly typed argument is refused rather \\
    ///  than ignored"
    /// ```
    ///
    /// is one unbroken sentence at runtime. The scanner searched the raw file,
    /// so a guard whose literal straddled a continuation looked dead when it
    /// was not -- which is exactly what happened when rustfmt wrapped a
    /// message added in this release. Worth fixing rather than shortening the
    /// guard: a false positive here trains you to edit the guard until the
    /// test passes, which is the opposite of what it is for, and the wrap
    /// point moves whenever the surrounding code does.
    fn join_continuations(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find("\\\n") {
            out.push_str(&rest[..at]);
            rest = rest[at + 2..].trim_start_matches([' ', '\t']);
        }
        out.push_str(rest);
        out
    }

    fn collect(dir: &std::path::Path, skip: &std::path::Path, out: &mut String) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, skip, out);
            } else if path.extension().is_some_and(|e| e == "rs") && path != skip {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    out.push_str(&join_continuations(&text.replace("\r\n", "\n")));
                    out.push('\n');
                }
            }
        }
    }
}
