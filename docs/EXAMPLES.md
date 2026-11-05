# IronVCS Usage Examples

## Example 1: Simple Project

```bash
# Initialize a new project
$ mkdir my-secure-project
$ cd my-secure-project
$ ironvcs init
Initialized empty IronVCS repository in .ironvcs

# Create some files
$ echo "# Secure Project" > README.md
$ echo "SECRET_KEY=xyz" > .env
$ echo "def calculate(): pass" > utils.py

# Stage files
$ ironvcs add README.md utils.py
Added 2 file(s) to staging area

# Check status
$ ironvcs status
On branch main

Changes to be committed:
  (use "ironvcs checkout -- <file>..." to unstage)

        modified:   README.md
        modified:   utils.py

Untracked files:
  (use "ironvcs add <file>..." to include in what will be committed)

        .env

# Commit
$ ironvcs commit -m "Initial project setup"
[main a1b2c3d4] Initial project setup
2 file(s) changed

# View log
$ ironvcs log
commit a1b2c3d4e5f6...
  (HEAD -> main)
Author: user
Date:   Wed Oct 23 14:30:00 2025 +0000

    Initial project setup
```

## Example 2: Feature Branch Workflow

```bash
# Start on main branch
$ ironvcs branch
* main

# Create feature branch
$ ironvcs checkout -b feature/authentication
Switched to a new branch 'feature/authentication'

# Work on feature
$ echo "class AuthSystem: pass" > auth.py
$ ironvcs add auth.py
$ ironvcs commit -m "Add authentication system"
[feature/authentication x9y8z7w6] Add authentication system
1 file(s) changed

# Add more commits
$ echo "def login(): pass" >> auth.py
$ ironvcs add auth.py
$ ironvcs commit -m "Implement login function"
[feature/authentication q5r6s7t8] Implement login function
1 file(s) changed

# View branch history
$ ironvcs log --count 5
commit q5r6s7t8u9v0...
  (HEAD -> feature/authentication)
Author: user
Date:   Wed Oct 23 14:45:00 2025 +0000

    Implement login function

commit x9y8z7w6v5u4...
Author: user
Date:   Wed Oct 23 14:40:00 2025 +0000

    Add authentication system

commit a1b2c3d4e5f6...
Author: user
Date:   Wed Oct 23 14:30:00 2025 +0000

    Initial project setup

# Switch back to main
$ ironvcs checkout main
Switched to branch 'main'

# Verify auth.py doesn't exist on main
$ ls auth.py
ls: cannot access 'auth.py': No such file or directory

# List all branches
$ ironvcs branch --all
* main
  feature/authentication
```

## Example 3: Multiple Developers (Local Branches)

```bash
# Developer 1: UI work
$ ironvcs checkout -b feature/ui
Switched to a new branch 'feature/ui'
$ echo "UI components" > ui.py
$ ironvcs add ui.py
$ ironvcs commit -m "Add UI components"

# Developer 2: Database work (on different machine)
$ ironvcs checkout -b feature/database
Switched to a new branch 'feature/database'
$ echo "Database models" > models.py
$ ironvcs add models.py
$ ironvcs commit -m "Add database models"

# View all branches
$ ironvcs branch --all
  main
  feature/ui
* feature/database
  feature/authentication
```

## Example 4: Examining Repository History

```bash
# Compact log
$ ironvcs log --oneline
q5r6s7t8 Implement login function
x9y8z7w6 Add authentication system
a1b2c3d4 Initial project setup

# Show specific commit
$ ironvcs show a1b2c3d4
commit a1b2c3d4e5f6a7b8c9d0...
Author: user
Date:   Wed Oct 23 14:30:00 2025 +0000

    Initial project setup

# Show current branch
$ ironvcs log --count 1
commit q5r6s7t8u9v0...
  (HEAD -> feature/authentication)
Author: user
Date:   Wed Oct 23 14:45:00 2025 +0000

    Implement login function
```

## Example 5: Remote Configuration (Intranet)

