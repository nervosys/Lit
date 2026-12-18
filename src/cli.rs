//! The command-line interface.
//!
//! This lives in the library rather than in a `main.rs` because the project
//! ships two binaries -- `ironvcs` and its former name `lit` -- from one
//! source. Two `[[bin]]` targets pointing at the same file makes Cargo warn
//! that the file belongs to several targets, and the alias is not a thing to
//! build on a warning; so the CLI is a module and each binary is a three-line
//! shim that calls [`main`].
//!
//! It is still a consumer of the rest of the library rather than a second
//! copy: the modules below are imported, not declared.
use crate::{
    commands, config, core, crypto, errors, events, federation, formatter, identity, network,
    ontology, response,
};

use clap::{Parser, Subcommand};
use formatter::Format;
use std::path::PathBuf;
use std::process;

#[derive(Parser)]
#[command(name = "ironvcs")]
#[command(about = "IronVCS - The agentic-first distributed version control system", long_about = None)]
// Takes the version from Cargo.toml, so `lit --version` and `-V` answer the
// question every CLI is expected to answer. Without this clap rejects both as
// unknown arguments, which left a released binary unable to say what it was.
#[command(version)]
struct Cli {
    /// Enable airgap mode (blocks all network protocols, allows only physical transports)
    #[arg(long, global = true)]
    airgapped: bool,

    /// Output as JSON (default for agents)
    #[arg(long, global = true)]
    json: bool,

    /// Output as human-readable text
    #[arg(long, global = true)]
    human: bool,

    /// Pretty-print (indent) JSON output. Token-heavy; for human inspection.
    #[arg(long, global = true, env = "IRONVCS_PRETTY")]
    pretty: bool,

    /// Output format: json, human, msgpack
    #[arg(long, global = true, env = "IRONVCS_OUTPUT")]
    output: Option<String>,

    /// Passphrase for encrypted repositories (avoids interactive prompt)
    #[arg(
        long,
        global = true,
        env = "IRONVCS_PASSPHRASE",
        hide_env_values = true
    )]
    passphrase: Option<String>,

    /// Path to file containing passphrase (avoids interactive prompt)
    #[arg(long, global = true, env = "IRONVCS_PASSPHRASE_FILE")]
    passphrase_file: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

/// Read a server account password without putting it on the command line.
///
/// IronVCS is a zero-prompt tool, so there is no interactive fallback: the password
/// comes from a file, from stdin, or from `IRONVCS_SERVER_PASSWORD`. There is
/// deliberately no `--password` flag — an argument is visible in the process
/// table to every other account on the host, which would undo the point of
/// having accounts at all.
fn read_server_password(
    password_file: Option<PathBuf>,
    password_stdin: bool,
) -> Result<String, crate::errors::LitError> {
    use std::io::Read;

    if let Some(path) = password_file {
        let raw = std::fs::read_to_string(&path).map_err(|e| {
            crate::errors::LitError::Config(format!(
                "Failed to read password file {}: {}",
                path.display(),
                e
            ))
        })?;
        return Ok(raw.trim_end_matches(['\n', '\r']).to_string());
    }

    if password_stdin {
        let mut raw = String::new();
        std::io::stdin().read_to_string(&mut raw).map_err(|e| {
            crate::errors::LitError::Config(format!("Failed to read password from stdin: {}", e))
        })?;
        return Ok(raw.trim_end_matches(['\n', '\r']).to_string());
    }

    if let Ok(value) = std::env::var("IRONVCS_SERVER_PASSWORD") {
        if !value.is_empty() {
            return Ok(value);
        }
    }

    Err(crate::errors::LitError::Config(
        "No password supplied. Use --password-file <path>, --password-stdin, or set IRONVCS_SERVER_PASSWORD."
            .to_string(),
    ))
}

#[derive(Subcommand, Clone, Debug)]
enum ServerCommands {
    /// Run the hardened server
    Serve {
        /// Address to bind. Binding a routable address requires TLS.
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,

        /// Port to listen on
        #[arg(short, long, default_value = "3000")]
        port: u16,

        /// ECDSA P-384 PEM certificate chain for hybrid TLS 1.3
        #[arg(long, requires = "tls_key")]
        tls_cert: Option<PathBuf>,

        /// P-384 PEM private key, unencrypted, owner-readable only
        #[arg(long, requires = "tls_cert")]
        tls_key: Option<PathBuf>,

        /// System use notification shown before authentication (03.01.09)
        #[arg(long)]
        banner: Option<PathBuf>,

        /// Account store (default: ~/.ironvcs/server/users.json)
        #[arg(long)]
        users: Option<PathBuf>,

        /// Machine token store (default: tokens.json beside --users)
        #[arg(long)]
        tokens: Option<PathBuf>,

        /// Audit log path (default: ~/.ironvcs/audit.log)
        #[arg(long)]
        audit_log: Option<String>,

        /// Disable audit logging. Recorded at startup when used.
        #[arg(long)]
        no_audit: bool,

        /// Serve plaintext on a routable address anyway
        #[arg(long)]
        allow_plaintext: bool,

        /// Address of a reverse proxy whose X-Forwarded-For may be believed.
        /// Repeatable. Omit it and the header is ignored entirely, which is the
        /// safe default: it is caller-supplied, and trusting it from anyone
        /// lets every client choose its own audit source and rate-limit bucket.
        #[arg(long = "trusted-proxy", value_name = "IP")]
        trusted_proxy: Vec<std::net::IpAddr>,

        /// Terminate a session after this many seconds idle
        #[arg(long, default_value = "900")]
        idle_timeout: u64,

        /// Terminate a session this many seconds after it was created
        #[arg(long, default_value = "28800")]
        max_lifetime: u64,

        /// Consecutive failed logons before an account locks
        #[arg(long, default_value = "5")]
        max_attempts: u32,

        /// Seconds an account stays locked; 0 means until an admin unlocks it
        #[arg(long, default_value = "900")]
        lockout_secs: i64,
    },

    /// Manage server accounts
    User {
        #[command(subcommand)]
        command: ServerUserCommands,
    },

    /// Manage long-lived, revocable, role-scoped machine tokens for CI and automation
    Token {
        #[command(subcommand)]
        command: ServerTokenCommands,
    },
}

#[derive(Subcommand, Clone, Debug)]
enum ServerTokenCommands {
    /// Mint a new machine token (secret is printed once; only its SHA-512 digest is stored)
    Create {
        /// Existing enabled account that owns this machine token
        owner: String,

        /// Human/automation label for audit and listing (e.g. ci-cloner)
        #[arg(long)]
        label: String,

        /// Scoped role: reader (default), contributor, or maintainer (never admin)
        #[arg(long, default_value = "reader")]
        role: String,

        /// Optional expiry in days (omit for non-expiring until revoked)
        #[arg(long)]
        expires_days: Option<u64>,

        /// Account store (default: ~/.ironvcs/server/users.json)
        #[arg(long)]
        users: Option<PathBuf>,

        /// Machine token store (default: tokens.json beside --users)
        #[arg(long)]
        tokens: Option<PathBuf>,
    },

    /// List machine tokens (metadata only; hashes and secrets are never shown)
    List {
        /// Optional owner username filter
        #[arg(long)]
        owner: Option<String>,

        /// Account store (used to locate sibling tokens.json when --tokens is omitted)
        #[arg(long)]
        users: Option<PathBuf>,

        /// Machine token store (default: tokens.json beside --users)
        #[arg(long)]
        tokens: Option<PathBuf>,
    },

    /// Revoke a machine token immediately by ID (tok-...)
    Revoke {
        /// Public token ID (e.g. tok-0123456789abcdef)
        id: String,

        /// Account store (used to locate sibling tokens.json when --tokens is omitted)
        #[arg(long)]
        users: Option<PathBuf>,

        /// Machine token store (default: tokens.json beside --users)
        #[arg(long)]
        tokens: Option<PathBuf>,
    },
}

#[derive(Subcommand, Clone, Debug)]
enum ServerUserCommands {
    /// Create an account
    Add {
        username: String,

        /// Role: reader, contributor, maintainer, or admin
        #[arg(long, default_value = "reader")]
        role: String,

        /// File containing the password
        #[arg(long)]
        password_file: Option<PathBuf>,

        /// Read the password from stdin
        #[arg(long)]
        password_stdin: bool,

        /// Account store (default: ~/.ironvcs/server/users.json)
        #[arg(long)]
        users: Option<PathBuf>,
    },

    /// List accounts
    List {
        #[arg(long)]
        users: Option<PathBuf>,
    },

    /// Change an account's role
    Role {
        username: String,
        /// Role: reader, contributor, maintainer, or admin
        role: String,
        #[arg(long)]
        users: Option<PathBuf>,
    },

    /// Change an account's password
    Password {
        username: String,
        #[arg(long)]
        password_file: Option<PathBuf>,
        #[arg(long)]
        password_stdin: bool,
        #[arg(long)]
        users: Option<PathBuf>,
    },

    /// Disable an account without removing it
    Disable {
        username: String,
        #[arg(long)]
        users: Option<PathBuf>,
    },

    /// Re-enable a disabled account
    Enable {
        username: String,
        #[arg(long)]
        users: Option<PathBuf>,
    },

    /// Remove an account
    Remove {
        username: String,
        #[arg(long)]
        users: Option<PathBuf>,
    },

    /// Clear an account lockout
    Unlock {
        username: String,
        #[arg(long)]
        users: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a new IronVCS repository
    Init {
        /// Create a bare repository
        #[arg(long)]
        bare: bool,

        /// Use the old `.lit` metadata directory instead of `.ironvcs`, so an
        /// IronVCS 2.x or Lit binary can read the repository
        #[arg(long)]
        compat_layout: bool,

        /// Enable FIPS 140-3 AES-256-GCM encryption at rest from initialization
        /// (encrypts HEAD and index immediately)
        #[arg(long)]
        encrypt: bool,

        /// Path to initialize (defaults to current directory)
        path: Option<String>,
    },

    /// Add file contents to the staging area
    Add {
        /// Files to add
        files: Vec<String>,
    },

    /// Record changes to the repository
    Commit {
        /// Commit message
        #[arg(short, long)]
        message: String,

        /// Author name (optional)
        #[arg(short, long)]
        author: Option<String>,

        /// Attach this commit to an active intent
        #[arg(long)]
        intent: Option<String>,
    },

    /// Show the working tree status
    Status,

    /// Show commit logs
    Log {
        /// Number of commits to show
        #[arg(short, long, default_value = "10")]
        count: usize,

        /// Show one line per commit
        #[arg(long)]
        oneline: bool,
    },

    /// List, create, or delete branches
    Branch {
        /// Branch name to create
        name: Option<String>,

        /// Delete branch
        #[arg(short, long)]
        delete: bool,

        /// List all branches
        #[arg(short, long)]
        all: bool,
    },

    /// Switch branches or restore working tree files
    Checkout {
        /// Branch or commit to checkout
        target: String,

        /// Create new branch
        #[arg(short, long)]
        b: bool,

        /// Discard uncommitted changes to files this checkout would overwrite
        #[arg(long)]
        force: bool,
    },

    /// Join two or more development histories together
    Merge {
        /// Branch to merge into current branch
        branch: String,

        /// Merge strategy (recursive, ours, theirs)
        ///
        /// Defaults to `merge.default_strategy`, itself `recursive`.
        //
        // No `default_value`: it would be supplied ahead of the configuration
        // and the configured value could never be reached. See
        // `commands::merge::resolve_strategy`.
        #[arg(long)]
        strategy: Option<String>,
    },

    /// Resolve merge conflicts
    Resolve {
        /// File to resolve
        file: Option<String>,

        /// Resolution strategy (ours or theirs)
        #[arg(long)]
        strategy: Option<String>,

        /// Resolve all conflicting files
        #[arg(long)]
        all: bool,

        /// Finalize merge after resolving all conflicts
        #[arg(long = "continue", alias = "finish")]
        finish: bool,
    },

    /// Show various types of objects
    Show {
        /// Object hash or reference
        object: String,
    },

    /// Manage set of tracked repositories (LAN only)
    Remote {
        #[command(subcommand)]
        command: Option<RemoteCommands>,
    },

    /// Update remote refs along with associated objects (LAN only)
    Push {
        /// Remote name
        remote: String,

        /// Branch name
        branch: String,

        /// Force push
        #[arg(short, long)]
        force: bool,
    },

    /// Fetch from and integrate with another repository (LAN only)
    Pull {
        /// Remote name
        remote: String,

        /// Branch name
        branch: String,
    },

    /// Download objects and refs from a remote repository (LAN only)
    Fetch {
        /// Remote name
        remote: String,

        /// Branch name (fetch all if omitted)
        branch: Option<String>,
    },

    /// Clone a repository into a new directory (from an `ironvcs serve` or a path)
    Clone {
        /// Repository URL: https://, ssh://, ironvcs://, lit:// or a local path. Not a Git
        /// remote -- use `ironvcs import-git` for those.
        url: String,

        /// Directory name
        directory: Option<String>,

        /// Clone and checkout a specific branch instead of the remote's default branch
        #[arg(short, long)]
        branch: Option<String>,

        /// Checkout a specific remote branch, tag, or full commit hash in detached HEAD mode
        #[arg(long)]
        rev: Option<String>,

        /// Create a shallow clone truncated to the specified number of commits
        #[arg(long)]
        depth: Option<usize>,
    },

    /// Show configuration settings
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommands>,
    },

    /// Show changes between commits, working tree, and index
    Diff {
        /// Show staged changes (index vs HEAD)
        #[arg(long)]
        staged: bool,

        /// Show diffstat summary only
        #[arg(long)]
        stat: bool,

        /// Show word-level inline diff
        #[arg(long)]
        word_diff: bool,

        /// First ref (commit or branch)
        ref1: Option<String>,

        /// Second ref (commit or branch, defaults to HEAD)
        ref2: Option<String>,
    },

    /// Create, list, delete, or verify tags
    Tag {
        /// Tag name (for create/delete/verify)
        name: Option<String>,

        /// Create annotated tag
        #[arg(short, long)]
        annotate: bool,

        /// Tag message (implies annotated)
        #[arg(short, long)]
        message: Option<String>,

        /// Delete a tag
        #[arg(short, long)]
        delete: bool,

        /// Sign tag with post-quantum signature (ML-DSA-87)
        #[arg(long)]
        sign: bool,

        /// Verify tag signature
        #[arg(long)]
        verify: bool,

        /// List all tags
        #[arg(short, long)]
        list: bool,

        /// Target commit (defaults to HEAD)
        #[arg(long)]
        commit: Option<String>,
    },

