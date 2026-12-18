//! Lit Ontology — machine-readable capability schema for autonomous agent discovery.
//!
//! Provides a structured representation of all Lit commands, types, workflows,
//! and interaction protocols so that autonomous agents can discover and use Lit
//! without prior training or documentation.

use serde::Serialize;

/// Top-level ontology for the Lit version control system
#[derive(Debug, Serialize)]
pub struct LitOntology {
    #[serde(rename = "@context")]
    pub context: OntologyContext,
    /// `owl:sameAs` bridging for the namespace rename.
    pub owl: OntologyOwl,
    #[serde(rename = "@type")]
    pub type_name: &'static str,
    pub name: &'static str,
    /// The name this project published under through 2.0.0.
    ///
    /// Stated rather than dropped so an agent that was trained on, or has
    /// cached, the old name can confirm it is looking at the same tool instead
    /// of concluding it is missing.
    pub former_name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub capabilities: Vec<Capability>,
    pub types: Vec<TypeDef>,
    pub commands: Vec<CommandDef>,
    pub workflows: Vec<Workflow>,
    pub protocols: Protocols,
    pub errors: ErrorOntology,
}

/// The JSON-LD context: prefix bindings for the IRIs this ontology uses.
///
/// Both `ironvcs:` and `lit:` are bound, to the new and the old namespace
/// respectively, and [`OntologyOwl::same_as`] states that the terms under them
/// are the same terms. An IRI is a name that other people's data points at:
/// the old namespace cannot simply stop being published, because a triple
/// store that ingested `https://lit-vcs.dev/ontology/v1#Commit` last year
/// still holds it, and dropping the prefix would turn every one of those
/// statements into a dangling reference rather than a renamed one.
///
/// The new namespace is under `nervosys.ai`, the company's domain, rather than
/// a project-specific one. There is no third prefix for an intermediate
/// `ironvcs.dev` spelling because 3.0.0 was never released with it: nothing
/// outside this repository ever saw that IRI, so it needs no bridge. Only
/// published names need compatibility, which is the whole test to apply
/// before adding a binding here.
#[derive(Debug, Serialize)]
pub struct OntologyContext {
    /// The current namespace for this project's own terms.
    pub ironvcs: &'static str,
    /// The namespace used through 2.0.0. Still bound; see `owl:sameAs`.
    pub lit: &'static str,
    pub schema: &'static str,
    pub vcs: &'static str,
    /// The namespace `vcs:` used through 2.0.0.
    pub vcs_legacy: &'static str,
    pub mcp: &'static str,
    pub owl: &'static str,
}

