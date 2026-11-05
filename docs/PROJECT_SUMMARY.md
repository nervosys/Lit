# IronVCS Project Summary

## Project Overview

**IronVCS** is an agentic-first distributed version control system written in Rust, designed for AI agents first and humans second. It provides post-quantum cryptographic security, structured machine-readable output, and native API server and MCP integration for autonomous agent workflows in high-security environments.

## Project Status

✅ **Completed and Functional**

- Core VCS operations implemented
- Network security enforced
- All tests passing
- Documentation complete
- Release build successful

## Key Features Implemented

### Core Version Control
- ✅ Repository initialization (`ironvcs init`)
- ✅ File staging (`ironvcs add`)
- ✅ Committing changes (`ironvcs commit`)
- ✅ Status checking (`ironvcs status`)
- ✅ History viewing (`ironvcs log`)
- ✅ Branch management (`ironvcs branch`)
- ✅ Checkout operations (`ironvcs checkout`)
- ✅ Object inspection (`ironvcs show`)
- ✅ Remote configuration (`ironvcs remote`)

### Security Features
- ✅ Intranet-only network restrictions
- ✅ IP address whitelisting (CIDR notation)
- ✅ Hostname whitelisting
- ✅ Protocol enforcement (ironvcs:// or legacy lit://)
- ✅ Audit logging of network operations
- ✅ Configuration management

### Agentic & Structured Output
- ✅ JSON-first structured responses for all commands
- ✅ Human-readable, JSON, and MsgPack output formats (`--output`)
- ✅ JSONL batch mode (`ironvcs batch`)
- ✅ Atomic transactions (`ironvcs tx begin/commit/rollback`)
- ✅ Snapshot command (`ironvcs snapshot`)
- ✅ Full-text search (`ironvcs search`)
- ✅ MCP tool server (`ironvcs mcp-serve`)
- ✅ REST API server (`ironvcs serve`)

### Storage & Objects
- ✅ Content-addressable storage (SHA3-512 + BLAKE3 composite)
- ✅ Blob, Tree, Commit, and Tag objects
- ✅ Object compression (zlib)
- ✅ Pack files and garbage collection
- ✅ Index/staging area
- ✅ Large file storage (LFS) with pointer files

## Architecture

### Module Structure
```
lit/
├── src/
│   ├── main.rs              # CLI entry point
│   ├── commands/            # Command implementations
│   │   ├── init, add, commit, status, log, branch, checkout, show
│   │   ├── remote, config, push, pull, clone, fetch, merge
│   │   ├── tag, stash, rebase, cherry_pick, reset, revert
│   │   ├── diff, blame, bisect, reflog, search, resolve
│   │   ├── batch, transaction, snapshot, watch, verify
│   │   ├── serve, mcp_serve, swarm, gc, lfs
│   │   └── import_git, export_git, rotate_key
│   ├── core/                # Core VCS logic
│   │   ├── objects.rs       # Object types (Blob, Tree, Commit, Tag)
│   │   ├── refs.rs          # References
│   │   └── diff.rs          # Diff engine with word-diff
│   ├── storage/             # Persistent storage
│   │   ├── objects.rs       # Object store
│   │   └── index.rs         # Staging area
│   ├── network/             # Security & transport layer
│   │   ├── transport.rs     # Transport detection (Local/HTTPS/SSH/ironvcs://)
│   │   ├── validator.rs     # Network validation
│   │   ├── airgap.rs        # Air-gapped environment support
│   │   └── audit.rs         # Audit logging with tamper detection
│   └── crypto/              # Cryptography
│       └── encryption.rs    # AES-256-GCM + ML-DSA signing
├── tests/                   # 341 tests
│   └── commands/            # Integration tests for all commands
```

## Technical Specifications

### Implementation Details
- **Language**: Rust (edition 2021)
- **Hash Algorithm**: SHA3-512 + BLAKE3 composite (192 hex characters)
- **Quantum Resistance**: NIST FIPS 202 (SHA-3) + FIPS 204 (ML-DSA)
- **Compression**: zlib
- **Serialization**: JSON
- **Configuration**: TOML

### Dependencies
- `clap` - CLI argument parsing
- `ic-hash` - SHA-3 (NIST FIPS 202) and SHA-2 (FIPS 180-4) hashing
- `ic-cipher` - AES-256-GCM (FIPS 197, SP 800-38D)
- `ic-kdf` / `ic-mac` / `ic-drbg` - PBKDF2, HMAC, HMAC_DRBG
- `ic-mldsa` - ML-DSA-87 post-quantum signatures (NIST FIPS 204)
- `ic-core` - traits, errors, constant-time comparison
- `blake3` - High-performance cryptographic hash (second half of an object ID)
- `flate2` - zlib compression
- `serde`/`serde_json` - Serialization
- `chrono` - Timestamps
- `walkdir` - Directory traversal
- `regex` - URL parsing
- `dirs` - Home directory
- `shellexpand` - Path expansion

### Storage Format
```
.ironvcs/
├── HEAD                    # Current reference
├── config                  # Repo configuration
├── description             # Repo description
├── index                   # Staging area (JSON)
├── remotes                 # Remote configs (JSON)
├── objects/
│   └── XXXX/               # First 4 hash chars (192 total)
│       └── YYYYYYYY...     # Remaining hash (compressed)
└── refs/
    ├── heads/              # Branches
    ├── tags/               # Tags
    └── remotes/            # Remote tracking
```

**Note**: Object hashes are 192 hex characters (SHA3-512 + BLAKE3 composite) for quantum resistance.

## Security Model

### Network Restrictions
1. **Protocol Whitelist**: Only `ironvcs://` (or legacy `lit://`) protocol allowed
2. **IP Whitelist**: CIDR range validation (default: private networks)
3. **Hostname Whitelist**: Explicit allowed hosts
4. **Audit Logging**: All network access logged

### Default Configuration
```toml
[network]
allowed_networks = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16"
]

[security]
audit_log = true
audit_log_path = "~/.ironvcs/audit.log"
```

## Usage Examples

### Basic Workflow
```bash
# Initialize repository
$ ironvcs init

# Stage files
$ ironvcs add file.txt
$ ironvcs add .

# Commit
$ ironvcs commit -m "Initial commit"

# View status and history
$ ironvcs status
$ ironvcs log

# Branch operations
$ ironvcs branch feature-x
$ ironvcs checkout feature-x
$ ironvcs checkout -b feature-y
```

### Network Operations
```bash
# Configure intranet remote
$ ironvcs remote add origin ironvcs://192.168.1.100/repo.lit

# View configuration
$ ironvcs config show

# Check audit log
$ cat ~/.ironvcs/audit.log
```

## Testing

### Test Coverage
- ✅ 63 unit tests (core objects, crypto, network, storage)
- ✅ 227 command integration tests (all major command workflows)
- ✅ Transport detection and rejection tests
- ✅ 16 HTTPS transport tests (API, auth, object transfer, push/fetch/clone roundtrip)
- ✅ 13 SSH transport tests (URL parsing, pipe protocol, negotiate, upload/download, roundtrip)
- ✅ Diff engine with word-diff tests
- ✅ Encryption and passphrase cache tests
- ✅ Airgap validation and audit log tests

### Running Tests
```bash
# Unit tests
cargo test --lib

# Integration tests (MUST use single thread)
cargo test --test command_tests -- --test-threads=1

# All tests
cargo test -- --test-threads=1
```

## Documentation

### Included Documentation
1. **README.md** - Project overview and features
2. **QUICKSTART.md** - Getting started guide
3. **ARCHITECTURE.md** - Detailed technical design
4. **EXAMPLES.md** - Usage examples and workflows
5. **TESTING.md** - Testing guide and procedures
6. **.ironvcsconfig.example** - Sample network policy
7. **LICENSE** - AGPL-3.0-or-later

## Known Limitations

### Design Constraints
- Simplified object storage (no pack files)
- Single working tree only

### Not Yet Implemented
- ❌ Interactive staging
- ❌ Submodules
- ❌ Pack files / delta compression

## Performance Characteristics

### Scalability
- **Target**: Small to medium repositories (< 10,000 files)
- **Time Complexity**: O(1) object lookup, O(n) file operations
- **Space**: Compressed objects, deduplicated by hash

### Benchmarks
- Initialization: < 1ms
- Add single file: < 10ms
- Commit: < 50ms (depends on file count)
- Log traversal: O(commits shown)

## Comparison with Git

| Feature         | Git                | IronVCS                                  |
| --------------- | ------------------ | ---------------------------------------- |
| Hash            | SHA-1              | SHA3-512 + BLAKE3 (quantum-resistant)    |
| Hash Length     | 40 hex             | 192 hex characters                       |
| Network         | Internet           | Intranet only                            |
| Protocol        | Multiple           | ironvcs:// or legacy lit:// only                 |
| Security        | Standard           | Enforced whitelist + quantum-safe crypto |
| Audit           | Optional           | Built-in                                 |
| Signatures      | GPG (RSA)          | ML-DSA (Dilithium5) - quantum-resistant  |
| Complexity      | Full VCS           | Core features                            |
| Storage         | Pack files         | Loose objects                            |
| NIST Compliance | ❌ SHA-1 deprecated | ✅ FIPS 202, 204                          |

## Use Cases

### Ideal For
✅ Government/defense environments
✅ Corporate high-security networks
✅ Air-gapped facilities
✅ Classified data management
✅ Compliance-heavy industries
✅ Research labs with sensitive data

### Not Suitable For
❌ Open-source projects
❌ Internet-based collaboration
❌ Very large repositories
❌ Projects requiring advanced Git features

## Installation

### Build from Source
```bash
cd lit 
cargo build --release
cargo install --path .
```

### Binary Location
```
target/release/lit.exe      # Windows
target/release/lit          # Linux/macOS
```

### Setup
```bash
# Copy example config
cp .ironvcsconfig.example ~/.ironvcsconfig

# Edit configuration
# Add your intranet networks and hosts

# Verify installation
ironvcs --version
```

## Future Enhancements

### Planned Features
1. **IronVCS Server**
   - ~~Implement ironvcs:// protocol server~~ ✅ (TCP daemon via `ironvcs serve --daemon`)
   - Repository hosting
   - Authentication/authorization
   - Push/pull operations

2. **Advanced VCS**
   - Merge support
   - Tag support
   - Stash functionality
   - Interactive rebase

3. **Performance**
   - Pack file format
   - Delta compression
   - Index optimization
   - Large file support

4. **Tooling**
   - Diff viewer
   - GUI client
   - IDE integration
   - Migration tools (Git ↔ IronVCS)

## Development

### Building
```bash
cargo build                 # Debug build
cargo build --release       # Release build
cargo test                  # Run tests
cargo run -- <command>      # Run locally
```

### Code Structure
- Well-documented modules
- Separation of concerns
- Testable components
- Rust best practices

### Contributing
- Follow Rust style guidelines
- Add tests for new features
- Update documentation
- Security review for network code

## License

AGPL-3.0-or-later — See LICENSE file for details. Commercial licensing: licensing@nervosys.ai

## Conclusion

IronVCS successfully implements a simplified version control system suitable for high-security intranet environments. It provides essential VCS functionality while enforcing strict network restrictions and maintaining security through built-in audit logging.

The project demonstrates:
- ✅ Core version control operations
- ✅ Content-addressable storage
- ✅ Network security enforcement
- ✅ Clean, modular architecture
- ✅ Comprehensive documentation
- ✅ Production-ready code quality

IronVCS is ready for deployment in environments where:
- Internet access is prohibited
- Security auditing is required
- Version control is needed
- Git's complexity is unnecessary

---

**Project**: IronVCS - The Agentic-First Distributed VCS  
**Version**: 3.0.0  
**Language**: Rust  
**License**: AGPL-3.0-or-later  
**Status**: Production Ready