    /// Hold a passphrase between commands
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },

    /// Rotate encryption passphrase
    RotateKey {
        /// New passphrase for the repository (prefer --new-passphrase-file or IRONVCS_NEW_PASSPHRASE)
        #[arg(long, env = "IRONVCS_NEW_PASSPHRASE", hide_env_values = true)]
        new_passphrase: Option<String>,

        /// Path to file containing the new passphrase
        #[arg(long, env = "IRONVCS_NEW_PASSPHRASE_FILE")]
        new_passphrase_file: Option<String>,
    },

    /// Encrypt a repository created before encryption was enabled
    MigrateEncryption,

    /// Rename this repository's metadata directory from `.lit` to `.ironvcs`
    ///
    /// Not required: both names are read. This only changes what is on disk.
    /// An older binary cannot read `.ironvcs`, so migrating a repository other
    /// tools still open with `lit` 2.x will stop them finding it.
    MigrateLayout {
        /// Report what would change without changing anything
        #[arg(long)]
        dry_run: bool,

        /// Migrate `~/.lit` to `~/.ironvcs` instead of a repository
        #[arg(long)]
        user: bool,

        /// Repository to migrate (defaults to the current directory)
        ///
        /// Must be a repository root. Unlike other commands this does not
        /// search upwards, because it renames a directory.
        path: Option<String>,
    },

    // --- Phase 1.5-1.8 ---
    /// Stash changes temporarily
    Stash {
        #[command(subcommand)]
        command: Option<StashCommands>,
    },

    /// Reset current HEAD to a specified state
    Reset {
        /// Target commit
        target: String,

        /// Keep changes in staging
        #[arg(long)]
        soft: bool,

        /// Discard all changes
        #[arg(long)]
        hard: bool,
    },

    /// Revert a commit by creating a new inverse commit
    Revert {
        /// Commit hash to revert
        target: String,
    },

    /// Apply a commit from another branch
    CherryPick {
        /// Commit hash to cherry-pick
        target: String,
    },

    /// Rebase current branch onto another base
    Rebase {
        /// Base branch or commit. Not needed with --abort or --continue,
        /// which act on the rebase already in progress.
        base: Option<String>,

        /// Interactive rebase
        #[arg(short, long)]
        interactive: bool,

        /// Rebase onto a specific commit
        #[arg(long)]
        onto: Option<String>,

        /// Abort an in-progress rebase
        #[arg(long)]
        abort: bool,

        /// Continue a paused rebase
        #[arg(long = "continue", alias = "cont")]
        cont: bool,
    },

    /// Show what revision and author last modified each line of a file
    Blame {
        /// File to blame
        file: String,
    },

    /// Binary search to find the commit that introduced a bug
    Bisect {
        #[command(subcommand)]
        command: Option<BisectCommands>,
    },

    /// Show reference log history
    Reflog {
        /// Reference name (default: HEAD)
        #[arg(long)]
        ref_name: Option<String>,

        /// Number of entries to show
        #[arg(short, long, default_value = "20")]
        count: usize,
    },

    // --- Phase 2: Agentic Features ---
    /// Execute multiple operations from JSONL stdin
    ///
    /// One JSON object per line, each with a `command` field and an `args`
    /// object. Accepted commands: add, commit, status, branch, checkout,
    /// log, snapshot. A line that cannot be read refuses the whole batch.
    Batch {
        /// Wrap the batch in a WAL transaction and roll back preceding
        /// operations if any operation fails
        #[arg(long)]
        atomic: bool,

        /// Check each operation's command name and required arguments
        /// without running any of them
        #[arg(long)]
        dry_run: bool,
    },

    /// Transaction operations (begin/commit/rollback)
    Tx {
        #[command(subcommand)]
        command: TxCommands,
    },

    /// Atomic add-all + commit in one step
    Snapshot {
        /// Commit message
        #[arg(short, long)]
        message: String,

        /// Author name
        #[arg(short, long)]
        author: Option<String>,

        /// Agent metadata as JSON string
        #[arg(long)]
        metadata: Option<String>,
    },

    /// Search file contents, commit messages, or metadata
    Search {
        /// Search query
        query: String,

        /// Search commit messages instead of files
        #[arg(long)]
        messages: bool,

        /// Search metadata (key=value)
        #[arg(long)]
        metadata: Option<String>,

        /// Maximum results
        #[arg(long, default_value = "100")]
        max_results: usize,
    },

    /// Monitor filesystem for changes (emit JSONL events)
    Watch {
        /// Debounce interval in milliseconds
        #[arg(long, default_value = "500")]
        debounce: u64,

        /// Filter pattern (glob)
        #[arg(long)]
        filter: Option<String>,
    },

    /// Check objects, refs, DAG reachability, the index, and pack checksums
    Verify,

    // --- Phase 3: API Server & MCP ---
    /// Start the IronVCS REST API server
    Serve {
        /// Port to listen on
        #[arg(short, long, default_value = "3000")]
        port: u16,

        /// Bearer token for authentication
        #[arg(long, env = "IRONVCS_API_TOKEN", hide_env_values = true)]
        token: Option<String>,

        /// Use stdio transport (for SSH pipe mode)
        #[arg(long)]
        stdio: bool,

        /// Run as lit:// protocol daemon (TCP, port 9418 default)
        #[arg(long)]
        daemon: bool,
    },

    /// Self-hosted server: accounts, roles, sessions, TLS, and audit
    ///
    /// Unlike `lit serve`, which is a loopback development server, this is the
    /// command intended to be hosted. See docs/SELF_HOSTING.md.
    Server {
        #[command(subcommand)]
        command: ServerCommands,
    },

    /// Start the MCP (Model Context Protocol) tool server
    McpServe {
        /// Use stdio transport (default)
        #[arg(long)]
        stdio: bool,

        /// Use HTTP transport on specified port
        #[arg(long)]
        port: Option<u16>,
    },

    /// Multi-agent swarm coordination
    Swarm {
        #[command(subcommand)]
        command: SwarmCommands,
    },

    // --- Phase 4: Git Interop ---
    /// Import a Git repository into IronVCS format
    ImportGit {
        /// Path to Git repository (directory containing .git)
        source: String,
    },

    /// Export an IronVCS repository to Git format
    ExportGit {
        /// Destination path for Git repository
        destination: String,
    },

    // --- Phase 5: Performance ---
    /// Garbage collection - pack loose objects (and consolidate packs with --repack)
    Gc {
        /// Consolidate existing packs into a single verified pack and retire superseded packs
        #[arg(long)]
        repack: bool,
    },

    /// Large File Storage operations
    Lfs {
        #[command(subcommand)]
        command: LfsCommands,
    },
    /// Output the IronVCS ontology for agent discovery
    Ontology,
    /// Generate JSON Schema from the ontology for agent SDK discovery
    Schema {
        /// Optional command ID to generate schema for a single command
        #[arg(long)]
        command: Option<String>,
    },

    // --- Sandbox ---
    /// Run repos in an isolated sandbox (restricted filesystem, env, and network)
    Sandbox {
        #[command(subcommand)]
        command: SandboxCommands,
    },

    // --- Phase 6: Decentralized Identity & Federation ---
    /// Manage decentralized identity (DID)
    Did {
        #[command(subcommand)]
        command: DidCommands,
    },

    /// Issue and manage UCAN capability delegation tokens
    Ucan {
        #[command(subcommand)]
        command: UcanCommands,
    },

    /// Agent trust scoring
    Trust {
        #[command(subcommand)]
        command: TrustCommands,
    },

    /// Local-first issue tracker (stored as refs)
    Issue {
        #[command(subcommand)]
        command: IssueCommands,
    },

    /// Local-first pull requests (stored as refs)
    Pr {
        #[command(subcommand)]
        command: PrCommands,
    },

    /// Event subscriptions and notifications
    Subscribe {
        #[command(subcommand)]
        command: SubscribeCommands,
    },

    /// Agent task delegation protocol
    Delegate {
        #[command(subcommand)]
        command: DelegateCommands,
    },

    /// Declare an intent — a scoped unit of agentic work
    Intent {
        #[command(subcommand)]
        command: IntentCommands,
    },

    /// Converge an intent's commits into the mainline
    Converge {
        /// Intent ID to converge
        intent_id: String,

        /// Strategy: auto (default), rebase, squash, accumulate
        #[arg(long, default_value = "auto")]
        strategy: Option<String>,

        /// Verify commit objects before converging
        #[arg(long)]
        verify: bool,

        /// Show what would happen without making changes
        #[arg(long)]
        dry_run: bool,

        /// Target branch (defaults to current branch)
        #[arg(long)]
        target: Option<String>,
    },

    // --- Generic Versioning & Datacenter ---
    /// CAD assembly review — validate bundles, compute structural & mesh diffs,
    /// render orthographic surface-diff PNGs, and post safe PR review comments
    Cad {
        #[command(subcommand)]
        command: CadCommands,
    },

    /// Content type registry — register, detect, and manage content types
    /// for CAD, EDA, manuscripts, databases, scientific data, media, and more
    ContentType {
        #[command(subcommand)]
        command: ContentTypeCommands,
    },

    /// Datacenter deployment — cluster management, sharding, replication,
    /// health monitoring, and Prometheus-style metrics
    Datacenter {
        #[command(subcommand)]
        command: DatacenterCommands,
    },

    /// Agent profiles — domain-specific agent types with capabilities,
    /// trust levels, content type affinity, and resource limits
    AgentProfile {
        #[command(subcommand)]
        command: AgentProfileCommands,
    },

    /// Content-addressed federation and peer management
    Peer {
        #[command(subcommand)]
        command: PeerCommands,
    },

    // --- GitButler-parity features ---
    /// Amend the most recent commit with staged changes
    Amend {
        /// New commit message (keeps original if omitted)
        #[arg(short, long)]
        message: Option<String>,

        /// New author name (keeps original if omitted)
        #[arg(short, long)]
        author: Option<String>,
    },

    /// Reword the message of HEAD or an ancestor commit on the current first-parent history
    Reword {
        /// New commit message
        message: String,

        /// Target revision (branch, tag, HEAD~N, or full commit hash; defaults to HEAD)
        #[arg(long)]
        target: Option<String>,
    },

    /// Squash the last N commits into one
    Squash {
        /// Number of commits to squash
        count: usize,

        /// Squash commit message (auto-generated if omitted)
        #[arg(short, long)]
        message: Option<String>,
    },

    /// Uncommit the last commit, keeping changes in the working tree
    Uncommit {
        /// Discard the committed content instead of keeping it
        #[arg(long)]
        discard: bool,
    },

    /// Auto-assign working directory changes to the correct ancestor commits
    Absorb {
        /// Base branch/commit to stop at
        #[arg(long)]
        base: Option<String>,

        /// Show what would happen without making changes
        #[arg(long)]
        dry_run: bool,
    },

    /// Operation log and undo timeline
    Undo {
        #[command(subcommand)]
        command: UndoCommands,
    },

    /// Stacked branch management
    Stack {
        #[command(subcommand)]
        command: StackCommands,
    },

    /// Parallel (virtual) branch workspace
    Workspace {
        #[command(subcommand)]
        command: WorkspaceCommands,
    },

    /// Remove empty branches
    Clean {
        /// Show what would be removed without removing
        #[arg(long)]
        dry_run: bool,
    },

    /// AI-assisted generation (commit messages, branch names, PR descriptions)
    Ai {
        #[command(subcommand)]
        command: AiCommands,
    },
}

#[derive(Subcommand)]
enum RemoteCommands {
    /// Add a remote
    Add {
        /// Remote name
        name: String,
        /// Remote URL (must be LAN)
        url: String,
    },

    /// Remove a remote
    Remove {
        /// Remote name
        name: String,
    },

    /// List remotes
    List {
        /// Show URLs
        #[arg(short, long)]
        verbose: bool,
    },
}

