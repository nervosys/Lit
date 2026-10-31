# Airgap Mode - Isolated Network Operations

## Overview

IronVCS's **Airgap Mode** is a security feature designed for environments that require complete network isolation. It blocks all network protocols (HTTP, HTTPS, SSH, FTP, and even the custom `ironvcs://` protocol) and restricts operations to **physical transports only**:

- **USB drives and removable media**
- **Network file shares (SMB/CIFS)** - when not in strict mode
- **Direct filesystem paths**
- **`file://` protocol**

This is ideal for:
- **Air-gapped networks** (physically isolated from the internet)
- **Classified environments** (military, government, intelligence)
- **High-security facilities** (nuclear plants, critical infrastructure)
- **Compliance requirements** (ITAR, EAR, CUI handling)

---

## Quick Start

### Enable Airgap Mode (Command Line)

```bash
# Enable for a single command
ironvcs --airgapped clone file:///mnt/usb/repo.lit

# Enable for all operations
ironvcs config set airgap.enabled true

# Enable strict mode (USB/removable media only, blocks network shares)
ironvcs config set airgap.strict_mode true
```

### Enable Airgap Mode (Configuration File)

Create or edit `~/.ironvcs/airgap.toml` (`~/.lit/` is still read if it already exists):

```toml
enabled = true
strict_mode = false  # Set to true to block network shares
audit_log = true
audit_log_path = "~/.ironvcs/airgap_audit.log"

# Allowed transport types
allowed_transports = [
    "LocalFilesystem",
    "RemovableMedia",
    "NetworkShare",
    "FileProtocol"
]

# Optional: Restrict to specific removable media paths
# allowed_media = [
#     "/mnt/approved_usb",
#     "E:\\",  # Windows drive letter
# ]

# Optional: Restrict to specific network shares
# allowed_shares = [
#     "\\\\approved-server\\lit-repos",
#     "//10.0.0.5/shared/repos"
# ]
```

---

## Transport Types

### ✅ Allowed in Airgap Mode

#### 1. **Local Filesystem**
Direct paths on the local machine (always allowed).

```bash
ironvcs clone /path/to/repo
ironvcs remote add origin /opt/repos/project.lit
```

#### 2. **Removable Media (USB, External Drives)**
Automatically detected on:
- **Windows**: Removable drive types (E:, F:, etc.)
- **Linux/macOS**: Common mount points (`/media/`, `/mnt/`, `/Volumes/`)

```bash
# Linux/macOS
ironvcs clone /media/usb/repo.lit
ironvcs clone /mnt/external/project.lit

# macOS
ironvcs clone /Volumes/USB_DRIVE/repo.lit

# Windows
ironvcs clone E:\repos\project.lit
ironvcs clone F:\backup\repo.lit
```

#### 3. **Network File Shares**
SMB/CIFS network shares (blocked in strict mode).

```bash
# Windows UNC paths
ironvcs clone \\server\share\repo.lit
ironvcs remote add backup \\10.0.0.5\lit-repos\project.lit

# Unix-style
ironvcs clone //server/share/repo.lit
```

#### 4. **File Protocol**
Standard `file://` URLs.

```bash
ironvcs clone file:///path/to/repo
ironvcs remote add origin file:///opt/repos/project.lit

# Windows
ironvcs clone file:///E:/repos/project.lit
```

---

### 🚫 Blocked in Airgap Mode

All network protocols are automatically blocked:

| Protocol            | Example                        | Blocked |
| ------------------- | ------------------------------ | ------- |
| HTTP/HTTPS          | `https://github.com/user/repo` | ✅ Yes   |
| SSH/SCP             | `ssh://server/repo`            | ✅ Yes   |
| Custom IronVCS Protocol | `ironvcs://192.168.1.100/repo`     | ✅ Yes   |
| FTP/FTPS            | `ftp://server/repo`            | ✅ Yes   |
| Any other network   | `git://`, `rsync://`, etc.     | ✅ Yes   |

When you attempt a blocked operation:

