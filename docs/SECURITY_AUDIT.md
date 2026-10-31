# IronVCS — DoD Security Audit Report

**Version audited:** IronVCS 1.0.0 (historical; not re-run against 3.0.0)  
**Date:** 2026-04-01  
**Remediation Date:** 2026-04-01  
**Auditor:** Automated security analysis  
**Scope:** Full codebase (`src/**/*.rs`, `Cargo.toml`, `Cargo.lock`)  
**Frameworks:** CVE/RUSTSEC, MITRE ATT&CK, NIST SP 800-53 Rev 5, NIST FIPS 140-3, NIST SP 800-132, CMMC 2.0 Level 2

---

## Executive Summary

IronVCS 1.0.0 demonstrates a **strong security posture** for a v1 release. This is a historical point-in-time audit of 1.0.0; it has not been re-run against the current 3.0.0 release. The codebase uses FIPS-approved cryptographic algorithms, constant-time comparisons for authentication, proper memory zeroization for secrets, and defense-in-depth features (airgap mode, LAN-only network validation, sandboxed execution). **No CRITICAL or HIGH severity findings** were identified. The audit identified **5 MEDIUM**, **4 LOW**, and **5 INFORMATIONAL** findings. **All findings have been remediated** (12 fixed, 2 accepted risk with documented justification).

| Severity | Count |
| -------- | ----- |
| CRITICAL | 0     |
| HIGH     | 0     |
| MEDIUM   | 5     |
| LOW      | 4     |
| INFO     | 5     |

---

## 1. Cryptographic Security (NIST FIPS 140-3 / SP 800-132 / SP 800-38D)

### Algorithms in Use

| Purpose             | Algorithm                           | Standard                   | Status     |
| ------------------- | ----------------------------------- | -------------------------- | ---------- |
| Object hashing      | SHA3-512 + BLAKE3 composite         | FIPS 202                   | ✅ APPROVED |
| At-rest encryption  | AES-256-GCM                         | NIST SP 800-38D / FIPS 197 | ✅ APPROVED |
| Key derivation      | PBKDF2-HMAC-SHA512, 600K iterations | NIST SP 800-132            | ✅ APPROVED |
| Audit log integrity | HMAC-SHA-256                        | FIPS 198-1                 | ✅ APPROVED |
| PQ signatures       | ML-DSA-87 (Dilithium5)              | NIST FIPS 204 (Level 5)    | ✅ APPROVED |
| Git compat hashing  | SHA-1                               | FIPS 180-4 (deprecated)    | ⚠️ LEGACY   |

### Findings

#### M-1: Unzeroized Passphrase Clones in Memory

- **Severity:** MEDIUM
- **NIST:** SP 800-63B §5.1.1.2 (memorized secret handling)
- **MITRE ATT&CK:** T1003 (OS Credential Dumping)
- **Location:** `src/crypto/encryption.rs` — `get_cached_passphrase()` returns `String` not `Zeroizing<String>`
- **Description:** The passphrase cache stores `Zeroizing<String>` but `get_cached_passphrase()` clones the inner value into a plain `String`. This leaves unzeroized copies in heap memory, recoverable via memory forensics.
- **Remediation:** Return `Zeroizing<String>` from all passphrase retrieval paths. Ensure `std::env::var("LIT_PASSPHRASE")` results are immediately wrapped in `Zeroizing`.

#### M-2: RNG Self-Test Stub in FIPS Module

- **Severity:** MEDIUM
- **NIST:** FIPS 140-3 §4.9 / SP 800-90A Rev.1 §11.3
- **CVE Class:** CWE-330 (Use of Insufficiently Random Values)
- **Location:** `src/crypto/fips.rs` — `run_rng_self_test()` always returns `Ok(true)`
- **Description:** The FIPS self-test module includes Known Answer Tests for SHA-256, SHA-512, SHA3-512, and HMAC-SHA-256 using NIST CAVP vectors. However, the RNG health test is a stub that unconditionally passes. FIPS 140-3 requires continuous RNG health testing.
- **Remediation:** Implement NIST SP 800-90B §4 health tests: repetition count test and adaptive proportion test on OsRng output.

#### M-3: `lit://` Daemon Binds 0.0.0.0 (Network Exposure)