#[derive(Subcommand)]
enum AgentAction {
    /// Run the agent. Blocks until stopped, so background it.
    Start {
        /// Forget a passphrase after this many seconds unused
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Prompt for this repository's passphrase and hand it to the agent
    Unlock {
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Make the agent forget this repository's passphrase
    Lock {
        /// Forget every repository, not just this one
        #[arg(long)]
        all: bool,
    },
    /// Report whether an agent is running and how much it holds
    Status,
    /// Stop the agent, clearing everything it holds
    Stop,
}

#[derive(Subcommand)]
enum ConfigCommands {
    /// Show all configuration
    Show,

    /// Get a configuration value
    Get {
        /// Configuration key
        key: String,
    },

    /// Set a configuration value
    Set {
        /// Configuration key
        key: String,
        /// Configuration value
        value: String,
        /// Write to the user-global file instead of this repository's
        #[arg(long)]
        global: bool,
    },
}

#[derive(Subcommand)]
enum StashCommands {
    /// Save changes to stash
    Push {
        /// Stash message
        #[arg(short, long)]
        message: Option<String>,
    },
    /// Pop the latest stash entry
    Pop,
    /// Apply a stash entry without removing it
    Apply {
        /// Stash index
        index: Option<usize>,
    },
    /// List all stash entries
    List,
    /// Drop a stash entry
    Drop {
        /// Stash index
        index: Option<usize>,
    },
}

#[derive(Subcommand)]
enum BisectCommands {
    /// Start bisecting
    Start,
    /// Mark current commit as good
    Good {
        /// Commit hash
        commit: String,
    },
    /// Mark current commit as bad
    Bad {
        /// Commit hash
        commit: String,
    },
    /// End bisect session
    Reset,
}

// Translating the parsed CLI into the library's own subcommand types.
//
// The enums above carry clap's derive and its help text; the library's
// counterparts are plain data, which is what keeps clap out of its public API.
// The two sets are deliberately identical in shape, so these are mechanical —
// and being exhaustive matches, a variant added on one side without the other
// fails to compile rather than going unnoticed.
//
// These are free functions rather than `From` impls because both the trait and
// the target type are foreign here, which the orphan rule forbids.

fn to_lib_remote(command: RemoteCommands) -> crate::RemoteCommands {
    match command {
        RemoteCommands::Add { name, url } => crate::RemoteCommands::Add { name, url },
        RemoteCommands::Remove { name } => crate::RemoteCommands::Remove { name },
        RemoteCommands::List { verbose } => crate::RemoteCommands::List { verbose },
    }
}

fn to_lib_config(command: ConfigCommands) -> crate::ConfigCommands {
    match command {
        ConfigCommands::Show => crate::ConfigCommands::Show,
        ConfigCommands::Get { key } => crate::ConfigCommands::Get { key },
        ConfigCommands::Set { key, value, global } => {
            crate::ConfigCommands::Set { key, value, global }
        }
    }
}

fn to_lib_stash(command: StashCommands) -> crate::StashCommands {
    match command {
        StashCommands::Push { message } => crate::StashCommands::Push { message },
        StashCommands::Pop => crate::StashCommands::Pop,
        StashCommands::Apply { index } => crate::StashCommands::Apply { index },
        StashCommands::List => crate::StashCommands::List,
        StashCommands::Drop { index } => crate::StashCommands::Drop { index },
    }
}

fn to_lib_bisect(command: BisectCommands) -> crate::BisectCommands {
    match command {
        BisectCommands::Start => crate::BisectCommands::Start,
        BisectCommands::Good { commit } => crate::BisectCommands::Good { commit },
        BisectCommands::Bad { commit } => crate::BisectCommands::Bad { commit },
        BisectCommands::Reset => crate::BisectCommands::Reset,
    }
}

#[derive(Subcommand)]
enum TxCommands {
    /// Begin a new transaction
    Begin,
    /// Commit the current transaction
    Commit,
    /// Rollback the current transaction
    Rollback,
}

#[derive(Subcommand)]
enum SwarmCommands {
    /// Register an agent in the swarm
    Register {
        /// Unique agent identifier
        agent_id: String,
    },
    /// List registered agents
    List,
    /// Acquire exclusive file lease
    LeaseAcquire {
        /// Agent ID
        #[arg(long)]
        agent: String,
        /// File path to lease
        #[arg(long)]
        path: String,
        /// Lease duration in seconds
        #[arg(long, default_value = "300")]
        duration: u64,
    },
    /// Release a file lease
    LeaseRelease {
        /// Agent ID
        #[arg(long)]
        agent: String,
        /// File path to release
        #[arg(long)]
        path: String,
    },
    /// List all active leases
    LeaseList,
}

#[derive(Subcommand)]
enum LfsCommands {
    /// Track file patterns for LFS
    Track {
        /// Glob patterns to track (e.g., "*.bin", "*.dat")
        patterns: Vec<String>,
    },
    /// Migrate existing large files to LFS
    Migrate {
        /// Size threshold in bytes
        ///
        /// Defaults to `performance.lfs_threshold`, itself 10 MiB (10485760).
        /// A file matching a tracked pattern is migrated whatever its size.
        #[arg(long)]
        threshold: Option<u64>,
    },
}

#[derive(Subcommand)]
enum SandboxCommands {
    /// Create a new sandbox from the current repo
    Init {
        /// Sandbox name (auto-generated if omitted)
        name: Option<String>,
    },
    /// Run a command inside a sandbox with restricted environment
    Run {
        /// Sandbox name
        name: String,

        /// Refuse to run if this host cannot enforce the requested confinement,
        /// instead of running with less. Without it the run proceeds and reports
        /// every control it did not get.
        #[arg(long)]
        strict: bool,

        /// Allow the command to reach the network. Denied by default, and denial
        /// is only enforced where the host can — see controls_enforced.
        #[arg(long)]
        allow_network: bool,

        /// Command and arguments to run (after --)
        #[arg(last = true)]
        cmd: Vec<String>,
    },
    /// List all sandboxes
    List,
    /// Destroy a sandbox
    Destroy {
        /// Sandbox name
        name: String,
    },
}

#[derive(Subcommand)]
enum DidCommands {
    /// Generate a new DID identity
    Generate {
        /// Key method: ml-dsa-87 (default, FIPS 204)
        #[arg(long, default_value = "ml-dsa-87")]
        method: String,
    },
    /// Show current DID identity
    Show,
    /// Resolve a DID to its document
    Resolve {
        /// DID to resolve
        did: String,
    },
}

#[derive(Subcommand)]
enum UcanCommands {
    /// Issue a UCAN capability delegation token
    Issue {
        /// Audience DID (the agent receiving capabilities)
        audience: String,
        /// Resource (e.g., "repo:*", "branch:main", "file:src/*")
        #[arg(long)]
        resource: String,
        /// Action (e.g., "push", "commit", "merge")
        #[arg(long)]
        action: String,
        /// Duration in seconds (default: 3600)
        #[arg(long, default_value = "3600")]
        duration: i64,
    },
    /// List UCAN tokens
    List {
        /// Filter by audience DID
        audience: Option<String>,
    },
    /// Revoke a UCAN token
    Revoke {
        /// Token CID (or prefix)
        cid: String,
    },
    /// Delegate an attenuated child UCAN token signed with the local ML-DSA-87 DID
    Delegate {
        /// Parent token CID/prefix, file path, or raw JSON
        parent: String,
        /// Audience DID receiving the attenuated capabilities
        audience: String,
        /// Attenuated resource (must be covered by the parent token)
        #[arg(long)]
        resource: String,
        /// Attenuated action (must be covered by the parent token)
        #[arg(long)]
        action: String,
        /// Duration in seconds (capped at parent expiration; default: 3600)
        #[arg(long, default_value = "3600")]
        duration: i64,
    },
    /// Cryptographically verify a UCAN token and proof chain against `(resource, action)`
    Verify {
        /// Token CID/prefix, file path, or raw JSON
        token: String,
        /// Requested resource (e.g. "branch:main")
        #[arg(long)]
        resource: String,
        /// Requested action (e.g. "commit", "push")
        #[arg(long)]
        action: String,
    },
    /// Configure repository UCAN capability enforcement policy and trusted issuer keys
    Policy {
        #[command(subcommand)]
        command: UcanPolicyCommands,
    },
}

#[derive(Subcommand, Clone, Debug)]
enum UcanPolicyCommands {
    /// Show current UCAN enforcement policy, trusted roots, and registered key count
    Show,
    /// Enable UCAN enforcement on guarded write commands (commit, snapshot, push, branch, merge, tag, reset)
    Enable {
        /// Optional trusted root DID (defaults to the local repository ML-DSA-87 DID)
        #[arg(long)]
        root_did: Option<String>,
        /// ML-DSA-87 public key hex for `--root-did` (required when `--root-did` is supplied)
        #[arg(long, requires = "root_did")]
        public_key: Option<String>,
    },
    /// Disable UCAN enforcement on this repository
    Disable,
    /// Register an ML-DSA-87 public key for verifying an issuer DID (optionally as a trusted root)
    TrustKey {
        /// Issuer DID (`did:ironvcs:...` or `did:lit:...`)
        did: String,
        /// Hex-encoded ML-DSA-87 public key (must bind to `did`)
        public_key: String,
        /// Also add this DID to `trusted_roots`
        #[arg(long)]
        root: bool,
    },
}

#[derive(Subcommand)]
enum TrustCommands {
    /// Show trust score for an agent
    Show {
        /// Agent DID
        did: String,
    },
    /// List all tracked agents
    List,
    /// Show trust event history
    History {
        /// Agent DID
        did: String,
    },
}

#[derive(Subcommand)]
enum IssueCommands {
    /// Create a new issue
    Create {
        /// Issue title
        title: String,
        /// Issue body
        #[arg(long, default_value = "")]
        body: String,
        /// Labels
        #[arg(long)]
        label: Vec<String>,
    },
    /// List issues
    List {
        /// Filter by state: open, closed, all
        #[arg(long, default_value = "open")]
        state: String,
    },
    /// Show issue details
    Show {
        /// Issue ID
        id: u64,
    },
    /// Close an issue
    Close {
        /// Issue ID
        id: u64,
    },
    /// Add a comment to an issue
    Comment {
        /// Issue ID
        id: u64,
        /// Comment body
        body: String,
    },
}

#[derive(Subcommand)]
enum PrCommands {
    /// Create a new pull request
    Create {
        /// PR title
        title: String,
        /// PR body
        #[arg(long, default_value = "")]
        body: String,
        /// Source (head) branch
        #[arg(long)]
        head: String,
        /// Target (base) branch
        #[arg(long, default_value = "main")]
        base: String,
        /// Labels
        #[arg(long)]
        label: Vec<String>,
    },
    /// List pull requests
    List {
        /// Filter by state: open, merged, closed, all
        #[arg(long, default_value = "open")]
        state: String,
    },
    /// Show PR details
    Show {
        /// PR ID
        id: u64,
    },
    /// Merge a pull request
    Merge {
        /// PR ID
        id: u64,
    },
    /// Close a pull request
    Close {
        /// PR ID
        id: u64,
    },
    /// Add a comment to a PR
    Comment {
        /// PR ID
        id: u64,
        /// Comment body
        body: String,
    },
}

#[derive(Subcommand)]
enum SubscribeCommands {
    /// Subscribe to event types
    Add {
        /// Event types (e.g., commit-pushed, branch-created, issue-opened)
        event_types: Vec<String>,
        /// Optional branch filter
        #[arg(long)]
        branch: Option<String>,
    },
    /// List active subscriptions
    List,
    /// Remove a subscription
    Remove {
        /// Subscription ID
        id: String,
    },
    /// Read recent events
    Events {
        /// Filter by event type
        #[arg(long)]
        event_type: Option<String>,
        /// Max events to show
        #[arg(long, default_value = "50")]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum DelegateCommands {
    /// Create a new delegated task
    Create {
        /// Delegatee agent DID
        to: String,
        /// Task title
        title: String,
        /// Task description
        #[arg(long, default_value = "")]
        description: String,
        /// Priority: low, medium (default), high, critical
        #[arg(long, default_value = "medium")]
        priority: String,
        /// File/path scope
        #[arg(long)]
        scope: Vec<String>,
    },
    /// Accept a delegated task
    Accept {
        /// Task ID
        task_id: String,
    },
    /// Complete a delegated task
    Complete {
        /// Task ID
        task_id: String,
        /// Result summary
        result: String,
    },
    /// List delegated tasks
    List {
        /// Filter by agent DID
        #[arg(long)]
        agent: Option<String>,
        /// Filter by status
        #[arg(long)]
        status: Option<String>,
    },
    /// Show task details
    Show {
        /// Task ID
        task_id: String,
    },
}

#[derive(Subcommand)]
enum IntentCommands {
    /// Create a new intent with declared scope
    Create {
        /// Intent title
        title: String,
        /// Agent identifier (DID or name)
        #[arg(long)]
        agent: String,
        /// File/path scope patterns (e.g. src/auth/**)
        #[arg(long)]
        scope: Vec<String>,
        /// Priority: low, medium (default), high, critical
        #[arg(long, default_value = "medium")]
        priority: String,
        /// Parent intent ID for hierarchical decomposition
        #[arg(long)]
        parent: Option<String>,
        /// UCAN proof token
        #[arg(long)]
        ucan_proof: Option<String>,
    },
    /// List intents
    List {
        /// Filter by status: active, converged, abandoned
        #[arg(long)]
        status: Option<String>,
        /// Filter by agent
        #[arg(long)]
        agent: Option<String>,
    },
    /// Show details of an intent
    Show {
        /// Intent ID
        intent_id: String,
    },
    /// Close (abandon) an intent
    Close {
        /// Intent ID
        intent_id: String,
    },
}

#[derive(Subcommand)]
enum CadCommands {
    /// Validate a committed CAD bundle directory (`review.json` v1 + `model.glb`)
    Validate {
        /// Path to the CAD bundle directory
        bundle: String,
    },
    /// Compare two CAD bundle directories and render surface-diff PNGs + manifest
    Compare {
        /// Path to the base (`before`) CAD bundle directory
        before: String,
        /// Path to the revised (`after`) CAD bundle directory
        after: String,
        /// Output directory for `manifest.json`, `comment.md`, and rendered PNGs
        #[arg(long)]
        out: Option<String>,
        /// Base commit hash stored in the manifest
        #[arg(long)]
        base_commit: Option<String>,
        /// Head commit hash stored in the manifest
        #[arg(long)]
        head_commit: Option<String>,
        /// Review heading title (default: "CAD")
        #[arg(long, default_value = "CAD")]
        title: String,
        /// Skip PNG rendering (text & JSON manifest comparison only)
        #[arg(long)]
        no_render: bool,
    },
    /// Compare two committed IronVCS revisions of a CAD bundle and optionally post on a PR
    Review {
        /// Repository-relative path to the CAD bundle directory (e.g. `cad/wheel`)
        bundle: String,
        /// Base branch, tag, or commit hash (defaults to PR base or parent of `--head`)
        #[arg(long)]
        base: Option<String>,
        /// Head branch, tag, or commit hash (defaults to PR head or `HEAD`)
        #[arg(long)]
        head: Option<String>,
        /// Output directory for `manifest.json`, `comment.md`, and rendered PNGs
        #[arg(long)]
        out: Option<String>,
        /// Review heading title (default: "CAD")
        #[arg(long, default_value = "CAD")]
        title: String,
        /// Skip PNG rendering (text & JSON manifest comparison only)
        #[arg(long)]
        no_render: bool,
        /// Post or update the CAD review comment on a local IronVCS Pull Request ID
        #[arg(long)]
        pr: Option<u64>,
    },
    /// Rebuild safe PR review Markdown strictly from a validated `manifest.json`
    Comment {
        /// Path to `manifest.json` produced by `cad compare` or `cad review`
        manifest: String,
        /// Review heading title (default: "CAD")
        #[arg(long, default_value = "CAD")]
        title: String,
        /// Optional HTTPS URL linking to the CI run or review archive
        #[arg(long)]
        link: Option<String>,
        /// Optional JSON file mapping PNG filenames to GitHub attachment asset URLs
        #[arg(long)]
        attachments: Option<String>,
        /// Optional name of missing attachment secret to explain text-only fallback
        #[arg(long)]
        missing_secret: Option<String>,
        /// Write rebuilt Markdown comment to this file
        #[arg(long)]
        out: Option<String>,
    },
}

#[derive(Subcommand)]
enum ContentTypeCommands {
    /// List all registered content types
    List {
        /// Filter by domain (e.g. cad, eda, manuscript, database, scientific, media)
        #[arg(long)]
        domain: Option<String>,
    },
    /// Show details of a content type
    Show {
        /// Content type ID (e.g. cad/step, eda/kicad-pcb, db/sqlite)
        type_id: String,
    },
    /// Register a custom content type
    Register {
        /// Unique type ID (e.g. custom/my-format)
        id: String,
        /// Human-readable name
        #[arg(long)]
        name: String,
        /// Domain: software, cad, eda, manuscript, database, scientific, media, geospatial, legal, financial, config, documentation
        #[arg(long)]
        domain: String,
        /// File extensions (comma-separated, without dot)
        #[arg(long, value_delimiter = ',')]
        extensions: Vec<String>,
        /// Diff strategy: text, binary, structural, semantic, opaque
        #[arg(long)]
        diff_strategy: Option<String>,
        /// Merge strategy: text-three-way, manual-resolve, schema-aware, component-level, append-only, last-writer-wins
        #[arg(long)]
        merge_strategy: Option<String>,
        /// Storage tier: standard, lfs, chunked, external
        #[arg(long)]
        storage_tier: Option<String>,
    },
    /// Detect content type of file(s)
    Detect {
        /// File path(s) to examine
        paths: Vec<String>,
    },
}

#[derive(Subcommand)]
enum DatacenterCommands {
    /// Show cluster status — nodes, shards, config summary
    Status,
    /// Register a new cluster node
    RegisterNode {
        /// Unique node ID
        node_id: String,
        /// Human-readable name
        #[arg(long)]
        name: String,
        /// Network endpoint (host:port or URL)
        #[arg(long)]
        endpoint: String,
        /// Region / availability zone
        #[arg(long)]
        region: String,
        /// Role: primary, replica, relay, observer
        #[arg(long)]
        role: Option<String>,
    },
    /// Remove a node from the cluster
    RemoveNode {
        /// Node ID to remove
        node_id: String,
    },
    /// Configure cluster settings
    Configure {
        /// Object replication factor (e.g. 3)
        #[arg(long)]
        replication_factor: Option<u32>,
        /// Number of virtual shards (e.g. 256)
        #[arg(long)]
        shard_count: Option<u32>,
        /// Shard strategy: consistent-hash, range-prefix, round-robin, domain-affinity
        #[arg(long)]
        shard_strategy: Option<String>,
        /// Replication mode: sync, async, semi-sync
        #[arg(long)]
        replication_mode: Option<String>,
        /// Connection pool size per node
        #[arg(long)]
        connection_pool_size: Option<u32>,
        /// Enable or disable Prometheus metrics endpoint
        #[arg(long)]
        metrics_enabled: Option<bool>,
        /// Metrics endpoint port
        #[arg(long)]
        metrics_port: Option<u16>,
        /// Write concern — nodes that must confirm a write
        #[arg(long)]
        write_concern: Option<u32>,
    },
    /// Run health checks on all registered nodes
    Health,
    /// Collect Prometheus-style metrics
    Metrics,
}

#[derive(Subcommand)]
enum AgentProfileCommands {
    /// List all agent profiles
    List {
        /// Filter by domain (e.g. software, cad, eda, writer, dba, reviewer)
        #[arg(long)]
        domain: Option<String>,
    },
    /// Show details of an agent profile
    Show {
        /// Profile ID (e.g. swe-default, cad-designer, dba)
        profile_id: String,
    },
    /// Register a custom agent profile
    Register {
        /// Unique profile ID
        profile_id: String,
        /// Human-readable name
        #[arg(long)]
        name: String,
        /// Domain: software, cad, eda, writer, dba, reviewer, ci, security, data-science, devops, qa, general
        #[arg(long)]
        domain: String,
        /// Capabilities (comma-separated): read, write, branch, merge, review, deploy, test, diff, lfs, intent, converge, orchestrate, etc.
        #[arg(long, value_delimiter = ',')]
        capabilities: Vec<String>,
        /// Trust level: untrusted, limited, standard, elevated, admin
        #[arg(long)]
        trust_level: Option<String>,
        /// Supported content type IDs (comma-separated)
        #[arg(long, value_delimiter = ',')]
        content_types: Vec<String>,
        /// Allowed path patterns (comma-separated globs)
        #[arg(long, value_delimiter = ',')]
        allowed_paths: Vec<String>,
        /// Denied path patterns (comma-separated globs)
        #[arg(long, value_delimiter = ',')]
        denied_paths: Vec<String>,
    },
    /// List capabilities across domains
    Capabilities {
        /// Filter by domain
        #[arg(long)]
        domain: Option<String>,
    },
    /// Remove a custom agent profile
    Remove {
        /// Profile ID to remove
        profile_id: String,
    },
}

#[derive(Subcommand)]
enum PeerCommands {
    /// Add a federation peer
    Add {
        /// Peer DID
        did: String,
        /// Network endpoint
        #[arg(long)]
        endpoint: String,
        /// Peer public key (hex)
        #[arg(long)]
        public_key: String,
        /// Human-readable alias
        #[arg(long)]
        alias: Option<String>,
    },
    /// Remove a peer
    Remove {
        /// Peer DID
        did: String,
    },
    /// List all peers
    List,
    /// Show peer details
    Show {
        /// Peer DID
        did: String,
    },
    /// Sync with a peer
    Sync {
        /// Peer DID
        did: String,
    },
}

#[derive(Subcommand)]
enum UndoCommands {
    /// List recent operations
    List {
        /// Number of entries to show
        #[arg(short, long, default_value = "20")]
        count: usize,
    },
    /// Undo the last operation (or a specific one by ID)
    Revert {
        /// Operation ID to undo (defaults to most recent)
        id: Option<u64>,
    },
    /// Redo a previously undone operation
    Redo {
        /// Operation ID to redo (defaults to most recent undone)
        id: Option<u64>,
    },
}

#[derive(Subcommand)]
enum StackCommands {
    /// List all stacked branch chains
    List,
    /// Push a new branch onto the current branch (create a stacked branch)
    Push {
        /// Name for the new stacked branch
        name: String,
    },
    /// Restack all dependent branches after amending/editing commits
    Restack,
    /// Show the stack containing the current branch
    Show,
}

#[derive(Subcommand)]
enum WorkspaceCommands {
    /// List all virtual branches in the workspace
    List,
    /// Create a new virtual branch
    Create {
        /// Branch name
        name: String,
    },
    /// Apply a virtual branch to the workspace
    Apply {
        /// Branch name
        name: String,
    },
    /// Unapply a virtual branch from the workspace
    Unapply {
        /// Branch name
        name: String,
    },
    /// Move a file from one virtual branch to another
    MoveFile {
        /// File path
        file: String,
        /// Source branch
        #[arg(long)]
        from: String,
        /// Destination branch
        #[arg(long)]
        to: String,
    },
}

#[derive(Subcommand)]
enum AiCommands {
    /// Generate a commit message from staged changes
    CommitMessage {
        /// Additional context for the AI
        #[arg(long)]
        context: Option<String>,
    },
    /// Generate a branch name from a description
    BranchName {
        /// Description of the work
        description: String,
    },
    /// Generate a PR description from branch diff
    PrDescription {
        /// Head branch (defaults to current)
        #[arg(long)]
        head: Option<String>,
        /// Base branch (defaults to main)
        #[arg(long)]
        base: Option<String>,
    },
}

/// Run the CLI. Both binaries call this and nothing else.
pub fn main() {
    // Honour the former `LIT_*` variable names before anything reads the
    // environment, and before the worker thread below exists -- `set_var`
    // wants a single-threaded process.
    crate::env_compat::bridge_legacy_vars();

    // Use a thread with a larger stack to avoid stack overflow in debug builds.
    // The Commands enum + route_request match arms produce large stack frames
    // that exceed the default 8 MB stack in unoptimized debug builds on Windows.
    const STACK_SIZE: usize = 16 * 1024 * 1024; // 16 MB

    let builder = std::thread::Builder::new()
        .name("ironvcs-main".to_string())
        .stack_size(STACK_SIZE);

    let handler = builder.spawn(run).expect("Failed to spawn main thread");

    if let Err(e) = handler.join() {
        // Re-panic on the main thread so the exit code is non-zero
        std::panic::resume_unwind(e);
    }
}

/// Which metadata directory a newly created repository gets.
///
/// `--compat-layout` wins over `IRONVCS_LAYOUT`, because a flag on this
/// invocation is a more specific statement than a variable inherited from the
/// environment.
fn layout_for_new(compat_layout: bool) -> core::layout::Layout {
    if compat_layout {
        core::layout::Layout::Legacy
    } else {
        core::layout::Layout::default_for_new()
    }
}

/// Parse the command line, naming the command after however it was invoked.
///
/// The binary is installed twice, as `ironvcs` and as `lit`. Usage and error
/// text must name the command the reader actually typed: help that says
/// `ironvcs` to someone who typed `lit` cannot be copied back into their
/// shell, and for an agent reading `--help` to discover the interface it is
/// worse than cosmetic -- it would learn a command name that may not be on
/// its `PATH`.
///
/// Anything other than `lit` is reported as `ironvcs`, including a renamed
/// copy, since inventing a third name from `argv[0]` would let a symlink
/// decide what the tool calls itself.
/// The subcommand path as invoked, e.g. `status` or `server user add`.
///
/// Set once from clap's matches; empty before `parse_args` runs, which is the
/// case for library callers and the server.
static COMMAND_PATH: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The name to put in a response's `command` field.
fn command_path() -> &'static str {
    match COMMAND_PATH.get() {
        Some(p) if !p.is_empty() => p.as_str(),
        _ => "ironvcs",
    }
}

fn parse_args() -> Cli {
    use clap::{CommandFactory, FromArgMatches};

    // Records the invoked name for every later message, not just for clap.
    let name = crate::progname::init();

    let matches = Cli::command().name(name).bin_name(name).get_matches();

    // The subcommand path, while the matches are still here to ask. The error
    // envelope has a `command` field and it was being filled with the error
    // code, so every failure reported `"command":"REPO_NOT_FOUND"` -- the one
    // field that tells a caller which of its requests failed carried no
    // information at all, and duplicated the field next to it.
    let mut path = Vec::new();
    let mut cursor = matches.subcommand();
    while let Some((sub, sub_matches)) = cursor {
        path.push(sub.to_string());
        cursor = sub_matches.subcommand();
    }
    let _ = COMMAND_PATH.set(path.join(" "));
    match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        // clap has already written the message; mirror its own exit path.
        Err(e) => e.exit(),
    }
}

fn run() {
    // FIPS 140-3 IG 9.6: Run power-on self-tests before any crypto operations
    let crypto_config = crypto::CryptoConfig::load();
    if crypto_config.enable_self_tests {
        let mut fips = crypto::fips::FipsModule::new();
        if let Err(e) = fips.power_on_self_test() {
            eprintln!("FATAL: FIPS power-on self-test failed: {}", e);
            eprintln!("Cryptographic module integrity cannot be verified. Aborting.");
            process::exit(1);
        }
    }

    let cli = parse_args();

    // Enable airgap mode if flag is set
    if cli.airgapped {
        network::AirgapConfig::enable_airgap_mode();
        eprintln!("🔒 AIRGAP MODE ENABLED - Network protocols blocked");
    }

    // Set passphrase env var from CLI flags (so encryption functions pick it up)
    if let Some(passphrase) = &cli.passphrase {
        // SAFETY: Called in single-threaded main() before any thread spawning
        unsafe {
            std::env::set_var("IRONVCS_PASSPHRASE", passphrase);
        }
    } else if let Some(file_path) = &cli.passphrase_file {
        // SAFETY: Called in single-threaded main() before any thread spawning
        unsafe {
            std::env::set_var("IRONVCS_PASSPHRASE_FILE", file_path);
        }
    }

    // SECURITY: Clear passphrase from environment immediately after encryption
    // subsystem reads it, to minimize exposure window. Deferred to after command
    // dispatch so encryption functions can still read it.
    // We use a scope guard pattern: set a flag to clear on exit.
    struct PassphraseCleaner {
        clear_passphrase: bool,
        clear_passphrase_file: bool,
    }
    impl Drop for PassphraseCleaner {
        fn drop(&mut self) {
            // SAFETY: Called during main() cleanup, no other threads accessing env
            unsafe {
                if self.clear_passphrase {
                    std::env::remove_var("IRONVCS_PASSPHRASE");
                }
                if self.clear_passphrase_file {
                    std::env::remove_var("IRONVCS_PASSPHRASE_FILE");
                }
            }
        }
    }
    let _passphrase_cleaner = PassphraseCleaner {
        clear_passphrase: cli.passphrase.is_some(),
        clear_passphrase_file: cli.passphrase_file.is_some(),
    };

    // Load hierarchical config (user global -> repo-local -> env vars).
    //
    // The warnings are no longer dropped: they go into the envelope of
    // whatever command this process runs, so a caller whose configuration
    // file could not be read, could not be parsed, or named a key that no
    // longer exists is told about it in the response it is already reading.
    // Loading happens before any command, so there is no response of its own
    // to attach them to -- hence the hand-off rather than a return value.
    //
    // Each setting connected here had to be connected against the default the
    // code already applied rather than on top of it: `merge.default_strategy`
    // needed clap to stop supplying `recursive` ahead of it, and
    // `performance.lfs_threshold` had a second 10 MiB literal in `lfs
    // migrate`. Several settings are still read by nothing -- see the
    // `performance` and `lfs` notes in `config.rs` for which, and why
    // connecting them means building the feature rather than passing a value.
    let loaded = config::LitConfig::load(core::find_repo_root().ok().as_deref());
    response::set_startup_warnings(loaded.warnings);
    // Published for every command in this process, before any of them runs.
    config::set_active(loaded.config);

    let format = Format::resolve(cli.json, cli.human, cli.output.as_deref(), cli.pretty);

    // Helper macro to run a command, render its response, and handle errors
    // Structured error output uses LitError for machine-readable codes and suggestions
    macro_rules! run {
        ($expr:expr) => {
            match $expr {
                Ok(resp) => {
                    let output = formatter::format_response(&resp, format);
                    use std::io::Write;
                    if std::io::stdout().write_all(&output).is_err() {
                        process::exit(1);
                    }
                    println!();
                }
                Err(e) => {
                    let output = formatter::format_error(&e, command_path(), format);
                    use std::io::Write;
                    let _ = std::io::stderr().write_all(&output);
                    let _ = std::io::stderr().write_all(b"\n");
                    process::exit(1);
                }
            }
        };
    }

    match cli.command {
        Commands::Init {
            bare,
            compat_layout,
            encrypt,
            path,
        } => run!(commands::init::execute_with_options(
            bare,
            path,
            layout_for_new(compat_layout),
            encrypt
        )),
        Commands::Add { files } => run!(commands::add::execute(files)),
        Commands::Commit {
            message,
            author,
            intent,
        } => {
            match intent {
                None => run!(commands::commit::execute(message, author)),
                Some(intent_id) => {
                    // Checked before the commit, not after. `attach_commit`
                    // fails when the intent does not exist or is not Active,
                    // and both are knowable now -- so a request that cannot
                    // be honoured in full is refused before anything is
                    // written, rather than half-done and reported as whole.
                    let attached = (|| -> Result<_, crate::errors::LitError> {
                        let root = core::find_repo_root()?;
                        // Fails here if the intent does not exist, before
                        // anything is written.
                        commands::intent::load_intent(&root, &intent_id)?;
                        let resp = commands::commit::execute(message, author)?;
                        // Not `let _ =`: the pre-check makes a failure here a
                        // genuine surprise, and the commit it belongs to is
                        // already recorded, so swallowing it would leave the
                        // intent silently unlinked.
                        commands::intent::attach_commit(&root, &intent_id, &resp.hash)?;
                        Ok(resp)
                    })();
                    run!(attached)
                }
            }
        }
        Commands::Status => run!(commands::status::execute()),
        Commands::Log { count, oneline } => run!(commands::log::execute(count, oneline)),
        Commands::Branch { name, delete, all } => {
            run!(commands::branch::execute(name, delete, all))
        }
        Commands::Checkout { target, b, force } => {
            run!(commands::checkout::execute(target, b, force))
        }
        Commands::Merge { branch, strategy } => {
            run!(commands::merge::execute(branch, strategy))
        }
        Commands::Resolve {
            file,
            strategy,
            all,
            finish,
        } => run!(commands::resolve::execute(file, strategy, all, finish)),
        Commands::Show { object } => run!(commands::show::execute(object)),
        Commands::Remote { command } => run!(commands::remote::execute(command.map(to_lib_remote))),
        Commands::Push {
            remote,
            branch,
            force,
        } => run!(commands::push::execute(remote, branch, force)),
        Commands::Pull { remote, branch } => run!(commands::pull::execute(remote, branch)),
        Commands::Fetch { remote, branch } => run!(commands::fetch::execute(remote, branch)),
        Commands::Clone {
            url,
            directory,
            branch,
            rev,
            depth,
        } => run!(commands::clone::execute_with_options(
            url,
            directory,
            commands::clone::CloneOptions { branch, rev, depth },
        )),
        Commands::Config { command } => run!(commands::config::execute(command.map(to_lib_config))),
        Commands::Diff {
            staged,
            stat,
            word_diff,
            ref1,
            ref2,
        } => run!(commands::diff::execute(staged, stat, word_diff, ref1, ref2)),
        Commands::Tag {
            name,
            message,
            annotate,
            delete,
            sign,
            verify,
            list,
            commit,
        } => run!(commands::tag::execute(
            name, message, annotate, delete, sign, verify, list, commit
        )),
        Commands::Agent { action } => match action {
            AgentAction::Start { timeout } => run!(commands::agent::start(timeout)),
            AgentAction::Unlock { timeout } => run!(commands::agent::unlock(timeout)),
            AgentAction::Lock { all } => run!(commands::agent::lock(all)),
            AgentAction::Status => run!(commands::agent::status()),
            AgentAction::Stop => run!(commands::agent::stop()),
        },
        Commands::RotateKey {
            new_passphrase,
            new_passphrase_file,
        } => run!(commands::rotate_key::rotate_key_with_options(
            new_passphrase.as_deref(),
            new_passphrase_file.as_deref(),
        )),
        Commands::MigrateEncryption => run!(commands::migrate_encryption::execute()),
        Commands::MigrateLayout {
            dry_run,
            user,
            path,
        } => run!(commands::migrate_layout::execute(dry_run, user, path)),

        // Phase 1.5-1.8
        Commands::Stash { command } => run!(commands::stash::execute(command.map(to_lib_stash))),
        Commands::Reset { target, soft, hard } => {
            run!(commands::reset::execute(target, soft, hard))
        }
        Commands::Revert { target } => run!(commands::revert::execute(target)),
        Commands::CherryPick { target } => run!(commands::cherry_pick::execute(target)),
        Commands::Rebase {
            base,
            interactive,
            onto,
            abort,
            cont,
        } => {
            run!(commands::rebase::execute(
                base,
                interactive,
                onto,
                abort,
                cont
            ))
        }
        Commands::Blame { file } => run!(commands::blame::execute(file)),
        Commands::Bisect { command } => run!(commands::bisect::execute(command.map(to_lib_bisect))),
        Commands::Reflog { ref_name, count } => run!(commands::reflog::execute(ref_name, count)),

        // Phase 2
        Commands::Batch { atomic, dry_run } => {
            let resp = commands::batch::execute(atomic, dry_run);
            let failed = resp.as_ref().map(|r| r.failed).unwrap_or(0);
            run!(resp);
            // `run!` returns on Ok, and a batch with failed operations was
            // reported `status: "ok"` with exit code 0 -- so
            // `ironvcs batch < ops.jsonl && deploy` ran the deploy after a
            // batch in which every operation failed. The per-operation
            // results are still printed above, because they are the useful
            // part; what changes is that the shell is told.
            if failed > 0 {
                process::exit(1);
            }
        }
        Commands::Tx { command } => match command {
            TxCommands::Begin => run!(commands::transaction::execute_begin()),
            TxCommands::Commit => run!(commands::transaction::execute_commit_tx()),
            TxCommands::Rollback => run!(commands::transaction::execute_rollback()),
        },
        Commands::Snapshot {
            message,
            author,
            metadata,
        } => {
            let meta = match metadata
                .map(|s| serde_json::from_str::<serde_json::Value>(&s))
                .transpose()
            {
                Ok(v) => v,
                Err(e) => {
                    let lit_err =
                        errors::LitError::general(format!("Invalid metadata JSON: {}", e));
                    let output = formatter::format_error(&lit_err, "snapshot", format);
                    use std::io::Write;
                    let _ = std::io::stderr().write_all(&output);
                    let _ = std::io::stderr().write_all(b"\n");
                    process::exit(1);
                }
            };
            run!(commands::snapshot::execute(message, author, meta))
        }
        Commands::Search {
            query,
            messages,
            metadata,
            max_results,
        } => {
            run!(commands::search::execute(
                query,
                messages,
                metadata,
                max_results
            ))
        }
        Commands::Watch { debounce, filter } => run!(commands::watch::execute(debounce, filter)),
        Commands::Verify => run!(commands::verify::execute()),

        // Phase 3
        Commands::Serve {
            port,
            token,
            stdio,
            daemon,
        } => {
            // Only the HTTP form checks a bearer token. `execute_stdio` and
            // `execute_daemon` take none and have no authentication at all,
            // so passing `--token` with either used to serve an unauthenticated
            // endpoint while the operator believed otherwise -- and `--token`
            // also reads IRONVCS_API_TOKEN, so exporting it once was enough.
            if token.is_some() && (stdio || daemon) {
                let which = if stdio { "--stdio" } else { "--daemon" };
                // Through `run!` rather than an early return: that is what
                // renders the error code and the suggestions, and an
                // unexplained refusal here would be no better than the
                // silent drop it replaces.
                run!(Err::<response::ServeResponse, crate::errors::LitError>(
                    crate::errors::LitError::from(format!(
                        "serve: {} does not check a bearer token, so --token would be ignored \
                         and the endpoint served without authentication",
                        which
                    ))
                ))
            } else if stdio {
                run!(commands::serve::execute_stdio())
            } else if daemon {
                run!(commands::serve::execute_daemon(port))
            } else {
                run!(commands::serve::execute(port, token))
            }
        }
        Commands::Server { command } => match command {
            ServerCommands::Serve {
                bind,
                port,
                tls_cert,
                tls_key,
                banner,
                users,
                tokens,
                audit_log,
                no_audit,
                allow_plaintext,
                trusted_proxy,
                idle_timeout,
                max_lifetime,
                max_attempts,
                lockout_secs,
            } => {
                let mut options = match crate::server::ServerOptions::local(port) {
                    Ok(o) => o,
                    Err(e) => {
                        let err = crate::errors::LitError::Config(e);
                        let output = formatter::format_error(&err, command_path(), format);
                        use std::io::Write;
                        let _ = std::io::stderr().write_all(&output);
                        let _ = std::io::stderr().write_all(
                            b"
",
                        );
                        process::exit(1);
                    }
                };
                options.bind = format!("{}:{}", bind, port);
                options.tls = match (tls_cert, tls_key) {
                    (Some(certificate), Some(private_key)) => Some(crate::server::tls::TlsPaths {
                        certificate,
                        private_key,
                    }),
                    // clap's `requires` makes the mixed cases unreachable.
                    _ => None,
                };
                options.banner_path = banner;
                if let Some(path) = users {
                    options.users_path = path;
                }
                options.tokens_path = tokens;
                options.audit_path = audit_log;
                options.audit_enabled = !no_audit;
                options.allow_plaintext = allow_plaintext;
                options.trusted_proxies = trusted_proxy;
                options.session_policy = crate::server::session::SessionPolicy {
                    idle_timeout: std::time::Duration::from_secs(idle_timeout),
                    max_lifetime: std::time::Duration::from_secs(max_lifetime),
                    ..crate::server::session::SessionPolicy::default()
                };
                options.lockout_policy = crate::server::auth::LockoutPolicy {
                    max_attempts,
                    lockout_secs,
                    ..crate::server::auth::LockoutPolicy::default()
                };
                run!(commands::server::execute_serve(options))
            }

            ServerCommands::User { command } => match command {
                ServerUserCommands::Add {
                    username,
                    role,
                    password_file,
                    password_stdin,
                    users,
                } => {
                    let password = match read_server_password(password_file, password_stdin) {
                        Ok(p) => p,
                        Err(e) => {
                            let output = formatter::format_error(&e, command_path(), format);
                            use std::io::Write;
                            let _ = std::io::stderr().write_all(&output);
                            let _ = std::io::stderr().write_all(
                                b"
",
                            );
                            process::exit(1);
                        }
                    };
                    run!(commands::server::user_add(username, password, role, users))
                }
                ServerUserCommands::List { users } => {
                    run!(commands::server::user_list(users))
                }
                ServerUserCommands::Role {
                    username,
                    role,
                    users,
                } => run!(commands::server::user_role(username, role, users)),
                ServerUserCommands::Password {
                    username,
                    password_file,
                    password_stdin,
                    users,
                } => {
                    let password = match read_server_password(password_file, password_stdin) {
                        Ok(p) => p,
                        Err(e) => {
                            let output = formatter::format_error(&e, command_path(), format);
                            use std::io::Write;
                            let _ = std::io::stderr().write_all(&output);
                            let _ = std::io::stderr().write_all(
                                b"
",
                            );
                            process::exit(1);
                        }
                    };
                    run!(commands::server::user_password(username, password, users))
                }
                ServerUserCommands::Disable { username, users } => {
                    run!(commands::server::user_set_disabled(username, true, users))
                }
                ServerUserCommands::Enable { username, users } => {
                    run!(commands::server::user_set_disabled(username, false, users))
                }
                ServerUserCommands::Remove { username, users } => {
                    run!(commands::server::user_remove(username, users))
                }
                ServerUserCommands::Unlock { username, users } => {
                    run!(commands::server::user_unlock(username, users))
                }
            },

            ServerCommands::Token { command } => match command {
                ServerTokenCommands::Create {
                    owner,
                    label,
                    role,
                    expires_days,
                    users,
                    tokens,
                } => run!(commands::server::token_create(
                    owner,
                    label,
                    role,
                    expires_days,
                    users,
                    tokens,
                )),
                ServerTokenCommands::List {
                    owner,
                    users,
                    tokens,
                } => run!(commands::server::token_list(owner, users, tokens)),
                ServerTokenCommands::Revoke { id, users, tokens } => {
                    run!(commands::server::token_revoke(id, users, tokens))
                }
            },
        },

        Commands::McpServe { stdio, port } => {
            // `--stdio` names the default, so it was discarded with
            // `let _ = stdio`. That made `--stdio --port 8080` serve HTTP
            // and report success, which is the opposite of what was asked
            // for on one of the two flags.
            match (stdio, port) {
                (true, Some(_)) => {
                    run!(Err::<response::McpServeResponse, crate::errors::LitError>(
                        crate::errors::LitError::from(
                            "mcp-serve: --stdio and --port name different transports; pass one",
                        )
                    ))
                }
                (_, Some(p)) => run!(commands::mcp_serve::execute_http(p)),
                (_, None) => run!(commands::mcp_serve::execute_stdio()),
            }
        }
        Commands::Swarm { command } => match command {
            SwarmCommands::Register { agent_id } => {
                run!(commands::swarm::execute_register(agent_id))
            }
            SwarmCommands::List => run!(commands::swarm::execute_list()),
            SwarmCommands::LeaseAcquire {
                agent,
                path,
                duration,
            } => {
                run!(commands::swarm::execute_lease_acquire(
                    agent, path, duration
                ))
            }
            SwarmCommands::LeaseRelease { agent, path } => {
                run!(commands::swarm::execute_lease_release(agent, path))
            }
            SwarmCommands::LeaseList => run!(commands::swarm::execute_lease_list()),
        },
        // Phase 4: Git Interop
        Commands::ImportGit { source } => run!(commands::import_git::execute(source)),
        Commands::ExportGit { destination } => run!(commands::export_git::execute(destination)),

        // Phase 5: Performance
        Commands::Gc { repack } => run!(commands::gc::execute_with_options(repack)),
        Commands::Lfs { command } => match command {
            LfsCommands::Track { patterns } => run!(commands::lfs::execute_track(patterns)),
            LfsCommands::Migrate { threshold } => run!(commands::lfs::execute_migrate(threshold)),
        },

        Commands::Ontology => {
            let ont = ontology::get_ontology();
            let resp =
                response::OntologyResponse::new(serde_json::to_value(&ont).unwrap_or_default());
            let output = formatter::format_response(&resp, format);
            use std::io::Write;
            if std::io::stdout().write_all(&output).is_err() {
                process::exit(1);
            }
            println!();
        }

        Commands::Schema { command } => {
            let schema = if let Some(ref cmd_id) = command {
                match ontology::generate_command_schema(cmd_id) {
                    Some(s) => s,
                    None => {
                        let err = errors::LitError::general(format!("unknown command: {cmd_id}"));
                        let output = formatter::format_error(&err, "schema", format);
                        use std::io::Write;
                        let _ = std::io::stderr().write_all(&output);
                        eprintln!();
                        process::exit(1);
                    }
                }
            } else {
                ontology::generate_schemas()
            };
            let resp = response::SchemaResponse::new(schema);
            let output = formatter::format_response(&resp, format);
            use std::io::Write;
            if std::io::stdout().write_all(&output).is_err() {
                process::exit(1);
            }
            println!();
        }

        // Sandbox
        Commands::Sandbox { command } => match command {
            SandboxCommands::Init { name } => run!(commands::sandbox::execute_init(name)),
            SandboxCommands::Run {
                name,
                strict,
                allow_network,
                cmd,
            } => run!(commands::sandbox::execute_run_with(
                name,
                cmd,
                commands::sandbox::RunOptions {
                    strict,
                    allow_network,
                },
            )),
            SandboxCommands::List => run!(commands::sandbox::execute_list()),
            SandboxCommands::Destroy { name } => run!(commands::sandbox::execute_destroy(name)),
        },

        // Phase 6: Decentralized Identity & Federation
        Commands::Did { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            match command {
                DidCommands::Generate { method } => {
                    let did_method = match method.to_ascii_lowercase().as_str() {
                        "ml-dsa-87" | "mldsa87" => Ok(identity::did::DidMethod::MlDsa87),
                        "ed25519" => Ok(identity::did::DidMethod::Ed25519),
                        other => Err(errors::LitError::invalid_input(format!(
                            "Unsupported DID method '{}'. Supported: ml-dsa-87",
                            other
                        ))),
                    };

                    run!(did_method
                        .and_then(identity::did::DidKeyPair::generate)
                        .and_then(|keypair| {
                            let doc = identity::did::DidDocument::from_keypair(&keypair);
                            identity::did::save_identity(&repo_root, &keypair).map(|storage| {
                                // Said plainly rather than left to be assumed.
                                // The file permissions are a real control but
                                // they are not encryption, and a caller who
                                // believes a signing key is encrypted when it
                                // is not has been misled by our silence.
                                let warnings = match storage {
                                    identity::did::IdentityStorage::Encrypted => Vec::new(),
                                    identity::did::IdentityStorage::Plaintext => {
                                        vec!["The identity's private key is stored unencrypted, \
                                         readable only by your user account. Enable \
                                         encryption for this repository to protect it at \
                                         rest."
                                            .to_string()]
                                    }
                                };
                                response::DidResponse::new(
                                    "generate".into(),
                                    format!("DID identity generated: {}", keypair.did),
                                )
                                .did(keypair.did.clone())
                                .with_warnings(warnings)
                                .with_details(serde_json::to_value(&doc).unwrap_or_default())
                            })
                        }))
                }

                DidCommands::Show => {
                    run!(identity::did::load_identity(&repo_root).map(|kp| {
                        let doc = identity::did::DidDocument::from_keypair(&kp);

                        response::DidResponse::new(
                            "show".into(),
                            format!("Current identity: {}", kp.did),
                        )
                        .did(kp.did.clone())
                        .with_details(serde_json::to_value(&doc).unwrap_or_default())
                    }))
                }

                DidCommands::Resolve { did } => {
                    run!(identity::did::resolve_did(&repo_root, &did).map(|doc| {
                        response::DidResponse::new("resolve".into(), "DID resolved".into())
                            .did(did)
                            .with_details(serde_json::to_value(&doc).unwrap_or_default())
                    }))
                }
            }
        }

        Commands::Ucan { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            match command {
                UcanCommands::Issue {
                    audience,
                    resource,
                    action,
                    duration,
                } => {
                    run!(identity::did::load_identity(&repo_root).and_then(|kp| {
                        if duration <= 0 {
                            return Err(errors::LitError::invalid_input(
                                "UCAN duration must be positive",
                            ));
                        }
                        if audience.trim().is_empty()
                            || resource.trim().is_empty()
                            || action.trim().is_empty()
                        {
                            return Err(errors::LitError::invalid_input(
                                "UCAN audience, resource, and action must not be empty",
                            ));
                        }
                        if kp.method != identity::did::DidMethod::MlDsa87 {
                            return Err(errors::LitError::not_implemented(format!(
                                "Cannot issue UCAN with {} identity; regenerate with `{} did generate --method ml-dsa-87`",
                                kp.method,
                                crate::progname::get()
                            )));
                        }
                        let sk = kp.private_key.as_deref().ok_or_else(|| {
                            errors::LitError::invalid_input(
                                "Stored DID identity has no private key available for signing UCAN tokens",
                            )
                        })?;

                        let cap = identity::ucan::Capability {
                            resource,
                            action,
                            caveats: None,
                        };

                        let mut token = identity::ucan::UcanToken::new(
                            kp.did.clone(),
                            audience,
                            vec![cap],
                            duration,
                        );
                        token.sign(sk)?;

                        let cid = identity::ucan::save_token(&repo_root, &token)?;

                        Ok(
                            response::UcanResponse::new("issue".into(), "UCAN token issued".into())
                                .token_cid(cid)
                                .with_details(serde_json::to_value(&token).unwrap_or_default()),
                        )
                    }))
                }

                UcanCommands::List { audience } => {
                    let aud = audience.unwrap_or_default();

                    run!(
                        identity::ucan::load_tokens_for(&repo_root, &aud).map(|tokens| {
                            response::UcanResponse::new(
                                "list".into(),
                                format!("{} token(s) found", tokens.len()),
                            )
                            .with_details(serde_json::to_value(&tokens).unwrap_or_default())
                        })
                    )
                }

                UcanCommands::Revoke { cid } => {
                    run!(identity::ucan::revoke_token(&repo_root, &cid).map(|()| {
                        response::UcanResponse::new("revoke".into(), "Token revoked".into())
                            .token_cid(cid)
                    }))
                }

                UcanCommands::Delegate {
                    parent,
                    audience,
                    resource,
                    action,
                    duration,
                } => {
                    run!((|| -> Result<response::UcanResponse, errors::LitError> {
                        let delegator = identity::did::load_identity(&repo_root)?;
                        let parent_tok = identity::ucan::resolve_token_spec(&repo_root, &parent)?;
                        let policy = identity::ucan::UcanPolicy::load(&repo_root)?;
                        let parent_pk =
                            policy.resolve_public_key(&repo_root, &parent_tok.issuer)?;
                        let cap = identity::ucan::Capability {
                            resource,
                            action,
                            caveats: None,
                        };
                        let child = parent_tok.delegate(
                            &parent_pk,
                            &delegator,
                            audience,
                            vec![cap],
                            duration,
                        )?;
                        let cid = identity::ucan::save_token(&repo_root, &child)?;
                        Ok(response::UcanResponse::new(
                            "delegate".into(),
                            "Delegated UCAN token issued".into(),
                        )
                        .token_cid(cid)
                        .with_details(serde_json::to_value(&child).unwrap_or_default()))
                    })())
                }

                UcanCommands::Verify {
                    token,
                    resource,
                    action,
                } => {
                    run!((|| -> Result<response::UcanResponse, errors::LitError> {
                        let resolved = identity::ucan::resolve_token_spec(&repo_root, &token)?;
                        let policy = identity::ucan::UcanPolicy::load(&repo_root)?;
                        let revoked = identity::ucan::load_revoked_cids(&repo_root)?;
                        let pool = identity::ucan::load_all_stored_tokens(&repo_root)?;
                        let verified = identity::ucan::verify_authorization(
                            &repo_root, &resolved, &resource, &action, &policy, &revoked, &pool,
                        )?;
                        let cid = verified.cid.clone();
                        Ok(response::UcanResponse::new(
                            "verify".into(),
                            format!(
                                "Verified ML-DSA-87 UCAN authorization for '{}:{}' (chain depth {})",
                                resource, action, verified.chain_depth
                            ),
                        )
                        .token_cid(cid)
                        .with_details(serde_json::to_value(&verified).unwrap_or_default()))
                    })())
                }

                UcanCommands::Policy { command } => match command {
                    UcanPolicyCommands::Show => {
                        run!(identity::ucan::UcanPolicy::load(&repo_root).map(|policy| {
                            response::UcanResponse::new(
                                "policy-show".into(),
                                format!(
                                    "UCAN enforcement: {} ({} trusted root(s), {} registered key(s))",
                                    if policy.enforce { "enabled" } else { "disabled" },
                                    policy.trusted_roots.len(),
                                    policy.known_keys.len()
                                ),
                            )
                            .with_details(serde_json::json!({
                                "enforce": policy.enforce,
                                "trusted_roots": policy.trusted_roots,
                                "registered_keys": policy.known_keys.keys().collect::<Vec<_>>(),
                            }))
                        }))
                    }
                    UcanPolicyCommands::Enable {
                        root_did,
                        public_key,
                    } => {
                        run!((|| -> Result<response::UcanResponse, errors::LitError> {
                            let mut policy = identity::ucan::UcanPolicy::load(&repo_root)?;
                            match (root_did, public_key) {
                                (Some(did), Some(pk)) => {
                                    policy.register_key(&did, &pk, true)?;
                                }
                                (Some(_), None) => {
                                    return Err(errors::LitError::invalid_input(
                                        "--public-key is required when --root-did is provided",
                                    ));
                                }
                                (None, _) => {
                                    if policy.trusted_roots.is_empty() {
                                        let local = identity::did::load_identity(&repo_root)?;
                                        policy.register_key(&local.did, &local.public_key, true)?;
                                    }
                                }
                            }
                            if policy.trusted_roots.is_empty() {
                                return Err(errors::LitError::invalid_input(
                                    "Cannot enable UCAN enforcement without at least one trusted root DID",
                                ));
                            }
                            policy.enforce = true;
                            policy.save(&repo_root)?;
                            Ok(response::UcanResponse::new(
                                "policy-enable".into(),
                                format!(
                                    "UCAN enforcement enabled ({} trusted root(s))",
                                    policy.trusted_roots.len()
                                ),
                            )
                            .with_details(serde_json::json!({
                                "enforce": policy.enforce,
                                "trusted_roots": policy.trusted_roots,
                            })))
                        })())
                    }
                    UcanPolicyCommands::Disable => {
                        run!((|| -> Result<response::UcanResponse, errors::LitError> {
                            let mut policy = identity::ucan::UcanPolicy::load(&repo_root)?;
                            policy.enforce = false;
                            policy.save(&repo_root)?;
                            Ok(response::UcanResponse::new(
                                "policy-disable".into(),
                                "UCAN enforcement disabled".into(),
                            )
                            .with_details(serde_json::json!({ "enforce": false })))
                        })())
                    }
                    UcanPolicyCommands::TrustKey {
                        did,
                        public_key,
                        root,
                    } => {
                        run!((|| -> Result<response::UcanResponse, errors::LitError> {
                            let mut policy = identity::ucan::UcanPolicy::load(&repo_root)?;
                            policy.register_key(&did, &public_key, root)?;
                            policy.save(&repo_root)?;
                            Ok(response::UcanResponse::new(
                                "policy-trust-key".into(),
                                format!(
                                    "Registered ML-DSA-87 public key for '{}'{}",
                                    did,
                                    if root { " as trusted root" } else { "" }
                                ),
                            )
                            .with_details(serde_json::json!({
                                "did": did,
                                "trusted_root": root,
                                "trusted_roots": policy.trusted_roots,
                            })))
                        })())
                    }
                },
            }
        }

        Commands::Trust { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            let engine = identity::trust::TrustEngine::new(&repo_root);

            match command {
                TrustCommands::Show { did } => {
                    run!(engine.get_score(&did).map(|score| {
                        response::TrustResponse::new(
                            "show".into(),
                            format!("Trust score for {}: {:.1}", score.did, score.score),
                        )
                        .did(score.did.clone())
                        .score(score.score)
                        .level(score.level.to_string())
                        .with_details(serde_json::to_value(&score).unwrap_or_default())
                    }))
                }

                TrustCommands::List => {
                    run!(engine.list_agents().map(|agents| {
                        response::TrustResponse::new(
                            "list".into(),
                            format!("{} agent(s) tracked", agents.len()),
                        )
                        .with_details(serde_json::to_value(&agents).unwrap_or_default())
                    }))
                }

                TrustCommands::History { did } => {
                    run!(engine.get_score(&did).map(|score| {
                        response::TrustResponse::new(
                            "history".into(),
                            format!("{} events for {}", score.events.len(), score.did),
                        )
                        .did(score.did.clone())
                        .score(score.score)
                        .level(score.level.to_string())
                        .with_details(serde_json::to_value(&score.events).unwrap_or_default())
                    }))
                }
            }
        }

        Commands::Issue { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            let author = identity::did::load_identity(&repo_root)
                .map(|kp| kp.did.clone())
                .unwrap_or_else(|_| "anonymous".to_string());

            match command {
                IssueCommands::Create { title, body, label } => {
                    run!(
                        commands::issue::create_issue(&repo_root, &title, &body, &author, label)
                            .map(|issue| {
                                response::IssueResponse::new(
                                    "create".into(),
                                    format!("Issue #{} created: {}", issue.id, issue.title),
                                )
                                .id(issue.id)
                                .with_details(serde_json::to_value(&issue).unwrap_or_default())
                            })
                    )
                }

                IssueCommands::List { state } => {
                    let filter = match state.as_str() {
                        "closed" => Some(commands::issue::IssueState::Closed),

                        "all" => None,

                        _ => Some(commands::issue::IssueState::Open),
                    };

                    run!(
                        commands::issue::list_issues(&repo_root, filter).map(|issues| {
                            response::IssueResponse::new(
                                "list".into(),
                                format!("{} issue(s)", issues.len()),
                            )
                            .with_details(serde_json::to_value(&issues).unwrap_or_default())
                        })
                    )
                }

                IssueCommands::Show { id } => {
                    run!(commands::issue::get_issue(&repo_root, id).map(|issue| {
                        response::IssueResponse::new(
                            "show".into(),
                            format!("#{}: {} [{}]", issue.id, issue.title, issue.state),
                        )
                        .id(issue.id)
                        .with_details(serde_json::to_value(&issue).unwrap_or_default())
                    }))
                }

                IssueCommands::Close { id } => {
                    run!(commands::issue::close_issue(&repo_root, id).map(|issue| {
                        response::IssueResponse::new(
                            "close".into(),
                            format!("Issue #{} closed", issue.id),
                        )
                        .id(issue.id)
                    }))
                }

                IssueCommands::Comment { id, body } => {
                    run!(
                        commands::issue::comment_issue(&repo_root, id, &author, &body).map(
                            |issue| {
                                response::IssueResponse::new(
                                    "comment".into(),
                                    format!("Comment added to issue #{}", issue.id),
                                )
                                .id(issue.id)
                            }
                        )
                    )
                }
            }
        }

        Commands::Pr { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            let author = identity::did::load_identity(&repo_root)
                .map(|kp| kp.did.clone())
                .unwrap_or_else(|_| "anonymous".to_string());

            match command {
                PrCommands::Create {
                    title,
                    body,
                    head,
                    base,
                    label,
                } => {
                    run!(commands::pr::create_pr(
                        &repo_root, &title, &body, &author, &head, &base, label
                    )
                    .map(|pr| {
                        response::PrResponse::new(
                            "create".into(),
                            format!("PR #{} created: {}", pr.id, pr.title),
                        )
                        .id(pr.id)
                        .with_details(serde_json::to_value(&pr).unwrap_or_default())
                    }))
                }

                PrCommands::List { state } => {
                    let filter = match state.as_str() {
                        "merged" => Some(commands::pr::PrState::Merged),

                        "closed" => Some(commands::pr::PrState::Closed),

                        "all" => None,

                        _ => Some(commands::pr::PrState::Open),
                    };

                    run!(commands::pr::list_prs(&repo_root, filter).map(|prs| {
                        response::PrResponse::new("list".into(), format!("{} PR(s)", prs.len()))
                            .with_details(serde_json::to_value(&prs).unwrap_or_default())
                    }))
                }

                PrCommands::Show { id } => {
                    run!(commands::pr::get_pr(&repo_root, id).map(|pr| {
                        response::PrResponse::new(
                            "show".into(),
                            format!(
                                "#{}: {} [{} -> {}] {}",
                                pr.id, pr.title, pr.head, pr.base, pr.state
                            ),
                        )
                        .id(pr.id)
                        .with_details(serde_json::to_value(&pr).unwrap_or_default())
                    }))
                }

                PrCommands::Merge { id } => {
                    run!(commands::pr::merge_pr(&repo_root, id).map(|pr| {
                        response::PrResponse::new("merge".into(), format!("PR #{} merged", pr.id))
                            .id(pr.id)
                    }))
                }

                PrCommands::Close { id } => {
                    run!(commands::pr::close_pr(&repo_root, id).map(|pr| {
                        response::PrResponse::new("close".into(), format!("PR #{} closed", pr.id))
                            .id(pr.id)
                    }))
                }

                PrCommands::Comment { id, body } => {
                    run!(
                        commands::pr::comment_pr(&repo_root, id, &author, &body).map(|pr| {
                            response::PrResponse::new(
                                "comment".into(),
                                format!("Comment added to PR #{}", pr.id),
                            )
                            .id(pr.id)
                        })
                    )
                }
            }
        }

        Commands::Subscribe { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            let subscriber = identity::did::load_identity(&repo_root)
                .map(|kp| kp.did.clone())
                .unwrap_or_else(|_| "local".to_string());

            match command {
                SubscribeCommands::Add {
                    event_types,
                    branch,
                } => {
                    let parsed: Result<Vec<events::subscription::EventType>, _> =
                        event_types.iter().map(|s| s.parse()).collect();

                    match parsed {
                        Ok(types) => {
                            run!(events::subscription::subscribe(
                                &repo_root,
                                &subscriber,
                                types,
                                branch
                            )
                            .map(|sub| {
                                response::SubscribeResponse::new(
                                    "add".into(),
                                    format!("Subscribed ({})", sub.id),
                                )
                                .subscription_id(sub.id.clone())
                                .with_details(serde_json::to_value(&sub).unwrap_or_default())
                            }))
                        }

                        Err(e) => {
                            let err =
                                errors::LitError::general(format!("Invalid event type: {}", e));

                            let output = formatter::format_error(&err, "subscribe", format);

                            use std::io::Write;

                            let _ = std::io::stderr().write_all(&output);

                            let _ = std::io::stderr().write_all(b"\n");

                            process::exit(1);
                        }
                    }
                }

                SubscribeCommands::List => {
                    run!(
                        events::subscription::list_subscriptions(&repo_root).map(|subs| {
                            response::SubscribeResponse::new(
                                "list".into(),
                                format!("{} subscription(s)", subs.len()),
                            )
                            .with_details(serde_json::to_value(&subs).unwrap_or_default())
                        })
                    )
                }

                SubscribeCommands::Remove { id } => {
                    let id_clone = id.clone();

                    run!(
                        events::subscription::unsubscribe(&repo_root, &id).map(|()| {
                            response::SubscribeResponse::new(
                                "remove".into(),
                                "Subscription removed".into(),
                            )
                            .subscription_id(id_clone)
                        })
                    )
                }

                SubscribeCommands::Events { event_type, limit } => {
                    let et = event_type
                        .as_deref()
                        .map(|s| s.parse::<events::subscription::EventType>())
                        .transpose();

                    match et {
                        Ok(filter) => {
                            run!(events::subscription::read_events(
                                &repo_root,
                                filter.as_ref(),
                                limit
                            )
                            .map(|evts| {
                                response::SubscribeResponse::new(
                                    "events".into(),
                                    format!("{} event(s)", evts.len()),
                                )
                                .with_details(serde_json::to_value(&evts).unwrap_or_default())
                            }))
                        }

                        Err(e) => {
                            let err =
                                errors::LitError::general(format!("Invalid event type: {}", e));

                            let output = formatter::format_error(&err, "subscribe", format);

                            use std::io::Write;

                            let _ = std::io::stderr().write_all(&output);

                            let _ = std::io::stderr().write_all(b"\n");

                            process::exit(1);
                        }
                    }
                }
            }
        }

        Commands::Delegate { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            let my_did = identity::did::load_identity(&repo_root)
                .map(|kp| kp.did.clone())
                .unwrap_or_else(|_| "anonymous".to_string());

            match command {
                DelegateCommands::Create {
                    to,
                    title,
                    description,
                    priority,
                    scope,
                } => {
                    let prio = match priority.as_str() {
                        "low" => commands::delegate::TaskPriority::Low,

                        "high" => commands::delegate::TaskPriority::High,

                        "critical" => commands::delegate::TaskPriority::Critical,

                        _ => commands::delegate::TaskPriority::Medium,
                    };

                    run!(commands::delegate::create_task(
                        &repo_root,
                        &my_did,
                        &to,
                        &title,
                        &description,
                        prio,
                        scope,
                        None,
                        None,
                    )
                    .map(|task| {
                        response::DelegateResponse::new(
                            "create".into(),
                            format!("Task '{}' delegated to {}", task.title, task.delegatee),
                        )
                        .task_id(task.id.clone())
                        .with_details(serde_json::to_value(&task).unwrap_or_default())
                    }))
                }

                DelegateCommands::Accept { task_id } => {
                    run!(commands::delegate::update_task_status(
                        &repo_root,
                        &task_id,
                        commands::delegate::TaskStatus::Accepted,
                        Some("Accepted".into()),
                    )
                    .map(|task| {
                        response::DelegateResponse::new(
                            "accept".into(),
                            format!("Task {} accepted", task.id),
                        )
                        .task_id(task.id.clone())
                    }))
                }

                DelegateCommands::Complete { task_id, result } => {
                    run!(
                        commands::delegate::complete_task(&repo_root, &task_id, &result).map(
                            |task| {
                                response::DelegateResponse::new(
                                    "complete".into(),
                                    format!("Task {} completed", task.id),
                                )
                                .task_id(task.id.clone())
                                .with_details(serde_json::to_value(&task).unwrap_or_default())
                            }
                        )
                    )
                }

                DelegateCommands::List { agent, status } => {
                    let st = status.map(|s| match s.as_str() {
                        "pending" => commands::delegate::TaskStatus::Pending,

                        "accepted" => commands::delegate::TaskStatus::Accepted,

                        "in-progress" => commands::delegate::TaskStatus::InProgress,

                        "completed" => commands::delegate::TaskStatus::Completed,

                        "failed" => commands::delegate::TaskStatus::Failed,

                        "rejected" => commands::delegate::TaskStatus::Rejected,

                        _ => commands::delegate::TaskStatus::Pending,
                    });

                    run!(
                        commands::delegate::list_tasks(&repo_root, agent.as_deref(), st).map(
                            |tasks| {
                                response::DelegateResponse::new(
                                    "list".into(),
                                    format!("{} task(s)", tasks.len()),
                                )
                                .with_details(serde_json::to_value(&tasks).unwrap_or_default())
                            }
                        )
                    )
                }

                DelegateCommands::Show { task_id } => {
                    run!(
                        commands::delegate::get_task(&repo_root, &task_id).map(|task| {
                            response::DelegateResponse::new(
                                "show".into(),
                                format!("{} [{}]", task.title, task.status),
                            )
                            .task_id(task.id.clone())
                            .with_details(serde_json::to_value(&task).unwrap_or_default())
                        })
                    )
                }
            }
        }

        Commands::Peer { command } => {
            let repo_root = core::find_repo_root()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());

            match command {
                PeerCommands::Add {
                    did,
                    endpoint,
                    public_key,
                    alias,
                } => {
                    let peer = federation::peers::PeerInfo {
                        did: did.clone(),

                        alias,

                        endpoint,

                        public_key_hex: public_key,

                        last_known_head: None,

                        last_sync: None,

                        reachable: false,

                        added: chrono::Utc::now().to_rfc3339(),
                    };

                    run!(federation::peers::add_peer(&repo_root, &peer).map(|()| {
                        response::FederationResponse::new(
                            "add".into(),
                            format!("Peer {} added", did),
                        )
                        .with_details(serde_json::to_value(&peer).unwrap_or_default())
                    }))
                }

                PeerCommands::Remove { did } => {
                    let did_clone = did.clone();

                    run!(federation::peers::remove_peer(&repo_root, &did).map(|()| {
                        response::FederationResponse::new(
                            "remove".into(),
                            format!("Peer {} removed", did_clone),
                        )
                    }))
                }

                PeerCommands::List => {
                    run!(federation::peers::list_peers(&repo_root).map(|peers| {
                        response::FederationResponse::new(
                            "list".into(),
                            format!("{} peer(s)", peers.len()),
                        )
                        .with_details(serde_json::to_value(&peers).unwrap_or_default())
                    }))
                }

                PeerCommands::Show { did } => {
                    run!(federation::peers::get_peer(&repo_root, &did).map(|peer| {
                        response::FederationResponse::new(
                            "show".into(),
                            format!(
                                "Peer: {} ({})",
                                peer.did,
                                if peer.reachable {
                                    "reachable"
                                } else {
                                    "unreachable"
                                }
                            ),
                        )
                        .with_details(serde_json::to_value(&peer).unwrap_or_default())
                    }))
                }

                PeerCommands::Sync { did } => {
                    // This computes a want list from the local repository and
                    // does not contact the peer -- there is no transfer code
                    // on the path. It used to report `action: "sync"` with
                    // `status: ok`, which reads as a completed sync; against a
                    // peer on a closed port it said so just as cheerfully.
                    // The action and the message now say what was done, and
                    // the peer's own reachability is reported rather than
                    // implied.
                    // The message around this was already made honest about
                    // not transferring anything; the number in it was not.
                    // `unwrap_or_default()` reported "0 objects wanted" when
                    // the want list could not be computed, which tells the
                    // operator the peer needs nothing -- the one answer that
                    // makes a sync look unnecessary.
                    run!(
                        federation::peers::generate_want_list(&repo_root).and_then(|wants| {
                            federation::peers::get_peer(&repo_root, &did).map(|peer| {
                                response::FederationResponse::new(
                                    "sync-plan".into(),
                                    format!(
                                        "Planned a sync with {}: {} objects wanted. Nothing was \
                                 transferred and the peer was not contacted -- object exchange \
                                 is not implemented.",
                                        did,
                                        wants.len()
                                    ),
                                )
                                .with_details(serde_json::json!({
                                    "wants": wants,
                                    "transferred": 0,
                                    "peer_contacted": false,
                                    "endpoint": peer.endpoint,
                                    "last_known_reachable": peer.reachable,
                                }))
                            })
                        })
                    )
                }
            }
        }

        Commands::Intent { command } => match command {
            IntentCommands::Create {
                title,
                agent,
                scope,
                priority,
                parent,
                ucan_proof,
            } => {
                let prio = match priority.as_str() {
                    "low" => commands::intent::IntentPriority::Low,
                    "high" => commands::intent::IntentPriority::High,
                    "critical" => commands::intent::IntentPriority::Critical,
                    _ => commands::intent::IntentPriority::Medium,
                };
                run!(commands::intent::execute_create(
                    title, agent, scope, prio, parent, ucan_proof
                ))
            }
            IntentCommands::List { status, agent } => {
                run!(commands::intent::execute_list(status, agent))
            }
            IntentCommands::Show { intent_id } => {
                run!(commands::intent::execute_show(intent_id))
            }
            IntentCommands::Close { intent_id } => {
                run!(commands::intent::execute_close(intent_id))
            }
        },

        Commands::Converge {
            intent_id,
            strategy,
            verify,
            dry_run,
            target,
        } => {
            run!(commands::converge::execute(
                intent_id, strategy, verify, dry_run, target
            ))
        }

        Commands::Cad { command } => match command {
            CadCommands::Validate { bundle } => run!(commands::cad::execute_validate(&bundle)),
            CadCommands::Compare {
                before,
                after,
                out,
                base_commit,
                head_commit,
                title,
                no_render,
            } => run!(commands::cad::execute_compare(
                &before,
                &after,
                out,
                base_commit,
                head_commit,
                title,
                no_render,
            )),
            CadCommands::Review {
                bundle,
                base,
                head,
                out,
                title,
                no_render,
                pr,
            } => run!(commands::cad::execute_review(
                &bundle, base, head, out, title, no_render, pr,
            )),
            CadCommands::Comment {
                manifest,
                title,
                link,
                attachments,
                missing_secret,
                out,
            } => run!(commands::cad::execute_comment(
                &manifest,
                title,
                link,
                attachments,
                missing_secret,
                out,
            )),
        },

        Commands::ContentType { command } => match command {
            ContentTypeCommands::List { domain } => {
                run!(commands::content_type::execute_list(domain))
            }
            ContentTypeCommands::Show { type_id } => {
                run!(commands::content_type::execute_show(type_id))
            }
            ContentTypeCommands::Register {
                id,
                name,
                domain,
                extensions,
                diff_strategy,
                merge_strategy,
                storage_tier,
            } => {
                run!(commands::content_type::execute_register(
                    id,
                    name,
                    domain,
                    extensions,
                    diff_strategy,
                    merge_strategy,
                    storage_tier,
                ))
            }
            ContentTypeCommands::Detect { paths } => {
                run!(commands::content_type::execute_detect(paths))
            }
        },

        Commands::Datacenter { command } => match command {
            DatacenterCommands::Status => {
                run!(commands::datacenter::execute_status())
            }
            DatacenterCommands::RegisterNode {
                node_id,
                name,
                endpoint,
                region,
                role,
            } => {
                run!(commands::datacenter::execute_register_node(
                    node_id, name, endpoint, region, role
                ))
            }
            DatacenterCommands::RemoveNode { node_id } => {
                run!(commands::datacenter::execute_remove_node(node_id))
            }
            DatacenterCommands::Configure {
                replication_factor,
                shard_count,
                shard_strategy,
                replication_mode,
                connection_pool_size,
                metrics_enabled,
                metrics_port,
                write_concern,
            } => {
                run!(commands::datacenter::execute_configure(
                    replication_factor,
                    shard_count,
                    shard_strategy,
                    replication_mode,
                    connection_pool_size,
                    metrics_enabled,
                    metrics_port,
                    write_concern,
                ))
            }
            DatacenterCommands::Health => {
                run!(commands::datacenter::execute_health())
            }
            DatacenterCommands::Metrics => {
                run!(commands::datacenter::execute_metrics())
            }
        },

        Commands::AgentProfile { command } => match command {
            AgentProfileCommands::List { domain } => {
                run!(commands::agent_profile::execute_list(domain))
            }
            AgentProfileCommands::Show { profile_id } => {
                run!(commands::agent_profile::execute_show(profile_id))
            }
            AgentProfileCommands::Register {
                profile_id,
                name,
                domain,
                capabilities,
                trust_level,
                content_types,
                allowed_paths,
                denied_paths,
            } => {
                run!(commands::agent_profile::execute_register(
                    profile_id,
                    name,
                    domain,
                    capabilities,
                    trust_level,
                    content_types,
                    allowed_paths,
                    denied_paths,
                ))
            }
            AgentProfileCommands::Capabilities { domain } => {
                run!(commands::agent_profile::execute_capabilities(domain))
            }
            AgentProfileCommands::Remove { profile_id } => {
                run!(commands::agent_profile::execute_remove(profile_id))
            }
        },

        // GitButler-parity features
        Commands::Amend { message, author } => run!(commands::amend::execute(message, author)),
        Commands::Reword { message, target } => run!(commands::reword::execute(message, target)),
        Commands::Squash { count, message } => run!(commands::squash::execute(count, message)),
        Commands::Uncommit { discard } => run!(commands::uncommit::execute(discard)),
        Commands::Absorb { base, dry_run } => run!(commands::absorb::execute(base, dry_run)),
        Commands::Clean { dry_run } => run!(commands::clean::execute(dry_run)),
        Commands::Undo { command } => match command {
            UndoCommands::List { count } => run!(commands::undo::execute_list(count)),
            UndoCommands::Revert { id } => run!(commands::undo::execute_undo(id)),
            UndoCommands::Redo { id } => run!(commands::undo::execute_redo(id)),
        },
        Commands::Stack { command } => match command {
            StackCommands::List => run!(commands::stack::execute_list()),
            StackCommands::Push { name } => run!(commands::stack::execute_push(name)),
            StackCommands::Restack => run!(commands::stack::execute_restack()),
            StackCommands::Show => run!(commands::stack::execute_show()),
        },
        Commands::Workspace { command } => match command {
            WorkspaceCommands::List => run!(commands::workspace::execute_list()),
            WorkspaceCommands::Create { name } => run!(commands::workspace::execute_create(name)),
            WorkspaceCommands::Apply { name } => run!(commands::workspace::execute_apply(name)),
            WorkspaceCommands::Unapply { name } => {
                run!(commands::workspace::execute_unapply(name))
            }
            WorkspaceCommands::MoveFile { file, from, to } => {
                run!(commands::workspace::execute_move_file(file, from, to))
            }
        },
        Commands::Ai { command } => match command {
            AiCommands::CommitMessage { context } => {
                run!(commands::ai::execute_commit_message(context))
            }
            AiCommands::BranchName { description } => {
                run!(commands::ai::execute_branch_name(description))
            }
            AiCommands::PrDescription { head, base } => {
                run!(commands::ai::execute_pr_description(head, base))
            }
        },
    }
}