```bash
# Configure intranet remote
$ ironvcs remote add origin ironvcs://192.168.1.100/secure-repo.lit
Added remote 'origin'

# List remotes
$ ironvcs remote
origin

# Verbose remote list
$ ironvcs remote list -v
origin  ironvcs://192.168.1.100/secure-repo.lit

# Try to add invalid remote (Internet)
$ ironvcs remote add github http://github.com/user/repo.git
Error: Invalid protocol 'http'. Only 'ironvcs://' (or legacy 'lit://') protocol is allowed for intranet operations

# Add another intranet remote
$ ironvcs remote add backup ironvcs://10.0.1.50/backup-repo.lit
Added remote 'backup'

# Remove a remote
$ ironvcs remote remove backup
Removed remote 'backup'
```

## Example 6: Configuration Management

```bash
# View current configuration
$ ironvcs config show
ironvcs Configuration
=================

[network]
Allowed Networks:
  - 10.0.0.0/8
  - 172.16.0.0/12
  - 192.168.0.0/16

Allowed Hosts:
  - git.internal.company.com

[security]
Audit Log: enabled
Audit Log Path: ~/.ironvcs/audit.log  (~/.lit/ is still read if it already exists)

# Get specific config value
$ ironvcs config get network.allowed_networks
10.0.0.0/8
172.16.0.0/12
192.168.0.0/16
```

## Example 7: Security Audit

```bash
# View audit log
$ cat ~/.ironvcs/audit.log
2025-10-23T14:50:00Z | NETWORK ACCESS | ironvcs://192.168.1.100/secure-repo.lit
2025-10-23T14:51:30Z | NETWORK ACCESS | ironvcs://10.0.1.50/backup-repo.lit

# Monitor network access in real-time
$ tail -f ~/.ironvcs/audit.log
```

## Example 8: Working with Detached HEAD

```bash
# Checkout specific commit
$ ironvcs log --oneline
q5r6s7t8 Implement login function
x9y8z7w6 Add authentication system
a1b2c3d4 Initial project setup

$ ironvcs checkout a1b2c3d4
HEAD is now at a1b2c3d4 (detached)

# View status in detached state
$ ironvcs status
HEAD detached

# Create branch from detached HEAD
$ ironvcs checkout -b hotfix/issue-123
Switched to a new branch 'hotfix/issue-123'
```

## Example 9: Staging Workflow

```bash
# Create multiple files
$ echo "config1" > config.json
$ echo "config2" > settings.json
$ echo "temp" > temp.txt

# Stage specific files
$ ironvcs add config.json settings.json
Added 2 file(s) to staging area

# Check what's staged
$ ironvcs status
On branch main

Changes to be committed:
  (use "ironvcs checkout -- <file>..." to unstage)

        modified:   config.json
        modified:   settings.json

Untracked files:
  (use "ironvcs add <file>..." to include in what will be committed)

        temp.txt

# Commit staged files
$ ironvcs commit -m "Update configuration files"
[main m8n9o0p1] Update configuration files
2 file(s) changed

# temp.txt remains untracked
$ ironvcs status
On branch main

Untracked files:
  (use "ironvcs add <file>..." to include in what will be committed)

        temp.txt

nothing to commit, working tree clean (except untracked files)
```

## Example 10: Branch Management

```bash
# Create multiple branches
$ ironvcs branch feature-1
Created branch 'feature-1'

$ ironvcs branch feature-2
Created branch 'feature-2'

$ ironvcs branch experimental
Created branch 'experimental'

# List all branches
$ ironvcs branch
  experimental
  feature-1
  feature-2
* main

# Delete a branch
$ ironvcs branch -d experimental
Deleted branch 'experimental'

# Try to delete current branch (error)
$ ironvcs branch -d main
Error: Cannot delete the currently checked out branch

# Switch and delete
$ ironvcs checkout feature-1
Switched to branch 'feature-1'

$ ironvcs branch -d main
Deleted branch 'main'  # This works now
```

## Example 11: Complete Project Lifecycle