/// `owl:sameAs` statements bridging the renamed namespaces.
///
/// One statement per namespace rather than one per term: `owl:sameAs` between
/// two IRIs is about those two resources, so strictly a consumer wanting
/// term-level equivalence needs term-level triples. Publishing the namespace
/// equivalence plus the term lists the ontology already carries lets a
/// consumer derive them, and it keeps this document from growing a few hundred
/// redundant triples. A consumer that cannot derive them should treat the old
/// IRIs as opaque and read the new ones.
#[derive(Debug, Serialize)]
pub struct OntologyOwl {
    /// Pairs of equivalent namespace IRIs: `[current, legacy]`.
    pub same_as: Vec<[&'static str; 2]>,
    /// How to turn a legacy term IRI into a current one.
    pub note: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Capability {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Serialize)]
pub struct TypeDef {
    pub id: String,
    pub name: String,
    pub description: String,
    pub properties: Vec<PropertyDef>,
}

#[derive(Debug, Serialize)]
pub struct PropertyDef {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub description: String,
    pub required: bool,
}

#[derive(Debug, Serialize)]
pub struct CommandDef {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub parameters: Vec<ParamDef>,
    pub returns: String,
    pub side_effects: Vec<String>,
    pub preconditions: Vec<String>,
    pub examples: Vec<Example>,
    /// Commands that commonly follow this one
    pub follows: Vec<String>,
    /// Commands that commonly precede this one
    pub preceded_by: Vec<String>,
    pub idempotent: bool,
    pub safe: bool,
}

#[derive(Debug, Serialize)]
pub struct ParamDef {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub description: String,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Example {
    pub description: String,
    pub cli: String,
    pub json: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub steps: Vec<WorkflowStep>,
    pub agent_optimized: bool,
}

#[derive(Debug, Serialize)]
pub struct WorkflowStep {
    pub order: usize,
    pub command: String,
    pub description: String,
    pub optional: bool,
}

#[derive(Debug, Serialize)]
pub struct Protocols {
    pub cli: CliProtocol,
    pub rest: RestProtocol,
    pub mcp: McpProtocol,
    pub batch: BatchProtocol,
}

#[derive(Debug, Serialize)]
pub struct CliProtocol {
    pub binary: &'static str,
    pub global_flags: Vec<FlagDef>,
    pub output_formats: Vec<&'static str>,
    pub default_format: &'static str,
}

#[derive(Debug, Serialize)]
pub struct FlagDef {
    pub flag: String,
    pub description: String,
}

#[derive(Debug, Serialize)]
pub struct RestProtocol {
    pub base_path: &'static str,
    pub auth: Vec<&'static str>,
    pub content_type: &'static str,
}

#[derive(Debug, Serialize)]
pub struct McpProtocol {
    pub protocol_version: &'static str,
    pub transports: Vec<McpTransport>,
    pub tool_prefix: &'static str,
}

#[derive(Debug, Serialize)]
pub struct McpTransport {
    pub name: String,
    pub command: String,
    pub description: String,
}

#[derive(Debug, Serialize)]
pub struct BatchProtocol {
    pub format: &'static str,
    pub input: &'static str,
    pub flags: Vec<FlagDef>,
}

#[derive(Debug, Serialize)]
pub struct ErrorOntology {
    pub format: ErrorFormat,
    pub categories: Vec<ErrorCategory>,
}

#[derive(Debug, Serialize)]
pub struct ErrorFormat {
    pub json_envelope: serde_json::Value,
    pub fields: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ErrorCategory {
    pub code: String,
    pub description: String,
    pub recoverable: bool,
    pub suggested_action: String,
}

/// Build and return the complete IronVCS ontology
pub fn get_ontology() -> LitOntology {
    LitOntology {
        context: OntologyContext {
            ironvcs: "https://ironvcs.nervosys.ai/ontology/v1#",
            lit: "https://lit-vcs.dev/ontology/v1#",
            schema: "https://schema.org/",
            vcs: "https://ironvcs.nervosys.ai/ontology/vcs#",
            vcs_legacy: "https://lit-vcs.dev/ontology/vcs#",
            mcp: "https://modelcontextprotocol.io/schema/v1#",
            owl: "http://www.w3.org/2002/07/owl#",
        },
        owl: OntologyOwl {
            same_as: vec![
                [
                    "https://ironvcs.nervosys.ai/ontology/v1#",
                    "https://lit-vcs.dev/ontology/v1#",
                ],
                [
                    "https://ironvcs.nervosys.ai/ontology/vcs#",
                    "https://lit-vcs.dev/ontology/vcs#",
                ],
            ],
            note: "IronVCS was formerly Lit. A term under the lit: namespace \
                   denotes the same resource as the identically-named term under \
                   ironvcs:; replace the namespace IRI and the local name is \
                   unchanged.",
        },
        type_name: "VersionControlSystem",
        name: "IronVCS",
        former_name: "Lit",
        version: env!("CARGO_PKG_VERSION"),
        description: "Agentic-first distributed version control system. A complete Git replacement designed for AI agents first and humans second. Features post-quantum signatures (ML-DSA-87), FIPS-approved algorithms, structured JSON I/O, batch mode, transactions, and MCP integration.",
        capabilities: build_capabilities(),
        types: build_types(),
        commands: build_commands(),
        workflows: build_workflows(),
        protocols: build_protocols(),
        errors: build_errors(),
    }
}

fn build_capabilities() -> Vec<Capability> {
    vec![
        cap("version-control", "Distributed Version Control", "Full DAG-based version control with branches, merges, commits, and tags"),
        cap(
            "post-quantum-crypto",
            "Post-Quantum Cryptography",
            "ML-DSA-87 (FIPS 204) signing primitive and SHA-512 hashing. Native HTTPS requires hybrid P-384 and ML-KEM-1024. IMPORTANT: a tag \
             signature does NOT establish authorship. `tag --sign` generates a throwaway \
             keypair per call and embeds the public key in the tag; verification reads that \
             same embedded key and consults no trust store, so a \"Good signature\" means the \
             tag matches the key it carries -- tamper-evidence against casual modification, \
             not proof of who made it. The `tagger` field is the USER environment variable \
             and is not covered by any identity check. Commit signing is implemented but no \
             command calls it.",
        ),
        cap("fips-approved-algorithms", "FIPS-Approved Algorithms", "SHA-512, AES-256-GCM, HMAC-SHA-512, PBKDF2-HMAC-SHA512, HMAC_DRBG, with secure zeroization. Not a CMVP-validated module, and legacy object IDs also use BLAKE3, which is not approved -- so this does not satisfy a control requiring FIPS-validated cryptography."),
        cap("structured-io", "Structured I/O", "All commands produce structured JSON output by default, with human-readable alternative"),
        cap("batch-mode", "Batch Operations", "Execute multiple operations from JSONL stdin with atomic and dry-run modes"),
        cap(
            "transactions",
            "WAL-Backed Transactions",
            "Begin/commit/rollback transactions with file-level write-ahead logging (WAL). \
             Serializes writers and records pre-transaction before-images for repository \
             metadata (index, refs, HEAD, oplog, stash, merge state) and working-tree files \
             modified by IronVCS commands so `tx rollback` and `batch --atomic` restore prior \
             state cleanly. Encrypted at rest when repository encryption is enabled.",
        ),
        cap("agent-metadata", "Agent Metadata", "First-class metadata field on commits for agent_id, task_id, confidence, intent, tool_versions"),
        cap("search", "Full-Text Search", "Search file contents, commit messages, and agent metadata"),
        cap("snapshot", "Atomic Snapshots", "Single-command add-all + commit for agent workflows"),
        cap("integrity-verification", "Repository Verification", "Checks objects, refs, DAG reachability, the index, and packed-object checksums. Loose objects are re-hashed against their names; packed objects are checked against the checksums recorded when they were written. Not a content audit of every tree and blob"),
        cap("mcp-server", "MCP Tool Server", "Model Context Protocol server for LLM agent integration (stdio and HTTP transports)"),
        cap("rest-api", "REST API Server", "HTTP API for remote repository operations with bearer token authentication"),
        cap(
            "swarm-coordination",
            "Multi-Agent Swarm",
            "Agent registration, branch namespacing, and an ADVISORY file lease system. A \
             lease only makes a competing `swarm lease-acquire` for the same path fail: no \
             write path consults leases, so `add`, `commit`, `snapshot`, `checkout`, `reset`, \
             `merge` and `push` all proceed whoever holds one. Acquire is a non-atomic \
             check-then-write, so two agents racing can both believe they hold it. Treat a \
             lease as a convention between cooperating agents, never as a lock.",
        ),
        cap(
            "airgap-mode",
            "Air-Gap Mode",
            "Refuses outbound http(s), ssh/scp, lit:// and ftp(s) transports for clone, fetch, \
             push, pull, remote add and the ai command, allowing only local and removable-media \
             paths. It does NOT prevent this process from listening: `serve`, `server serve`, \
             `mcp-serve --port` and the key agent all bind a socket regardless, though all \
             except `server serve` bind loopback only. Enforcement is per call site rather \
             than in the transport layer, so it covers the commands named here and not the \
             transport primitives beneath them.",
        ),
        cap(
            "encryption-at-rest",
            "Encryption at Rest",
            "AES-256-GCM, key derived with PBKDF2-HMAC-SHA512. OFF BY DEFAULT for plain \
             `init`, or enabled from creation with `init --encrypt` (which encrypts HEAD and \
             the index immediately). Existing unencrypted repositories can be migrated by \
             enabling encryption in config and running `migrate-encryption` with a passphrase. \
             When enabled it covers objects (so commit messages), packs, the index, refs, \
             HEAD, oplog, and transaction WAL; the repository config, description, and the \
             encryption config itself stay in the clear by design.",
        ),
        cap(
            "cad-review",
            "CAD Assembly Review & Surface Diffing",
            "Pure-Rust validation, comparison, orthographic surface-diff PNG rendering, and \
             trust-boundary Markdown PR comment rebuilding for committed CAD bundles \
             (`model.glb` + `review.json` v1). Enforces 0.33 mm GLB-to-report bounding-box \
             reconciliation, <= 0.05 mm STEP/native exchange gates, order-independent SHA-256 \
             triangle-set mesh signatures, 2x supersampled coral/teal/gray renders (0.001 mm \
             ray display threshold), cylinder-wall topology checks, assembly context x-ray \
             views, and 24-viewpoint detail close-ups with zero external CAD kernel or browser \
             dependencies.",
        ),
    ]
}

fn build_types() -> Vec<TypeDef> {
    vec![
        TypeDef {
            id: "ObjectHash".to_string(),
            name: "Object Hash".to_string(),
            description:
                "SHA-512 (128 hex characters) or legacy SHA3-512 + BLAKE3 (192 hex characters)".to_string(),
            properties: vec![prop("digest", "string", "Full hexadecimal object ID", true)],
        },
        TypeDef {
            id: "Commit".to_string(),
            name: "Commit Object".to_string(),
            description: "A snapshot of the repository state at a point in time".to_string(),
            properties: vec![
                prop("tree", "ObjectHash", "Hash of the root tree object", true),
                prop(
                    "parents",
                    "ObjectHash[]",
                    "Parent commit hashes (empty for initial commit)",
                    true,
                ),
                prop("author", "string", "Author identity", true),
                prop(
                    "timestamp",
                    "integer",
                    "Unix timestamp (seconds since epoch)",
                    true,
                ),
                prop("message", "string", "Commit message", true),
                prop(
                    "metadata",
                    "object|null",
                    "Optional JSON metadata (agent_id, task_id, confidence, etc.)",
                    false,
                ),
                prop(
                    "signature",
                    "PQSignature|null",
                    "Optional ML-DSA-87 signature",
                    false,
                ),
            ],
        },
        TypeDef {
            id: "Tree".to_string(),
            name: "Tree Object".to_string(),
            description: "A directory listing mapping names to object hashes".to_string(),
            properties: vec![prop(
                "entries",
                "TreeEntry[]",
                "List of entries (files and subdirectories)",
                true,
            )],
        },
        TypeDef {
            id: "Blob".to_string(),
            name: "Blob Object".to_string(),
            description: "File contents stored as a compressed byte sequence".to_string(),
            properties: vec![prop("data", "bytes", "Compressed file content", true)],
        },
        TypeDef {
            id: "Tag".to_string(),
            name: "Tag Object".to_string(),
            description: "A named reference to a specific commit, optionally signed".to_string(),
            properties: vec![
                prop("name", "string", "Tag name", true),
                prop("target", "ObjectHash", "The tagged commit hash", true),
                prop("tagger", "string", "Author of the tag", true),
                prop("message", "string", "Tag message", true),
                prop(
                    "signature",
                    "PQSignature|null",
                    "Optional ML-DSA-87 signature",
                    false,
                ),
            ],
        },
        TypeDef {
            id: "Branch".to_string(),
            name: "Branch Reference".to_string(),
            description: "A mutable named pointer to a commit hash, stored in .ironvcs/refs/heads/"
                .to_string(),
            properties: vec![
                prop("name", "string", "Branch name", true),
                prop(
                    "target",
                    "ObjectHash",
                    "The commit hash this branch points to",
                    true,
                ),
            ],
        },
        TypeDef {
            id: "AgentMetadata".to_string(),
            name: "Agent Metadata".to_string(),
            description: "Structured metadata attached to commits by autonomous agents".to_string(),
            properties: vec![
                prop(
                    "agent_id",
                    "string",
                    "Unique identifier of the agent that created the commit",
                    false,
                ),
                prop(
                    "agent_model",
                    "string",
                    "Model name/version (e.g., 'claude-opus-4-20250514', 'gpt-4o')",
                    false,
                ),
                prop(
                    "task_id",
                    "string",
                    "Identifier for the task or work item being addressed",
                    false,
                ),
                prop(
                    "confidence",
                    "number",
                    "Agent's self-assessed confidence in the changes (0.0 - 1.0)",
                    false,
                ),
                prop(
                    "intent",
                    "string",
                    "Human-readable description of what the agent intended to do",
                    false,
                ),
                prop(
                    "tool_versions",
                    "object",
                    "Versions of tools used (e.g., compiler, linter)",
                    false,
                ),
                prop(
                    "parent_task",
                    "string",
                    "Reference to a parent task for hierarchical workflows",
                    false,
                ),
                prop(
                    "session_id",
                    "string",
                    "Conversation or session identifier",
                    false,
                ),
            ],
        },
        TypeDef {
            id: "FileLease".to_string(),
            name: "File Lease".to_string(),
            description: "Exclusive write lock on a file for swarm coordination".to_string(),
            properties: vec![
                prop("agent_id", "string", "The agent holding the lease", true),
                prop("path", "string", "File path the lease covers", true),
                prop(
                    "acquired_at",
                    "integer",
                    "Unix timestamp when lease was acquired",
                    true,
                ),
                prop(
                    "expires_at",
                    "integer",
                    "Unix timestamp when lease expires",
                    true,
                ),
            ],
        },
        TypeDef {
            id: "TreeEntry".to_string(),
            name: "Tree Entry".to_string(),
            description: "A single entry in a tree object, mapping a name to an object hash".to_string(),
            properties: vec![
                prop("mode", "string", "File mode: 100644 (normal), 100755 (executable), 040000 (directory)", true),
                prop("name", "string", "File or directory name", true),
                prop("hash", "ObjectHash", "Hash of the referenced blob or tree", true),
                prop("object_type", "string", "Object type: 'blob' or 'tree'", true),
            ],
        },
        TypeDef {
            id: "PQSignature".to_string(),
            name: "Post-Quantum Signature".to_string(),
            description: "ML-DSA-87 (Dilithium5) digital signature for quantum-resistant authentication".to_string(),
            properties: vec![
                prop("algorithm", "string", "Signature algorithm identifier (ML-DSA-87)", true),
                prop("signature", "bytes", "Raw signature bytes", true),
            ],
        },
        TypeDef {
            id: "PQKeyPair".to_string(),
            name: "Post-Quantum Key Pair".to_string(),
            description: "ML-DSA-87 key pair for signing and verification".to_string(),
            properties: vec![
                prop("public_key", "bytes", "Public key for verification", true),
                // The secret key is held in a zeroizing buffer inside the
                // keypair and is not readable from outside it, so it is not
                // part of the type an agent can address.
            ],
        },
        TypeDef {
            id: "IndexEntry".to_string(),
            name: "Index Entry".to_string(),
            description: "A staged file in the index (staging area), mapping a path to its object hash".to_string(),
            properties: vec![
                prop("path", "string", "Relative file path", true),
                prop("hash", "string", "Object hash of the staged content", true),
                prop("mode", "string", "File mode (100644, 100755, etc.)", true),
            ],
        },
        TypeDef {
            id: "EncryptionConfig".to_string(),
            name: "Encryption Configuration".to_string(),
            description: "Repository encryption settings using AES-256-GCM with PBKDF2 key derivation".to_string(),
            properties: vec![
                prop("enabled", "boolean", "Whether encryption is active", true),
                prop("algorithm", "string", "Encryption algorithm (AES-256-GCM)", true),
                prop("salt", "bytes", "Random salt for key derivation", true),
                prop("kdf_iterations", "integer", "PBKDF2 iteration count", true),
            ],
        },
        TypeDef {
            id: "LfsPointer".to_string(),
            name: "LFS Pointer".to_string(),
            description: "Lightweight pointer replacing large file content, referencing the actual data stored separately".to_string(),
            properties: vec![
                prop("version", "string", "LFS pointer format version", true),
                prop("oid", "string", "Object identifier (sha512:hash or legacy sha3-blake3:hash)", true),
                prop("size", "integer", "Original file size in bytes", true),
            ],
        },
        TypeDef {
            id: "PackFile".to_string(),
            name: "Pack File".to_string(),
            description: "LITP-format pack file containing multiple compressed objects with CRC32 integrity".to_string(),
            properties: vec![
                prop("magic", "string", "File magic bytes: LITP", true),
                prop("version", "integer", "Pack format version", true),
                prop("object_count", "integer", "Number of objects in the pack", true),
            ],
        },
        TypeDef {
            id: "TransactionState".to_string(),
            name: "Transaction State".to_string(),
            description: "Write-ahead log state for transactional operations with rollback support".to_string(),
            properties: vec![
                prop("tx_id", "string", "Unique transaction identifier", true),
                prop("started_at", "integer", "Unix timestamp when transaction began", true),
                prop("operations", "object[]", "List of operations within the transaction", true),
            ],
        },
        TypeDef {
            id: "DiffHunk".to_string(),
            name: "Diff Hunk".to_string(),
            description: "A contiguous block of changes between two versions of a file".to_string(),
            properties: vec![
                prop("old_start", "integer", "Starting line number in original", true),
                prop("old_count", "integer", "Number of lines in original", true),
                prop("new_start", "integer", "Starting line number in modified", true),
                prop("new_count", "integer", "Number of lines in modified", true),
                prop("lines", "DiffLine[]", "Individual line changes", true),
            ],
        },
        TypeDef {
            id: "DiffLine".to_string(),
            name: "Diff Line".to_string(),
            description: "A single line in a diff hunk with its change kind".to_string(),
            properties: vec![
                prop("kind", "string", "Change type: context, add, or remove", true),
                prop("content", "string", "Line content", true),
            ],
        },
        TypeDef {
            id: "RemoteConfig".to_string(),
            name: "Remote Configuration".to_string(),
            description: "Named remote repository URL configuration stored in .ironvcs/remotes".to_string(),
            properties: vec![
                prop("name", "string", "Remote name (e.g., 'origin')", true),
                prop("url", "string", "Remote repository URL", true),
            ],
        },
        TypeDef {
            id: "ReflogEntry".to_string(),
            name: "Reflog Entry".to_string(),
            description: "A single entry in a reference log, recording a ref state transition".to_string(),
            properties: vec![
                prop("index", "integer", "Entry index (0 = most recent)", true),
                prop("old_hash", "ObjectHash", "Previous ref target", true),
                prop("new_hash", "ObjectHash", "New ref target", true),
                prop("action", "string", "Action that caused the change (commit, checkout, merge, etc.)", true),
                prop("message", "string", "Description of the change", true),
                prop("timestamp", "integer", "Unix timestamp", true),
            ],
        },
    ]
}

fn build_commands() -> Vec<CommandDef> {
    vec![
        // Core VCS
        cmd("init", "Initialize Repository", "core", "Create a new IronVCS repository in the current or specified directory",
            vec![
                param("bare", "boolean", "Create a bare repository (no working tree)", false, None),
                param("path", "string", "Directory path (defaults to current directory)", false, None),
                param("encrypt", "boolean", "Enable FIPS 140-3 AES-256-GCM encryption from initialization (encrypts HEAD and index immediately)", false, Some("false")),
            ],
            "InitResponse", vec!["Creates .ironvcs/ directory structure"], vec![],
            vec![ex("Initialize", "ironvcs init", serde_json::json!({"bare": false}))],
            vec!["add", "config"], vec![], true, true),
        cmd("add", "Stage Files", "core", "Add file contents to the staging area (index)",
            vec![param("files", "string[]", "File paths to stage", true, None)],
            "AddResponse", vec!["Modifies .ironvcs/index"], vec!["Repository must be initialized"],
            vec![ex("Stage files", "ironvcs add src/main.rs", serde_json::json!({"files": ["src/main.rs"]}))],
            vec!["commit", "status"], vec!["init", "checkout"], false, true),
        cmd("commit", "Create Commit", "core", "Record staged changes as a new commit object",
            vec![
                param("message", "string", "Commit message describing the changes", true, None),
                param("author", "string", "Author name", false, None),
            ],
            "CommitResponse", vec!["Creates commit and tree objects", "Updates HEAD ref"], vec!["Files must be staged"],
            vec![ex("Commit", "ironvcs commit -m 'fix bug'", serde_json::json!({"message": "fix bug"}))],
            vec!["push", "log", "status"], vec!["add"], false, false),
        cmd("status", "Show Status", "core", "Show the working tree status: branch, staged, modified, and untracked files",
            vec![],
            "StatusResponse", vec![], vec!["Repository must be initialized"],
            vec![ex("Check status", "ironvcs status", serde_json::json!({}))],
            vec!["add", "commit", "diff"], vec![], true, true),
        cmd("log", "Show History", "core", "Display commit history from HEAD or a specified ref",
            vec![
                param("count", "integer", "Number of commits to show", false, Some("10")),
                param("oneline", "boolean", "Compact one-line format", false, Some("false")),
            ],
            "LogResponse", vec![], vec!["Repository must have commits"],
            vec![ex("Recent history", "ironvcs log -c 5", serde_json::json!({"count": 5}))],
            vec!["show", "diff"], vec!["commit"], true, true),
        cmd("diff", "Show Changes", "core", "Show differences between working tree, index, and commits",
            vec![
                param("staged", "boolean", "Compare index to HEAD", false, Some("false")),
                param("stat", "boolean", "Show statistics only", false, Some("false")),
                param("ref1", "string", "First reference", false, None),
                param("ref2", "string", "Second reference", false, None),
                param("word_diff", "boolean", "Highlight changed words within a line rather than whole lines", false, Some("false")),
            ],
            "DiffResponse", vec![], vec![],
            vec![ex("Working tree diff", "ironvcs diff", serde_json::json!({}))],
            vec!["add", "commit"], vec![], true, true),
        cmd("show", "Show Object", "core", "Display contents of a commit, tree, or blob object",
            vec![param("object", "string", "Object hash or ref name", true, None)],
            "ShowResponse", vec![], vec![],
            vec![ex("Show commit", "ironvcs show HEAD", serde_json::json!({"object": "HEAD"}))],
            vec![], vec!["log"], true, true),
        // Branching
        cmd("branch", "Manage Branches", "branching", "List, create, or delete branches",
            vec![
                param("name", "string", "Branch name to create", false, None),
                param("delete", "boolean", "Delete the named branch", false, Some("false")),
                param("all", "boolean", "List all branches", false, Some("false")),
            ],
            "BranchResponse", vec!["May create or delete refs"], vec![],
            vec![ex("List branches", "ironvcs branch --all", serde_json::json!({"all": true}))],
            vec!["checkout"], vec![], true, true),
        cmd("checkout", "Switch Branch", "branching", "Switch to a different branch or restore working tree files",
            vec![
                param("target", "string", "Branch name or commit hash", true, None),
                param("b", "boolean", "Create and switch to new branch", false, Some("false")),
            ],
            "CheckoutResponse", vec!["Updates working tree", "Updates HEAD"], vec![],
            vec![ex("Switch branch", "ironvcs checkout main", serde_json::json!({"target": "main"}))],
            vec!["add", "commit", "merge"], vec!["branch"], false, false),
        cmd("merge", "Merge Branches", "branching", "Merge another branch into the current branch",
            vec![
                param("branch", "string", "Branch to merge", true, None),
                // No advertised default: this one is not a constant. Omitting
                // `strategy` uses `merge.default_strategy`, so a JSON-schema
                // `"default": "recursive"` would tell an agent the wrong
                // thing the moment that key is set to anything else.
                param("strategy", "string", "Merge strategy (recursive, ours, theirs). Omit to use the configured `merge.default_strategy`, itself `recursive`", false, None),
            ],
            "MergeResponse", vec!["May create merge commit", "May produce conflicts"], vec!["Must be on a branch"],
            vec![ex("Merge feature", "ironvcs merge feature-x", serde_json::json!({"branch": "feature-x"}))],
            vec!["resolve", "commit", "push"], vec!["checkout", "pull"], false, false),
        // Collaboration
        cmd("push", "Push Changes", "collaboration", "Upload local commits to a remote repository (LAN only)",
            vec![
                param("remote", "string", "Remote name", true, None),
                param("branch", "string", "Branch name", true, None),
                param("force", "boolean", "Force push", false, Some("false")),
            ],
            "PushResponse", vec!["Updates remote refs"], vec!["Remote must be configured"],
            vec![ex("Push to origin", "ironvcs push origin main", serde_json::json!({"remote": "origin", "branch": "main"}))],
            vec![], vec!["commit", "merge"], false, false),
        cmd("pull", "Pull Changes", "collaboration", "Fetch and merge changes from a remote repository",
            vec![
                param("remote", "string", "Remote name", true, None),
                param("branch", "string", "Branch name", true, None),
            ],
            "PullResponse", vec!["Updates local refs and working tree"], vec!["Remote must be configured"],
            vec![ex("Pull from origin", "ironvcs pull origin main", serde_json::json!({"remote": "origin", "branch": "main"}))],
            vec!["merge", "commit"], vec![], false, false),
        // Agent-optimized
        cmd("snapshot", "Atomic Snapshot", "agent", "Stage all files and commit in one atomic operation — the preferred agent workflow",
            vec![
                param("message", "string", "Commit message", true, None),
                param("author", "string", "Author name", false, None),
                param("metadata", "AgentMetadata", "Agent metadata JSON object", false, None),
            ],
            "SnapshotResponse", vec!["Stages all files", "Creates commit"], vec![],
            vec![ex("Agent snapshot", "ironvcs snapshot -m 'implement feature X' --metadata '{\"agent_id\":\"claude-1\",\"confidence\":0.95}'",
                serde_json::json!({"message": "implement feature X", "metadata": {"agent_id": "claude-1", "confidence": 0.95}}))],
            vec!["push", "log"], vec![], false, false),
        cmd("batch", "Batch Operations", "agent", "Execute multiple operations from JSONL on stdin",
            vec![
                param("atomic", "boolean", "Wrap the batch in a WAL transaction and roll back preceding operations on first failure", false, Some("false")),
                param("dry_run", "boolean", "Validate without executing", false, Some("false")),
            ],
            "BatchResponse", vec!["Depends on operations"], vec![],
            vec![ex("Batch", "echo '{\"command\":\"status\"}' | ironvcs batch", serde_json::json!({"atomic": false}))],
            vec![], vec![], false, false),
        cmd("search", "Search Repository", "agent", "Full-text search across file contents, commit messages, or agent metadata",
            vec![
                param("query", "string", "Search query string", true, None),
                param("messages", "boolean", "Search commit messages", false, Some("false")),
                param("metadata", "string", "Search metadata (key=value)", false, None),
                param("max_results", "integer", "Maximum results to return", false, Some("100")),
            ],
            "SearchResponse", vec![], vec![],
            vec![ex("Search files", "ironvcs search 'TODO'", serde_json::json!({"query": "TODO"}))],
            vec![], vec![], true, true),
        cmd("verify", "Verify Integrity", "agent", "Check objects, refs, DAG reachability, the index, and packed-object checksums. Reports what it could not check rather than passing over it",
            vec![],
            "VerifyResponse", vec![], vec!["Repository must be initialized"],
            vec![ex("Verify", "ironvcs verify", serde_json::json!({}))],
            vec![], vec![], true, true),
        // Swarm
        cmd("swarm register", "Register Agent", "swarm", "Register an agent for multi-agent coordination with branch namespacing",
            vec![param("agent_id", "string", "Unique agent identifier", true, None)],
            "SwarmResponse", vec!["Creates agent namespace in refs"], vec![],
            vec![ex("Register", "ironvcs swarm register claude-1", serde_json::json!({"agent_id": "claude-1"}))],
            vec!["swarm lease-acquire"], vec![], true, false),
        cmd("swarm lease-acquire", "Acquire Advisory File Lease", "swarm",
            "Record an advisory lease on a file for a duration. This does NOT give exclusive \
             write access: no write command consults leases, so any other agent or process \
             can still modify the file. It only causes a competing `swarm lease-acquire` for \
             the same path to fail while the lease is held and unexpired, and that check is a \
             non-atomic read-then-write that two agents can pass at once.",
            vec![
                param("agent_id", "string", "Agent requesting the lease", true, None),
                param("path", "string", "File path to lease", true, None),
                param("duration", "integer", "Lease duration in seconds", false, Some("300")),
            ],
            // "Agent must be registered" was not true: `execute_lease_acquire`
            // never reads the agent records. A precondition an agent trusts and
            // the tool does not enforce is worse than none.
            "SwarmResponse", vec!["Creates lease file"], vec![],
            vec![ex("Acquire lease", "ironvcs swarm lease-acquire --agent claude-1 --path src/main.rs --duration 300",
                serde_json::json!({"agent_id": "claude-1", "path": "src/main.rs", "duration": 300}))],
            vec!["swarm lease-release"], vec!["swarm register"], false, false),
        cmd("swarm lease-release", "Release File Lease", "swarm", "Release an exclusive write lease on a file",
            vec![
                param("agent_id", "string", "Agent releasing the lease", true, None),
                param("path", "string", "File path to release", true, None),
            ],
            "SwarmResponse", vec!["Removes lease file"], vec!["Lease must be held by this agent"],
            vec![ex("Release lease", "ironvcs swarm lease-release --agent claude-1 --path src/main.rs",
                serde_json::json!({"agent_id": "claude-1", "path": "src/main.rs"}))],
            vec![], vec!["swarm lease-acquire"], true, false),
        cmd("swarm list", "List Agents", "swarm", "List all registered agents in the swarm",
            vec![],
            "SwarmResponse", vec![], vec![],
            vec![ex("List agents", "ironvcs swarm list", serde_json::json!({}))],
            vec![], vec!["swarm register"], true, true),
        cmd("swarm lease-list", "List Leases", "swarm", "List all active file leases across all agents",
            vec![],
            "SwarmResponse", vec![], vec![],
            vec![ex("List leases", "ironvcs swarm lease-list", serde_json::json!({}))],
            vec![], vec![], true, true),
        // Remote & collaboration
        cmd("remote", "Manage Remotes", "collaboration", "Add, remove, or list remote repository URLs (LAN only)",
            vec![
                param("command", "string", "Subcommand: add, remove, list", true, None),
                param("name", "string", "Remote name (for add/remove)", false, None),
                param("url", "string", "Remote URL (for add)", false, None),
                param("verbose", "boolean", "Show URLs in list", false, Some("false")),
            ],
            "RemoteResponse", vec!["May modify .ironvcs/remotes config"], vec![],
            vec![
                ex("List remotes", "ironvcs remote list", serde_json::json!({"command": "list"})),
                ex("Add remote", "ironvcs remote add origin smb://server/repo", serde_json::json!({"command": "add", "name": "origin", "url": "smb://server/repo"})),
            ],
            vec!["push", "pull", "fetch"], vec!["init", "clone"], true, true),
        cmd("clone", "Clone Repository", "collaboration", "Clone a remote repository into a new local directory (supports --branch, --rev, and shallow --depth)",
            vec![
                param("url", "string", "Repository URL or local path", true, None),
                param("directory", "string", "Destination directory name", false, None),
                param("branch", "string", "Clone and checkout a specific branch instead of the remote default", false, None),
                param("rev", "string", "Checkout a specific remote branch, tag, or full commit hash in detached HEAD mode", false, None),
                param("depth", "integer", "Create a shallow clone truncated to at most this many commits (>= 1)", false, None),
            ],
            "CloneResponse", vec!["Creates new directory", "Downloads objects and refs"], vec![],
            vec![
                ex("Clone", "ironvcs clone https://server.example/repo myrepo", serde_json::json!({"url": "https://server.example/repo", "directory": "myrepo"})),
                ex("Shallow single-branch clone", "ironvcs clone https://server.example/repo myrepo --branch release --depth 1", serde_json::json!({"url": "https://server.example/repo", "directory": "myrepo", "branch": "release", "depth": 1})),
            ],
            vec!["status", "log", "checkout"], vec![], false, false),
        cmd("fetch", "Fetch Remote", "collaboration", "Download objects and refs from a remote without merging",
            vec![
                param("remote", "string", "Remote name", true, None),
                param("branch", "string", "Specific branch to fetch (omit for all)", false, None),
            ],
            "FetchResponse", vec!["Updates remote-tracking refs"], vec!["Remote must be configured"],
            vec![ex("Fetch all", "ironvcs fetch origin", serde_json::json!({"remote": "origin"}))],
            vec!["merge", "log"], vec![], false, true),
        // Configuration
        cmd("config", "Configuration", "configuration", "Show, get, or set repository and global configuration values",
            vec![
                param("command", "string", "Subcommand: show, get, set", true, None),
                param("key", "string", "Configuration key (for get/set). `config show` lists every key", false, None),
                param("value", "string", "Configuration value (for set)", false, None),
                param("global", "boolean", "Write to the user-global file instead of this repository's (for set)", false, Some("false")),
            ],
            "ConfigResponse", vec!["May modify <metadata dir>/config.toml or the user-global config"], vec![],
            vec![
                ex("Show all config", "ironvcs config show", serde_json::json!({"command": "show"})),
                ex("Get value", "ironvcs config get core.default_branch", serde_json::json!({"command": "get", "key": "core.default_branch"})),
                ex("Set a value for this repository", "ironvcs config set lfs.enabled true", serde_json::json!({"command": "set", "key": "lfs.enabled", "value": "true"})),
                ex("Set a value for this user", "ironvcs config set --global core.default_branch main", serde_json::json!({"command": "set", "key": "core.default_branch", "value": "main", "global": true})),
            ],
            vec![], vec!["init"], true, true),
        // Tagging
        cmd("tag", "Manage Tags", "branching", "Create, list, delete, sign, or verify tags. Supports annotated and post-quantum-signed tags (ML-DSA-87)",
            vec![
                param("name", "string", "Tag name", false, None),
                param("annotate", "boolean", "Create annotated tag", false, Some("false")),
                param("message", "string", "Tag message (implies annotated)", false, None),
                param("delete", "boolean", "Delete the named tag", false, Some("false")),
                param("sign", "boolean", "Sign tag with ML-DSA-87", false, Some("false")),
                param("verify", "boolean", "Verify tag signature", false, Some("false")),
                param("list", "boolean", "List all tags", false, Some("false")),
                param("commit", "string", "Target commit (defaults to HEAD)", false, None),
            ],
            "TagResponse", vec!["May create or delete refs/tags/"], vec![],
            vec![
                ex("Create annotated tag", "ironvcs tag v1.0 -a -m 'Release 1.0'", serde_json::json!({"name": "v1.0", "annotate": true, "message": "Release 1.0"})),
                ex("List tags", "ironvcs tag --list", serde_json::json!({"list": true})),
                ex("Sign tag", "ironvcs tag v1.0 --sign -m 'Signed release'", serde_json::json!({"name": "v1.0", "sign": true, "message": "Signed release"})),
            ],
            vec!["push"], vec!["commit"], true, true),
        // History manipulation
        cmd("stash", "Stash Changes", "history", "Save, restore, list, or drop temporarily stashed changes",
            vec![
                param("command", "string", "Subcommand: push, pop, apply, list, drop", true, None),
                param("message", "string", "Stash message (for push)", false, None),
                param("index", "integer", "Stash index (for apply/drop)", false, None),
            ],
            "StashResponse", vec!["May modify .ironvcs/stash and working tree"], vec![],
            vec![
                ex("Save changes", "ironvcs stash push -m 'WIP'", serde_json::json!({"command": "push", "message": "WIP"})),
                ex("Restore latest", "ironvcs stash pop", serde_json::json!({"command": "pop"})),
                ex("List stashes", "ironvcs stash list", serde_json::json!({"command": "list"})),
            ],
            vec!["checkout", "commit"], vec![], false, false),
        cmd("reset", "Reset HEAD", "history", "Reset current HEAD to a specified state. Supports soft (HEAD only), mixed (HEAD + index), and hard (HEAD + index + working tree)",
            vec![
                param("target", "string", "Target commit hash or HEAD~N expression", true, None),
                param("soft", "boolean", "Keep changes in staging area", false, Some("false")),
                param("hard", "boolean", "Discard all changes (index + working tree)", false, Some("false")),
            ],
            "ResetResponse", vec!["Updates HEAD", "May modify index and working tree"], vec![],
            vec![
                ex("Soft reset", "ironvcs reset HEAD~1 --soft", serde_json::json!({"target": "HEAD~1", "soft": true})),
                ex("Hard reset", "ironvcs reset HEAD~3 --hard", serde_json::json!({"target": "HEAD~3", "hard": true})),
            ],
            vec!["status", "log"], vec!["log", "commit"], false, false),
        cmd("revert", "Revert Commit", "history", "Create a new inverse commit that undoes the changes from a specified commit",
            vec![param("target", "string", "Commit hash to revert", true, None)],
            "RevertResponse", vec!["Creates inverse commit"], vec!["Target commit must exist"],
            vec![ex("Revert commit", "ironvcs revert abc123", serde_json::json!({"target": "abc123"}))],
            vec!["push", "log"], vec!["log"], false, false),
        cmd("cherry-pick", "Cherry-Pick Commit", "history", "Apply the changes from a specific commit onto the current branch",
            vec![param("target", "string", "Commit hash to cherry-pick", true, None)],
            "CherryPickResponse", vec!["Creates new commit with applied changes"], vec!["Target commit must exist"],
            vec![ex("Cherry-pick", "ironvcs cherry-pick abc123", serde_json::json!({"target": "abc123"}))],
            vec!["push", "log"], vec!["log", "checkout"], false, false),
        cmd("rebase", "Rebase Branch", "history", "Reapply commits from the current branch onto a new base. Supports interactive mode with todo editing",
            vec![
                param("base", "string", "Base branch or commit to rebase onto", true, None),
                param("interactive", "boolean", "Interactive rebase with todo list", false, Some("false")),
                param("onto", "string", "Specific commit to rebase onto", false, None),
                param("abort", "boolean", "Abort an in-progress rebase", false, Some("false")),
                param("continue", "boolean", "Continue a paused rebase", false, Some("false")),
            ],
            "RebaseResponse", vec!["Rewrites commit history", "Updates HEAD"], vec!["Working tree must be clean"],
            vec![
                ex("Rebase onto main", "ironvcs rebase main", serde_json::json!({"base": "main"})),
                ex("Interactive rebase", "ironvcs rebase main --interactive", serde_json::json!({"base": "main", "interactive": true})),
            ],
            vec!["push --force", "log"], vec!["checkout"], false, false),
        cmd("blame", "Blame File", "history", "Show what revision and author last modified each line of a file",
            vec![param("file", "string", "File path to blame", true, None)],
            "BlameResponse", vec![], vec!["File must exist in repository"],
            vec![ex("Blame file", "ironvcs blame src/main.rs", serde_json::json!({"file": "src/main.rs"}))],
            vec!["show", "log"], vec![], true, true),
        cmd("bisect", "Binary Search", "history", "Binary search through commit history to find the commit that introduced a bug",
            vec![
                param("command", "string", "Subcommand: start, good, bad, reset", true, None),
                param("commit", "string", "Commit hash (for good/bad)", false, None),
            ],
            "BisectResponse", vec!["Updates HEAD to test commits", "Saves state to .ironvcs/bisect.json"], vec![],
            vec![
                ex("Start bisect", "ironvcs bisect start", serde_json::json!({"command": "start"})),
                ex("Mark good", "ironvcs bisect good abc123", serde_json::json!({"command": "good", "commit": "abc123"})),
            ],
            vec!["bisect good", "bisect bad", "bisect reset"], vec![], false, false),
        cmd("reflog", "Reference Log", "history", "Show the history of reference changes (HEAD updates, branch moves, etc.)",
            vec![
                param("ref_name", "string", "Reference name (default: HEAD)", false, Some("HEAD")),
                param("count", "integer", "Number of entries to show", false, Some("20")),
            ],
            "ReflogResponse", vec![], vec![],
            vec![ex("Show reflog", "ironvcs reflog", serde_json::json!({}))],
            vec!["reset", "checkout"], vec![], true, true),
        cmd("undo", "Undo, Redo or List Operations", "history",
            "Move the current branch back to where a recorded operation left it, redo an \
             operation already undone, or list what can be undone. Only `commit` and `reset` \
             record an entry, and an undo never touches the working tree or the index.",
            vec![
                param("command", "string", "Subcommand: list, revert, redo", true, None),
                param("count", "integer", "Number of entries to show (for list)", false, Some("20")),
                param("id", "integer", "Operation id from `undo list` (for revert/redo; default: the most recent)", false, None),
            ],
            "OpLogResponse", vec!["May move the current branch ref"], vec!["Repository must be initialized"],
            vec![
                ex("List operations", "ironvcs undo list", serde_json::json!({"command": "list"})),
                ex("Undo the last operation", "ironvcs undo revert", serde_json::json!({"command": "revert"})),
                ex("Undo a specific operation", "ironvcs undo revert 3", serde_json::json!({"command": "revert", "id": 3})),
            ],
            vec!["log", "reflog"], vec![], true, true),
        cmd("undo list", "List Undoable Operations", "history",
            "List the operations that can be undone, newest first, each marked with the branch \
             it moved and whether it has already been undone. Only `commit` and `reset` record \
             an entry; a branch moved by `merge`, `rebase` or a direct ref write leaves none.",
            vec![
                param("count", "integer", "Number of entries to show", false, Some("20")),
            ],
            "OpLogResponse", vec![], vec!["Repository must be initialized"],
            vec![ex("List operations", "ironvcs undo list", serde_json::json!({}))],
            vec!["undo revert"], vec![], true, true),
        cmd("undo revert", "Undo an Operation", "history",
            "Move the current branch back to where it pointed before a recorded operation. \
             This does NOT restore the working tree or the index. It is refused if the entry \
             was recorded on another branch, if the branch has moved since by something that \
             records no entry, or if the operation is the first commit on the branch -- in each \
             case undoing would discard work with no record of it.",
            vec![
                param("id", "integer", "Operation id from `undo list` (default: the most recent)", false, None),
            ],
            "OpLogResponse",
            vec!["Moves the current branch ref", "Marks the operation undone in the log"],
            vec!["The entry must name the current branch", "HEAD must be where the operation left it"],
            vec![ex("Undo the last operation", "ironvcs undo revert", serde_json::json!({}))],
            vec!["undo list", "revert"], vec![], false, false),
        cmd("resolve", "Resolve Conflicts", "branching", "Resolve merge conflicts using a specified strategy or finalize a merge after manual resolution",
            vec![
                param("file", "string", "Specific file to resolve", false, None),
                param("strategy", "string", "Resolution strategy: ours or theirs", false, None),
                param("all", "boolean", "Resolve all conflicting files", false, Some("false")),
                param("finish", "boolean", "Finalize merge after resolving all conflicts", false, Some("false")),
            ],
            "ResolveResponse", vec!["Modifies conflicting files", "May create merge commit"], vec!["Merge conflicts must exist"],
            vec![
                ex("Resolve all with ours", "ironvcs resolve --all --strategy ours", serde_json::json!({"all": true, "strategy": "ours"})),
                ex("Finish merge", "ironvcs resolve --continue", serde_json::json!({"finish": true})),
            ],
            vec!["commit", "push"], vec!["merge", "pull"], false, false),
        // Monitoring
        cmd("watch", "Watch Filesystem", "agent", "Monitor the working tree for file changes and emit a continuous stream of JSONL events",
            vec![
                param("debounce", "integer", "Debounce interval in milliseconds", false, Some("500")),
                param("filter", "string", "Glob pattern to filter watched files", false, None),
            ],
            "WatchResponse (continuous JSONL stream)", vec![], vec![],
            vec![ex("Watch with filter", "ironvcs watch --filter '*.rs'", serde_json::json!({"filter": "*.rs"}))],
            vec!["snapshot"], vec![], true, true),
        // Transactions
        cmd("tx begin", "Begin Transaction", "agent",
            "Start a transaction with file-level write-ahead logging. Serializes writers and \
             records pre-transaction before-images for repository metadata (index, refs, HEAD, \
             oplog, stash, merge state) and working-tree files modified by IronVCS commands so \
             `tx rollback` can restore them. Encrypted at rest when repository encryption is on.",
            vec![],
            "TransactionResponse", vec!["Creates .ironvcs/transaction.json and .ironvcs/transaction.lock"], vec!["No other transaction active"],
            vec![ex("Begin transaction", "ironvcs tx begin", serde_json::json!({}))],
            vec!["tx commit", "tx rollback"], vec![], false, false),
        cmd("tx commit", "Commit Transaction", "agent",
            "Finalize the active transaction, keeping all changes and discarding the write-ahead log.",
            vec![],
            "TransactionResponse", vec!["Removes transaction lock and WAL state"], vec!["Transaction must be active"],
            vec![ex("Commit transaction", "ironvcs tx commit", serde_json::json!({}))],
            vec![], vec!["tx begin"], false, false),
        cmd("tx rollback", "Rollback Transaction", "agent",
            "Abort the active transaction and replay its write-ahead log in reverse, restoring \
             recorded repository metadata and working-tree files to their pre-transaction state. \
             Clears the transaction lock even if the WAL file is missing or unreadable.",
            vec![],
            "TransactionResponse", vec!["Restores recorded files and metadata", "Removes transaction files"], vec!["Transaction must be active"],
            vec![ex("Rollback", "ironvcs tx rollback", serde_json::json!({}))],
            vec![], vec!["tx begin"], false, false),
        // Server / API
        cmd("serve", "REST API Server", "server", "Start the IronVCS REST API server with optional bearer token authentication. Supports HTTP, stdio, and ironvcs:// daemon modes (lit:// is still accepted)",
            vec![
                param("port", "integer", "Port to listen on", false, Some("3000")),
                param("token", "string", "Bearer token for authentication (or IRONVCS_API_TOKEN env)", false, None),
                param("stdio", "boolean", "Use stdio transport (for SSH pipe mode)", false, Some("false")),
                param("daemon", "boolean", "Run as lit:// protocol daemon (TCP, port 9418)", false, Some("false")),
            ],
            "ServeResponse", vec!["Starts long-running HTTP/TCP server"], vec!["Repository must be initialized"],
            vec![ex("Start server", "ironvcs serve --port 3000 --token secret", serde_json::json!({"port": 3000, "token": "secret"}))],
            vec![], vec!["init"], false, false),
        cmd("mcp-serve", "MCP Tool Server", "server", "Start the Model Context Protocol (MCP) tool server for LLM agent integration. Exposes tools named ironvcs_<command> (underscore, not dot) via JSON-RPC 2.0; call tools/list for the current names and schemas",
            vec![
                param("stdio", "boolean", "Use stdio transport (default)", false, Some("true")),
                param("port", "integer", "Use HTTP transport on specified port", false, None),
            ],
            "McpServeResponse", vec!["Starts long-running MCP server"], vec!["Repository must be initialized"],
            vec![
                ex("MCP stdio", "ironvcs mcp-serve --stdio", serde_json::json!({"stdio": true})),
                ex("MCP HTTP", "ironvcs mcp-serve --port 3001", serde_json::json!({"port": 3001})),
            ],
            vec![], vec!["init"], false, false),
        cmd("server serve", "Self-Hosted Server", "server", "Start the hardened, self-hostable server: named accounts, role-based authorization, expiring sessions, TLS, a system use notification, and an audit record for every authentication and authorization decision. Unlike `serve`, which is a loopback development server with an optional shared token, this is the command intended to be hosted. Refuses to serve plaintext on a non-loopback address unless --allow-plaintext is passed. See docs/SELF_HOSTING.md and docs/NIST_800-171.md",
            vec![
                param("bind", "string", "Address to bind; a routable address requires TLS", false, Some("127.0.0.1")),
                param("port", "integer", "Port to listen on", false, Some("3000")),
                param("tls-cert", "string", "ECDSA P-384 PEM certificate chain for hybrid TLS 1.3", false, None),
                param("tls-key", "string", "P-384 PEM private key, unencrypted, owner-readable only", false, None),
                param("banner", "string", "System use notification shown before authentication (NIST SP 800-171r3 03.01.09)", false, None),
                param("users", "string", "Account store path", false, Some("~/.ironvcs/server/users.json")),
                param("audit-log", "string", "Audit log path", false, Some("~/.ironvcs/audit.log")),
                param("no-audit", "boolean", "Disable audit logging; recorded at startup when used", false, Some("false")),
                param("allow-plaintext", "boolean", "Serve plaintext on a routable address anyway", false, Some("false")),
                param("idle-timeout", "integer", "Seconds of inactivity before a session is terminated", false, Some("900")),
                param("max-lifetime", "integer", "Seconds after creation before a session is terminated", false, Some("28800")),
                param("max-attempts", "integer", "Consecutive failed logons before an account locks", false, Some("5")),
                param("lockout-secs", "integer", "Seconds an account stays locked; 0 means until an admin unlocks it", false, Some("900")),
            ],
            "ServeResponse",
            vec!["Starts a long-running HTTP/HTTPS server", "Writes audit records", "Updates last_login in the account store"],
            vec!["Repository must be initialized", "At least one account must exist"],
            vec![
                ex("Loopback", "ironvcs server serve --bind 127.0.0.1 --port 3000 --banner /etc/lit/banner.txt",
                   serde_json::json!({"bind": "127.0.0.1", "port": 3000, "banner": "/etc/lit/banner.txt"})),
                ex("With TLS", "ironvcs server serve --bind 0.0.0.0 --port 8443 --tls-cert /etc/lit/tls/fullchain.pem --tls-key /etc/lit/tls/privkey.pem",
                   serde_json::json!({"bind": "0.0.0.0", "port": 8443, "tls-cert": "/etc/lit/tls/fullchain.pem", "tls-key": "/etc/lit/tls/privkey.pem"})),
            ],
            vec![], vec!["init", "server user add"], false, false),
        cmd("server user", "Server Account Administration", "server", "Manage self-hosted server accounts: add, list, role, password, disable, enable, remove, unlock. Passwords are never taken as a command-line argument, because arguments are visible in the process table; use --password-file, --password-stdin, or IRONVCS_SERVER_PASSWORD. Changes are picked up by a running server, but do not terminate sessions that account already holds",
            vec![
                param("action", "string", "add | list | role | password | disable | enable | remove | unlock", true, None),
                param("username", "string", "Account name", false, None),
                param("role", "string", "reader | contributor | maintainer | admin", false, Some("reader")),
                param("password-file", "string", "File containing the password", false, None),
                param("password-stdin", "boolean", "Read the password from stdin", false, Some("false")),
                param("users", "string", "Account store path", false, Some("~/.ironvcs/server/users.json")),
            ],
            "ServerAdminResponse",
            vec!["Creates or modifies the account store", "Refuses to remove, demote, or disable the only enabled admin"],
            vec!["Password must be at least 15 characters and must not contain the username"],
            vec![
                ex("First administrator", "ironvcs server user add alice --role admin --password-stdin",
                   serde_json::json!({"action": "add", "username": "alice", "role": "admin", "password-stdin": true})),
                ex("List accounts", "ironvcs server user list", serde_json::json!({"action": "list"})),
                ex("Revoke", "ironvcs server user remove dave", serde_json::json!({"action": "remove", "username": "dave"})),
            ],
            vec!["server serve"], vec![], false, false),
        cmd("server token", "Manage Machine Tokens", "server",
            "Create, list, and revoke long-lived, role-scoped machine credentials (`ivcs_tok_...`) for automated cloners and CI runners. Only SHA-512 digests are persisted; tokens default to `reader`, cannot hold `admin`, and are capped at their owner's live role",
            vec![
                param("action", "string", "One of: create, list, revoke", true, None),
                param("owner", "string", "Owner account name (required for create; optional filter for list)", false, None),
                param("label", "string", "Token label (required for create)", false, None),
                param("role", "string", "Scoped role: reader (default), contributor, or maintainer", false, Some("reader")),
                param("expires_days", "integer", "Optional expiry horizon in days (omit for non-expiring until revoked)", false, None),
                param("id", "string", "Public token ID (tok-...) to revoke", false, None),
            ],
            "ServerTokenResponse",
            vec!["Creates or updates tokens.json with owner-only permissions", "Revocation takes effect on the next server request without restarting"],
            vec!["Owner account must exist and be enabled in users.json"],
            vec![
                ex("Create read-only CI token", "ironvcs server token create ci-bot --label github-cloner --role reader",
                   serde_json::json!({"action": "create", "owner": "ci-bot", "label": "github-cloner", "role": "reader"})),
                ex("List machine tokens", "ironvcs server token list", serde_json::json!({"action": "list"})),
                ex("Revoke a machine token", "ironvcs server token revoke tok-0123456789abcdef",
                   serde_json::json!({"action": "revoke", "id": "tok-0123456789abcdef"})),
            ],
            vec!["server serve", "clone"], vec!["server user"], false, false),
        // Git interop
        cmd("import-git", "Import Git Repository", "interop", "Import a Git repository into IronVCS format, converting SHA-1 objects to SHA-512 hashes",
            vec![param("source", "string", "Path to Git repository (directory containing .git)", true, None)],
            "ImportGitResponse", vec!["Creates IronVCS objects from Git objects", "Creates IronVCS refs from Git refs"], vec!["Source must be a valid Git repository"],
            vec![ex("Import", "ironvcs import-git /path/to/git-repo", serde_json::json!({"source": "/path/to/git-repo"}))],
            vec!["log", "status", "verify"], vec![], false, false),
        cmd("export-git", "Export to Git", "interop", "Export an IronVCS repository to Git format, converting composite hashes back to SHA-1",
            vec![param("destination", "string", "Destination path for the Git repository", true, None)],
            "ExportGitResponse", vec!["Creates bare Git repository at destination"], vec!["IronVCS repository must have commits"],
            vec![ex("Export", "ironvcs export-git /path/to/output", serde_json::json!({"destination": "/path/to/output"}))],
            vec![], vec!["commit"], false, false),
        // Performance
        cmd("gc", "Garbage Collection", "performance", "Pack loose objects into pack files (LITP format), reducing disk usage and improving read performance. The new pack is checked against its recorded CRC32 checksums before any loose object is deleted, and nothing is deleted if that check fails",
            vec![],
            "GcResponse", vec!["Creates pack files", "Removes packed loose objects"], vec!["Repository must be initialized"],
            vec![ex("Run GC", "ironvcs gc", serde_json::json!({}))],
            vec!["verify"], vec![], false, false),
        cmd("lfs track", "LFS Track Patterns", "performance", "Track file patterns for Large File Storage, writing rules to .ironvcsattributes (or .litattributes where a repository already has that name)",
            vec![param("patterns", "string[]", "Glob patterns to track (e.g., '*.bin', '*.dat')", true, None)],
            "LfsTrackResponse", vec!["Modifies .ironvcsattributes, or .litattributes where a repository already has that name"], vec![],
            vec![ex("Track binaries", "ironvcs lfs track '*.bin' '*.dat'", serde_json::json!({"patterns": ["*.bin", "*.dat"]}))],
            vec!["lfs migrate", "add"], vec!["init"], true, true),
        cmd("lfs migrate", "LFS Migrate", "performance", "Migrate existing large files to LFS pointer format, replacing content with lightweight references",
            // Not a constant: omitting it uses `performance.lfs_threshold`.
            vec![param("threshold", "integer", "Size threshold in bytes. Omit to use the configured `performance.lfs_threshold`, itself 10485760 (10 MiB)", false, None)],
            "LfsMigrateResponse", vec!["Replaces large blobs with LFS pointers"], vec!["LFS patterns must be configured"],
            vec![ex("Migrate large files", "ironvcs lfs migrate --threshold 5242880", serde_json::json!({"threshold": 5242880}))],
            vec!["commit"], vec!["lfs track"], false, false),
        // Security
        cmd("migrate-encryption", "Encrypt an Existing Repository", "configuration",
            "Rewrite an existing repository's objects, refs, HEAD and index in encrypted form. \
             Requires `enabled = true` in the repository's encryption config and a passphrase \
             available via --passphrase or IRONVCS_PASSPHRASE. For brand-new repositories, \
             `init --encrypt` encrypts HEAD and the index from creation.",
            vec![],
            "MigrateEncryptionResponse",
            vec!["Rewrites objects, refs, HEAD and the index", "Deletes the plaintext loose ref files"],
            vec!["Encryption must be enabled in the repository's encryption config", "A passphrase must be available"],
            vec![ex("Encrypt the repository", "ironvcs migrate-encryption", serde_json::json!({}))],
            vec!["verify"], vec!["init"], false, false),
        cmd("rotate-key", "Rotate Encryption Key", "security",
            "Re-encrypt all repository objects, refs, HEAD, index, and undo log with a new \
             passphrase. Supports non-interactive rotation via --new-passphrase, \
             --new-passphrase-file, IRONVCS_NEW_PASSPHRASE, or IRONVCS_NEW_PASSPHRASE_FILE \
             (never reuses IRONVCS_PASSPHRASE as the new passphrase), or interactive TTY prompts.",
            vec![
                param("new_passphrase", "string", "New passphrase (prefer --new-passphrase-file or IRONVCS_NEW_PASSPHRASE)", false, None),
                param("new_passphrase_file", "string", "Path to file containing the new passphrase (or IRONVCS_NEW_PASSPHRASE_FILE)", false, None),
            ],
            "RotateKeyResponse", vec!["Re-encrypts all objects, index, HEAD, refs, and oplog"], vec!["Repository must be encrypted", "No active transaction"],
            vec![ex("Rotate key", "ironvcs rotate-key --new-passphrase-file /path/to/new.pass", serde_json::json!({"new_passphrase_file": "/path/to/new.pass"}))],
            vec!["verify"], vec![], false, false),
        // Discovery
        cmd("schema", "Generate JSON Schema", "agent", "Emit JSON Schema generated from the ontology, for agent SDK and tool-definition generation. With no command, emits the schema for every command",
            vec![
                param("command", "string", "Emit the schema for one command instead of all of them", false, None),
            ],
            "SchemaResponse", vec![], vec![],
            vec![
                ex("Schema for every command", "ironvcs schema", serde_json::json!({})),
                ex("Schema for one command", "ironvcs schema --command commit", serde_json::json!({"command": "commit"})),
            ],
            vec![], vec![], true, true),
        cmd("ontology", "Show Ontology", "agent", "Output the complete IronVCS ontology as structured JSON for autonomous agent discovery. Includes all commands, types, workflows, protocols, and error categories",
            vec![],
            "OntologyResponse", vec![], vec![],
            vec![ex("Get ontology", "ironvcs ontology", serde_json::json!({}))],
            vec![], vec![], true, true),
        // CAD assembly review
        cmd("cad", "CAD Assembly Review", "review",
            "Validate, compare, review, or rebuild trust-boundary PR comments for committed CAD bundles (`model.glb` + `review.json` v1) in pure Rust",
            vec![
                param("command", "string", "CAD subcommand: validate, compare, review, or comment", true, None),
                param("bundle", "string", "Path to CAD bundle directory (validate) or repo-relative bundle path (review)", false, None),
                param("before", "string", "Base CAD bundle directory (compare)", false, None),
                param("after", "string", "Revised CAD bundle directory (compare)", false, None),
                param("manifest", "string", "Path to manifest.json (comment)", false, None),
                param("base", "string", "Base branch, ref, or commit hash (review)", false, None),
                param("head", "string", "Head branch, ref, or commit hash (review)", false, None),
                param("base_commit", "string", "40/128/192-char hex base commit hash (compare)", false, None),
                param("head_commit", "string", "40/128/192-char hex head commit hash (compare)", false, None),
                param("out", "string", "Output directory for manifest/PNGs/comment (compare/review) or Markdown file path (comment)", false, None),
                param("title", "string", "Review heading title (compare, review, comment)", false, None),
                param("no_render", "boolean", "Skip orthographic PNG surface-diff rendering (compare, review)", false, None),
                param("pr", "integer", "Local IronVCS pull request ID to update with the CAD review comment (review)", false, None),
                param("link", "string", "Optional HTTPS CI run or artifact URL (comment)", false, None),
                param("attachments", "string", "Path to JSON file mapping PNG filenames to GitHub user-attachment URLs (comment)", false, None),
                param("missing_secret", "string", "Missing secret name to explain in a text-only fallback comment (comment)", false, None),
            ],
            "CadResponse",
            vec!["May write manifest.json, comment.md, and surface-diff PNGs to `out`", "When `pr` is provided on `review`, inserts or updates the `<!-- cad-ci -->` PR comment"],
            vec!["Bundle must contain valid `review.json` v1 and reconciled `model.glb`"],
            vec![
                ex("Validate a CAD bundle", "ironvcs cad validate cad/wheel", serde_json::json!({"command": "validate", "bundle": "cad/wheel"})),
                ex("Compare two CAD bundles", "ironvcs cad compare before/ after/ --out review-out --title Wheel", serde_json::json!({"command": "compare", "before": "before/", "after": "after/", "out": "review-out", "title": "Wheel"})),
                ex("Review committed CAD changes on a PR", "ironvcs cad review cad/wheel --pr 1 --out review-out", serde_json::json!({"command": "review", "bundle": "cad/wheel", "pr": 1, "out": "review-out"})),
                ex("Rebuild Markdown comment from manifest", "ironvcs cad comment review-out/manifest.json --title Wheel", serde_json::json!({"command": "comment", "manifest": "review-out/manifest.json", "title": "Wheel"})),
            ],
            vec!["pr"], vec!["commit", "snapshot"], true, true),
    ]
}

fn build_workflows() -> Vec<Workflow> {
    vec![
        Workflow {
            id: "agent-basic".to_string(),
            name: "Basic Agent Workflow".to_string(),
            description: "The simplest agent workflow: make changes, snapshot, push".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "status", "Check current repository state", false),
                wstep(
                    2,
                    "snapshot",
                    "Stage all changes and commit atomically",
                    false,
                ),
                wstep(3, "push", "Push to remote", true),
            ],
        },
        Workflow {
            id: "agent-branch".to_string(),
            name: "Agent Branch Workflow".to_string(),
            description: "Create a feature branch, make changes, merge back".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(
                    1,
                    "checkout -b",
                    "Create and switch to feature branch",
                    false,
                ),
                wstep(2, "snapshot", "Make changes and commit", false),
                wstep(3, "checkout", "Switch back to main branch", false),
                wstep(4, "merge", "Merge feature branch", false),
                wstep(5, "push", "Push merged changes", true),
            ],
        },
        Workflow {
            id: "agent-batch".to_string(),
            name: "Batch Operation Workflow".to_string(),
            description: "Submit multiple operations as JSONL for batch execution".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(
                    1,
                    "batch --dry-run",
                    "Validate operations without executing",
                    true,
                ),
                wstep(2, "batch --atomic", "Execute operations atomically", false),
            ],
        },
        Workflow {
            id: "agent-transaction".to_string(),
            name: "Transaction Workflow".to_string(),
            description: "Group operations with rollback support".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "tx begin", "Start a new WAL-backed transaction", false),
                wstep(
                    2,
                    "add",
                    "Perform repository operations (any mutating command works; before-images \
                     of index, refs, HEAD, oplog, stash, merge state, and modified working-tree \
                     files are recorded in the WAL)",
                    false,
                ),
                wstep(
                    3,
                    "tx commit",
                    "Finalize the transaction and discard the WAL (or run `tx rollback` to \
                     replay the WAL in reverse and restore pre-transaction state)",
                    false,
                ),
            ],
        },
        Workflow {
            id: "swarm-collaboration".to_string(),
            name: "Multi-Agent Collaboration".to_string(),
            description:
                "Multiple agents working on the same repository with lease-based coordination"
                    .to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "swarm register", "Register agent identity", false),
                wstep(
                    2,
                    "swarm lease-acquire",
                    "Acquire exclusive lease on files to edit",
                    false,
                ),
                wstep(3, "checkout -b", "Create agent-namespaced branch", false),
                wstep(4, "snapshot", "Make and commit changes", false),
                wstep(5, "swarm lease-release", "Release file leases", false),
                wstep(
                    6,
                    "push",
                    "Push agent branch for coordinator to merge",
                    false,
                ),
            ],
        },
        Workflow {
            id: "verify-and-fix".to_string(),
            name: "Verify and Fix".to_string(),
            description: "Check repository integrity and take corrective action if needed"
                .to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "verify", "Check objects, refs, DAG, index and pack checksums", false),
                wstep(
                    2,
                    "search",
                    "Search for related issues if verification fails",
                    true,
                ),
                wstep(3, "snapshot", "Commit fixes if any were applied", true),
            ],
        },
        Workflow {
            id: "git-migration".to_string(),
            name: "Git Migration".to_string(),
            description: "Import an existing Git repository into IronVCS format and verify integrity".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "import-git", "Import Git objects and refs into IronVCS", false),
                wstep(2, "verify", "Verify integrity of imported data", false),
                wstep(3, "log", "Review imported commit history", true),
                wstep(4, "branch --all", "List imported branches", true),
            ],
        },
        Workflow {
            id: "agent-code-review".to_string(),
            name: "Agent Code Review".to_string(),
            description: "Review changes on a branch, provide feedback via commits".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "log", "Review recent commit history", false),
                wstep(2, "diff", "Examine changes in detail", false),
                wstep(3, "blame", "Check authorship of specific files", true),
                wstep(4, "search", "Search for patterns or issues", true),
                wstep(5, "snapshot", "Commit review annotations as metadata", true),
            ],
        },
        Workflow {
            id: "agent-bisect".to_string(),
            name: "Automated Bug Bisection".to_string(),
            description: "Binary search through commit history to find the commit that introduced a regression".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "bisect start", "Begin bisection", false),
                wstep(2, "bisect bad", "Mark the known-bad commit", false),
                wstep(3, "bisect good", "Mark a known-good commit", false),
                wstep(4, "verify", "Test current commit (repeat until found)", false),
                wstep(5, "bisect reset", "End bisection session", false),
            ],
        },
        Workflow {
            id: "encrypted-repo".to_string(),
            name: "Encrypted Repository".to_string(),
            description: "Work with an encrypted repository using passphrase-based access".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(
                    1,
                    "init",
                    "Initialize repository (pass `--encrypt` with a passphrase to encrypt HEAD and the index from creation)",
                    false,
                ),
                wstep(
                    2,
                    "migrate-encryption",
                    "For an existing unencrypted repository, set `enabled = true` in encryption config and run `migrate-encryption` with a passphrase to rewrite objects, refs, HEAD, and the index",
                    true,
                ),
                wstep(3, "snapshot", "Create encrypted commits (passphrase via --passphrase or IRONVCS_PASSPHRASE)", false),
                wstep(4, "rotate-key", "Periodically rotate encryption passphrase", true),
                wstep(5, "verify", "Verify encrypted integrity", true),
            ],
        },
        Workflow {
            id: "cad-review".to_string(),
            name: "CAD Assembly Review".to_string(),
            description: "Validate a committed CAD bundle, render surface-diff PNGs between revisions, and post or rebuild the PR review comment".to_string(),
            agent_optimized: true,
            steps: vec![
                wstep(1, "cad validate", "Validate review.json v1, exchanges gate (<= 0.05 mm), and 0.33 mm GLB bbox reconciliation", false),
                wstep(2, "cad review", "Compare committed base/head bundles, render surface-diff PNGs, and upsert local PR review comment", false),
                wstep(3, "cad comment", "Rebuild trust-boundary Markdown comment from manifest.json and validated attachment URLs", true),
            ],
        },
    ]
}