/// Does every command the documentation shows actually parse?
///
/// Six flags had accumulated across README.md and docs/ that the CLI does not
/// have: `remote -v` (it is `remote list -v`), `tag -s` (`sign` is long-only),
/// `reset --mixed` (mixed is the default and has no flag),
/// `serve --auth-token` (`--token`), `ucan issue --expiry` (`--duration`) and
/// `log --encrypted` (no such flag). Each was found by hand, one at a time.
/// Nothing checked them, which is why there were six.
///
/// This checks only what those six had in common: an unknown argument or an
/// unknown subcommand. It deliberately tolerates missing required arguments
/// and unparseable values, because documentation is written with placeholders
/// -- `<name>`, `[path]`, `...` -- and substituting them faithfully is not
/// possible. A test that also enforced values would fail on prose and get
/// deleted, which is worse than a narrower test that stays.
#[cfg(test)]
mod documented_command_tests {
    use super::*;
    use clap::error::ErrorKind;
    use clap::Parser;

    /// Split on whitespace, keeping quoted runs together.
    fn tokenize(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        for c in line.chars() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => cur.push(c),
                None if c == '\'' || c == '"' => quote = Some(c),
                None if c.is_whitespace() => {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                }
                None => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    /// Remove shell redirections, which are not arguments.
    ///
    /// `--password-stdin < ci.key` and `--password-stdin <<< "..."` are
    /// documented forms, and reading the `<` as a placeholder reported both
    /// as unknown arguments.
    fn strip_redirects(line: &str) -> String {
        let mut out = String::new();
        let mut rest = line;
        loop {
            // `<<<` swallows the remainder of the line; `<` and `>` swallow
            // one word.
            let next = ["<<<", ">>", "<", ">"]
                .iter()
                .filter_map(|m| rest.find(m).map(|i| (i, *m)))
                .min_by_key(|(i, _)| *i);
            let Some((at, marker)) = next else {
                out.push_str(rest);
                return out;
            };
            // An angle region like `<name>` is a placeholder, not a
            // redirect. It is copied whole, including its `>`: copying only
            // up to the `<` left the closing `>` to be found on the next
            // pass and read as an output redirect, which swallowed the
            // following word.
            if marker == "<" {
                if let Some(close) = rest[at..].find('>') {
                    if !rest[at + 1..at + close].contains(' ') {
                        out.push_str(&rest[..at + close + 1]);
                        rest = &rest[at + close + 1..];
                        continue;
                    }
                }
            }
            out.push_str(&rest[..at]);
            if marker == "<<<" {
                return out;
            }
            let after = rest[at + marker.len()..].trim_start();
            let word_end = after.find(' ').unwrap_or(after.len());
            rest = &after[word_end..];
        }
    }

    /// Does a region list subcommand alternatives rather than flags?
    fn enumerates_subcommands(line: &str) -> bool {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let close = match chars[i] {
                '<' => '>',
                '[' => ']',
                _ => {
                    i += 1;
                    continue;
                }
            };
            match chars[i..].iter().position(|c| *c == close) {
                Some(len) => {
                    let inner: String = chars[i + 1..i + len].iter().collect();
                    if inner.contains('|') && !inner.trim_start().starts_with('-') {
                        return true;
                    }
                    i += len + 1;
                }
                None => i += 1,
            }
        }
        false
    }