```bash
$ ironvcs --airgapped clone https://github.com/user/repo
Error: 🚫 AIRGAP MODE: Transport type Http is blocked.
Only physical transports allowed (USB, network shares, local filesystem).
Use --airgapped=false to disable airgap mode.
```

---

## Operating Modes

### Standard Airgap Mode

Allows USB drives, local filesystem, network shares, and `file://` protocol.

```bash
ironvcs config set airgap.enabled true
ironvcs config set airgap.strict_mode false
```

**Use case**: Organizations with isolated networks but internal file servers.

### Strict Airgap Mode

Allows **only** USB drives and local filesystem. Blocks network shares.

```bash
ironvcs config set airgap.enabled true
ironvcs config set airgap.strict_mode true
```

**Use case**: Completely air-gapped facilities with no network connectivity.

---

## Security Features

### 1. Transport Validation

Every `clone`, `push`, `pull`, and `remote add` operation validates the transport:

```bash
$ ironvcs --airgapped clone file:///mnt/usb/repo.lit
🔒 AIRGAP MODE ENABLED - Network protocols blocked
🔍 Transport: FileProtocol
📍 Path: /mnt/usb/repo.lit
```

### 2. Audit Logging

All transport access attempts are logged (enabled by default).

**Log location**: `~/.ironvcs/airgap_audit.log`

```
2025-10-24T10:30:45Z | AIRGAP TRANSPORT | FileProtocol | /mnt/usb/repo.lit
2025-10-24T10:31:12Z | AIRGAP TRANSPORT | RemovableMedia | E:\repos\project.lit
2025-10-24T10:32:05Z | AIRGAP TRANSPORT | NetworkShare | \\server\share\repo.lit
```

Disable logging (not recommended for security):

```bash
# Edit ~/.ironvcs/airgap.toml
audit_log = false
```

### 3. Whitelist Configuration

Restrict access to specific devices or shares:

```toml
# Only allow specific USB drives
allowed_media = [
    "/media/approved_usb_001",
    "E:\\"  # Specific Windows drive
]

# Only allow specific network shares
allowed_shares = [
    "\\\\secure-server\\lit-repos",
    "//10.0.1.50/approved/repos"
]
```

Attempts to access non-whitelisted paths will be blocked:

```bash
$ ironvcs clone /media/unknown_usb/repo
Error: 🚫 AIRGAP MODE: Removable media path '/media/unknown_usb/repo' 
is not in the allowed list. Configure allowed media in ~/.ironvcs/airgap.toml
```

---

## Workflow Examples

### Scenario 1: USB-Based Code Transfer

**Goal**: Transfer commits between two air-gapped machines using a USB drive.

```bash
# Machine A (source)
cd /home/user/project
ironvcs commit -m "Feature complete"

# Create a bundle on USB
ironvcs push usb master --force  # After configuring remote

# Machine B (destination)
cd /opt/projects/project
ironvcs pull usb master

# Configure the USB remote (one-time setup)
ironvcs remote add usb file:///media/usb/project.lit
```

### Scenario 2: Network Share Repository

**Goal**: Central repository on an isolated network file server.

```bash
# Create bare repository on network share
mkdir \\server\lit-repos\project.lit
ironvcs init --bare \\server\lit-repos\project.lit

# Developers configure the remote
ironvcs remote add origin \\server\lit-repos\project.lit

# Normal workflow (all in airgap mode)
ironvcs --airgapped push origin master
ironvcs --airgapped pull origin master
```

### Scenario 3: Strict Airgap (USB Only)

**Goal**: Maximum isolation for classified work.

```bash
# Enable strict mode
ironvcs config set airgap.strict_mode true

# Only USB and local paths work
ironvcs clone /media/classified_usb/project.lit  # ✅ Works
ironvcs clone \\server\share\repo.lit            # ❌ Blocked

Error: 🚫 AIRGAP STRICT MODE: Network shares are blocked in strict mode.
Use USB/removable media only.
```

---

## Configuration Reference

### Airgap Configuration File

**Location**: `~/.ironvcs/airgap.toml`