fn build_protocols() -> Protocols {
    Protocols {
        cli: CliProtocol {
            // Was the literal "lit". Driven:
            // `/ontology/protocols/cli/binary` reported "lit" on a 3.0.0
            // build. This is the one field in the whole machine-readable
            // contract that says what command to run, and an agent on an
            // install that has only the primary binary would have been told to
            // run a name it does not have -- exactly the failure
            // `progname.rs` was written to prevent.
            binary: crate::progname::DEFAULT,
            global_flags: vec![
                flag("--json", "Output as JSON (default)"),
                flag("--human", "Output as human-readable text"),
                flag("--airgapped", "Enable air-gap mode (block network)"),
                flag(
                    "--passphrase <PASSPHRASE>",
                    "Encryption passphrase (or IRONVCS_PASSPHRASE env)",
                ),
                flag(
                    "--passphrase-file <PATH>",
                    "Path to passphrase file (or IRONVCS_PASSPHRASE_FILE env)",
                ),
            ],
            output_formats: vec!["json", "human"],
            default_format: "json",
        },
        rest: RestProtocol {
            base_path: "/api/v1",
            auth: vec!["Bearer token", "None (localhost only)"],
            content_type: "application/json",
        },
        mcp: McpProtocol {
            protocol_version: "2024-11-05",
            tool_prefix: "lit_",
            transports: vec![
                McpTransport {
                    name: "stdio".to_string(),
                    command: "ironvcs mcp-serve --stdio".to_string(),
                    description: "JSON-RPC 2.0 over stdin/stdout — standard MCP transport"
                        .to_string(),
                },
                McpTransport {
                    name: "http".to_string(),
                    command: "ironvcs mcp-serve --port 3001".to_string(),
                    description: "JSON-RPC 2.0 over HTTP POST".to_string(),
                },
            ],
        },
        batch: BatchProtocol {
            format: "JSONL",
            input: "stdin",
            flags: vec![
                flag("--atomic", "Stop on first failure"),
                flag("--dry-run", "Validate without executing"),
            ],
        },
    }
}