    /// Replace `<placeholder>` regions with a literal, and pull out
    /// `[--optional|--groups]` so each alternative can be tried.
    ///
    /// Character level, not token level: `[--intent <id>]` is one region
    /// spanning two whitespace-separated words.
    fn substitute_regions(line: &str) -> (String, Vec<String>) {
        let mut out = String::new();
        let mut optional: Vec<String> = Vec::new();
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '<' => match chars[i..].iter().position(|c| *c == '>') {
                    Some(len) => {
                        out.push('X');
                        i += len + 1;
                    }
                    None => {
                        out.push(chars[i]);
                        i += 1;
                    }
                },
                '[' => match chars[i..].iter().position(|c| *c == ']') {
                    Some(len) => {
                        let inner: String = chars[i + 1..i + len].iter().collect();
                        if inner.trim_start().starts_with('-') {
                            // Only an alternative that begins with `-` is a
                            // separate spelling. `[--state open|closed|all]`
                            // is one flag with three values, so splitting it
                            // would try `closed` as an argument;
                            // `[--soft|--hard]` really is two flags.
                            for alt in inner.split('|') {
                                let alt = alt.replace(['<', '>'], "");
                                let alt = alt.trim().to_string();
                                if alt.starts_with('-') {
                                    optional.push(alt);
                                }
                            }
                        }
                        i += len + 1;
                    }
                    None => {
                        out.push(chars[i]);
                        i += 1;
                    }
                },
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        (out, optional)
    }

