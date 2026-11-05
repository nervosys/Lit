# IronVCS - Quantum-Resistant Version Control

## Quick Start Guide

### Installation

1. Build from source:
   ```bash
   cd lit 
   cargo build --release
   ```

2. Install the binary:
   ```bash
   cargo install --path .
   ```

3. Configure your intranet settings:
   ```bash
   cp .ironvcsconfig.example ~/.ironvcsconfig
   # Edit ~/.ironvcsconfig to add your intranet networks and hosts
   ```

### Basic Workflow

#### Initialize a Repository

```bash
# Create a new directory for your project
mkdir my-project
cd my-project

# Initialize ironvcs repository
ironvcs init
```

#### Make Changes and Commit

```bash
# Create or modify files
echo "Hello, IronVCS!" > README.txt

# Stage files
ironvcs add README.txt
# Or stage all changes
ironvcs add .

# Commit changes
ironvcs commit -m "Initial commit"

# View status
ironvcs status

# View history
ironvcs log
```

#### Working with Branches

```bash
# Create a new branch
ironvcs branch feature-x

# Switch to branch
ironvcs checkout feature-x

# Or create and switch in one command
ironvcs checkout -b feature-y

# List branches
ironvcs branch

# Delete a branch
ironvcs branch -d feature-x
```

#### Remote Operations (Intranet Only)

```bash
# Add an intranet remote
ironvcs remote add origin ironvcs://192.168.1.100/repo.lit

# List remotes
ironvcs remote list -v

# Push to remote (when server is available)
ironvcs push origin main

# Pull from remote (when server is available)
ironvcs pull origin main
```

## Security Features

### Encryption Workflow

IronVCS provides military-grade AES-256-GCM encryption for all repository data:

```bash
# 1. Initialize repository
mkdir secure-project
cd secure-project
ironvcs init

# 2. Enable encryption
cat > .ironvcs/encryption.toml << EOF
enabled = true
fips_mode = true
cache_timeout_secs = 300
EOF

# 3. First encrypted commit (will prompt for passphrase)
echo "Classified data" > secret.txt
ironvcs add secret.txt
ironvcs commit -m "First encrypted commit"
# Enter passphrase: ********
# (creates this repository's own key file under ~/.ironvcs/keys/ with a random salt)

# 4. Subsequent operations (within 5-minute cache window)
echo "More data" > secret2.txt
ironvcs add secret2.txt
ironvcs commit -m "Second commit"
# ✓ Using cached passphrase (no prompt)

# 5. After cache timeout
ironvcs status
# Enter passphrase: ******** (prompted again)

# 6. View encrypted files (all data encrypted on disk)
cat .ironvcs/objects/*/ab* 
# �����binary encrypted data�����

# 7. Rotate passphrase when needed
ironvcs rotate-key
# Enter current passphrase: ********
# Enter new passphrase: ********
# Confirm new passphrase: ********
# ✅ All 156 objects re-encrypted
```

**What Gets Encrypted**:
- ✅ All objects (blobs, trees, commits)
- ✅ Index (staging area)
- ✅ All refs (branches, tags, remotes)
- ✅ HEAD file

**Passphrase Management**:
- **Strong Passphrase**: Minimum 16 characters recommended
- **Caching**: Default 5 minutes, configurable in `encryption.toml`
- **Rotation**: Use `ironvcs rotate-key` every 90 days for compliance
- **Storage**: Passphrase NEVER stored on disk, only salt in key file

**FIPS 140-3 Compliance**:
- AES-256-GCM authenticated encryption (FIPS 197, NIST SP 800-38D)
- PBKDF2-HMAC-SHA512 key derivation (600,000 iterations, NIST SP 800-132)
- DRBG random generation (NIST SP 800-90A Rev. 1)
- See [ENCRYPTION.md](ENCRYPTION.md) for complete compliance documentation

### Network Restrictions

IronVCS enforces strict network access controls:

1. **IP Whitelisting**: Only configured intranet IP ranges are allowed
2. **Protocol Enforcement**: Only the `ironvcs://` (or legacy `lit://`) protocol is permitted
3. **Audit Logging**: All network access attempts are logged

### Configuration

Edit `~/.ironvcsconfig`:

```toml
[network]
allowed_networks = [
    "10.0.0.0/8",
    "192.168.0.0/16"
]

allowed_hosts = [
    "git.internal.company.com"
]

[security]
audit_log = true
audit_log_path = "~/.ironvcs/audit.log"
```

### Viewing Audit Logs

```bash
# View recent network access
tail -f ~/.ironvcs/audit.log
```

## Architecture

### Storage Structure

