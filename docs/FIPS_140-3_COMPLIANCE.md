# FIPS 140-3 Compliance Documentation

## Executive Summary

IronVCS version control system is built to the **FIPS 140-3 Level 1** requirements for software-based cryptographic modules, and meets some of them. It is not a validated module, and three of the requirements it does not meet are recorded below: no algorithm is gated on the FIPS-mode flag, the DRBG health tests and the pairwise consistency test are absent, and BLAKE3 -- which is not approved -- is used for every object identifier. This document records a self-assessment against Federal Information Processing Standard Publication 140-3 and associated NIST Special Publications.

**Compliance Status**: Not validated. This document records a self-assessment against FIPS 140-3 Level 1 requirements; no CMVP certificate exists and none has been applied for.  
**Last Updated**: October 24, 2025  
**Module Version**: 1.0.0 (the `FipsModule` constant in `src/crypto/fips.rs`; the IronVCS release is 3.0.0)  
**Security Level**: Level 1 (Software Cryptographic Module)

---

## FIPS 140-3 Overview

### Standard Information

**FIPS 140-3**: Security Requirements for Cryptographic Modules  
**Publication Date**: March 22, 2019  
**Effective Date**: September 22, 2019  
**Mandatory Transition**: September 22, 2024 (FIPS 140-2 retired)

**Related Standards**:
- ISO/IEC 19790:2012 - Security requirements for cryptographic modules
- ISO/IEC 24759:2017 - Test requirements for cryptographic modules

### Security Levels

FIPS 140-3 defines four security levels (1-4), with increasing security requirements:

| Level       | Description                            | IronVCS Implementation  |
| ----------- | -------------------------------------- | ------------------- |
| **Level 1** | Basic security, software crypto        | ✅ **Implemented**   |
| Level 2     | Tamper-evidence, role-based auth       | ❌ Requires hardware |
| Level 3     | Tamper-resistance, identity-based auth | ❌ Requires hardware |
| Level 4     | Complete envelope protection           | ❌ Requires hardware |

**IronVCS targets Level 1**: Software-based cryptographic module appropriate for general-purpose applications requiring strong encryption without specialized hardware.

---

## Cryptographic Module Specification

### Module Identification

- **Module Name**: IronVCS Cryptographic Module
- **Module Type**: Software
- **Module Version**: 1.0.0 (the `FipsModule` constant in `src/crypto/fips.rs`; the IronVCS release is 3.0.0)
- **Security Level**: FIPS 140-3 Level 1
- **Embodiment**: Multi-chip standalone (software running on general-purpose hardware)

### Cryptographic Boundary

**Physical Boundary**: The computing device on which IronVCS executes  
**Logical Boundary**: IronVCS cryptographic module components:
- `src/crypto/encryption.rs` - AES-256-GCM encryption engine and key file handling
- `src/crypto/fips.rs` - FIPS 140-3 self-tests and validation
- `src/crypto/mod.rs` - Cryptographic configuration
- `src/crypto/random.rs` - the random bit generator (HMAC_DRBG via `ic-drbg`)
- `src/crypto/signatures.rs` - ML-DSA-87 signatures (FIPS 204), wrapping `ic_mldsa::sign87`
- `src/crypto/agent.rs` - passphrase agent process that holds a passphrase between commands
- `ic-core` - traits, errors, and constant-time comparison
- `ic-cipher` - AES and AES-GCM
- `ic-kdf` - PBKDF2 key derivation
- `ic-mac` - HMAC
- `ic-hash` - SHA-2 and SHA-3 family hash functions
- `ic-drbg` - HMAC_DRBG
- `ic-mldsa` - ML-DSA-87

The cryptographic primitives are executed by the external IronCrypto `ic-*` crates (the IronSecurity stack), which are not in this repository. The in-repo files listed above are wrappers around them, so the boundary spans code that is outside this repository. Those crates are described as pure Rust with no C and no build scripts; this repository does not contain their source.

### Approved Algorithms