    /// Reduce a documented shell line to the `ironvcs ...` invocations in it,
    /// with the optional flag groups it advertised.
    fn invocations(raw: &str) -> Vec<(Vec<String>, Vec<String>)> {
        let mut line = raw.trim();
        if let Some(rest) = line.strip_prefix("$ ") {
            line = rest.trim();
        }
        let line = line.split(" # ").next().unwrap_or(line);
        // A trailing `\` continues onto the next line, which this scanner
        // does not see. Checking the fragment would report every flag on
        // the following lines as absent, so the line is skipped.
        if line.trim_end().ends_with('\\') {
            return Vec::new();
        }
        // `<command>` and `<subcommand>` stand for a subcommand, so no
        // spelling of them can parse.
        if line.contains("<command>") || line.contains("<subcommand>") {
            return Vec::new();
        }
        // A region that enumerates alternatives and is not a flag group is
        // listing subcommands: `bisect <start|good|bad|reset>`,
        // `stash [push|pop|apply|list|drop]`, `config [get|set|show]`.
        // These are reference summaries, and substituting them produces an
        // invalid subcommand every time.
        if enumerates_subcommands(line) {
            return Vec::new();
        }
        let line = strip_redirects(line);
        let line = line.trim().trim_end_matches('&').trim().to_string();

        // Regions first, pipelines second. A flag group can contain a `|`
        // (`[--method ed25519|ml-dsa-87]`), so splitting on `|` before
        // substituting cut the group in half and reported its first half as
        // an unknown argument.
        let (line, optional) = substitute_regions(&line);

        let mut found = Vec::new();
        for stage in line.split("&&") {
            // The invocation is the last stage of a pipeline.
            for part in stage.split('|') {
                let optional = optional.clone();
                let mut toks = tokenize(part.trim());
                while toks
                    .first()
                    .is_some_and(|t| t.contains('=') && !t.starts_with('-'))
                {
                    toks.remove(0);
                }
                let Some(first) = toks.first() else { continue };
                if first != "ironvcs" && first != "lit" {
                    continue;
                }
                toks.remove(0);
                let Some(sub) = toks.first() else { continue };
                // A substituted placeholder in the subcommand position, or
                // prose that happens to sit inside a fence: no real
                // subcommand is `X` or starts with a capital.
                if sub == "X" || sub.starts_with(char::is_uppercase) {
                    continue;
                }
                found.push((toks, optional));
            }
        }
        found
    }