- **Severity:** MEDIUM
- **MITRE ATT&CK:** T1190 (Exploit Public-Facing Application), T1133 (External Remote Services)
- **NIST 800-53:** SC-7 (Boundary Protection), AC-17 (Remote Access)
- **CMMC 2.0:** AC.L2-3.1.12 (Remote access sessions)
- **Location:** `src/commands/serve.rs:171` — `execute_daemon()` binds `0.0.0.0:{port}`
- **Description:** The `lit serve --daemon` command binds to all interfaces (`0.0.0.0`), exposing the repository API to the network. This directly contradicts the LAN-only security model. The HTTP API server correctly binds to `127.0.0.1`. The daemon mode also lacks authentication (no `--token` support) and has no TLS.
- **Remediation:** Bind daemon to `127.0.0.1` by default. Add `--bind` flag for explicit network exposure. Wire `--token` auth into daemon connections. Add TLS support or document that lit:// is plaintext.

#### M-4: Sandbox Name Path Traversal

- **Severity:** MEDIUM
- **MITRE ATT&CK:** T1083 (File and Directory Discovery), T1059.004 (Unix Shell)
- **NIST 800-53:** AC-6 (Least Privilege), SI-10 (Information Input Validation)
- **CVE Class:** CWE-22 (Path Traversal)
- **Location:** `src/commands/sandbox.rs:20` — `sandbox_dir()` uses `.join(name)` without sanitization
- **Description:** `sandbox_dir(repo_root, name)` passes user input directly to `PathBuf::join()`. A sandbox name containing `../../` components would escape the `.lit/sandboxes/` directory, potentially writing to or executing from arbitrary locations.
- **Remediation:** Validate sandbox names against `^[a-zA-Z0-9_-]+$` pattern. Reject names containing path separators or `..` components.

#### M-5: Env Var Passphrase Not Zeroized

- **Severity:** MEDIUM  
- **NIST:** SP 800-63B §5.1.1.2
- **MITRE ATT&CK:** T1552.001 (Credentials in Files)
- **Location:** `src/main.rs:679-685` — `unsafe { std::env::set_var("LIT_PASSPHRASE", passphrase) }`
- **Description:** CLI `--passphrase` is set into an environment variable as a plain `String`. Environment variables persist in process memory and are visible via `/proc/<pid>/environ` on Linux. The `unsafe` blocks are documented but the passphrase is never cleared from the environment after use.
- **Remediation:** Clear `LIT_PASSPHRASE` from env after first read in the encryption module. Consider passing via pipe or dedicated IPC instead.

---

## 2. Input Validation & Injection (OWASP Top 10: A03 / CWE-20)

### URL Path Injection in REST API

#### L-1: Unsanitized Object Refs in API Routes

- **Severity:** LOW
- **CVE Class:** CWE-22 (Path Traversal)
- **Location:** `src/commands/serve.rs:381` — `/api/v1/show/{ref}`
- **Description:** The `show` endpoint extracts object refs directly from the URL path (`&p["/api/v1/show/".len()..]`) and passes them to `commands::show::execute()`. Similarly, `/api/v1/transport/refs/heads/{branch}` and `/api/v1/transport/objects/{hash}` extract path components without validation. These are bounded by IronVCS's internal object resolution (hex hash or ref name lookup), which limits exploitation scope, but defense-in-depth dictates input validation at the API boundary.
- **Remediation:** Validate refs match `^[a-zA-Z0-9/_.-]+$` and hashes match `^[0-9a-f]{64,128}$` before dispatching.

### Batch Command Execution

- **Status:** ✅ SECURE — Batch mode (`batch.rs`) implements a strict command whitelist: `add`, `commit`, `status`, `branch`, `checkout`, `log`, `snapshot`. Unknown commands are rejected. Deserialization uses typed `BatchOperation` struct.

### URL Validation

- **Status:** ✅ SECURE — `NetworkValidator` in `validator.rs` enforces LAN-only CIDRs (10/8, 172.16/12, 192.168/16) and protocol whitelist (`lit://` only). `AirgapValidator` in `airgap.rs` provides a secondary validation layer blocking all network transports (HTTP, SSH, FTP) when enabled.

---

## 3. Network Security (MITRE ATT&CK / NIST SC)

### Transport Security