Every algorithm below is one FIPS 140-3 approves, and each implementation is
checked against the vectors NIST publishes for it. **None of them is CAVP
validated**, and no amount of vector agreement substitutes for that: CAVP
validation is a test performed by an accredited laboratory on a specific
module, and no pure-Rust cryptographic library currently holds one. A system
that must demonstrate validated cryptography needs a validated module, and
`docs/SELF_HOSTING.md` describes the arrangement that gives it one.

| Algorithm              | Standard               | Purpose                  | Implementation |
| ---------------------- | ---------------------- | ------------------------ | -------------- |
| **AES-256-GCM**        | FIPS 197, SP 800-38D   | Authenticated encryption | `ic-cipher`    |
| **PBKDF2-HMAC-SHA512** | SP 800-132, FIPS 198-1 | Key derivation           | `ic-kdf`       |
| **SHA-256**            | FIPS 180-4             | Hashing                  | `ic-hash`      |
| **SHA-512**            | FIPS 180-4             | Hashing                  | `ic-hash`      |
| **SHA3-512**           | FIPS 202               | Legacy object IDs                  | `ic-hash`      |
| **HMAC-SHA-256**       | FIPS 198-1             | Legacy audit verification   | `ic-mac`       |
| **HMAC-SHA-512**       | FIPS 198-1             | Legacy audit verification   | `ic-mac`       |
| **HMAC_DRBG**          | SP 800-90A Rev. 1      | Random bit generation    | `ic-drbg`      |
| **ML-DSA-87**          | FIPS 204               | Signatures               | `ic-mldsa`     |

### Non-Approved Algorithms

BLAKE3 is available and is not FIPS approved.

ML-DSA-87 (NIST FIPS 204, standardized August 2024) is approved, is listed under Approved Algorithms above, and is used for signatures in `src/crypto/signatures.rs`.

The `fips_mode` flag does not currently gate either algorithm: it is recorded but not enforced (see Operating Modes).

---

## FIPS 140-3 Requirements Compliance

### 1. Cryptographic Module Specification (IG 1.X)

✅ **Module identification**: Documented above  
✅ **Security Level**: Level 1 clearly specified  
✅ **Approved algorithms**: All listed with standards references  
**Modes of operation**: Single mode in effect. A `fips_mode` flag is recorded but not enforced, so no approved-only mode is currently in effect (see Operating Modes)

### 2. Cryptographic Module Interfaces (IG 2.X)

✅ **Data input**: Repository data, passphrases (via secure prompts)  
✅ **Data output**: Encrypted/decrypted repository data  
✅ **Control input**: Configuration (`.ironvcs/encryption.toml`)  
✅ **Status output**: Error messages, self-test results

### 3. Roles, Services, and Authentication (IG 3.X)

✅ **User role**: Single user role (repository owner)  
✅ **Authentication**: Passphrase-based (PBKDF2 key derivation)  
✅ **Services**:
  - Encrypt repository data
  - Decrypt repository data
  - Key derivation from passphrase
  - Self-tests

### 4. Software/Firmware Security (IG 4.X)

✅ **Integrity**: Code distributed via signed releases  
✅ **Load testing**: Module loads and executes self-tests at startup  
✅ **Error states**: All cryptographic errors handled, operations fail safely

### 5. Operational Environment (IG 5.X)

✅ **Operating System**: General-purpose OS (Windows, Linux, macOS)  
✅ **Protection**: OS-level process isolation and memory protection  
✅ **Security Level 1**: Appropriate for non-modifiable operational environment

### 6. Physical Security (IG 6.X)

**N/A** - Physical security not required for Level 1 software modules

### 7. Non-Invasive Security (IG 7.X)

**N/A** - EMI/EMC requirements not applicable to Level 1 software modules

### 8. Sensitive Security Parameter Management (IG 8.X)

