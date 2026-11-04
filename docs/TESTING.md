# IronVCS Testing Guide

## Automated Test Suite

IronVCS has a comprehensive automated test suite with **382 tests** covering all features:

- **239 CLI command tests** (coverage across 50 command modules incl. HTTPS, SSH, and ironvcs:// transport)
- **68 unit tests** (core objects, crypto, network, storage, identity, issues, federation)
- **38 integration tests** (core functionality, network transport, decentralized features)
- **9 performance benchmarks** (baseline metrics)
- **5 adversarial/security tests** (airgap validation, nonce collision, path traversal)
- **9 concurrency tests** (parallel operations, lock contention)
- **14 network integration tests** (transport protocols, remote operations)

### Quick Start

```powershell
# Run all command tests (REQUIRES --test-threads=1)
cargo test --test command_tests -- --test-threads=1

# Run integration tests
cargo test --test feature_integration_test

# Run performance benchmarks
cargo test --test performance_benchmarks --release -- --nocapture
```

### Documentation

- 📋 **[TESTING_QUICK_REFERENCE.md](TESTING_QUICK_REFERENCE.md)** - Command cheat sheet
- 📊 **[TEST_SUITE_SUMMARY.md](TEST_SUITE_SUMMARY.md)** - Comprehensive test summary
- 📈 **[TEST_COVERAGE_PLAN.md](TEST_COVERAGE_PLAN.md)** - Coverage tracking
- 📁 **[tests/commands/README.md](tests/commands/README.md)** - Command test details

---

## Manual Testing

### Basic Workflow Test

1. **Initialize a repository:**
   ```bash
   mkdir test-repo
   cd test-repo
   ironvcs init
   ```

   Expected output: `Initialized empty IronVCS repository in .ironvcs`

2. **Create and add files:**
   ```bash
   echo "Hello, IronVCS!" > README.txt
   echo "print('test')" > test.py
   ironvcs add README.txt test.py
   ```

   Expected output: `Added 2 file(s) to staging area`

3. **Check status:**
   ```bash
   ironvcs status
   ```

   Expected output: Shows files in "Changes to be committed"

4. **Commit changes:**
   ```bash
   ironvcs commit -m "Initial commit"
   ```

   Expected output: `[main xxxxxxxx] Initial commit`

5. **View history:**
   ```bash
   ironvcs log
   ```

   Expected output: Shows commit with message "Initial commit"

6. **Create a branch:**
   ```bash
   ironvcs branch feature-test
   ironvcs branch
   ```

   Expected output: Lists both `main` (with *) and `feature-test`

7. **Switch branches:**
   ```bash
   ironvcs checkout feature-test
   ironvcs branch
   ```

   Expected output: Now `feature-test` is marked with *

8. **Make changes on branch:**
   ```bash
   echo "Feature work" > feature.txt
   ironvcs add feature.txt
   ironvcs commit -m "Add feature"
   ```

9. **Switch back to main:**
   ```bash
   ironvcs checkout main
   ls
   ```

   Expected: `feature.txt` should not be present

10. **View log on different branches:**
    ```bash
    ironvcs log
    ironvcs checkout feature-test
    ironvcs log
    ```

### Network Security Test

1. **View configuration:**
   ```bash
   ironvcs config show
   ```

   Expected: Shows network and security configuration

2. **Try to add invalid remote:**
   ```bash
   ironvcs remote add bad http://github.com/repo.git
   ```

   Expected: Error - only `ironvcs://` (or legacy `lit://`) protocol allowed

3. **Add valid intranet remote:**
   ```bash
   ironvcs remote add origin ironvcs://192.168.1.100/repo.lit
   ironvcs remote list -v
   ```

   Expected: Shows the configured remote

4. **Check audit log (if enabled):**
   ```bash
   cat ~/.ironvcs/audit.log
   ```

   Expected: Shows logged network operations

### Object Inspection Test

1. **Show commit:**
   ```bash
   ironvcs log --oneline
   # Copy a commit hash
   ironvcs show <hash>
   ```

   Expected: Shows commit details

## Automated Testing

Run the test suite:

```bash
cargo test
```

### Test Coverage

The current test suite covers:
- Object hash generation (SHA3-512 + BLAKE3)
- Blob, Tree, Commit, and Tag creation
- Index operations
- Object storage and retrieval
- CIDR network matching
- URL parsing
- Transport detection (HTTPS/SSH/lit://)
- Diff engine with word-diff and stat modes
- Encryption and passphrase caching
- Airgap validation and audit logging

## Integration Testing

### Test with Real Repository

```bash
# Create a test project
mkdir my-test-project
cd my-test-project
ironvcs init

# Create multiple files
echo "# Project" > README.md
echo "TODO items" > TODO.txt
mkdir src
echo "fn main() {}" > src/main.rs

# Add and commit
ironvcs add .
ironvcs commit -m "Initial project structure"

# Create branches
ironvcs checkout -b dev
echo "Development work" > dev.txt
ironvcs add dev.txt
ironvcs commit -m "Dev work"

# Switch back and verify isolation
ironvcs checkout main
# dev.txt should not exist here

# View history
ironvcs log --count 20
```

## Performance Testing

### Large Repository Test

```bash
# Create many files
for i in {1..100}; do
    echo "File $i" > "file_$i.txt"
done

# Add all
ironvcs add .

# Commit
ironvcs commit -m "100 files"

# Check status
ironvcs status
```

## Error Handling Tests

1. **Not in a repository:**
   ```bash
   cd /tmp
   ironvcs status
   ```
   Expected: Error - "Not in a lit repository"

2. **Empty commit:**
   ```bash
   ironvcs commit -m "Empty"
   ```
   Expected: Error - "Nothing to commit"

3. **Delete current branch:**
   ```bash
   ironvcs branch -d main
   ```
   Expected: Error - "Cannot delete the currently checked out branch"

## Cleanup

```bash
# Remove test repositories
rm -rf test-repo my-test-project
```

## Known Limitations

The following features are not yet implemented:
- [ ] Network operations (push, pull, clone) - requires server
- [ ] Merge functionality
- [ ] Interactive staging
- [ ] Diff viewing
- [ ] Deep directory nesting in trees
- [ ] Binary file detection
- [ ] Large file handling
- [ ] Submodules
- [ ] Tags
- [ ] Stash

## Reporting Issues

When reporting issues, include:
1. IronVCS version: `ironvcs --version`
2. Steps to reproduce
3. Expected behavior
4. Actual behavior
5. Operating system
6. Error messages