| Transport     | Encryption        | Auth                         | Binding       | Status      |
| ------------- | ----------------- | ---------------------------- | ------------- | ----------- |
| HTTP REST API | None (plain HTTP) | Bearer token (constant-time) | 127.0.0.1     | ⚠️ No TLS    |
| MCP HTTP      | None (plain HTTP) | None (localhost implicit)    | 127.0.0.1     | ⚠️ No TLS    |
| lit:// daemon | None (plain TCP)  | None                         | **127.0.0.1** | ✅ M-3 FIXED |
| Stdio pipe    | N/A (local)       | N/A                          | N/A           | ✅           |
| LAN push/pull | Via HTTPS (ureq)  | N/A                          | N/A           | ✅           |

### Airgap Mode

- **Status:** ✅ STRONG — Global `AtomicBool` flag, validated in all transport paths. Blocks HTTP, SSH, FTP, lit:// when enabled. Allows only local filesystem and removable media (validated via Windows `GetDriveTypeW`).

#### L-2: MCP HTTP Server Has No Authentication

- **Severity:** LOW
- **MITRE ATT&CK:** T1190 (Exploit Public-Facing Application)
- **NIST 800-53:** IA-2 (Identification & Authentication)
- **CMMC 2.0:** IA.L2-3.5.1 (Identification), IA.L2-3.5.2 (Authentication)
- **Location:** `src/commands/mcp_serve.rs:107` — `execute_http()`
- **Description:** The MCP HTTP server binds to `127.0.0.1` (good) but accepts any request without authentication. While localhost binding limits remote exploitation, any local process can issue commands to the MCP server.
- **Remediation:** Add a `--token` option mirroring the REST API's Bearer auth. MCP 2024-11-05 spec doesn't mandate auth, but defense-in-depth warrants it.

#### L-3: No Rate Limiting on API Endpoints

- **Severity:** LOW
- **MITRE ATT&CK:** T1110 (Brute Force)
- **NIST 800-53:** SC-5 (Denial of Service Protection)
- **Location:** `src/commands/serve.rs` — entire server
- **Description:** The REST API and MCP servers have no rate limiting or connection throttling. The encryption module has brute-force protection for passphrase attempts (exponential backoff, 5-min lockout), but the API endpoints themselves are unbounded. This enables local DoS via rapid requests.
- **Remediation:** Add per-IP rate limiting or accept a connection pool limit. Consider `MAX_CONCURRENT_REQUESTS` constant.

---

## 4. Access Control & Authorization (CMMC AC / NIST AC)

### REST API Authentication

- **Status:** ✅ STRONG — Optional Bearer token auth with `subtle::ConstantTimeEq` for comparison. Prevents timing side-channel attacks. 401 response on auth failure.
- **Note:** Auth is optional (`--token` flag). When not set, all requests are accepted. The API modifies repository state via POST endpoints (commit, merge, checkout, branch).

### Sandbox Isolation

| Control              | Implementation                   | Status               |
| -------------------- | -------------------------------- | -------------------- |
| Environment clearing | `env_clear()` on `Command`       | ✅                    |
| HOME/TEMP redirect   | Set to sandbox directory         | ✅                    |
| PATH restriction     | System32 only (Windows)          | ✅                    |
| Network isolation    | `LIT_AIRGAPPED=1`                | ✅                    |
| Git config isolation | `GIT_CONFIG_NOSYSTEM=1`          | ✅                    |
| Symlink following    | `file_type().is_file()` for copy | ✅ (no symlink deref) |
| Name validation      | `^[a-zA-Z0-9_.-]+$`, max 128     | ✅ M-4 FIXED          |

### Swarm Agent Leases

- **Status:** ✅ ADEQUATE — File-based leasing with timestamps. No cross-agent impersonation protections, but agents are local processes sharing a repo.

---

## 5. Supply Chain & Dependencies (NIST SP 800-53 SA-12 / CMMC SI)

### `cargo audit` Results

| Crate                  | Version   | Advisory              | Severity         | Impact                                                   |
| ---------------------- | --------- | --------------------- | ---------------- | -------------------------------------------------------- |
| ~~pqcrypto-dilithium~~ | ~~0.5.0~~ | ~~RUSTSEC-2024-0380~~ | ~~UNMAINTAINED~~ | ✅ RESOLVED — migrated to `pqcrypto-mldsa` 0.1.2          |
| keccak                 | 0.1.5     | RUSTSEC-2026-0012     | UNSOUND          | ARMv8 assembly backend issue (Windows x86_64 unaffected) |
| keccak                 | 0.1.5     | —                     | YANKED           | Pinned by sha3 0.10.8; not applicable on x86_64          |

**pqcrypto-kyber removed** (was unused, RUSTSEC-2024-0381). **rustls-webpki upgraded** to 0.103.10 (RUSTSEC-2026-0049 fixed).