```bash
# 1. Initialize
$ mkdir classified-project
$ cd classified-project
$ ironvcs init

# 2. Setup configuration
$ cp .ironvcsconfig.example ~/.ironvcsconfig   # from the repository root
# Edit to add your intranet servers

# 3. Create initial structure
$ mkdir -p src tests docs
$ echo "# Classified Project" > README.md
$ echo "Main code" > src/main.py
$ echo "Tests" > tests/test_main.py
$ echo "Documentation" > docs/guide.md

# 4. Initial commit
$ ironvcs add .
$ ironvcs commit -m "Initial project structure"

# 5. Development branch
$ ironvcs checkout -b develop
$ echo "Development work" >> src/main.py
$ ironvcs add src/main.py
$ ironvcs commit -m "Add development features"

# 6. Feature branch from develop
$ ironvcs checkout -b feature/new-capability
$ echo "New capability" > src/feature.py
$ ironvcs add src/feature.py
$ ironvcs commit -m "Implement new capability"

# 7. View project history
$ ironvcs log --count 10

# 8. Configure remote
$ ironvcs remote add origin ironvcs://git.internal.company.com/classified.lit

# 9. View repository state
$ ironvcs branch --all
$ ironvcs remote list -v
$ ironvcs status
```

## Tips and Tricks

### Quick Status Check
```bash
alias gs='ironvcs status'
alias gl='ironvcs log --oneline'
alias gb='ironvcs branch'
```

### Branch Navigation
```bash
# Quickly switch between branches
$ ironvcs checkout -b temp-work
# ... do work ...
$ ironvcs checkout main
```

### Finding Commits
```bash
# Show recent commits
$ ironvcs log --count 5 --oneline

# Show specific commit details
$ ironvcs show <hash>
```

### Configuration
```bash
# Always check your config before adding remotes
$ ironvcs config show

# Verify allowed networks
$ ironvcs config get network.allowed_networks
```

## Common Workflows

### Solo Developer
1. Initialize repository
2. Make changes
3. Stage and commit
4. Create branches for experiments
5. Switch between branches as needed

### Small Team (Same Network)
1. Each developer has local repository
2. Use branches for features
3. Configure shared intranet remote
4. (When server available) Push and pull changes
5. Review audit logs regularly

### High-Security Environment
1. Strict network configuration
2. Regular audit log reviews
3. Branch-per-feature workflow
4. Code review before merging
5. Separate public (git) and private (IronVCS) repos

## Example 12: Working with Tags

```bash
# Create a lightweight tag at HEAD
$ ironvcs tag v1.0
Created lightweight tag 'v1.0'

# Create an annotated tag
$ ironvcs tag v2.0 -a -m "Production release v2.0"
Created annotated tag 'v2.0'

# Create a signed tag (post-quantum ML-DSA-87)
$ ironvcs tag v3.0 -a --sign -m "Signed release"
Created signed tag 'v3.0' (PQ: ML-DSA-87)

# List all tags
$ ironvcs tag --list
v1.0
v2.0
v3.0

# Verify a signed tag
$ ironvcs tag --verify v3.0
Good signature on tag 'v3.0' (PQ)

# Delete a tag
$ ironvcs tag -d v1.0
Deleted tag 'v1.0'
```

## Example 13: Stash Workflow

```bash
# You're working on a feature but need to switch branches
$ echo "new feature code" >> feature.py
$ ironvcs status
Modified files:
  feature.py

# Stash your changes
$ ironvcs stash push -m "WIP: new feature"
Saved working directory to stash@{0}: WIP: new feature

# Working tree is now clean
$ ironvcs status
On branch feature/auth
nothing to commit, working tree clean

# Switch branches, do other work...
$ ironvcs checkout main

# Come back and restore your work
$ ironvcs checkout feature/auth
$ ironvcs stash pop
Restored stash@{0}: WIP: new feature

# View stash list
$ ironvcs stash list
stash@{0}: WIP: feature work
stash@{1}: WIP: bugfix

# Apply without removing from stash
$ ironvcs stash apply 1

# Drop a specific entry
$ ironvcs stash drop 0
```

## Example 14: Snapshots (Quick Commits)

```bash
# Snapshot stages all files and commits in one step
$ ironvcs snapshot -m "Quick checkpoint before refactor"
[a1b2c3d4] Snapshot: Quick checkpoint before refactor
  15 file(s) captured
  Author: user

# Snapshot with explicit author
$ ironvcs snapshot -m "Pair programming session" --author "Alice & Bob"
[e5f6a7b8] Snapshot: Pair programming session
  15 file(s) captured
  Author: Alice & Bob

# Snapshot with metadata (for agentic workflows)
$ ironvcs snapshot -m "Build 42" --metadata '{"ticket":"PROJ-123","ci":"passed"}'
[c9d0e1f2] Snapshot: Build 42
  15 file(s) captured
  Author: user
```

## Example 15: Search

