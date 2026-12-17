# ![IronVCS — The Agentic-First Distributed Version Control System](https://raw.githubusercontent.com/nervosys/IronVCS/master/media/banner_logo_v01.jpg)

English | [简体中文](README.zh-CN.md)

**The world's first universal version control system designed for AI agents first and humans second.**

IronVCS is a complete Git replacement written in Rust — 67 commands, 30 MCP tools, post-quantum cryptographic security, confined command execution, and structured machine-readable output. Every interface is designed for autonomous agent workflows, with human-friendly output available via a single flag.

> **Formerly Lit.** The project was renamed from Lit to IronVCS in 3.0.0. The primary command is now `ironvcs`; `lit` remains available as an alias for the same binary, so existing scripts and muscle memory keep working.

Unlike Git, IronVCS is not limited to source code. Its pluggable content type system versions **CAD models, EDA schematics, manuscripts, databases, scientific datasets, media assets, geospatial data**, and any other domain content — with domain-appropriate diff, merge, and storage strategies. Arbitrary agent profiles let CAD designers, EDA engineers, technical writers, DBAs, and data scientists work alongside software agents in a unified versioned workspace. Datacenter deployment features enable cluster sharding, replication, health monitoring, and Prometheus-style metrics for production-scale operation.

## Why IronVCS?

Git was designed in 2005 for human developers using terminals. Every interface — output formatting, error messages, interactive prompts, conflict markers — assumes a human is reading and responding. AI agents must parse Git's freeform text output with fragile regex, work around interactive prompts, and translate `<<<<<<<` conflict markers into something actionable.

**IronVCS inverts this.** Every command emits structured JSON by default. Errors include machine-actionable codes and remediation hints. Merge conflicts are structured objects, not text markers. Batch operations accept JSONL on stdin. Nothing ever prompts for input. Humans get the same power through a `--human` flag.

|                         | Git                         | IronVCS                                      |
| ----------------------- | --------------------------- | ---------------------------------------- |
| **Designed for**        | Human developers            | AI agents (humans supported)             |
| **Default output**      | Freeform text               | Structured JSON                          |
| **Error handling**      | Freeform strings            | Typed error codes + remediation          |
| **Batch operations**    | Shell scripting             | Native JSONL batch mode                  |
| **API access**          | Third-party wrappers        | Built-in REST + MCP + `lit://` + stdio   |
| **Merge conflicts**     | `<<<<<<<` markers           | Structured conflict objects              |
| **Agent metadata**      | Commit message conventions  | First-class metadata field               |
| **Agent coordination**  | None                        | Swarm registration, file leasing         |
| **Agent workflow**      | Branch → PR → merge         | Intent → Commit → Converge               |
| **Identity**            | None                        | DID-based identity, UCAN delegation      |
| **Trust scoring**       | None                        | Reputation tracking per agent            |
| **Issues & PRs**        | None built-in               | Local-first, stored as git refs          |
| **Federation**          | Centralized (GitHub/GitLab) | Content-addressed peer-to-peer           |
| **Confined execution**  | None                        | OS-enforced limits, with per-host reporting of which |
| **Content types**       | Source code only            | CAD, EDA, CAM, simulation, AI models, manuscripts, DBs, media, etc. |
| **Agent types**         | N/A                         | SWE, CAD, EDA, writer, DBA, reviewer, CI |
| **Datacenter**          | N/A                         | Sharding, replication, metrics, health   |
| **Cryptography**        | SHA-1 / SHA-256             | SHA-512, ML-DSA-87 signatures    |
| **Signatures**          | GPG / SSH                   | ML-DSA-87 (NIST FIPS 204)                |
| **Encryption**          | None built-in               | AES-256-GCM at rest, TLS 1.3 in transit  |
| **Compliance**          | None                        | FIPS 140-3, auto self-test at startup    |
| **Interactive prompts** | Frequent                    | Never (zero-prompt design)               |

## Features