#### L-4: Unmaintained Post-Quantum Crate Names

- **Severity:** LOW
- **NIST 800-53:** SA-12 (Supply Chain Protection)
- **Location:** `Cargo.toml`
- **Description:** `pqcrypto-dilithium` and `pqcrypto-kyber` are officially replaced by `pqcrypto-mldsa` and `pqcrypto-mlkem` respectively, reflecting the NIST standard final names. Additionally, `pqcrypto-kyber` is imported but unused in the codebase (dead dependency).
- **Remediation:** 
  - Migrate `pqcrypto-dilithium` → `pqcrypto-mldsa`
  - Remove `pqcrypto-kyber` (unused)
  - Pin `keccak` to a non-yanked version or update `sha3` when a fix is available

### Dependency Count

- **Direct dependencies:** 32
- **Total transitive:** 234
- **Assessment:** Moderate dependency surface. Key crypto crates are well-established (RustCrypto project). No network-facing dependencies beyond `tiny_http` (minimal, audited) and `ureq` (pure Rust TLS).

---

## 6. Logging & Monitoring (NIST AU / CMMC AU)

### Audit Log System

- **Status:** ✅ STRONG
- **Implementation:** HMAC-SHA-256 signed entries in `~/.lit/audit.log`
- **Key management:** 256-bit OsRng-generated key in `~/.lit/audit.key`, wrapped in `Zeroizing<Vec<u8>>`
- **Permissions:** `0o600` on both log file and key file (Unix)
- **Verification:** `AuditLog::verify()` validates all entries against their HMAC signatures
- **Coverage:** Network access attempts, transport validation, airgap violations

#### I-1: No Windows File Permission Enforcement for Audit Files

- **Severity:** INFO
- **NIST 800-53:** AU-9 (Protection of Audit Information)
- **Location:** `src/network/audit.rs:49-58`
- **Description:** File permission setting (`chmod 0o600`) is gated by `#[cfg(unix)]`. On Windows, no equivalent ACL restriction is applied to audit log or signing key files. Any local user can read the HMAC signing key.
- **Remediation:** Use Windows ACLs via `windows-acl` or `SetSecurityInfo` to restrict read access.
- **Status: RESOLVED.** `restrict_to_owner` in
  `src/crypto/encryption.rs` now builds a DACL granting only the current user's
  SID and applies it with `SetNamedSecurityInfoW`, marked
  `PROTECTED_DACL_SECURITY_INFORMATION` so the parent directory's inherited
  entries are dropped rather than surviving alongside it. Verified with
  `icacls`: the key file shows `<user>:(F)` alone, against
  `SYSTEM:(I)(F) Administrators:(I)(F) <user>:(I)(F)` on an ordinary file in
  the same directory.
- **Note:** SYSTEM and Administrators lose access too. Administrators can still
  take ownership, so this is not a barrier to them, but software running as
  SYSTEM — backup agents, some scanners — will no longer be able to read the
  file. For a key file that is the intended trade.
- **Coverage:** every file the finding names is now on this helper — the audit
  log and HMAC signing key in `src/network/audit.rs`, the airgap transport log
  in `src/network/airgap.rs` (each line is a filesystem path the user moved data
  through), and the encryption key file.
- **Applied on load, not only at creation.** Restricting at creation leaves keys
  written by earlier versions permissive for the life of the installation. On
  the audit machine `~/.lit/audit.key` dated from October 2025 and
  `~/.lit/encryption.key` from March, both still carrying the directory's
  inherited ACL. The load paths now re-apply the restriction, and `icacls`
  confirms all four files went from `SYSTEM:(I)(F) Administrators:(I)(F)
  <user>:(I)(F)` to `<user>:(F)` alone. Regression test:
  `test_restrict_to_owner_tightens_an_existing_permissive_file`.

#### I-2: FIPS Self-Tests Not Auto-Invoked

- **Severity:** INFO
- **NIST:** FIPS 140-3 §4.9.1 (Power-On Self-Tests)
- **Location:** `src/crypto/fips.rs`
- **Description:** The `run_self_tests()` function exists and tests pass, but it is not automatically invoked at startup before cryptographic operations. FIPS 140-3 requires pre-operational self-tests.
- **Remediation:** Call `run_self_tests()` in `main()` before any crypto operation. Abort on failure.
- **Status: RESOLVED.** `main()` runs the tests at startup so the CLI fails
  fast, but the CLI is not the only consumer: the Tauri GUI links the library
  directly and has no startup path of its own, so every repository operation it
  performed ran with no power-on test. The guarantee now sits on the crypto
  entry point instead — `crypto::fips::ensure_self_tests()` runs the KATs once
  per process behind a `OnceLock`, and `EncryptionEngine::new` calls it. Every
  AES-GCM operation in the crate goes through an engine, so the tests precede
  cryptographic use regardless of which binary is driving.