    /// Argument lists to try: the base invocation, then the base plus each
    /// optional group the documentation advertised, one at a time.
    ///
    /// Linear rather than a cartesian product. `reset --mixed` hid inside
    /// such a group, which is why the groups are tried at all.
    fn variants(toks: &[String], optional: &[String]) -> Vec<Vec<String>> {
        let base: Vec<String> = toks.iter().filter(|t| *t != "...").cloned().collect();
        let mut out = vec![base.clone()];
        for group in optional {
            let mut with = base.clone();
            with.extend(tokenize(group));
            out.push(with);
        }
        out
    }

    fn doc_files() -> Vec<std::path::PathBuf> {
        let mut files = vec![
            std::path::PathBuf::from("README.md"),
            std::path::PathBuf::from("README.zh-CN.md"),
            std::path::PathBuf::from("CONTRIBUTING.md"),
        ];
        if let Ok(entries) = std::fs::read_dir("docs") {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "md") {
                    files.push(path);
                }
            }
        }
        files.retain(|p| p.exists());
        files
    }

    /// Every fenced `ironvcs ...` line in the documentation, with its source.
    fn documented_lines() -> Vec<(String, usize, String)> {
        let mut out = Vec::new();
        for path in doc_files() {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let name = path.display().to_string();
            let mut fenced = false;
            for (i, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("```") {
                    fenced = !fenced;
                    continue;
                }
                if !fenced {
                    continue;
                }
                let t = line.trim().trim_start_matches("$ ").trim();
                if t.starts_with("ironvcs ") || t.starts_with("lit ") {
                    out.push((name.clone(), i + 1, line.to_string()));
                }
            }
        }
        out
    }

    #[test]
    fn every_documented_invocation_names_real_subcommands_and_flags() {
        let lines = documented_lines();
        // Without this the test passes vacuously the moment the extractor
        // stops matching -- the same failure the MCP conformance scanner
        // guards against. The real count is in the high two hundreds.
        assert!(
            lines.len() > 150,
            "only {} documented invocations were found, so the extractor has stopped \
             matching and this test now checks nothing",
            lines.len()
        );

        let mut bad: Vec<String> = Vec::new();
        for (file, line_no, raw) in &lines {
            for (toks, optional) in invocations(raw) {
                for variant in variants(&toks, &optional) {
                    let mut argv = vec!["ironvcs".to_string()];
                    argv.extend(variant.iter().cloned());
                    if let Err(e) = Cli::try_parse_from(&argv) {
                        // Only unknown names are failures. A missing
                        // required argument or an unparseable value is an
                        // artefact of the placeholder, not a defect in the
                        // documentation.
                        if matches!(
                            e.kind(),
                            ErrorKind::UnknownArgument | ErrorKind::InvalidSubcommand
                        ) {
                            bad.push(format!(
                                "{}:{}: `{}` -> {:?}: {}",
                                file,
                                line_no,
                                variant.join(" "),
                                e.kind(),
                                raw.trim()
                            ));
                        }
                    }
                }
            }
        }

        assert!(
            bad.is_empty(),
            "the documentation shows {} invocation(s) the CLI cannot parse. A documented \
             flag that does not exist is a lie the documentation tells, and six of these \
             had accumulated before anything checked:\n  {}",
            bad.len(),
            bad.join("\n  ")
        );
    }

    /// Every subcommand name and alias clap knows about, taken from clap so
    /// that it cannot drift from the real CLI.
    fn real_subcommands() -> std::collections::HashSet<String> {
        use clap::CommandFactory;
        let mut out = std::collections::HashSet::new();
        for sc in Cli::command().get_subcommands() {
            out.insert(sc.get_name().to_string());
            for a in sc.get_all_aliases() {
                out.insert(a.to_string());
            }
        }
        out
    }

    /// `src/errors.rs` with Rust's `\`-continuations collapsed, alongside a
    /// map from each byte offset to the line it came from.
    ///
    /// A suggestion string is often written across several source lines, so a
    /// backticked command can be split mid-word by a continuation. Collapsing
    /// first is what makes the spans readable; the map is what keeps the
    /// failure locatable.
    fn collapsed_errors_source() -> (String, Vec<usize>) {
        const SOURCE: &str = include_str!("errors.rs");
        let mut out = String::new();
        let mut lines = Vec::new();
        for (i, line) in SOURCE.lines().enumerate() {
            let body = match line.strip_suffix('\\') {
                // A continuation strips the newline and the next line's
                // leading whitespace -- the same rule the whitespace scanner
                // in errors.rs is about.
                Some(head) => head.trim_start(),
                None => line.trim_start(),
            };
            for _ in body.chars() {
                lines.push(i + 1);
            }
            out.push_str(body);
            if !line.ends_with('\\') {
                out.push('\n');
                lines.push(i + 1);
            }
        }
        (out, lines)
    }

    /// Backticked spans in `errors.rs` whose first token is a real
    /// subcommand, with the line each came from.
    fn suggested_commands() -> Vec<(usize, String)> {
        let (text, line_of) = collapsed_errors_source();
        let subs = real_subcommands();
        let bytes: Vec<char> = text.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != '`' {
                i += 1;
                continue;
            }
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != '`' && bytes[j] != '\n' {
                j += 1;
            }
            if j >= bytes.len() || bytes[j] == '\n' {
                i = j + 1;
                continue;
            }
            let span: String = bytes[start..j].iter().collect();
            let first = span
                .trim()
                .trim_start_matches("ironvcs ")
                .trim_start_matches("lit ")
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            // A span can name a command in order to say it does *not* exist:
            // "There is no `merge --abort`". Checking those reports the
            // string that is telling the truth about them, so a span the
            // prose has just negated is skipped. Narrow on purpose -- it
            // looks only at the words immediately before the backtick.
            let before: String = bytes[..i].iter().rev().take(24).collect();
            let negated = {
                let head = before.chars().rev().collect::<String>();
                let head = head.trim_end();
                head.ends_with(" no") || head.ends_with(" not") || head.ends_with("There is no")
            };
            if subs.contains(&first) && !negated {
                // `invocations` requires the binary name as the first token.
                // A suggestion almost never writes it -- it says
                // `ai commit-message`, not `ironvcs ai commit-message`. The
                // first version of this scanner passed every span through
                // unprefixed, so `invocations` dropped all of them and the
                // test checked nothing while reporting success.
                let normalised = if span.trim_start().starts_with("ironvcs ")
                    || span.trim_start().starts_with("lit ")
                {
                    span.trim().to_string()
                } else {
                    format!("ironvcs {}", span.trim())
                };
                out.push((line_of.get(start).copied().unwrap_or(0), normalised));
            }
            i = j + 1;
        }
        out
    }

    /// A command named in a suggestion must be a command that exists.
    ///
    /// `documented_command_tests` above checks the documentation. It does not
    /// check `suggestions()`, and the suggestions are the part an agent
    /// actually reads: a refusal's message is sanitized to a fixed phrase, so
    /// the suggestion list is the whole of what reaches the caller. This was
    /// added after a suggestion drafted in this release advised
    /// `ai commit-message --local`, a flag that has never existed -- caught by
    /// reading `AiCommands` rather than by any test.
    #[test]
    fn every_command_named_in_a_suggestion_exists() {
        let found = suggested_commands();
        // Vacuity guard, as above: if the scanner stops matching, this test
        // silently checks nothing.
        assert!(
            found.len() > 40,
            "only {} suggested commands were found, so the scanner has stopped matching \
             and this test now checks nothing",
            found.len()
        );

        let mut bad: Vec<String> = Vec::new();
        let mut parsed = 0usize;
        for (line_no, span) in &found {
            for (toks, optional) in invocations(span) {
                for variant in variants(&toks, &optional) {
                    let mut argv = vec!["ironvcs".to_string()];
                    argv.extend(variant.iter().cloned());
                    parsed += 1;
                    if let Err(e) = Cli::try_parse_from(&argv) {
                        if matches!(
                            e.kind(),
                            ErrorKind::UnknownArgument | ErrorKind::InvalidSubcommand
                        ) {
                            bad.push(format!(
                                "src/errors.rs:{}: `{}` -> {:?}",
                                line_no,
                                variant.join(" "),
                                e.kind()
                            ));
                        }
                    }
                }
            }
        }

        // The guard that matters is this one, not the span count above.
        // Counting spans proved only that the scanner found backticks; the
        // first version of this test found 50-odd spans and parsed none of
        // them, and said nothing was wrong.
        assert!(
            parsed > 40,
            "{} spans were found but only {} reached clap, so the extractor is dropping \
             them and this test now checks nothing",
            found.len(),
            parsed
        );

        assert!(
            bad.is_empty(),
            "{} suggestion(s) name a command or flag the CLI does not have. A suggestion \
             is the only part of a refusal an agent can act on, so a wrong one sends it \
             somewhere that does not exist:\n  {}",
            bad.len(),
            bad.join("\n  ")
        );
    }

    /// The extractor has to survive the shapes the documentation actually
    /// uses. If these stop working, the test above silently narrows.
    #[test]
    fn the_extractor_handles_the_documented_shapes() {
        let cases: &[(&str, &[&str])] = &[
            ("ironvcs status", &["status"]),
            ("$ ironvcs log --count 5", &["log", "--count", "5"]),
            ("ironvcs add src/   # stage it", &["add", "src/"]),
            ("IRONVCS_LAYOUT=lit ironvcs clone X", &["clone", "X"]),
            ("echo '{}' | ironvcs batch", &["batch"]),
            ("ironvcs serve --port 3000 &", &["serve", "--port", "3000"]),
            ("ironvcs commit -m <message>", &["commit", "-m", "X"]),
            ("ironvcs init [--bare] [path]", &["init"]),
        ];
        for (line, want) in cases {
            let got = invocations(line);
            assert_eq!(got.len(), 1, "{line:?} produced {got:?}");
            let base = &variants(&got[0].0, &got[0].1)[0];
            assert_eq!(
                base.iter().map(String::as_str).collect::<Vec<_>>(),
                *want,
                "{line:?}"
            );
        }

        // Syntax summaries must be skipped, or every one is reported as an
        // unknown subcommand. These are the shapes that produced 36 false
        // reports in the first version of this test.
        for skipped in [
            "ironvcs <command>",
            "ironvcs --airgapped <command>",
            "ironvcs Configuration",
            "ironvcs server serve \\",
            "ironvcs content-type register custom/my-format \\",
        ] {
            assert!(
                invocations(skipped).is_empty(),
                "{skipped:?} should be skipped, got {:?}",
                invocations(skipped)
            );
        }

        // Regions that enumerate subcommands are summaries, not commands.
        for summary in [
            "ironvcs bisect <start|good|bad|reset>",
            "ironvcs tx <begin|commit|rollback>",
            "ironvcs stash [push|pop|apply|list|drop]",
            "ironvcs config [get|set|show]",
        ] {
            assert!(
                invocations(summary).is_empty(),
                "{summary:?} enumerates subcommands and should be skipped, got {:?}",
                invocations(summary)
            );
        }

        // A flag group with alternating values is one flag, not several
        // arguments.
        let (_, optional) = invocations("ironvcs issue list [--state open|closed|all]")[0].clone();
        assert_eq!(optional, ["--state open"], "values became arguments");

        // A multi-word optional group is one region, not two tokens.
        let (toks, optional) =
            invocations("ironvcs commit -m <message> [--intent <id>]")[0].clone();
        assert_eq!(toks, ["commit", "-m", "X"]);
        assert_eq!(optional, ["--intent id"]);

        // A redirect is not an argument.
        let (toks, _) =
            invocations("ironvcs server user add bob --password-stdin < bob.key")[0].clone();
        assert_eq!(toks, ["server", "user", "add", "bob", "--password-stdin"]);
        let (toks, _) =
            invocations("ironvcs server user add bob --password-stdin <<< \"pw\"")[0].clone();
        assert_eq!(toks, ["server", "user", "add", "bob", "--password-stdin"]);

        // An optional flag group expands to one variant per alternative,
        // plus the base. This is the shape `reset --mixed` hid in.
        let (toks, optional) = invocations("ironvcs reset [--soft|--hard] <target>")[0].clone();
        let vs = variants(&toks, &optional);
        assert_eq!(vs.len(), 3, "{vs:?}");
        assert!(vs.iter().any(|v| v.contains(&"--soft".to_string())));
        assert!(vs.iter().any(|v| v.contains(&"--hard".to_string())));
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    /// `lit --version` and `-V` must answer rather than error.
    ///
    /// The derive carried no `version` attribute, so clap treated both as
    /// unknown arguments and a released binary could not report which release
    /// it was. clap signals a version request by returning an error carrying
    /// `DisplayVersion`, which is the success case here.
    #[test]
    fn test_version_flag_reports_the_crate_version() {
        for flag in ["--version", "-V"] {
            // `Cli` is not Debug, so unwrap the Result by hand.
            let err = match Cli::try_parse_from(["lit", flag]) {
                Err(err) => err,
                Ok(_) => panic!("`lit {}` should be a version request", flag),
            };
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::DisplayVersion,
                "`lit {}` should be a version request, not a parse failure",
                flag
            );
            assert!(
                err.to_string().contains(env!("CARGO_PKG_VERSION")),
                "`lit {}` should name the crate version, got: {}",
                flag,
                err
            );
        }
    }
}