- **67 CLI commands** — full Git-equivalent workflow plus agent-native extensions
- **30 MCP tools** — LLM agents interact via Model Context Protocol tool calls
- **Decentralized identity** -- DID-based identity with ML-DSA-87 post-quantum keys (FIPS 204)
- **UCAN capability delegation** -- fine-grained permission tokens signed with ML-DSA-87, with bounded resource matching and verified delegation chains. Issued, listed and revoked; **not yet consulted for any access decision**
- **Agent trust scoring** -- reputation tracking with event-driven trust levels
- **Local-first issues & PRs** -- issue tracker and pull requests stored as git refs
- **Event subscriptions** -- subscribe to repository events (commits, branches, merges)
- **Agent task delegation** -- structured protocol for delegating work between agents
- **Content-addressed federation** -- peer-to-peer repository sync with want-list negotiation
- **4 transport protocols** — HTTPS, SSH, `lit://` (custom TCP), stdio pipe
- **Self-hosted server** — `ironvcs server serve` adds named accounts, four roles, expiring sessions, account lockout, TLS, a pre-authentication system use notification, and an HMAC-chained audit record for every authorization decision. Mapped requirement-by-requirement against NIST SP 800-171r3, gaps included, in [`docs/NIST_800-171.md`](docs/NIST_800-171.md)
- **Confined execution** — run a command against a copy of the working tree, through [`hv2-sandbox`](https://crates.io/crates/hv2-sandbox): namespaces, `pivot_root`, cgroup v2 and `no_new_privs` on Linux; job-object memory, process and CPU caps on Windows. Every run reports which controls the host actually enforced and, for the rest, why not — `--strict` refuses instead of under-confining. See [Sandbox](#sandbox)
- **Intent → Commit → Converge** — agentic workflow replacing branch/PR with scoped intents, commit attachment, and trust-gated convergence
- **Universal content types** — over 100 built-in types making IronVCS a one-stop VCS for modern engineering: CAD & 3D modeling (STEP, IGES, STL, 3MF, DWG/DXF, SolidWorks, CATIA, Inventor, Fusion 360, Creo, Siemens NX, Solid Edge, Rhino, Parasolid, ACIS, JT, OBJ, FBX, glTF/GLB, USD, COLLADA, PLY, Blender, Alembic), EDA (KiCad, Gerber, Excellon, Altium, EAGLE, OrCAD, Verilog/SystemVerilog, VHDL, GDSII, OASIS, IPC-2581, Touchstone, LEF/DEF, SPICE), CAM (G-code, STEP-NC, APT, Mastercam), simulation/FEA/CFD (Nastran, Abaqus, ANSYS, LS-DYNA, OpenFOAM, COMSOL, Gmsh, VTK, CGNS, Exodus, Modelica, Simulink, FMU), AI/ML models (ONNX, SafeTensors, PyTorch, TensorFlow, Keras, GGUF/GGML, TensorRT, Core ML, TFLite, NumPy, checkpoints), plus manuscripts, databases, scientific data, media, geospatial, legal, and financial formats — each with domain-appropriate diff, merge, and storage strategies
- **Datacenter deployment** — cluster node management, consistent-hash sharding, configurable replication (sync/async/semi-sync), health monitoring, Prometheus-style metrics, connection pooling, and chunked large-object transfer
- **Generic agent profiles** — 10 built-in profiles (SWE, CAD designer, EDA engineer, writer, DBA, reviewer, CI bot, security auditor, data scientist, orchestrator) with capabilities, trust levels, content type affinity, resource limits, and path-based access control
- **Swarm coordination** — multi-agent registration, file leasing, and conflict-free concurrent access
- **Post-quantum signatures** — ML-DSA-87 (NIST FIPS 204, Security Level 5)
- **Cryptographic self-tests** — AES-256-GCM, PBKDF2-HMAC-SHA512, automatic Known Answer Tests at startup
- **Airgap mode** — complete network isolation for classified environments (USB, file shares only)
- **Atomic transactions** — begin/commit/rollback multi-operation sequences
- **Large File Storage** — LFS tracking and migration for binary assets
- **Git interop** — bidirectional import/export with existing Git repositories
- **Command ontology** — machine-readable type graph for agent discovery and SDK generation
- **JSON Schema** — auto-generated draft 2020-12 schemas for all command inputs/outputs
- **Per-IP rate limiting** — sliding window throttle (100 req/60s) on all server endpoints
- **Tamper-evident audit logs** — HMAC-SHA512 signed, append-only operation logs

## Installation

Building the CLI or desktop client requires Rust 1.98.1 or newer. The HTTP
server's rustls dependency also builds AWS-LC. Install CMake and a native
toolchain for your target.

```bash
cargo build --release
cargo install --path .
```

Pre-built binaries for Linux, macOS, and Windows are available on the [Releases](https://github.com/nervosys/IronVCS/releases) page.

## Quick Start

### For Agents (JSON output — default)

```bash
# Initialize
ironvcs init
# → {"status":"ok","command":"init","path":"/path/to/repo"}

# Stage and commit
ironvcs add src/
ironvcs commit -m "implement feature X"
# → {"status":"ok","command":"commit","hash":"abc123...","short_hash":"abc123d","tree":"def456...","parent":"...","author":"...","message":"implement feature X","timestamp":1719000000}

# Check status
ironvcs status
# → {"status":"ok","command":"status","branch":"main","head":"...","staged":[],"modified":[],"untracked":[],"clean":true}

# Batch operations via JSONL stdin
echo '{"command":"add","args":{"files":["src/a.rs"]}}
{"command":"commit","args":{"message":"fix bug"}}' | ironvcs batch
```

### For Humans

```bash
# Use --human or -H for familiar output
ironvcs status --human
ironvcs log --human
ironvcs diff --human

# Or set globally
export IRONVCS_OUTPUT=human
```

## Commands (65+)

### Version Control

```bash
ironvcs init [--bare] [--encrypt] [path] # Initialize repository
ironvcs add <files...>                 # Stage files
ironvcs commit -m <message> [--intent <id>]  # Record changes (optionally attach to intent)
ironvcs status                         # Show working tree status
ironvcs log [--count N]                # Show commit history
ironvcs diff [--word-diff] [--stat]    # Show changes (structured hunks)
ironvcs show <object>                  # Inspect any object
ironvcs branch [name] [--delete]       # Manage branches
ironvcs checkout <target> [-b]         # Switch branches
ironvcs merge <branch>                 # Merge branches (3-way)
ironvcs resolve <file> --strategy=X    # Programmatic conflict resolution
ironvcs tag <name> [--sign]            # Create tags (with optional PQ signatures)
ironvcs stash [push|pop|apply|list|drop] # Stash work-in-progress
ironvcs reset [--soft|--hard] <target>  # Move HEAD (mixed is the default, no flag)
ironvcs revert <commit>                # Create inverse commit
ironvcs cherry-pick <commit>           # Apply specific commits
ironvcs rebase <base>                  # Replay commits
ironvcs blame <file>                   # Line-by-line authorship
ironvcs bisect <start|good|bad|reset>  # Binary search for bug-introducing commit
ironvcs reflog                         # Reference update history
```

**`merge`, `converge` and `rebase` all require a merge base.** If the two
histories have no commit in common — one was fetched or imported from an
unrelated repository — or if a commit in the ancestry is present but cannot be
read back, all three refuse and write nothing. There is no `--allow-unrelated`
equivalent, deliberately: a 3-way merge with no base cannot tell a file one
side *deleted* from a file the other side *added*, so it would put every
deletion back and report no conflict. `verify` reports which objects are
unreadable.

### Remote Operations

```bash
ironvcs remote add <name> <url>        # Add remote
ironvcs push <remote> <branch>         # Push to remote (--force available)
ironvcs pull <remote> <branch>         # Fetch and merge
ironvcs clone <url> [directory]        # Clone repository
ironvcs fetch <remote> [branch]        # Download without merging
```

Supported transports: HTTPS, SSH, `lit://` (custom TCP), `file://`, USB/removable media, network shares.

### Agentic Commands

```bash
ironvcs batch                          # Execute JSONL operations from stdin
ironvcs serve --port 3000              # Launch HTTP REST API server
ironvcs serve --stdio                  # Launch stdio JSON pipe server
ironvcs serve --daemon                 # Launch lit:// TCP daemon
ironvcs mcp-serve --stdio              # Launch MCP tool server (stdio)
ironvcs mcp-serve --port 8385          # Launch MCP tool server (HTTP)
ironvcs tx <begin|commit|rollback>     # Atomic transaction mode
ironvcs snapshot -m <msg>              # Add-all + commit in one step
ironvcs search <query>                 # Full-text search across history
ironvcs watch                          # Emit filesystem change events as JSON
ironvcs ontology                       # Output command ontology for agent discovery
ironvcs schema [--command <id>]        # JSON Schema (draft 2020-12) from ontology
```

### Swarm Coordination

```bash
ironvcs swarm register <agent-id>      # Register an agent in the swarm
ironvcs swarm list                     # List registered agents
ironvcs swarm lease-acquire --agent <id> --path <file> --duration 300
                                   # Acquire exclusive file lease (seconds)
ironvcs swarm lease-release --agent <id> --path <file>
                                   # Release a file lease
ironvcs swarm lease-list               # List all active leases
```

### Sandbox

Run a command against a copy of the working tree, with the environment scrubbed:

```bash
ironvcs sandbox init [name]                    # Create sandbox from working tree
ironvcs sandbox run <name> -- <cmd>            # Run, confined as far as the host allows
ironvcs sandbox run <name> --strict -- <cmd>   # Refuse rather than under-confine
ironvcs sandbox run <name> --allow-network -- <cmd>
ironvcs sandbox list                           # List all sandboxes
ironvcs sandbox destroy <name>                 # Remove a sandbox
```

> **How much this confines depends on your host, and it tells you which.**
>
> Earlier versions claimed process isolation with filesystem and network fences
> and provided none — a working directory and an environment scrub, no
> kernel-enforced restriction of any kind. It now runs through
> [`hv2-sandbox`](https://crates.io/crates/hv2-sandbox), which enforces what the
> host can and **reports the rest rather than implying it**.
>
> Every run prints `controls_enforced` and `controls_unenforced`, the latter with
> the reason for each gap. Pass `--strict` to refuse the run instead of
> proceeding with less.

On Windows the backend is a job object, so a run reports something like:

```json
"controls_enforced": ["memory-limit","process-count-limit","cpu-time-limit","wall-clock-deadline"],
"controls_unenforced": [
  "network-isolation: a job object does not isolate the network; use the microVM sandbox",
  "process-isolation: a job object bounds a process set but does not hide the rest of the process table",
  "no-new-privileges: Windows has no no-new-privileges bit; a restricted token would be a different mechanism with different semantics"
]
```

Linux *can* do the most — namespaces, `pivot_root`, cgroup v2, `no_new_privs` —
but do not assume it does. Measured on GitHub's `ubuntu-latest` by the crate's
own CI, an unprivileged user gets **1 of 4** containment controls: AppArmor's
`kernel.apparmor_restrict_unprivileged_userns=1` (the default on recent Ubuntu)
blocks the user-namespace id-map write, and when the namespaces go, network,
process *and* filesystem isolation go with them. No writable cgroup hierarchy
costs the memory and process-count caps on top.

Granting it back, where you control the host, takes two things: the sysctl above
set to `0` (or an AppArmor profile permitting user namespaces for the calling
program), and a cgroup delegated to your user — for instance running under
`systemd-run --user --scope -p Delegate=yes ...`, or from a service with
`Delegate=yes`. macOS gets `RLIMIT_*` only.

You should not need this README to find that out. Each entry in
`controls_unenforced` carries the reason from the host itself, naming the
mechanism that refused and the way round it, so the run that fell short tells
you how to fix it.

**This is the reason the report exists.** Even a platform-level rule of thumb —
"Linux is the strong one" — is wrong often enough to be dangerous. The only
trustworthy statement about a given run is `controls_enforced` from that run, on
that host, as that user.

**Filesystem isolation is not requested**, on any platform. Confining the
filesystem means giving the backend a root to pivot into plus the host paths to
mount read-only, and a sandbox directory is a copy of your working tree, not a
root filesystem — a workload pivoted into it would find none of its own tools.
Choosing that mount set is a design decision, not a default.

So: genuine confinement on Linux, resource limits on Windows, and in both cases
an honest statement of which. Do not infer more than `controls_enforced` says.

Environment hygiene, applied on every platform regardless:

| Measure     | Effect                                                    |
| ----------- | --------------------------------------------------------- |
| Working dir | Working tree copied to `.ironvcs/sandboxes/<name>/`, cwd set there |
| Environment | `env_clear()`, then a small allow-list is set             |
| Home / Temp | HOME, USERPROFILE, TEMP, TMP redirected into the sandbox  |
| PATH        | Restricted to system directories                          |
| Git config  | `GIT_CONFIG_NOSYSTEM=1`, so system config is not read     |
| Credentials | Not inherited — no cloud tokens, SSH agent, or API keys in the environment |

Note that `IRONVCS_AIRGAPPED=1` above is honoured by IronVCS and by nothing else — it is
not a network fence. Network denial, where it is enforced at all, comes from the
sandbox backend and appears in `controls_enforced`.

### Identity & Trust

```bash
ironvcs did generate [--method ml-dsa-87]          # Generate DID identity
ironvcs did show                                   # Show current identity
ironvcs did resolve <did>                          # Resolve a DID to its document
ironvcs ucan issue <audience> --resource <r> --action <a>  # Issue UCAN token
ironvcs ucan list [audience]                       # List UCAN tokens
ironvcs ucan revoke <cid>                          # Revoke a UCAN token
ironvcs trust show <did>                           # Show agent trust score
ironvcs trust list                                 # List all tracked agents
ironvcs trust history <did>                        # Show trust event history
```

### Issues & Pull Requests

```bash
ironvcs issue create <title> [--body <b>] [--label <l>]    # Create issue
ironvcs issue list [--state open|closed|all]                # List issues
ironvcs issue show <id>                                     # Show issue
ironvcs issue close <id>                                    # Close issue
ironvcs issue comment <id> <body>                           # Comment on issue
ironvcs pr create <title> --head <branch> [--base main]     # Create PR
ironvcs pr list [--state open|merged|closed|all]             # List PRs
ironvcs pr show <id>                                         # Show PR
ironvcs pr merge <id>                                        # Merge PR
ironvcs pr close <id>                                        # Close PR
ironvcs pr comment <id> <body>                               # Comment on PR
```

### Intent → Commit → Converge

Declare scoped intents, attach commits, and converge work — replacing the branch → PR → merge ceremony:

```bash
ironvcs intent create <title> --agent <id> --scope <paths...>  # Declare a scoped unit of work
ironvcs intent list [--status active] [--agent <id>]           # List intents
ironvcs intent show <intent-id>                                # Show intent details
ironvcs intent close <intent-id>                               # Abandon an intent
ironvcs commit -m <msg> --intent <intent-id>                   # Attach commit to intent
ironvcs converge <intent-id> [--strategy auto|squash|rebase|accumulate]
                                                           # Merge intent into mainline
ironvcs converge <intent-id> --dry-run                         # Preview convergence
ironvcs converge <intent-id> --verify                          # Verify commit objects first
```

Intents auto-acquire swarm leases for their scope, detect scope conflicts with other active intents, and support hierarchical decomposition (parent/child intents). The `accumulate` strategy waits for all child intents to converge before merging the parent.

### Versioning AI models

IronVCS automatically stores GGUF, SafeTensors, PyTorch checkpoints and exports
(.pt2), ONNX models and external weights (.onnx.data), ONNX Runtime (.ort),
ExecuTorch (.pte and .ptd), LiteRT (.litertlm) and other registered ML files using
content-defined chunking (FastCDC: 64 KiB min, 256 KiB target, 512 KiB max).
Legacy v4.1.x fixed-512 KiB model manifests remain fully readable and verifiable.
Sharded weights are tracked file by file. Commit the JSON index alongside them so
a checkout restores a consistent set.

    ironvcs content-type detect model.gguf
    ironvcs content-type detect model.safetensors
    ironvcs add model.gguf
    ironvcs diff --staged
    ironvcs commit -m "Track quantized model"
    ironvcs verify

FastCDC preserves chunk reuse across insertions and shifts while keeping every
chunk within the 512 KiB HTTP transfer bound and applying normal repository
encryption. For GGUF (v2/v3) and SafeTensors files, bounded header inspection
extracts architecture, quantization/dtype, key-value metadata, parameter counts,
and tensor directories without loading or executing model weights. `ironvcs diff`
reports sizes, SHA-512 digests, reused/added/removed chunks, changed metadata
keys, and added/removed/modified tensors (dtype, shape, size, offset). Malformed
or unsupported headers fall back gracefully to chunk-only diffing. Resolve
divergent model edits by choosing a complete file.

Upgrade clients and servers to 4.2.0 or later before adding FastCDC models
(4.1.1+ for legacy fixed-chunk models). Earlier blobs remain readable. Older
clients cannot read new manifests or chunks. Checkout needs temporary space for
the reconstructed files. Git export writes ordinary blobs. For very large
transfers prefer a local file remote because HTTP request size and rate limits
also apply to model transfers.

### CAD Assembly Review & Visual Surface Diffing

Validate committed CAD bundles (`review.json` v1 + glTF 2.0 `model.glb`), detect solid bound/bore/triangle-mesh/interface/parameter changes, render pure-Rust 2× supersampled orthographic surface-diff PNGs (coral former, teal revised, gray matched at `0.001 mm` display threshold with cylinder-wall topology verification, assembly context x-ray, and auto close-up), and post safe review comments on local IronVCS PRs or GitHub Actions CI:

```bash
ironvcs cad validate cad/assembly                              # Reconcile review.json, GLB (<=0.33 mm), and exchanges (<=0.05 mm)
ironvcs cad compare before/cad after/cad --out review-out      # Compare two bundle directories and render PNGs + manifest
ironvcs cad review cad/assembly --base main --head HEAD        # Compare two committed IronVCS revisions directly
ironvcs cad review cad/assembly --pr 1 --out review-out        # Post or update the CAD review comment on local PR #1
ironvcs cad comment review-out/manifest.json --title Assembly  # Rebuild safe Markdown strictly from manifest.json
```

See [CAD_REVIEW.md](docs/CAD_REVIEW.md) and the two-workflow CI templates in `templates/cad-review.yml` and `templates/cad-comment.yml`.

### Content Type Registry

Register, detect, and manage content types for domain-specific versioning. Over 100 built-in types make IronVCS a one-stop VCS for modern engineering — covering CAD, 3D modeling, EDA, CAM, simulation (FEA/CFD), AI/ML models, manuscripts, databases, scientific data, media, geospatial, and more — each with appropriate diff, merge, and storage strategies:

```bash
ironvcs content-type list                            # List all registered content types
ironvcs content-type list --domain cad               # Filter by domain
ironvcs content-type show cad/step                   # Show STEP CAD type details
ironvcs content-type show db/sqlite                  # Show SQLite database type
ironvcs content-type detect model.step circuit.kicad_pcb  # Auto-detect file types
ironvcs content-type register custom/my-format \     # Register custom type
    --name "My Format" --domain scientific \
    --extensions h5x,hdf --diff-strategy structural \
    --merge-strategy schema-aware --storage-tier chunked
```

Built-in domains: **software**, **cad** (STEP, IGES, STL, 3MF, DWG/DXF, SolidWorks, CATIA, Inventor, Fusion 360, Creo, Siemens NX, Solid Edge, Rhino, Parasolid, ACIS, JT, OBJ, FBX, glTF/GLB, USD, COLLADA, PLY, Blender, Alembic, 3DS), **eda** (KiCad PCB/schematic, Gerber, Excellon, Altium, EAGLE, OrCAD, Verilog/SystemVerilog, VHDL, GDSII, OASIS, IPC-2581, Touchstone, LEF/DEF, SPEF, SPICE), **cam** (G-code, STEP-NC, APT, Mastercam), **simulation** (Nastran, Abaqus, ANSYS, LS-DYNA, OpenFOAM, COMSOL, Gmsh, VTK, CGNS, Exodus, Modelica, Simulink, FMU), **ml-model** (ONNX, SafeTensors, PyTorch, TensorFlow, Keras, GGUF/GGML, TensorRT, Core ML, TFLite, NumPy, pickle, checkpoints, joblib), **manuscript** (LaTeX, DOCX, Typst, AsciiDoc), **database** (SQLite, CSV, Parquet, SQL migrations), **scientific** (HDF5, FITS, Jupyter), **media** (image, video, audio), **geospatial** (GeoJSON, Shapefile), **legal** (PDF), **financial** (Excel), **config** (Terraform, Kubernetes).

Each content type specifies:
- **Diff strategy** — text, binary, structural, semantic, or opaque
- **Merge strategy** — 3-way text, manual-resolve, schema-aware, component-level, append-only, or last-writer-wins
- **Storage tier** — standard, LFS, chunked, or external
- **Metadata schema** — JSON Schema fragment for domain-specific fields (triangle count, PCB layers, table schemas, etc.)

### Datacenter Deployment

Cluster management, sharding, replication, health monitoring, and Prometheus-style metrics for production datacenter deployments:

```bash
ironvcs datacenter status                             # Show cluster overview
ironvcs datacenter register-node node-1 \             # Register a cluster node
    --name "us-east-primary" --endpoint 10.0.1.1:9418 \
    --region us-east-1 --role primary
ironvcs datacenter configure \                        # Configure cluster settings
    --replication-factor 3 --shard-strategy consistent-hash \
    --replication-mode semi-sync --write-concern 2 \
    --metrics-enabled true --metrics-port 9090
ironvcs datacenter health                             # Run health checks on all nodes
ironvcs datacenter metrics                            # Collect Prometheus-style metrics
ironvcs datacenter remove-node node-1                 # Drain and remove a node
```

**Features:**
- **Consistent-hash sharding** — distribute objects across nodes with virtual shard rings
- **Configurable replication** — synchronous, asynchronous, or semi-sync with tunable write concern
- **Node roles** — primary, replica, relay (edge cache), observer (monitoring only)
- **Health monitoring** — heartbeat-based liveness detection with configurable timeout
- **Prometheus-format metrics** — `ironvcs_objects_total`, `ironvcs_objects_size_bytes`, `ironvcs_refs_total`, `ironvcs_cluster_nodes_total`, `ironvcs_cluster_nodes_healthy`. Emitted by the one-shot `datacenter metrics` command; there is no scrape endpoint, and `metrics-port` is stored but never listened on. The `lit_`-prefixed names this list gave until 3.0.0 never existed.
- **Connection pooling** — configurable per-node connection pool size
- **Chunked transfer** — large objects split into configurable chunks for inter-node transfer
- **Domain-affinity sharding** — keep a content domain's objects co-located for locality

### Agent Profiles

Domain-specific agent profiles with capabilities, trust levels, content type affinity, and resource limits — enabling arbitrary agents beyond software engineering:

```bash
ironvcs agent-profile list                            # List all profiles
ironvcs agent-profile list --domain cad               # Filter by domain
ironvcs agent-profile show cad-designer               # Show CAD designer profile
ironvcs agent-profile capabilities                    # List all capabilities across domains
ironvcs agent-profile capabilities --domain eda       # EDA-specific capabilities
ironvcs agent-profile register my-bot \               # Register custom profile
    --name "My Custom Agent" --domain devops \
    --capabilities read,write,deploy,test \
    --trust-level elevated \
    --content-types config/terraform,config/kubernetes \
    --allowed-paths 'infra/**,deploy/**'
ironvcs agent-profile remove my-bot                   # Remove custom profile
```

**Built-in profiles (10):**
| Profile            | Domain      | Capabilities                                                | Trust    | Content Types                |
| ------------------ | ----------- | ----------------------------------------------------------- | -------- | ---------------------------- |
| `swe-default`      | Software    | read, write, branch, merge, test, diff, intent, converge    | standard | All source code              |
| `cad-designer`     | CAD         | read, write, branch, lfs, diff, intent, structural-analysis | standard | STEP, STL, IGES, 3MF         |
| `eda-engineer`     | EDA         | read, write, branch, diff, intent, structural-analysis      | standard | KiCad, Gerber, SPICE         |
| `tech-writer`      | Writer      | read, write, branch, diff, intent, content-metadata         | standard | LaTeX, DOCX, Typst, AsciiDoc |
| `dba`              | DBA         | read, write, branch, diff, intent, schema-management        | elevated | SQLite, CSV, Parquet, SQL    |
| `reviewer`         | Reviewer    | read, review, diff, converge                                | elevated | All (read-only)              |
| `ci-bot`           | CI          | read, test, deploy, security-scan, diff                     | elevated | All                          |
| `security-auditor` | Security    | read, review, security-scan, diff                           | elevated | All (read-only)              |
| `data-scientist`   | DataScience | read, write, branch, lfs, intent, schema-management         | standard | HDF5, Jupyter, Parquet, CSV  |
| `orchestrator`     | General     | read, orchestrate, intent, converge, review                 | admin    | All                          |

Each profile enforces:
- **Capabilities** — what operations the agent can perform
- **Content type affinity** — which file types the agent is designed for
- **Path-based access control** — allowed/denied glob patterns
- **Resource limits** — max file size, storage quota, files per commit, concurrent leases, rate limits
- **Trust level** — untrusted → limited → standard → elevated → admin

### Events & Delegation

```bash
ironvcs subscribe add <event-types...> [--branch <b>]  # Subscribe to events
ironvcs subscribe list                                  # List subscriptions
ironvcs subscribe remove <id>                           # Remove subscription
ironvcs subscribe events [--event-type <t>] [--limit N] # Read recent events
ironvcs delegate create <to> <title> [--priority high]  # Delegate task to agent
ironvcs delegate accept <task-id>                        # Accept delegated task
ironvcs delegate complete <task-id> <result>              # Complete task
ironvcs delegate list [--agent <did>] [--status <s>]      # List tasks
ironvcs delegate show <task-id>                            # Show task details
```

### Federation

```bash
ironvcs peer add <did> --endpoint <url> --public-key <hex>  # Add peer
ironvcs peer remove <did>                                    # Remove peer
ironvcs peer list                                            # List all peers
ironvcs peer show <did>                                      # Show peer details
ironvcs peer sync <did>                                      # Sync with peer
```

### Large File Storage

```bash
ironvcs lfs track <patterns...>        # Track file patterns (e.g., "*.bin")
ironvcs lfs migrate [--threshold N]    # Migrate existing large files to LFS
```

### Maintenance & Migration

```bash
ironvcs verify                         # Full repository integrity check
ironvcs gc [--repack]                  # Garbage collection — incremental pack & retire old packs
ironvcs import-git <source>            # Import from Git repository
ironvcs export-git <destination>       # Export to Git format
ironvcs rotate-key [--new-passphrase-file <path>] # Rotate encryption passphrase
ironvcs config [get|set|show]          # Manage configuration settings
```

## Structured Errors

All commands return typed `LitError` values with machine-actionable codes, not freeform strings:

```json
{
  "status": "error",
  "command": "commit",
  "error": {
    "code": "REPO_NOT_FOUND",
    "message": "Not in an IronVCS repository",
    "suggestions": [
      "This directory, and no parent of it, holds a .ironvcs or .lit metadata directory",
      "Run `ironvcs init` to create a repository here",
      "Or change to a directory inside an existing repository -- the search walks upwards from the working directory",
      "A repository created by IronVCS 2.x or Lit uses .lit and is still read, so an old repository is not the cause"
    ]
  }
}
```

Error codes: `REPO_NOT_FOUND`, `REPO_CORRUPT`, `REF_NOT_FOUND`, `REF_CONFLICT`, `MERGE_CONFLICT`, `INDEX_LOCKED`, `AUTH_FAILED`, `TRANSPORT_DENIED`, `CRYPTO_ERROR`, `OBJECT_NOT_FOUND`, `INVALID_INPUT`, `NOT_IMPLEMENTED`, `IO_ERROR`, `CONFIG_ERROR`, `GENERAL_ERROR`.

## Warnings

A command that did part of what it was asked, and could not do the rest,
returns `status: "ok"` with a `warnings` array. Nothing is printed to stderr:
the callers of this tool read the response, so that is where a condition they
need to act on goes.

```bash
# `reset --hard` reads the index to learn which files were tracked, so it can
# remove the ones the target commit lacks. An unreadable index degrades --
# HEAD still moves, those files are left on disk -- and it says so.
ironvcs reset <commit> --hard
# → {"status":"ok","command":"reset","warnings":["The index could not be read,
#    so this reset cannot tell which files were tracked and did not remove
#    files missing from the target commit; they are left on disk: ..."],
#    "message":"HEAD is now at 0955d114e2ef4ca4 first","mode":"hard", ...}
```

The key is **absent when there is nothing to report**, which is the common
case, so a response from a command that went entirely to plan is unchanged.
Treat its presence as the signal; do not test for an empty array.

Every command can carry one. The commands that produce them today are
`merge`, `rebase`, `resolve`, `revert`, `cherry-pick`, `stash`, `checkout`,
`reset`, `commit`, `import-git`, `export-git` and `converge`. Under `--human`
each warning is printed on its own line prefixed `warning:`.

## Ontology & JSON Schema

IronVCS ships a built-in ontology — a typed knowledge graph of every command, type, relationship, and classification in the system. Agents use this for self-discovery, SDK generation, and input validation.

```bash
# Machine-readable ontology (JSON)
ironvcs ontology

# Full JSON Schema (draft 2020-12) — all types and command interfaces
ironvcs schema

# Single command schema
ironvcs schema --command commit
# → {"$schema": "https://json-schema.org/draft/2020-12/schema",
#    "input": {"properties": {"message": {"type": "string"}, ...}}}
```

The schema is auto-generated from the ontology — types map to `$defs`, commands map to input/output schemas with metadata (idempotent, safe, side_effects, preconditions). See [ONTOLOGY.md](docs/ONTOLOGY.md) for the complete human-readable reference.

## API Server

Four server modes for different integration patterns:

```bash
# HTTP REST API — for agent swarms and CI/CD
ironvcs serve --port 3000 --token $IRONVCS_TOKEN

# stdio JSON pipe — for direct process integration
ironvcs serve --stdio

# lit:// TCP daemon — for custom protocol clients
ironvcs serve --daemon --port 9418
```

```bash
# Example: agent commits via REST
curl -X POST http://localhost:3000/api/v1/commit \
  -H "Authorization: Bearer $IRONVCS_TOKEN" \
  -d '{"message":"implement feature X","author":"agent-7","sign":true}'
```

All server endpoints enforce per-IP rate limiting (100 requests per 60-second sliding window). Body size is capped at 1 MB.

## MCP Server

IronVCS exposes itself as an MCP (Model Context Protocol) tool server, enabling LLM agents to interact with repositories directly through tool calls:

```bash
ironvcs mcp-serve --stdio      # For stdio-based MCP clients (VS Code, Claude Desktop)
ironvcs mcp-serve --port 8385  # For HTTP-based MCP clients
```

**Tools (30):** `lit_status`, `lit_diff`, `lit_log`, `lit_show`, `lit_blame`, `lit_reflog`, `lit_add`, `lit_commit`, `lit_snapshot`, `lit_branch`, `lit_checkout`, `lit_merge`, `lit_resolve`, `lit_rebase`, `lit_cherry_pick`, `lit_revert`, `lit_reset`, `lit_stash`, `lit_tag`, `lit_push`, `lit_pull`, `lit_fetch`, `lit_clone`, `lit_search`, `lit_verify`, `lit_gc`, `lit_init`, `lit_config`, `lit_ontology`, `lit_schema`.

**Resources:** `lit://status`, `lit://branches`, `lit://log`, `lit://ontology`, `lit://schema`.

## Configuration

`config show` lists every key with its current value, `config get <key>` reads
one, and `config set <key> <value>` writes one. `set` edits a single key in
place, leaving the rest of the file and its comments untouched, and reports
the file it wrote. Add `--global` to write the user-global file instead of
this repository's.

An unrecognised key is an **error**, not a line that does nothing, so a
misspelling is reported rather than silently ignored. That makes the list
below exhaustive for these two files; a key not in it will be refused.

```toml
# <metadata dir>/config.toml (repo-local), or ~/.ironvcsconfig.toml (global).
# `.lit/config.toml` and `~/.litconfig.toml` are still read.
#
# Every section and key is optional. A file that sets one key layers over the
# defaults for everything else, and is not required to mention them.

[core]
default_branch = "main"
default_output = "json"        # json | human | msgpack | json-pretty

[agent]
auto_sign = false              # accepted and NOT implemented: commits are
                               # not signed. Only `tag --sign` signs, with
                               # ML-DSA-87. Setting it warns on every command.
default_metadata = { team = "infra" }   # attached to each commit; omit for none

[merge]
default_strategy = "recursive" # recursive | ours | theirs
# auto_resolve is accepted, does nothing, and warns: a recursive merge
# already attempts three-way resolution before reporting a conflict.

[security]
encryption = "aes-256-gcm"
fips_mode = true

[performance]
parallel_io = true
threads = 0                    # 0 means one per available core
auto_pack_threshold = 1000
lfs_threshold = 10485760       # 10 MiB

[lfs]
enabled = false
track_patterns = ["*.psd", "*.bin"]
```

The airgap and network settings live in their own files and are read and
written through the same command:

```toml
# ~/.ironvcs/airgap.toml and ~/.ironvcsconfig

[airgap]
enabled = false                # block all network protocols
strict_mode = false            # USB-only (no network shares)
```

`config set` writes `airgap.enabled` and `airgap.strict_mode`. The remaining
airgap and network keys -- the transport, host and network allowlists and the
audit-log paths -- are readable with `config get` but must be edited in the
files directly; `set` refuses them by name rather than pretending.

Configuration priority: CLI flags > environment variables (`IRONVCS_*`; the older `LIT_*` names are still read) > repo-local > user global > system > defaults.

Two caveats worth knowing before relying on any of this:

- **`security.audit_log` was removed.** It duplicated
  `security.network_audit_log`, which is the one that is wired. The old
  spelling is still accepted, ignored, and warned about, so an existing file
  keeps working.
- **Some of these settings are still read by no command.** Rather than say
  so in general, here is exactly which:

  | Setting | Status |
  | --- | --- |
  | `merge.default_strategy` | **Live.** `merge` obeys it; `--strategy` wins. |
  | `performance.lfs_threshold` | **Live.** `lfs migrate` obeys it; `--threshold` wins. |
  | `security.fips_mode`, `security.encryption` | **Live** via the crypto layer. |
  | `core.default_output` | **Live** via `IRONVCS_OUTPUT` and the formatter. |
  | `core.default_branch` | Stored; `init` does not consult it yet. |
  | `agent.auto_sign` | Not implemented, and warns on every command. |
  | `agent.default_metadata` | **Live.** Stamped on each new commit; an explicit `snapshot --metadata` wins. |
  | `merge.auto_resolve` | **Deprecated, no effect, warns.** Three-way resolution is already unconditional. |
  | `performance.parallel_io`, `performance.threads` | No parallel I/O exists to switch on. |
  | `performance.auto_pack_threshold` | No automatic packing exists to trigger. |
  | `lfs.enabled` | Nothing to gate: there is no automatic LFS path. |
  | `lfs.track_patterns` | Not read; `.ironvcsattributes` is what `lfs track` writes (`.litattributes` where a repository already has that name). |

  The last four are not pending plumbing. Connecting them means building the
  feature they would configure, so they are listed here rather than shipped
  as flags that appear to do something.

## Cryptographic Security

| Layer          | Algorithm                                     | Standard        |
| -------------- | --------------------------------------------- | --------------- |
| **Hashing**    | SHA-512 (128 hex characters)                  | NIST FIPS 180-4   |
| **Signatures** | ML-DSA-87 (Dilithium5), Security Level 5      | NIST FIPS 204   |
| **Encryption** | AES-256-GCM                                   | NIST FIPS 197   |
| **KDF**        | PBKDF2-HMAC-SHA512, 600,000 iterations        | NIST SP 800-132 |
| **Audit logs** | HMAC-SHA512, tamper-evident                   | NIST FIPS 198-1 |
| **Compliance** | Startup self-tests, no module validation | NIST FIPS 140-3 |
| **RBG**        | HMAC_DRBG, OS-seeded, self-reseeding          | NIST SP 800-90A |
| **PQ safety**  | Resistant to Shor's and Grover's algorithms   | —               |

**CNSA 2.0 defaults** apply to new object hashes, the signature primitive
and the cipher used when encryption is enabled. Upgrade clients, servers
and running passphrase agents together before writing new objects or rotating
keys. Older clients may lose references when copying SHA-512 objects. Existing
192-character IDs remain readable. Native repository HTTPS requires TLS 1.3
with hybrid P-384 and ML-KEM-1024 key exchange, AES-256-GCM and ECDSA P-384
certificates. Clients do not fall back to classical key exchange.
See [cryptography and compatibility](docs/CRYPTOGRAPHY.md).

[IronCrypto](https://github.com/nervosys/IronCrypto) supplies the core primitives
and the rustls provider for native repository HTTPS. Git interoperability
still uses SHA-1. Legacy IDs and lease naming still use BLAKE3.

**Certification limits.** IronCrypto has no CMVP certificate. TLS authentication
uses ECDSA P-384, and SSH, external proxies and plaintext connections remain
outside this profile. See [self-hosting](docs/SELF_HOSTING.md) for certificate
requirements and trust configuration.

FIPS Known Answer Tests (SHA-256, SHA-512, SHA3-512, HMAC-SHA-256, HMAC-SHA-512, RNG health) execute automatically on every startup when `fips_mode = true`.

See [ENCRYPTION.md](docs/ENCRYPTION.md), [FIPS_140-3_COMPLIANCE.md](docs/FIPS_140-3_COMPLIANCE.md), and [CRYPTOGRAPHY.md](docs/CRYPTOGRAPHY.md) for details.

## Transport Protocols

IronVCS auto-detects the transport from the URL and dispatches to the appropriate backend:

| Protocol    | URL Format                         | Use Case                              |
| ----------- | ---------------------------------- | ------------------------------------- |
| **HTTPS**   | `https://host/repo`                | Public and private remotes over TLS   |
| **SSH**     | `ssh://host/repo` or `host:repo`   | Authenticated access over SSH tunnels |
| **lit://**  | `lit://host:9418/repo`             | Custom binary TCP for LAN deployments |
| **file://** | `file:///path/to/repo`             | Local filesystem URL                  |
| **Local**   | `/path/to/repo` or `C:\repos\proj` | Bare path — no protocol prefix needed |
| **UNC**     | `\\server\share\repo`              | Windows network shares (SMB/CIFS)     |
| **USB**     | `E:\repos\proj` or `/media/usb/..` | Removable media (auto-detected)       |
| **stdio**   | `ironvcs serve --stdio`                | JSON pipe for direct process control  |

## Operating Modes

IronVCS supports four operating modes that can be combined (e.g., sandbox + airgap):

### Standard Mode

Full distributed VCS with all network and local transports enabled. Push, pull,
fetch, and clone work over HTTPS, SSH, `lit://`, and local paths.

Every one of those transports speaks to an `ironvcs serve` instance or to an IronVCS
repository on a filesystem. **IronVCS does not speak Git's wire protocol**, so a
GitHub or GitLab URL is not a clone source — bring a Git repository in with
`ironvcs import-git` instead, and see `docs/SELF_HOSTING.md` for standing up the
server these URLs point at.

```bash
ironvcs clone https://lit.example.com/myrepo     # HTTPS to an `ironvcs serve`
ironvcs clone ssh://server/srv/repos/project     # SSH
ironvcs clone lit://192.168.1.10:9418/repo       # Custom TCP
ironvcs clone /opt/repos/project                 # Local path
```

### Local-Only Mode

Operate without any remote configuration — purely local version control. All commands that don't involve a remote work identically. Useful for solo development, offline work, or repositories that never need to synchronize.

```bash
ironvcs init myproject && cd myproject
ironvcs add . && ironvcs commit -m "initial commit"
ironvcs branch feature && ironvcs checkout feature
ironvcs log --human
```

Local-only repos can add remotes later via `ironvcs remote add` with any supported transport.

### Airgap Mode

Complete network isolation for classified and air-gapped environments. All TCP-based protocols (HTTPS, SSH, `lit://`, FTP) are blocked at the transport layer. Only physical and filesystem transports are allowed:

| Transport         | Airgap  | Airgap Strict |
| ----------------- | ------- | ------------- |
| Local filesystem  | Allowed | Allowed       |
| `file://` URL     | Allowed | Allowed       |
| USB / removable   | Allowed | Allowed       |
| Network shares    | Allowed | **Blocked**   |
| HTTPS / SSH / lit | Blocked | Blocked       |

```bash
ironvcs --airgapped clone file:///media/usb/repo.lit
ironvcs config set airgap.enabled true
ironvcs config set airgap.strict_mode true   # USB-only, no network shares
```

Removable media is auto-detected via `GetDriveTypeW` on Windows and mount-point heuristics (`/media/`, `/mnt/`, `/Volumes/`) on Linux/macOS.

See [AIRGAP.md](docs/AIRGAP.md) for complete documentation.

### Sandbox Mode

Run untrusted code in process-isolated environments with filesystem, environment, and network fences:

```bash
ironvcs sandbox init demo
ironvcs sandbox run demo -- python3 -m pytest tests/
ironvcs sandbox destroy demo
```

Every sandboxed process gets:

- **Cleared environment** — `env_clear()` strips all host variables
- **Redirected HOME/TEMP** — point into the sandbox directory
- **Restricted PATH** — system binaries only, no user-installed tools
- **Forced airgap** — `IRONVCS_AIRGAPPED=1` blocks all network protocols
- **No credentials** — no cloud tokens, SSH keys, or API keys present
- **Symlink protection** — symlinks are skipped during sandbox copy to prevent escape

Sandboxes combine with airgap mode automatically. See [EXAMPLES.md § Sandboxed Execution](docs/EXAMPLES.md) and the cross-platform demo scripts in `examples/`.

## Use Cases

- **AI agent swarms** — multiple agents collaborating via structured API with file leasing
- **Hardware design teams** — CAD and EDA engineers versioning PCB layouts, schematics, and 3D models with structural diff and component-level locking
- **Research & publishing** — scientists and authors versioning LaTeX manuscripts, Jupyter notebooks, HDF5 datasets, and FITS astronomical data
- **Database versioning** — schema-aware diffing and merging of SQLite databases, Parquet files, CSV datasets, and SQL migration scripts
- **Datacenter-scale deployments** — distributed clusters with sharding, replication, health checks, and Prometheus metrics
- **CI/CD pipelines** — machine-readable output eliminates fragile text parsing
- **MCP-enabled IDEs** — LLM agents operate on repos through tool calls (VS Code, Claude Desktop)
- **Sandboxed builds** — run untrusted code in isolated process environments
- **Air-gapped environments** — government, defense, critical infrastructure
- **Post-quantum security** — organizations preparing for quantum computing threats
- **Git migration** — import existing Git repos, export back when needed

## At-rest encryption

Objects, the index, HEAD, refs, oplog, transaction WAL, and packs can be
encrypted with AES-256-GCM. Enable it on a **new** repository immediately with
`ironvcs init --encrypt` (which writes `.ironvcs/encryption.toml` and encrypts
`HEAD` and `index` from creation), or by writing `.ironvcs/encryption.toml`
before staging anything:

```toml
enabled = true
key_file = "~/.ironvcs/encryption.key"
fips_mode = false
cache_timeout_secs = 900
```

The passphrase is read from `IRONVCS_PASSPHRASE`, `IRONVCS_PASSPHRASE_FILE`, or the
cache — never by prompting, since IronVCS is zero-prompt by design. The key file is
created on first use. Without a passphrase the repository stays locked and
commands fail rather than falling back to plaintext.

`gc` packs through the same cipher, so packing an encrypted repository does not
put its contents on disk in the clear.

To switch encryption on for a repository that already has commits, write the
config and then migrate its existing content:

```bash
ironvcs migrate-encryption
```

That encrypts the loose objects, the index, the refs, HEAD and the identity's
private key, and expands any pack into encrypted loose objects — `gc` will pack
them again. It is idempotent, so an interrupted run is finished by running it a
second time rather than leaving the repository half-converted. Without it,
commands fail with suggestions telling you to run it.

Three things worth knowing:

- **The identity's private key follows `enabled`.** With encryption on,
  `.ironvcs/identity/did.json` is AES-256-GCM like everything else, and `did`
  commands need the passphrase. With it off — the default — the file is plain
  JSON protected by owner-only permissions, and `did generate` says so in its
  `warnings` rather than leaving you to infer it. Either way the write fails
  closed: if encryption is on and the key cannot be used, no identity is
  written at all, because a signing key in the clear in a repository
  configured against it is worse than no identity.

- **Refs are held in one encrypted index.** An encrypted repository stores all
  refs in `.ironvcs/refs.enc` rather than a file per ref, because a ref name is a
  filename and a directory would leak every branch and tag name however well
  the contents were encrypted. The cost is granularity: refs are read-modify-
  written as a unit, so two processes updating different branches at the same
  moment can race where separate files could not. An unencrypted repository
  keeps the directory, and its concurrency.
- **One key derivation per command.** PBKDF2-HMAC-SHA512 runs 600,000 iterations.
  With IronCrypto 0.11.0 a derivation took about 0.3 seconds on our Windows
  test machine in release mode. A command opens several stores, so the derived
  key stays in memory for the life of the process. The cache never
  touches disk, holds only successful derivations — a wrong passphrase still
  meets the rate limiter — and is keyed by passphrase as well as key file, so
  rotating within a process cannot hand back a stale key.

## Testing

`cargo test` runs 856 tests across unit, integration, and performance suites:

```shell
cargo test                                                       # everything
cargo test --lib -- --test-threads=1                             # 380 active unit tests (1 ignored)
cargo test --test command_tests -- --test-threads=1              # 399 command tests
cargo test --test feature_integration_test                       # 38 integration tests
cargo test --test performance_benchmarks --release               # 9 benchmarks
cargo test --test adversarial_test -- --test-threads=1           # 6 security tests
cargo test --test concurrency_test -- --test-threads=1           # 9 concurrency tests
cargo test --test network_integration_test -- --test-threads=1   # 14 network tests
```

These counts are measured from the per-target output of one `cargo test` run,
and one doc-test makes up the difference. They have twice been wrong by a wide
margin -- 424 against an actual 629, then 629 against an actual 830 -- so if
you change them, take the numbers from a run rather than from arithmetic. The
`--lib` figure needs two runs on a machine where the `server::auth` tests are
split out; the gate script in the handoff notes shows the split.

The unit tests live in the library. `--bin lit` has none of its own: the CLI
imports from `ironvcs::` rather than re-declaring its modules, so nothing is
compiled or tested twice.

The benchmarks assert wall-clock budgets written for an optimized build, so the
budgets are enforced only when the suite is built with `--release`. A plain
`cargo test` still runs them and prints each timing, but will not fail on the
timing of an unoptimized build. Set `IRONVCS_BENCH_SCALE=<n>` to widen the budgets
for a release run on a slow or heavily loaded machine.

## Documentation

- [QUICKSTART.md](docs/QUICKSTART.md) — Getting started guide
- [CAD_REVIEW.md](docs/CAD_REVIEW.md) — CAD assembly bundle validation, surface-diff rendering, and CI PR reviews
- [EXAMPLES.md](docs/EXAMPLES.md) — Usage examples (19 scenarios including sandbox demos)
- [DESIGN.md](docs/DESIGN.md) — Agentic-first architecture and design rationale
- [ARCHITECTURE.md](docs/ARCHITECTURE.md) — System architecture deep-dive
- [ONTOLOGY.md](docs/ONTOLOGY.md) — Complete conceptual reference and type graph
- [ROADMAP.md](docs/ROADMAP.md) — Implementation roadmap and milestones
- [TESTING.md](docs/TESTING.md) — Testing guide
- [ENCRYPTION.md](docs/ENCRYPTION.md) — Encryption system documentation
- [ENCRYPTION_ENHANCEMENTS.md](docs/ENCRYPTION_ENHANCEMENTS.md) — Encryption hardening details
- [CRYPTOGRAPHY.md](docs/CRYPTOGRAPHY.md) — Cryptographic design documentation
- [KEY_DISTRIBUTION.md](docs/KEY_DISTRIBUTION.md) — Key distribution and management
- [FIPS_140-3_COMPLIANCE.md](docs/FIPS_140-3_COMPLIANCE.md) — FIPS 140-3 compliance documentation
- [SECURITY.md](docs/SECURITY.md) — Security model and threat mitigation
- [SECURITY_AUDIT.md](docs/SECURITY_AUDIT.md) — DoD-standard security audit (14 findings, all remediated)
- [AIRGAP.md](docs/AIRGAP.md) — Airgap mode documentation
- [DEPLOYMENT.md](docs/DEPLOYMENT.md) — Deployment and operations guide
- [PROJECT_SUMMARY.md](docs/PROJECT_SUMMARY.md) — High-level project overview
- [CHANGELOG.md](CHANGELOG.md) — Release history
- [CONTRIBUTING.md](CONTRIBUTING.md) — Contribution guidelines

## License

This software is dual-licensed:

- **AGPL-3.0**: Free for open source use under the [GNU Affero General Public License v3.0](LICENSE)
- **Commercial**: Proprietary license available for organizations that cannot comply with AGPL requirements

For commercial licensing inquiries, contact: <licensing@nervosys.ai>

## Security

If you discover a security vulnerability, **do not** open a public issue. See [SECURITY.md](SECURITY.md) for responsible disclosure instructions.

For detailed security architecture: [docs/SECURITY.md](docs/SECURITY.md) | [docs/SECURITY_AUDIT.md](docs/SECURITY_AUDIT.md)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup, coding standards, and submission guidelines.

This is a security-focused tool — all contributions must pass CI, include tests, and preserve structured output.