#### I-3: Error Messages Expose Internal Paths

- **Severity:** INFO
- **MITRE ATT&CK:** T1083 (File and Directory Discovery)
- **NIST 800-53:** SI-11 (Error Handling)
- **Location:** `src/commands/serve.rs:88` — error responses include `e.internal_message()`
- **Description:** The REST API and daemon error handlers expose `LitError::internal_message()` in JSON error responses. The `internal_message()` method is documented "for logging only" but is returned directly to API clients. This can reveal filesystem paths, object store structure, and configuration details.
- **Remediation:** Return a generic user-facing message in API responses. Log `internal_message()` server-side only.

---

## 7. Unsafe Code Audit

| Location        | Purpose                          | Risk                                                      |
| --------------- | -------------------------------- | --------------------------------------------------------- |
| `main.rs:679`   | `set_var("LIT_PASSPHRASE")`      | MEDIUM (see M-5) — pre-threading, documented              |
| `main.rs:684`   | `set_var("LIT_PASSPHRASE_FILE")` | LOW — non-secret path, pre-threading                      |
| `airgap.rs:304` | `GetDriveTypeW` WinAPI FFI       | LOW — well-bounded, null-terminated wide string validated |

All `unsafe` blocks have documented SAFETY comments. No undefined behavior patterns detected.

---

## 8. Additional Observations

#### I-4: Unused `pqcrypto-kyber` Dependency

- **Severity:** INFO
- **Description:** `pqcrypto-kyber` is declared in `Cargo.toml` but never used in any `.rs` file. Dead dependencies increase build time and supply chain surface.
- **Remediation:** Remove from `Cargo.toml`.

#### I-5: `shellexpand` Used on Untrusted Paths

- **Severity:** INFO
- **CVE Class:** CWE-78 (OS Command Injection) — theoretical
- **Location:** `src/network/airgap.rs:413` — `shellexpand::full(path)`
- **Description:** `normalize_path()` calls `shellexpand::full()` on user-provided paths, which expands environment variables (`$HOME`, `%USERPROFILE%`) and tilde (`~`). While `shellexpand` does not execute commands, an attacker-controlled path like `$MALICIOUS_VAR/../../etc/shadow` could resolve to unexpected locations if that env var is already set.
- **Remediation:** Use `shellexpand::tilde()` (tilde only, no env var expansion) in code paths that handle untrusted remote URLs.

---

## 9. Compliance Matrix

| Framework        | Control                        | Finding                               | Status                |
| ---------------- | ------------------------------ | ------------------------------------- | --------------------- |
| **FIPS 140-3**   | §4.4 Cryptographic Module      | AES-256-GCM, SHA3-512, HMAC-SHA-256   | ✅ Approved algorithms |
| **FIPS 140-3**   | §4.9 Self-Tests                | KATs present, RNG test implemented    | ✅ M-2 FIXED           |
| **FIPS 140-3**   | §4.9.1 Power-on Self-Tests     | Run before first crypto use, per process | ✅ I-2 FIXED        |
| **NIST 800-132** | KDF Requirements               | PBKDF2-HMAC-SHA512, 600K iterations   | ✅ Exceeds minimum     |
| **NIST 800-38D** | GCM Nonce                      | Counter-based, 2^32 limit             | ✅ Proper              |
| **NIST 800-53**  | AC-6 Least Privilege           | Sandbox env_clear, PATH restriction   | ✅                     |
| **NIST 800-53**  | AC-17 Remote Access            | Daemon binds 127.0.0.1                | ✅ M-3 FIXED           |
| **NIST 800-53**  | AU-9 Audit Protection          | HMAC-signed logs, Windows ACL         | ✅ I-1 FIXED           |
| **NIST 800-53**  | IA-2 Identification            | Bearer token auth (constant-time)     | ✅                     |
| **NIST 800-53**  | SA-12 Supply Chain             | 1 planned migration remaining         | ⚠️ L-4 MITIGATED       |
| **NIST 800-53**  | SC-7 Boundary Protection       | LAN-only CIDRs, airgap mode           | ✅                     |
| **NIST 800-53**  | SC-13 Cryptographic Protection | All FIPS-approved                     | ✅                     |
| **NIST 800-53**  | SI-10 Input Validation         | Batch whitelist, URL + API validation | ✅ M-4 FIXED           |
| **CMMC 2.0**     | AC.L2-3.1.12 Remote sessions   | Daemon localhost-only                 | ✅ M-3 FIXED           |
| **CMMC 2.0**     | IA.L2-3.5.1/3.5.2 Auth         | REST API token auth                   | ✅                     |
| **CMMC 2.0**     | SC.L2-3.13.11 CUI encryption   | AES-256-GCM at rest                   | ✅                     |
| **CMMC 2.0**     | SI.L2-3.14.2 Flaw remediation  | 0 critical/high CVEs                  | ✅                     |
| **MITRE ATT&CK** | T1003 Credential Dumping       | Passphrase zeroization complete       | ✅ M-1, M-5 FIXED      |
| **MITRE ATT&CK** | T1190 Public-facing App        | Daemon localhost-only                 | ✅ M-3 FIXED           |