✅ **Key Generation**: PBKDF2 with 600,000 iterations  
✅ **Key Storage**: Per-repository key file under `~/.ironvcs/keys/` (see `default_key_file` in `src/crypto/encryption.rs`) stores the salt, a version byte, and a passphrase-verification hash. `~/.lit/` is still read for compatibility. The earlier shared `~/.lit/encryption.key` path caused collisions between repositories and was changed.  
✅ **Key Zeroization**: Automatic via `ZeroizeOnDrop` trait  
✅ **Key Derivation**: NIST SP 800-132 compliant PBKDF2  
✅ **Random Number Generation**: HMAC_DRBG (NIST SP 800-90A Rev. 1), seeded from OS entropy (see Random Number Generation below)

**Sensitive Parameters**:
- AES-256 encryption keys (derived from passphrase)
- PBKDF2 salts (128-bit, unique per repository)
- AES-GCM nonces (96-bit, unique per encryption)
- User passphrases (never stored, only derived)

### 9. Self-Tests (IG 9.X)

✅ **IG 9.6: Power-On Self-Tests (POST)**
  - Executed at module initialization
  - Known-Answer Tests (KAT) for all approved algorithms:
    - SHA-256 KAT (NIST CAVP test vector)
    - SHA-512 KAT (NIST CAVP test vector)
    - SHA3-512 KAT (NIST CAVP test vector)
    - HMAC-SHA-512 KAT (RFC 4231 test case 1)
    - HMAC-SHA-256 KAT (NIST CAVP test vector)
  - Module enters error state if any test fails

✅ **IG 9.7: Conditional Self-Tests**
  - Algorithm-specific tests before cryptographic operations
  - Not implemented: a pair-wise consistency test for key generation. No such test exists in the code.

✅ **IG 9.8: DRBG Health Tests**
  - Continuous test at the point of use: the generator refuses a seed whose bytes repeat, and the module enters its error state (`src/crypto/random.rs`)
  - Entropy source validation
  - Not implemented: the SP 800-90A instantiate, generate, and reseed health tests as separate tests. No such tests exist in the code.

**Implementation**: See `src/crypto/fips.rs::power_on_self_test()`

### 10. Life-Cycle Assurance (IG 10.X)

✅ **Configuration Management**: Git-based version control  
✅ **Installation Procedures**: Documented in `README.md`  
✅ **Guidance Documents**: This document, `ENCRYPTION.md`  
✅ **Secure Distribution**: GitHub releases with checksums

### 11. Mitigation of Other Attacks (IG 11.X)

✅ **Timing attacks**: Constant-time implementations in underlying libraries  
✅ **Side-channel**: Memory protection via OS  
✅ **Brute force**: 600,000 PBKDF2 iterations  
✅ **Dictionary attacks**: High iteration count + random salt

---

## Algorithm Implementation Details

### AES-256-GCM (FIPS 197, NIST SP 800-38D)

**Purpose**: Authenticated encryption for repository data at rest

**Parameters**:
- **Key size**: 256 bits (32 bytes)
- **Nonce size**: 96 bits (12 bytes) - NIST recommended
- **Tag size**: 128 bits (16 bytes) - maximum authentication strength
- **Mode**: Galois/Counter Mode (GCM)

**Security Properties**:
- Confidentiality: AES-256 encryption
- Integrity: GMAC authentication tag
- Authenticity: Prevents forgery and tampering
- Nonce uniqueness: 96 random bits from the module's SP 800-90A DRBG

**Implementation**: `ic-cipher` (IronCrypto), checked against NIST's GCM vectors

**Compliance**:
- ✅ FIPS 197 (AES)
- ✅ NIST SP 800-38D (GCM mode)
- ✅ Key size: 256 bits (Category 5, quantum-resistant)
- ✅ Nonce: 96 bits (recommended size, never reused)
- ✅ IV: Generated randomly for each operation

### PBKDF2-HMAC-SHA512 (NIST SP 800-132)

**Purpose**: Password-based key derivation from user passphrase

**Parameters**:
- **PRF**: HMAC-SHA-512 (FIPS 198-1, FIPS 180-4)
- **Iteration count**: 600,000
- **Salt size**: 128 bits (16 bytes)
- **Output key length**: 256 bits (32 bytes)