fn build_errors() -> ErrorOntology {
    ErrorOntology {
        format: ErrorFormat {
            json_envelope: serde_json::json!({
                "status": "error",
                "command": "<command_name>",
                "error": {
                    "code": "<error_code>",
                    "message": "<human_readable_message>",
                    "suggestions": ["<recovery_hint>"]
                }
            }),
            fields: vec![
                "status".to_string(),
                "command".to_string(),
                "error.code".to_string(),
                "error.message".to_string(),
                "error.suggestions".to_string(),
            ],
        },
        // Derived from `ErrorCode::PRODUCED` rather than written out here.
        //
        // The hand-written list this replaces advertised eighteen codes. Four
        // of them -- NO_COMMITS, NOTHING_STAGED, TX_IN_PROGRESS, LEASE_HELD --
        // were not even variants of `ErrorCode`, so no condition could ever
        // produce them, and five more were variants that nothing reaches. An
        // agent reading this taxonomy to write error handling would have
        // written most of it for codes that never arrive, and nothing would
        // have told it so. Deriving the list means the taxonomy cannot claim a
        // code the code cannot emit.
        categories: crate::errors::ErrorCode::PRODUCED
            .iter()
            .map(|c| ErrorCategory {
                code: c.as_str().to_string(),
                description: c.description().replace("{cmd}", crate::progname::get()),
                recoverable: c.recoverable(),
                suggested_action: c
                    .suggested_action()
                    .replace("{cmd}", crate::progname::get()),
            })
            .collect(),
    }
}