```
.ironvcs/
├── HEAD                    # Current branch reference
├── config                  # Repository configuration
├── description            # Repository description
├── index                  # Staging area
├── objects/              # Content-addressable object storage
│   ├── abcd/            # First 4 chars of hash
│   │   └── ef01...      # Remaining hash chars
│   └── ...
├── refs/
│   ├── heads/           # Branch references
│   │   └── main
│   ├── tags/            # Tag references
│   └── remotes/         # Remote-tracking branches
└── remotes              # Remote repository configurations
```

### Object Types

1. **Blob**: File content
2. **Tree**: Directory structure
3. **Commit**: Snapshot with metadata
4. **Tag**: Annotated reference with optional PQ signature

All objects are:
- Content-addressed (SHA3-512 + BLAKE3)
- Compressed (zlib)
- Immutable

## Differences from Git

| Feature   | Git                     | IronVCS            |
| --------- | ----------------------- | ------------------ |
| Network   | Internet + Intranet     | Intranet only      |
| Protocols | git://, http://, ssh:// | ironvcs:// only        |
| Security  | Standard                | Enforced whitelist |
| Audit     | Optional                | Built-in           |
| Features  | Full VCS                | Full VCS + agentic |

## Troubleshooting

### "Not in a lit repository"

Make sure you're in a directory initialized with `ironvcs init`.

### "Host not in allowed list"

Add the host to `~/.ironvcsconfig` under `[network] allowed_hosts`.

### "IP address not in allowed network range"

Add the appropriate CIDR range to `~/.ironvcsconfig` under `[network] allowed_networks`.

### Check Configuration

```bash
ironvcs config show
```

## Advanced Usage

### Viewing Objects

```bash
# Show a commit
ironvcs show <commit-hash>

# Show a commit by branch
ironvcs show main

# View detailed log
ironvcs log --count 20
```

### Repository Information

```bash
# Current status
ironvcs status

# Branch list
ironvcs branch --all

# Remote list
ironvcs remote list -v
```

## Best Practices

1. **Regular Commits**: Commit frequently with descriptive messages
2. **Branch Strategy**: Use branches for features and experiments
3. **Security Review**: Regularly review audit logs
4. **Configuration**: Keep network whitelist up to date
5. **Documentation**: Document your branching and workflow conventions

## Advanced Features

### Tags

```bash
# Create a lightweight tag
ironvcs tag v1.0

# Create an annotated tag with message
ironvcs tag v2.0 -a -m "Release v2.0"

# Create a signed tag (post-quantum ML-DSA-87)
ironvcs tag v3.0 -a --sign -m "Signed release"

# List tags
ironvcs tag --list

# Delete a tag
ironvcs tag -d v1.0

# Verify a signed tag
ironvcs tag --verify v3.0
```

### Stash

```bash
# Stash current changes
ironvcs stash push -m "WIP: feature work"

# List stash entries
ironvcs stash list

# Apply most recent stash
ironvcs stash pop

# Apply specific stash without removing
ironvcs stash apply 0

# Drop a stash entry
ironvcs stash drop 0
```

### Snapshots

```bash
# One-command stage-all-and-commit
ironvcs snapshot -m "Quick checkpoint"

# Snapshot with author
ironvcs snapshot -m "Checkpoint" --author "Alice"

# Snapshot with metadata
ironvcs snapshot -m "Build 42" --metadata '{"ticket":"PROJ-123"}'
```

### Search

```bash
# Search file contents
ironvcs search "TODO"

# Search commit messages
ironvcs search --messages "fix bug"

# Limit results
ironvcs search "pattern" --max-results 5
```

### Diff

```bash
# Show changes between working tree and index
ironvcs diff

# Word-level diff for prose/documentation
ironvcs diff --word-diff
```

### Transactions

```bash
# Begin a transaction (WAL-based)
ironvcs tx begin

# Perform operations...
ironvcs add .
ironvcs commit -m "Atomic update"

# Commit the transaction
ironvcs tx commit

# Or rollback on failure
ironvcs tx rollback
```

### Batch Operations

```bash
# Execute batch operations via JSONL stdin
echo '{"command":"status","args":{}}' | ironvcs batch

# Dry run mode
echo '{"command":"status","args":{}}' | ironvcs batch --dry-run

# Atomic mode (stop on first failure)
echo '{"command":"add","args":{"files":["a.txt"]}}' | ironvcs batch --atomic
```

### Output Formats

```bash
# JSON output for scripting
ironvcs status --output json

# Human-readable output (default)
ironvcs log --output human
```

## License

AGPL-3.0-or-later — See LICENSE file for details. Commercial licensing: licensing@nervosys.ai