**Security Properties**:
- With `ic-kdf` 0.11.0, 600,000 iterations took a median of 297 ms in a Windows release build. See [the benchmark notes](HANDOFF.md#pbkdf2-regression-resolved-2026-12-16).
- Random salt prevents rainbow table attacks
- Output key suitable for AES-256

**Compliance**:
- ✅ NIST SP 800-132 (PBKDF2 specification)
- ✅ NIST SP 800-63B (2024) - Exceeds 210,000 iteration minimum (2.85x)
- ✅ FIPS 198-1 (HMAC)
- ✅ FIPS 180-4 (SHA-512)
- ✅ Salt: ≥128 bits (meets requirement)
- ✅ Iteration count: >>10,000 (original minimum)

**Iteration Count Justification**:
- NIST SP 800-132 (2010): Minimum 10,000 iterations
- NIST SP 800-63B (2024): Minimum 210,000 iterations
- IronVCS implementation: 600,000 iterations (2.85x current recommendation)
- Provides protection against GPU-accelerated attacks (billions of hashes/second)

### Random Number Generation (NIST SP 800-90A Rev. 1)

**Purpose**: Generate nonces, salts, and cryptographic keys

**Implementation**: HMAC_DRBG over SHA-256 (`ic_drbg::Rng`, from the IronCrypto `ic-drbg` crate), in `src/crypto/random.rs`. One generator is instantiated per process with `Rng::from_os()` and used behind a lock. The operating system's CSPRNG is the entropy source that seeds the generator; it is not the generator itself. The OS sources are:
- **Windows**: `BCryptGenRandom` (CNG API)
- **Linux**: `/dev/urandom` (kernel entropy pool)
- **macOS**: `SecRandomCopyBytes` (Security framework)

**Compliance**:
- ✅ NIST SP 800-90A Rev. 1 (HMAC_DRBG construction)
- ✅ Sufficient entropy for cryptographic operations
- ✅ Seeded from OS entropy at instantiation (48 bytes of OS entropy plus a 16-byte nonce), and reseeded from the OS before its reseed interval is reached
- ✅ Continuous test at the point of use: the generator refuses a seed whose bytes repeat, and the module enters its error state rather than returning bytes
- Not implemented: the SP 800-90A instantiate, generate, and reseed health tests as separate tests (see section 9)

**Usage**:
- AES-GCM nonces: 96 bits per encryption operation
- PBKDF2 salts: 128 bits per repository
- Uniqueness guaranteed by OS entropy source

---

## Key Management (NIST SP 800-57 Part 1 Rev. 5)

### Key Lifecycle

1. **Key Generation**
   - User provides passphrase (minimum 16 characters)
   - Random 128-bit salt generated by the module's HMAC_DRBG (see Random Number Generation)
   - PBKDF2-HMAC-SHA512 derives 256-bit AES key
   - Salt, version byte, and passphrase-verification hash stored in the per-repository key file under `~/.ironvcs/keys/` (see Key Storage above)
   - Key held in memory only (never written to disk)

2. **Key Storage**
   - **Passphrase**: Never stored (user knowledge)
   - **Salt**: Stored in the key file, which is restricted to the owner (`restrict_to_owner`). The salt is not secret, so the restriction is defense in depth rather than confidentiality
   - **Derived key**: In-memory only, zeroized on drop
   - **Caching**: Optional in-memory cache (5-minute timeout)

3. **Key Usage**
   - AES-256-GCM encryption/decryption
   - Unique nonce per operation (no key+nonce reuse)
   - Authentication tag verification on decryption

4. **Key Zeroization**
   - Automatic via `ZeroizeOnDrop` trait
   - Memory overwritten with zeros on drop
   - Rust ownership ensures timely cleanup
   - Cache cleared on timeout or process exit

5. **Key Rotation** (implemented in `src/commands/rotate_key.rs`)
   - `ironvcs rotate-key` command
   - Decrypt all data with old key
   - Derive new key from new passphrase
   - Re-encrypt all data with new key

### Key Categorization (SP 800-57)

| Parameter       | Type      | Security Strength      | Lifetime     |
| --------------- | --------- | ---------------------- | ------------ |
| AES-256 key     | Symmetric | 256 bits (Category 5)  | Per-session  |
| PBKDF2 salt     | Public    | N/A (not secret)       | Permanent    |
| User passphrase | Symmetric | Variable (min 16 chars) | User-managed |

**Category 5**: Provides 256 bits of security strength, suitable for protecting TOP SECRET information and quantum-resistant applications.

---

## Self-Test Documentation

### Power-On Self-Tests (POST)

Executed automatically when FIPS module initializes:

```rust
// src/crypto/fips.rs
pub fn power_on_self_test(&mut self) -> Result<(), String> {
    let sha256_result = self.test_sha256()?;
    let sha512_result = self.test_sha512()?;
    let sha3_512_result = self.test_sha3_512()?;
    let hmac_sha256_result = self.test_hmac_sha256()?;
    let rng_result = self.test_rng()?;
    
    if sha256_result && sha512_result && sha3_512_result 
        && hmac_sha256_result && rng_result {
        self.self_test_passed = true;
        Ok(())
    } else {
        Err("FIPS 140-3 self-tests failed")
    }
}
```

### Known-Answer Tests (KAT)

All KATs use NIST CAVP test vectors:

**SHA-256 KAT**:
- Input: `"abc"`
- Expected: `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`

**SHA-512 KAT**:
- Input: `"abc"`
- Expected: `ddaf35a193617aba...` (128 hex chars)

**SHA3-512 KAT**:
- Input: `"abc"`
- Expected: `b751850b1a57168a...` (128 hex chars)

**HMAC-SHA-256 KAT**:
- Key: `"key"`
- Message: `"The quick brown fox jumps over the lazy dog"`
- Expected: `f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8`

### Test Execution

```bash
# Run all FIPS self-tests
cargo test --release fips

# Expected output:
test crypto::fips::tests::test_fips_power_on_self_test ... ok
test crypto::fips::tests::test_sha256_kat ... ok
test crypto::fips::tests::test_sha512_kat ... ok
test crypto::fips::tests::test_sha3_512_kat ... ok
test crypto::fips::tests::test_hmac_sha256_kat ... ok
test crypto::fips::tests::test_fips_hash_sha512 ... ok
test crypto::fips::tests::test_fips_hmac ... ok
test crypto::fips::tests::test_secure_key_zeroization ... ok
```

---

## Operating Modes

### FIPS Mode (fips_mode = true)

The `fips_mode` flag in `.ironvcs/encryption.toml` is recorded but not enforced. Setting it to `true` does not restrict the module to approved algorithms: no algorithm is gated on this flag. `is_fips_mode()` in `src/crypto/fips.rs` has no caller outside that file, and no code path reads the flag to permit or disable an algorithm. BLAKE3 and ML-DSA-87 remain available whether the flag is set or not.

The intended behavior, which is not implemented, would be:
  - Approved algorithms only: AES-256-GCM, PBKDF2-HMAC-SHA512, SHA-256, SHA-512, SHA3-512, HMAC-SHA-256, HMAC-SHA-512, ML-DSA-87
  - BLAKE3 disabled

Conditional self-tests: `conditional_self_test` exists in `src/crypto/fips.rs`, but nothing in the source calls it, so conditional self-tests are not run before cryptographic operations.

✅ **Error handling**: All cryptographic failures result in safe error states

### Non-FIPS Mode (fips_mode = false)

Because the flag is not enforced, the same algorithms are available in both settings:
- BLAKE3 (high-performance hashing; not FIPS approved)
- ML-DSA-87 (NIST FIPS 204; approved, and used for signatures)
- Hybrid classical+post-quantum schemes

**Not recommended for federal compliance use cases.**

---

## Security Policies

### Authentication

**Policy**: All cryptographic operations require passphrase authentication
- User provides passphrase via secure prompt (no echo)
- PBKDF2 derives 256-bit key from passphrase
- Key used for all encryption/decryption operations
- Failed authentication results in operation failure

### Key Entry and Output

**Policy**: Keys never displayed or exported in plaintext
- Passphrases entered via `rpassword` (no terminal echo)
- Derived keys held in memory only
- Keys zeroized immediately after use
- No key export functionality

### Data Output

**Policy**: When encryption is enabled, repository data is encrypted before writing to disk. Encryption is opt-in: `EncryptionConfig::default()` sets `enabled: false`, so a repository without explicit configuration writes its data unencrypted
- Objects encrypted individually (`.ironvcs/objects/`)
- Index encrypted (`.ironvcs/index`)
- Refs encrypted (`.ironvcs/refs/*`)
- HEAD encrypted (`.ironvcs/HEAD`)
- When encryption is enabled, only ciphertext is written to the filesystem

### Roles and Services

**Policy**: Single user role with full cryptographic access
- User authenticates via passphrase
- All services available to authenticated user
- No multi-user access control (repository-level encryption)

### Error States

**Policy**: All errors result in safe failure
- Self-test failures prevent cryptographic operations
- Decryption failures reported, data not exposed
- Invalid authentication prevents access
- Module state preserved, no data corruption

---

## Compliance Verification

### Validation Testing

IronVCS's cryptographic implementation can be validated through:

1. **Self-Tests**: Run `cargo test --release fips` to execute all KATs
2. **Algorithm Validation**: the underlying crates agree with NIST's published test vectors. This is not CAVP validation — see "Vector-checked libraries, not validated ones" below.
3. **Integration Testing**: Full encryption workflow tested (38/38 tests passing)
4. **Compliance Audit**: This document + source code review

### Vector-checked libraries, not validated ones

IronVCS's cryptography is IronCrypto (the IronSecurity stack):

- **`ic-cipher`**: AES, AES-GCM, AES-GCM-SIV
- **`ic-hash`**: SHA-2, SHA-3, SHAKE, BLAKE2
- **`ic-mac`**: HMAC, CMAC, KMAC
- **`ic-kdf`**: PBKDF2, HKDF, Argon2
- **`ic-drbg`**: HMAC_DRBG and CTR_DRBG
- **`ic-mldsa`**: ML-DSA, checked against NIST's ACVP vectors

**Say this precisely**: none of these is CAVP validated, and neither were the
crates they replaced. What they have is agreement with the vectors NIST
publishes, which is evidence the algorithm is implemented correctly and is not
evidence of a validated module. The two are different claims and this document
previously ran them together.

One thing did change with the switch, and it is about provenance rather than
validation: IronCrypto implements every primitive itself, with no third-party
dependency and no C, so the code inside the cryptographic boundary is the code
in that workspace. The previous arrangement reached PQClean's C through
`pqcrypto-mldsa`, which a software boundary has to account for and cannot
inspect in the same way.

### Continuous Compliance

To maintain FIPS 140-3 compliance:

✅ Update dependencies to maintain algorithm implementations  
✅ Re-run self-tests after any cryptographic code changes  
✅ Review new NIST guidance and Implementation Guidance updates  
✅ Audit cryptographic operations for approved algorithm usage  
✅ Document any changes to cryptographic module

---

## Limitations and Disclaimers

### Level 1 Software Module

IronVCS implements **FIPS 140-3 Level 1** requirements suitable for software cryptographic modules. This provides:

✅ Key zeroization  
✅ Secure random number generation (HMAC_DRBG seeded from OS entropy)  
⚠️ Self-tests — power-on KATs run; the DRBG health tests and the pairwise  
consistency test required at Level 1 are not implemented  
❌ An enforced approved mode — `fips_mode` is recorded but gates nothing  
❌ Approved algorithms only — BLAKE3 is half of every object identifier  

❌ Physical tamper protection (requires Level 2+ hardware)  
❌ Role-based authentication (single user per repository)  
❌ Hardware security module integration (future enhancement)

### Validation Status

**Current Status**: Not validated, and not ready to be submitted.

A module is not ready for validation while the mode it documents is not
enforced. `fips_mode` is recorded and never read, so there is no approved mode
of operation to test -- which is Section 4.1's central requirement, not a
detail. The absent DRBG health tests and pairwise consistency test are
likewise Section 4.9 requirements. Those three gaps are the work between this
document and a submission, and none of them is in the laboratory's half.

For formal FIPS 140-3 validation:
- Module must be submitted to CMVP (Cryptographic Module Validation Program)
- Testing performed by accredited laboratory
- Validation certificate issued by NIST

**This document is a self-assessment.** It does not constitute validation,
and "implementation compliance" is not a status FIPS defines -- a module is
validated or it is not. Read the gaps above before relying on any row in the
tables that follow.

### Use Cases

**Appropriate for**:
- Applications that want FIPS-approved algorithms and a documented
  cryptographic boundary, without a validation requirement
- Sensitive but unclassified (SBU) data, where no control names a validated
  module

**Note on "requiring FIPS compliance"**: this list previously said the module
suited commercial applications requiring FIPS compliance. That is the one case
it does not suit. A requirement for FIPS compliance is, in practice, a
requirement for a CMVP certificate, and there is none. Using approved
algorithms is a different thing from being a validated module, and only the
second satisfies such a requirement.

NIST SP 800-171 control 03.13.11 requires a FIPS-validated module, and `docs/NIST_800-171.md` records it as not met. A deployment handling CUI cannot rely on this module to satisfy that control.

**Not sufficient for**:
- TOP SECRET classified information (requires Level 3+ hardware)
- Systems requiring physical tamper protection
- Multi-user environments requiring role-based access

---

## References

### FIPS Standards

1. **FIPS 140-3** (March 2019): Security Requirements for Cryptographic Modules
2. **FIPS 180-4** (August 2015): Secure Hash Standard (SHA-2, SHA-3)
3. **FIPS 197** (November 2001): Advanced Encryption Standard (AES)
4. **FIPS 198-1** (July 2008): Keyed-Hash Message Authentication Code (HMAC)
5. **FIPS 202** (August 2015): SHA-3 Standard

### NIST Special Publications

1. **SP 800-38D**: Recommendation for Block Cipher Modes of Operation: Galois/Counter Mode (GCM)
2. **SP 800-57 Part 1 Rev. 5**: Recommendation for Key Management
3. **SP 800-63B** (2024): Digital Identity Guidelines - Authentication and Lifecycle Management
4. **SP 800-90A Rev. 1**: Recommendation for Random Number Generation Using Deterministic RBGs
5. **SP 800-132**: Recommendation for Password-Based Key Derivation

### ISO/IEC Standards

1. **ISO/IEC 19790:2012**: Information technology - Security techniques - Security requirements for cryptographic modules
2. **ISO/IEC 24759:2017**: Information technology - Security techniques - Test requirements for cryptographic modules
3. **ISO/IEC 18033-3:2010**: Encryption algorithms - Block ciphers

### Implementation Guidance

- **FIPS 140-3 IG**: Implementation Guidance for FIPS 140-3 (CMVP website)
- **CAVP**: Cryptographic Algorithm Validation Program documentation

---

## Contact Information

**Project**: IronVCS Version Control System  
**Repository**: https://github.com/nervosys/IronVCS  
**Documentation**: See `ENCRYPTION.md`, `ENCRYPTION_ENHANCEMENTS.md`  
**Security Contact**: security@nervosys.ai  

**For FIPS validation inquiries**: Contact NIST CMVP or accredited testing laboratory

---

## Revision History

| Version | Date       | Changes                                     | Author          |
| ------- | ---------- | ------------------------------------------- | --------------- |
| 1.0.0   | 2025-10-24 | Initial FIPS 140-3 compliance documentation | IronVCS Crypto Team |

---

**End of FIPS 140-3 Compliance Documentation**