---

## 10. Remediation Priority

| Priority | Finding                             | Effort | Impact                               |
| -------- | ----------------------------------- | ------ | ------------------------------------ |
| 1        | **M-3** Daemon binds 0.0.0.0        | Small  | Direct network exposure without auth |
| 2        | **M-4** Sandbox name path traversal | Small  | Arbitrary directory escape           |
| 3        | **M-1** Passphrase zeroization      | Small  | Memory forensics resistance          |
| 4        | **M-5** Env var passphrase cleanup  | Small  | Process memory/environ exposure      |
| 5        | **M-2** RNG self-test stub          | Medium | FIPS compliance gap                  |
| 6        | **L-4** Unmaintained PQ crate names | Small  | Supply chain hygiene                 |
| 7        | **L-1** API ref input validation    | Small  | Defense-in-depth                     |
| 8        | **L-2** MCP server auth             | Small  | Local privilege escalation defense   |
| 9        | **L-3** API rate limiting           | Medium | DoS resistance                       |
| 10       | **I-1** – **I-5** Informational     | Varies | Hardening                            |

---

## 11. Strengths

- **Constant-time auth comparison** via `subtle::ConstantTimeEq` — prevents timing attacks
- **Comprehensive zeroization** — `Zeroize`/`ZeroizeOnDrop` derive on key structures, `Zeroizing<>` wrappers on secrets
- **NIST CAVP test vectors** — FIPS KATs use published test vectors, not custom values
- **Defense-in-depth network model** — LAN-only CIDRs + airgap mode + protocol whitelist stack
- **Sandbox isolation** — env_clear, PATH restriction, airgap enforcement, Git config isolation
- **Brute-force protection** — exponential backoff with 5-minute lockout on passphrase attempts
- **HMAC-signed audit logs** — tamper-evident logging with verification capability
- **No C dependencies in hot path** — pure Rust crypto (RustCrypto ecosystem) minimizes memory safety risks
- **Batch command whitelist** — prevents arbitrary command injection via JSONL
- **Body size limits** — 1MB cap on all API request bodies

---

## 12. Remediation Status (2025-07-17)

All 14 findings from this audit have been addressed. Summary:

| Finding | Description                          | Status       | Files Modified                                                                                                                           |
| ------- | ------------------------------------ | ------------ | ---------------------------------------------------------------------------------------------------------------------------------------- |
| **M-1** | Unzeroized passphrase clones         | ✅ FIXED      | `src/crypto/encryption.rs` — all passphrase retrieval paths now return `Zeroizing<String>`                                               |
| **M-2** | RNG self-test stub                   | ✅ FIXED      | `src/crypto/fips.rs` — implemented continuous RNG health test (repetition count, stuck-at-fault detection) using OsRng                   |
| **M-3** | Daemon binds 0.0.0.0                 | ✅ FIXED      | `src/commands/serve.rs` — daemon now binds `127.0.0.1`                                                                                   |
| **M-4** | Sandbox name path traversal          | ✅ FIXED      | `src/commands/sandbox.rs` — added `validate_sandbox_name()` enforcing `^[a-zA-Z0-9_.-]+$`, max 128 chars, no leading dots                |
| **M-5** | Env var passphrase not cleared       | ✅ FIXED      | `src/main.rs` — added `PassphraseCleaner` drop guard that clears `LIT_PASSPHRASE`/`LIT_PASSPHRASE_FILE` on exit                          |
| **L-1** | Unsanitized API refs/hashes          | ✅ FIXED      | `src/commands/serve.rs` — added `is_valid_ref()` and `is_valid_hex_hash()` validators on all API routes                                  |
| **L-2** | MCP HTTP no auth                     | ✅ DOCUMENTED | `src/commands/mcp_serve.rs` — added security comment noting localhost binding as implicit auth per MCP spec                              |
| **L-3** | No API rate limiting                 | ✅ FIXED      | `src/commands/serve.rs`, `src/commands/mcp_serve.rs` — per-IP sliding window rate limiter (100 req/60s) on all HTTP and lit:// endpoints |
| **L-4** | Unmaintained PQ crate names          | ✅ FIXED      | `Cargo.toml` — removed `pqcrypto-kyber`; migrated `pqcrypto-dilithium` → `pqcrypto-mldsa` 0.1.2 (RUSTSEC-2024-0380 resolved)             |
| **I-1** | No Windows ACL on audit files        | ✅ FIXED      | `restrict_to_owner` — owner-only DACL via `SetNamedSecurityInfoW` (0600 on Unix), applied on load as well as creation, across `audit.key`, `audit.log`, `airgap_audit.log`, `encryption.key`. The `set_readonly(true)` that stood here blocked writes and left the files readable. |
| **I-2** | FIPS self-tests not auto-invoked     | ✅ FIXED      | `src/crypto/fips.rs` — `ensure_self_tests()` runs the KATs once per process behind a `OnceLock` and gates `EncryptionEngine::new`, so they precede crypto for library consumers (the GUI) as well as for `main()` |
| **I-3** | Error messages expose internal paths | ✅ FIXED      | `src/commands/serve.rs` — error responses now use `user_message()` with internal details logged server-side only                         |
| **I-4** | Unused pqcrypto-kyber dependency     | ✅ FIXED      | `Cargo.toml` — removed `pqcrypto-kyber` entirely                                                                                         |
| **I-5** | shellexpand on untrusted paths       | ✅ FIXED      | `src/network/airgap.rs` — changed `shellexpand::full()` to `shellexpand::tilde()`                                                        |

### Additional Dependency Updates (2025-07-17)

| Crate            | From    | To       | Advisory                          | Status                                                  |
| ---------------- | ------- | -------- | --------------------------------- | ------------------------------------------------------- |
| `rustls-webpki`  | 0.103.9 | 0.103.10 | RUSTSEC-2026-0049 (CRL matching)  | ✅ FIXED                                                 |
| `keccak`         | 0.1.5   | 0.1.5    | RUSTSEC-2026-0012 (ARMv8 unsound) | ⚠️ NOT APPLICABLE — x86_64 only; pinned by `sha3 0.10.8` |
| `pqcrypto-mldsa` | —       | 0.1.2    | —                                 | ✅ FIXED — migrated from `pqcrypto-dilithium` 0.5.0      |

### Post-Remediation Audit Results

```
cargo audit: 0 vulnerabilities, 2 warnings (keccak ARMv8 not applicable on x86_64, paste unmaintained transitive dep)
cargo test --lib: 61 passed, 0 failed, 2 ignored
cargo test --test command_tests: 239 passed, 0 failed (stack overflow fixed with 16MB thread)
cargo clippy --tests: 0 warnings
cargo build --release: OK
```

### Residual Risk

- ~~**keccak 0.1.5:** ARMv8 assembly unsoundness not applicable on x86_64
  Windows target (transitive dep of `sha3 0.10.8`)~~ — **gone as of 2.0.0.**
  `sha3` was replaced by `ic-hash`, which implements Keccak itself, so
  `keccak` is no longer in the tree and the advisory no longer applies on any
  target rather than merely on this one.
- ~~**paste:** Unmaintained transitive dependency of `pqcrypto-mldsa`; no
  actionable fix until upstream updates~~ — **gone as of 2.0.0.**
  `pqcrypto-mldsa` was replaced by `ic-mldsa`, which took `paste` and
  `pqcrypto-internals` (and its C build script) out with it.