```toml
# Enable airgap mode globally
enabled = true

# Enable strict mode (USB/local only, blocks network shares)
strict_mode = false

# Allowed transport types (do not modify unless you know what you're doing)
allowed_transports = [
    "LocalFilesystem",
    "RemovableMedia",
    "NetworkShare",
    "FileProtocol"
]

# Whitelist specific removable media (empty = allow all)
allowed_media = []

# Whitelist specific network shares (empty = allow all)
allowed_shares = []

# Enable audit logging
audit_log = true

# Audit log path
audit_log_path = "~/.ironvcs/airgap_audit.log"
```

### View Current Configuration

```bash
ironvcs config show
```

Output:
```
IronVCS Configuration
==================

[airgap]
Airgap Mode: ✅ ENABLED
Strict Mode: disabled
Allowed Transports:
  - LocalFilesystem
  - RemovableMedia
  - NetworkShare
  - FileProtocol

[network]
Allowed Networks:
  - 10.0.0.0/8
  - 172.16.0.0/12
  - 192.168.0.0/16

[security]
Network Audit Log: enabled
Network Audit Log Path: ~/.ironvcs/audit.log
Airgap Audit Log: enabled
Airgap Audit Log Path: ~/.ironvcs/airgap_audit.log
```

---

## Command Reference

### Global Flag

```bash
# Enable airgap mode for a single command
ironvcs --airgapped <command>

# Examples
ironvcs --airgapped clone file:///mnt/usb/repo.lit
ironvcs --airgapped push origin master
ironvcs --airgapped remote add backup \\server\share\repo.lit
```

### Configuration Commands

```bash
# Show all configuration
ironvcs config show

# Get airgap settings
ironvcs config get airgap.enabled
ironvcs config get airgap.strict_mode

# Enable airgap mode persistently
ironvcs config set airgap.enabled true

# Enable strict mode
ironvcs config set airgap.strict_mode true

# Disable airgap mode
ironvcs config set airgap.enabled false
```

---

## Security Best Practices

### 1. **Always Enable Audit Logging**

Keep `audit_log = true` in your configuration. Logs provide:
- Compliance evidence
- Incident investigation trails
- Detection of unauthorized access attempts

### 2. **Use Strict Mode for Classified Work**

If your environment prohibits any network connectivity:

```bash
ironvcs config set airgap.strict_mode true
```

This blocks even internal network shares, allowing only USB/removable media.

### 3. **Whitelist Approved Devices**

For maximum control, specify exact USB drive paths or network shares:

```toml
allowed_media = ["/media/approved_usb_001"]
allowed_shares = ["\\\\secure-server\\classified-repos"]
```

### 4. **Combine with FIPS 140-3 Mode**

For federal/military compliance:

```bash
# Enable both airgap and FIPS cryptography
ironvcs config set airgap.enabled true
ironvcs config set fips.enabled true  # (when FIPS CLI is implemented)

# Commits cannot be signed: `commit` has no --sign flag and
# `agent.auto_sign` is accepted but not implemented. Tags can be:
ironvcs commit -m "Classified feature"
ironvcs tag v1.0 --sign --message "Classified feature"
```

### 5. **Physical Security**

- **USB drives**: Use encrypted, FIPS-validated USB drives
- **Storage**: Keep USB media in approved secure containers
- **Destruction**: Follow data destruction protocols (DoD 5220.22-M)

### 6. **Regular Configuration Audits**

```bash
# Periodically review settings
ironvcs config show

# Check audit logs
tail -f ~/.ironvcs/airgap_audit.log
```

---

## Troubleshooting

### "Transport type is blocked"

**Problem**: Attempting to use a network protocol in airgap mode.

```
Error: 🚫 AIRGAP MODE: Transport type Http is blocked.
```

**Solution**: Use a physical transport:
```bash
# Change from HTTP to file://
ironvcs clone file:///mnt/usb/repo.lit

# Or disable airgap mode temporarily
ironvcs clone <url>  # (without --airgapped flag)
```

### "Not in the allowed list"

**Problem**: Path not whitelisted in configuration.

```
Error: 🚫 AIRGAP MODE: Removable media path '/media/usb2' 
is not in the allowed list.
```