// Builder helpers
fn cap(id: &str, name: &str, desc: &str) -> Capability {
    Capability {
        id: id.to_string(),
        name: name.to_string(),
        description: desc.to_string(),
    }
}

fn prop(name: &str, type_name: &str, desc: &str, required: bool) -> PropertyDef {
    PropertyDef {
        name: name.to_string(),
        type_name: type_name.to_string(),
        description: desc.to_string(),
        required,
    }
}

fn param(
    name: &str,
    type_name: &str,
    desc: &str,
    required: bool,
    default: Option<&str>,
) -> ParamDef {
    ParamDef {
        name: name.to_string(),
        type_name: type_name.to_string(),
        description: desc.to_string(),
        required,
        default: default.map(|s| s.to_string()),
    }
}

fn ex(desc: &str, cli: &str, json: serde_json::Value) -> Example {
    Example {
        description: desc.to_string(),
        cli: cli.to_string(),
        json,
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd(
    id: &str,
    name: &str,
    category: &str,
    desc: &str,
    parameters: Vec<ParamDef>,
    returns: &str,
    side_effects: Vec<&str>,
    preconditions: Vec<&str>,
    examples: Vec<Example>,
    follows: Vec<&str>,
    preceded_by: Vec<&str>,
    idempotent: bool,
    safe: bool,
) -> CommandDef {
    CommandDef {
        id: id.to_string(),
        name: name.to_string(),
        category: category.to_string(),
        description: desc.to_string(),
        parameters,
        returns: returns.to_string(),
        side_effects: side_effects.into_iter().map(|s| s.to_string()).collect(),
        preconditions: preconditions.into_iter().map(|s| s.to_string()).collect(),
        examples,
        follows: follows.into_iter().map(|s| s.to_string()).collect(),
        preceded_by: preceded_by.into_iter().map(|s| s.to_string()).collect(),
        idempotent,
        safe,
    }
}

fn wstep(order: usize, command: &str, description: &str, optional: bool) -> WorkflowStep {
    WorkflowStep {
        order,
        command: command.to_string(),
        description: description.to_string(),
        optional,
    }
}

fn flag(f: &str, desc: &str) -> FlagDef {
    FlagDef {
        flag: f.to_string(),
        description: desc.to_string(),
    }
}

// ============================================================================
// JSON Schema Generation
// ============================================================================

/// Map an ontology type string to a JSON Schema type
fn ontology_type_to_schema(type_name: &str) -> serde_json::Value {
    match type_name {
        "string" | "String" => serde_json::json!({ "type": "string" }),
        "boolean" | "bool" => serde_json::json!({ "type": "boolean" }),
        "integer" | "usize" | "i64" | "u64" | "i32" | "u32" => {
            serde_json::json!({ "type": "integer" })
        }
        "number" | "f64" | "f32" => serde_json::json!({ "type": "number" }),
        t if t.starts_with("array<") && t.ends_with('>') => {
            let inner = &t[6..t.len() - 1];
            serde_json::json!({
                "type": "array",
                "items": ontology_type_to_schema(inner)
            })
        }
        t if t.starts_with("optional<") && t.ends_with('>') => {
            let inner = &t[9..t.len() - 1];
            let mut schema = ontology_type_to_schema(inner);
            // Make nullable by allowing null
            if let Some(obj) = schema.as_object_mut() {
                if let Some(serde_json::Value::String(ty)) = obj.get("type").cloned() {
                    obj.insert("type".to_string(), serde_json::json!([ty, "null"]));
                }
            }
            schema
        }
        // Named types become $ref
        other => serde_json::json!({ "$ref": format!("#/$defs/{other}") }),
    }
}

/// Generate a JSON Schema for a single `TypeDef`
fn type_def_to_schema(td: &TypeDef) -> serde_json::Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();

    for prop in &td.properties {
        let mut prop_schema = ontology_type_to_schema(&prop.type_name);
        if let Some(obj) = prop_schema.as_object_mut() {
            obj.insert(
                "description".to_string(),
                serde_json::Value::String(prop.description.clone()),
            );
        }
        properties.insert(prop.name.clone(), prop_schema);
        if prop.required {
            required.push(serde_json::Value::String(prop.name.clone()));
        }
    }

    serde_json::json!({
        "type": "object",
        "description": td.description,
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

/// Generate a JSON Schema for a single command's input parameters
fn command_input_schema(cmd: &CommandDef) -> serde_json::Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();

    for param in &cmd.parameters {
        let mut param_schema = ontology_type_to_schema(&param.type_name);
        if let Some(obj) = param_schema.as_object_mut() {
            obj.insert(
                "description".to_string(),
                serde_json::Value::String(param.description.clone()),
            );
            if let Some(ref default) = param.default {
                obj.insert(
                    "default".to_string(),
                    serde_json::Value::String(default.clone()),
                );
            }
        }
        properties.insert(param.name.clone(), param_schema);
        if param.required {
            required.push(serde_json::Value::String(param.name.clone()));
        }
    }

    serde_json::json!({
        "type": "object",
        "description": format!("Input parameters for '{}'", cmd.name),
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

/// Generate the full JSON Schema document for the IronVCS ontology.
///
/// Produces a standard JSON Schema (draft 2020-12) with:
/// - `$defs` containing a schema for every ontology type
/// - `commands` containing input schemas for every command
pub fn generate_schemas() -> serde_json::Value {
    let ont = get_ontology();

    // Build $defs from types
    let mut defs = serde_json::Map::new();
    for td in &ont.types {
        defs.insert(td.id.clone(), type_def_to_schema(td));
    }

    // Build command schemas
    let mut commands = serde_json::Map::new();
    for cmd in &ont.commands {
        commands.insert(
            cmd.id.clone(),
            serde_json::json!({
                "description": cmd.description,
                "category": cmd.category,
                "input": command_input_schema(cmd),
                "returns": cmd.returns,
                "idempotent": cmd.idempotent,
                "safe": cmd.safe,
                "side_effects": cmd.side_effects,
                "preconditions": cmd.preconditions,
            }),
        );
    }

    serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://ironvcs.nervosys.ai/schema/v1",
        "title": "IronVCS Schema",
        "description": "JSON Schema for IronVCS: types and command interfaces for agent discovery",
        "version": ont.version,
        "$defs": defs,
        "commands": commands
    })
}

/// Generate a JSON Schema for a single command by its ID.
///
/// Returns `None` if the command is not found.
pub fn generate_command_schema(command_id: &str) -> Option<serde_json::Value> {
    let ont = get_ontology();
    ont.commands.iter().find(|c| c.id == command_id).map(|cmd| {
        serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": format!("https://ironvcs.nervosys.ai/schema/v1/commands/{}", cmd.id),
            "title": format!("ironvcs {}", cmd.name),
            "description": cmd.description,
            "input": command_input_schema(cmd),
            "returns": cmd.returns,
            "idempotent": cmd.idempotent,
            "safe": cmd.safe,
        })
    })
}

#[cfg(test)]
mod command_list_tests {
    /// No two commands may share an id or a title.
    ///
    /// Renaming `tx commit` and `tx rollback` to describe what they actually
    /// do left both titled "Clear Transaction Marker". An agent choosing
    /// between them by title had two identical options, and nothing
    /// complained -- the list is built by hand, so a collision is invisible
    /// until someone reads the output. Found by reading the output.
    #[test]
    fn command_ids_and_titles_are_unique() {
        let commands = super::build_commands();
        assert!(
            commands.len() > 40,
            "the command list is suspiciously short, so this test is checking nothing: {}",
            commands.len()
        );

        for (field, values) in [
            (
                "id",
                commands.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
            ),
            (
                "title",
                commands.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
            ),
        ] {
            let mut seen = std::collections::BTreeSet::new();
            let mut duplicates = std::collections::BTreeSet::new();
            for v in &values {
                if !seen.insert(v.clone()) {
                    duplicates.insert(v.clone());
                }
            }
            assert!(
                duplicates.is_empty(),
                "two or more commands share a {}, so a caller cannot tell them apart: {:?}",
                field,
                duplicates
            );
        }
    }

    /// Every workflow step must name a command that exists.
    ///
    /// A workflow is a sequence an agent is meant to follow, so a step naming
    /// something it cannot look up is a dead end. The encrypted-repository
    /// workflow had exactly that: step 2 was `config set`, which cannot enable
    /// encryption -- it accepts only the two airgap keys -- while steps 3 to 5
    /// carried on as though the repository were now encrypted. It never was.
    ///
    /// Steps may carry flags or subcommand words (`batch --atomic`,
    /// `bisect good`), so the first word is what has to resolve.
    #[test]
    fn every_workflow_step_names_a_real_command() {
        let ids: std::collections::BTreeSet<String> =
            super::build_commands().into_iter().map(|c| c.id).collect();
        let heads: std::collections::BTreeSet<&str> = ids
            .iter()
            .map(|i| i.split(' ').next().unwrap_or(""))
            .collect();

        let mut unresolved = Vec::new();
        for workflow in super::build_workflows() {
            for step in &workflow.steps {
                let head = step.command.split(' ').next().unwrap_or("");
                if !ids.contains(step.command.as_str()) && !heads.contains(head) {
                    unresolved.push(format!(
                        "{} step {}: {:?}",
                        workflow.id, step.order, step.command
                    ));
                }
            }
        }
        assert!(
            unresolved.is_empty(),
            "these workflow steps name commands that are not in the list, so an agent \
             following the workflow cannot look up what to run: {:?}",
            unresolved
        );
    }

    /// Every example must invoke the command it is an example of.
    ///
    /// The examples are free text beside the id, so one can drift from the
    /// other: this release found `ironvcs log -n 5` for a flag that is `-c`,
    /// and a `config get core.bare` for a key that does not exist. Checking
    /// that the example at least names its own command catches the cheapest
    /// half of that -- a copied example left pointing at another command.
    #[test]
    fn every_example_invokes_its_own_command() {
        for command in super::build_commands() {
            for example in &command.examples {
                let cli = &example.cli;
                // `contains`, not `starts_with`: an example may legitimately
                // pipe into the tool rather than begin with it.
                assert!(
                    cli.contains("ironvcs "),
                    "`{}` has an example that does not invoke the tool, or still names the old binary: {:?}",
                    command.id,
                    cli
                );
                // The id's first word is the subcommand; nested ids such as
                // "server user" carry theirs in order.
                let head = command.id.split_whitespace().next().unwrap_or("");
                assert!(
                    cli.contains(head),
                    "the example for `{}` never mentions `{}`, so it is an example of \
                     something else: {:?}",
                    command.id,
                    head,
                    cli
                );
            }
        }
    }
}

#[cfg(test)]
mod error_taxonomy_tests {
    use crate::errors::ErrorCode;

    /// The advertised taxonomy must hold exactly the codes a caller can
    /// receive -- no more, so nobody writes a handler for a code that never
    /// arrives, and no fewer, so nobody is surprised by one.
    ///
    /// The list this replaced advertised eighteen codes, four of which were not
    /// variants of `ErrorCode` at all.
    #[test]
    fn ontology_categories_match_the_produced_codes() {
        let advertised: Vec<String> = super::build_errors()
            .categories
            .into_iter()
            .map(|c| c.code)
            .collect();
        let produced: Vec<String> = ErrorCode::PRODUCED
            .iter()
            .map(|c| c.as_str().to_string())
            .collect();
        assert_eq!(advertised, produced);
    }

    /// Every advertised code says what to do, and the placeholder is resolved
    /// rather than published.
    #[test]
    fn every_advertised_code_is_actionable() {
        for c in super::build_errors().categories {
            assert!(!c.suggested_action.is_empty(), "{} has no action", c.code);
            assert!(!c.description.is_empty(), "{} has no description", c.code);
            assert!(
                !c.suggested_action.contains("{cmd}") && !c.description.contains("{cmd}"),
                "{} published an unresolved placeholder",
                c.code
            );
            assert!(
                !c.suggested_action.contains("not produced"),
                "{} is advertised but marked unproduced",
                c.code
            );
        }
    }
}