#[cfg(test)]
mod flag_name_tests {
    use super::*;
    use clap::CommandFactory;

    /// `--continue` must be spelled `--continue` on the command line.
    ///
    /// It was declared `#[arg(long, name = "continue")]`, which sets clap's
    /// internal argument id and leaves the flag derived from the field name --
    /// so `rebase` took `--cont` and `resolve` took `--finish`, while the help
    /// text, the doc comments, the suggestions and the ontology all said
    /// `--continue`. An agent following the documentation got
    /// "unexpected argument", which reads like the command is unsupported.
    #[test]
    fn continue_is_spelled_continue() {
        for args in [
            vec!["ironvcs", "rebase", "--continue"],
            vec!["ironvcs", "rebase", "main", "--continue"],
            vec!["ironvcs", "resolve", "--continue"],
        ] {
            Cli::command()
                .try_get_matches_from(&args)
                .unwrap_or_else(|e| panic!("{:?} must parse, but clap said: {}", args, e));
        }
    }

    /// The spellings the binary accepted before still work.
    #[test]
    fn the_previous_spellings_remain_accepted() {
        for args in [
            vec!["ironvcs", "rebase", "--cont"],
            vec!["ironvcs", "resolve", "--finish"],
        ] {
            Cli::command()
                .try_get_matches_from(&args)
                .unwrap_or_else(|e| panic!("{:?} was accepted before, and must stay: {}", args, e));
        }
    }

    /// `--abort` and `--continue` act on the rebase in progress and read no
    /// base, so neither may require the positional.
    #[test]
    fn aborting_a_rebase_needs_no_base() {
        for flag in ["--abort", "--continue"] {
            let m = Cli::command()
                .try_get_matches_from(["ironvcs", "rebase", flag])
                .unwrap_or_else(|e| panic!("`rebase {}` must parse with no base: {}", flag, e));
            let (_, sub) = m.subcommand().expect("rebase is a subcommand");
            assert!(
                sub.get_one::<String>("base").is_none(),
                "`rebase {}` should not have acquired a base from anywhere",
                flag
            );
        }
    }
}