**Solution**: Add to `~/.ironvcs/airgap.toml`:
```toml
allowed_media = ["/media/usb1", "/media/usb2"]
```

### "Network shares blocked in strict mode"

**Problem**: Trying to use network shares with `strict_mode = true`.

```
Error: 🚫 AIRGAP STRICT MODE: Network shares are blocked.
```

**Solution**: Either disable strict mode or use USB only:
```bash
ironvcs config set airgap.strict_mode false
```

---

## Comparison: Airgap vs Network Mode

| Feature               | Airgap Mode        | Network Mode                    |
| --------------------- | ------------------ | ------------------------------- |
| HTTP/HTTPS            | ❌ Blocked          | ✅ Allowed (with LAN validation) |
| SSH/SCP               | ❌ Blocked          | ✅ Allowed (with LAN validation) |
| Custom `ironvcs://`       | ❌ Blocked          | ✅ Allowed (LAN only)            |
| USB/Removable         | ✅ Allowed          | ✅ Allowed                       |
| Network Shares        | ✅ Allowed*         | ✅ Allowed                       |
| Local Filesystem      | ✅ Allowed          | ✅ Allowed                       |
| Strict Mode Available | ✅ Yes              | ❌ No                            |
| Audit Logging         | ✅ Yes (transports) | ✅ Yes (network access)          |

\* *Blocked in strict mode*

---

## Implementation Details

### Transport Detection Algorithm

1. **Protocol-based detection** (e.g., `http://`, `ssh://`, `file://`)
2. **Path prefix detection** (e.g., `\\`, `//` for network shares)
3. **Windows API** (`GetDriveTypeW`) for removable drive detection
4. **Mount point analysis** (Linux/macOS: `/media/`, `/mnt/`, `/Volumes/`)

### Removable Media Detection

**Windows**:
- Uses `GetDriveTypeW` API to check drive type
- Detects `DRIVE_REMOVABLE` flag
- Works with USB drives, SD cards, external drives

**Linux/macOS**:
- Checks common mount points: `/media/`, `/mnt/`, `/Volumes/`
- Future: Can integrate with `udisks2` or `diskutil` for enhanced detection

---

## Compliance & Standards

### NIST SP 800-53 Controls

Airgap mode helps satisfy:

- **SC-7 (Boundary Protection)**: Physical isolation from untrusted networks
- **AC-4 (Information Flow Enforcement)**: Control data flow to approved transports
- **AU-2 (Audit Events)**: Log all transport access attempts

### ITAR/EAR Compliance

For controlled technical data:
- Enable **strict mode** for USB-only transfers
- Configure **whitelist** for approved devices
- Maintain **audit logs** for compliance evidence

### DoD Environments

- Compatible with **SIPRNET** air-gapped networks
- Supports **Classified Information Handling**
- Integrates with **FIPS 140-3 cryptography**

---

## Roadmap

### Planned Features

- [ ] **Smart removable media detection** (enhanced device fingerprinting)
- [ ] **USB device whitelisting** by serial number/vendor ID
- [ ] **Automatic repository bundling** for USB transfer
- [ ] **Integrity verification** for USB-transferred data
- [ ] **Tamper detection** for audit logs
- [ ] **Integration with hardware security modules (HSMs)**

---

## See Also

- [CRYPTOGRAPHY.md](CRYPTOGRAPHY.md) - Quantum-resistant cryptography
- [FIPS_140-3_COMPLIANCE.md](FIPS_140-3_COMPLIANCE.md) - Federal cryptographic compliance
- [DEPLOYMENT.md](DEPLOYMENT.md) - Deployment strategies
- [EXAMPLES.md](EXAMPLES.md) - Usage examples

---

## Support

For issues or questions about airgap mode:

1. Check audit logs: `~/.ironvcs/airgap_audit.log`
2. Review configuration: `ironvcs config show`
3. Test transport detection: `ironvcs --airgapped clone <test-path>`

**Security Note**: Never disable airgap mode in environments that require physical isolation. This is a critical security control.