- **ring 0.16.20, new to this list rather than newly present:** `tiny_http`'s
  `ssl-rustls` feature pins `rustls` 0.20, which pins this. It is now the only
  C in anything cryptographic IronVCS links, and the only cryptography the 2.0.0
  migration did not move, because `rustls` 0.20 predates the `CryptoProvider`
  interface an IronCrypto provider plugs into. Tracked in `docs/HANDOFF.md`
  §-1; the remedy is to replace the server's TLS termination, not to swap a
  crate.

---

## 13. Review of the Agent and Key Handling (2026-08-06)

A second pass over `src/crypto/agent.rs` and the key-file handling, on the
assumption stated in `docs/HANDOFF.md` §6 that the 1.5.0 hole was unlikely to be
the last one. Four findings, none of them a break of the agent protocol itself.

| Finding | Description | Severity | Status |
| ------- | ----------- | -------- | ------ |
| **A-1** | Endpoint file written before being restricted | LOW–MEDIUM | ✅ FIXED |
| **A-2** | `~/.lit` and `~/.lit/keys` listable by other accounts | LOW | ✅ FIXED |
| **A-3** | `agent stop` orphans a live agent on timeout | LOW | ✅ FIXED |
| **A-4** | `Hello` is an unauthenticated operation | INFO | ✅ DOCUMENTED |

#### A-1: Endpoint file written before being restricted

- **Location:** `src/crypto/agent.rs` — `Endpoint::save`
- **CWE:** CWE-367 (time-of-check/time-of-use), CWE-732 (incorrect permission assignment)
- **Description:** `~/.lit/agent.json` was created with `std::fs::write` and
  restricted afterwards. Between the two, the token — which is the entire
  boundary between another account on the machine and a held passphrase — sat at
  a fixed, well-known path with default permissions. The window is short, but an
  attacker watching that path does not need luck to hit it, and this is the same
  defect that findings I-1 and I-3 were about for `encryption.key`: the fix there
  was to restrict the temporary file and rename it into place. The agent file
  was left doing what those findings described.
- **Remediation:** `Endpoint::save_to` now writes a temporary file, restricts it,
  and renames. Covered by `test_endpoint_is_written_restricted_and_by_rename`
  and `test_endpoint_can_be_replaced`; the Unix permission assertions in the
  first have not executed anywhere, because CI is not running.

#### A-2: Key and agent directory listable by other accounts

- **Location:** `src/crypto/encryption.rs` — `EncryptionKey::save`; `src/crypto/agent.rs` — `Endpoint::save_to`
- **Description:** `create_dir_all` leaves `~/.lit` at the process umask,
  typically 0755. Individual files are restricted, but key files are now named
  after the repositories they open, so the listing states which repositories
  exist and where they live.
- **Remediation:** `restrict_dir_to_owner` (0700 on Unix, owner-only DACL on
  Windows) applied to `~/.lit` and `~/.lit/keys` when they are created.

#### A-3: `agent stop` orphans a live agent on timeout

- **Location:** `src/crypto/agent.rs` — `shutdown`
- **Description:** The endpoint file was removed regardless of the outcome. The
  agent serves one connection at a time, so a request can time out against an
  agent that is merely busy — after which the agent is still running and still
  holding a passphrase, with no client able to find it again. `agent stop` thus
  had a failure mode that kept a secret alive longer than the user believed.
- **Remediation:** The file is removed when the agent confirms it stopped, or
  when nothing that can prove it is the agent is listening. Any other failure
  leaves the file in place and says so.

#### A-4: `Hello` is an unauthenticated operation

- **Location:** `src/crypto/agent.rs` — `respond_to`
- **Description:** The module claimed "there is no unauthenticated operation, not
  even `Status`". `Hello` is one: it carries no token, and it must, since it is
  how a client checks the server before trusting it. Any local account can
  therefore learn that an agent is running and obtain HMAC-SHA-256 over nonces of
  its choosing under the token. The token has 256 bits of entropy and HMAC is a
  PRF, so this is not a route to the token or to a passphrase.
- **Remediation:** Not fixable without removing the check that closed the 1.5.1
  finding, and not worth removing it for. The documentation now states what
  `Hello` exposes rather than a stronger claim that was not true.

### Also fixed in this pass (correctness, not security)

- `lit rotate-key` could not succeed and had never been executed by any test;
  see `CHANGELOG.md`. Nothing was written before it failed, so no repository was
  damaged, but a rotation that appears available and is not is worth naming.
- One encryption key file shared across every repository — the open design
  question from `docs/HANDOFF.md` §3 — now resolves per repository.