```bash
# Search file contents for a pattern
$ ironvcs search "TODO"
Search 'TODO': 3 result(s)
  src/main.py:42: # TODO: implement error handling
  src/utils.py:15: # TODO: add validation
  docs/guide.md:8: - TODO: write deployment section

# Search commit messages
$ ironvcs search --messages "fix"
Search 'fix': 2 result(s)
  commit a1b2c3d4: Fix critical bug in parser
  commit e5f6a7b8: Fix another bug

# Limit results
$ ironvcs search "import" --max-results 3
Search 'import': 3 result(s)
  src/main.py:1: import os
  src/main.py:2: import sys
  src/utils.py:1: import json
```

## Example 16: Diff and Word Diff

```bash
# View changes in working tree
$ ironvcs diff
diff --lit a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1,3 +1,4 @@
 # My Project
+## Overview
 This is a project.

# Word-level diff (great for prose)
$ ironvcs diff --word-diff
diff --lit a/README.md b/README.md
--- a/README.md
+++ b/README.md
# My {+Amazing+} Project
```

## Example 17: Transactions

```bash
# Begin an atomic transaction
$ ironvcs tx begin
Transaction begin: Transaction started [a1b2c3d4]

# Perform multiple operations
$ echo "update 1" > file1.txt
$ ironvcs add file1.txt
$ ironvcs commit -m "Update file 1"
$ echo "update 2" > file2.txt
$ ironvcs add file2.txt
$ ironvcs commit -m "Update file 2"

# Commit the transaction (all-or-nothing)
$ ironvcs tx commit
Transaction commit: Transaction committed [a1b2c3d4]

# Or rollback if something went wrong
$ ironvcs tx rollback
Transaction rollback: Transaction rolled back [a1b2c3d4]
```

## Example 18: JSON Output for Scripting

```bash
# Get status as JSON (for CI/CD pipelines)
$ ironvcs status --output json
{  "branch": "main",
  "staged": ["file1.txt"],
  "modified": [],
  "untracked": ["temp.txt"]
}

# Parse with jq
$ ironvcs log --output json | jq '.hash'
```

## Example 19: Sandboxed Execution

```bash
# Create a sandbox from the current working tree
$ ironvcs sandbox init demo
sandbox 'demo' created

# List sandboxes
$ ironvcs sandbox list
demo

# Run a command inside the sandbox (fully isolated environment)
# HOME, TEMP, PATH are redirected; network is airgapped
$ ironvcs sandbox run demo -- sh -c "echo HOME=\$HOME; echo PATH=\$PATH; ls"
command completed successfully
HOME=/path/to/repo/.ironvcs/sandboxes/demo
PATH=/usr/bin:/bin
README.md
src
tests

# Verify the sandbox environment is isolated
$ ironvcs sandbox run demo -- sh -c "env | sort"
GIT_CONFIG_NOSYSTEM=1
GIT_TERMINAL_PROMPT=0
HOME=/path/to/repo/.ironvcs/sandboxes/demo
IRONVCS_AIRGAPPED=1
IRONVCS_OUTPUT=json
PATH=/usr/bin:/bin
TEMP=/path/to/repo/.ironvcs/sandboxes/demo/tmp
TMP=/path/to/repo/.ironvcs/sandboxes/demo/tmp
TMPDIR=/path/to/repo/.ironvcs/sandboxes/demo/tmp

# Run a build or test command safely
$ ironvcs sandbox run demo -- python3 -m pytest tests/
command completed successfully
...test output...

# Destroy the sandbox when done
$ ironvcs sandbox destroy demo
sandbox 'demo' destroyed
```

### Sandbox Isolation Layers

| Layer       | Protection                                               |
| ----------- | -------------------------------------------------------- |
| Filesystem  | Working tree copied into `.ironvcs/sandboxes/<name>/`        |
| Environment | `env_clear()` — only minimal vars exposed                |
| Home / Temp | HOME, USERPROFILE, TEMP, TMP redirected to sandbox dir   |
| PATH        | Restricted to system directories only                    |
| Network     | `IRONVCS_AIRGAPPED=1` — blocks all network protocols         |
| Git config  | `GIT_CONFIG_NOSYSTEM=1` — prevents config file leaks     |
| Credentials | Cleared — no cloud tokens, SSH keys, or API keys present |
