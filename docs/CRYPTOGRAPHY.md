# IronVCS cryptography

## CNSA 2.0 defaults

IronVCS selects SHA-512 for new content, AES-256-GCM when repository encryption
is enabled, and ML-DSA-87 for signing. These choices follow the general-purpose
algorithm table in the [NSA CNSA 2.0 FAQ, page 3](https://www.nsa.gov/Portals/75/documents/CNSA%20Suite%20documents%2009-2026/CSI_CNSA_2.0_FAQ_.pdf#page=3).
The table limits standalone SHA-3 to specific hardware uses. IronVCS therefore
uses SHA-2 for new software object IDs. The internal hash functions specified
by ML-DSA remain unchanged.

## Native repository HTTPS

IronVCS uses IronCrypto's `cnsa2_provider` for the repository client and
the built-in HTTPS server. The only permitted exchange is
`SecP384r1MLKEM1024` ([RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html)).
TLS 1.3 uses AES-256-GCM with SHA-384. The server authenticates with ECDSA
P-384. A classical-only peer or a peer that offers only ML-KEM-768 cannot
negotiate a connection.

**Scope.** These algorithm choices do not confer CNSA 2.0 compliance or
CMVP validation. TLS authentication remains classical. SSH and external
TLS endpoints negotiate independently. Plain HTTP and the native TCP
transport carry no encryption. The optional AI service client and legacy
identity and federation formats are outside this policy.

| Operation | Default | Compatibility |
| --- | --- | --- |
| Object ID | SHA-512 of the serialized object, 128 lowercase hex characters | SHA3-512 followed by BLAKE3, 192 hex characters |
| LFS pointer | `oid sha512:` followed by SHA-512 of the raw file | `oid sha3-blake3:` with a composite ID |
| At-rest encryption | AES-256-GCM with a 12-byte nonce and 16-byte tag | Encrypted data header stays at version 1 |
| Passphrase derivation | PBKDF2-HMAC-SHA-512, 600,000 iterations, 16-byte salt, 32-byte key | Unchanged |
| Key file | 16-byte salt, version 2, 64-byte SHA-512 verifier | Version 1 with a SHA-256 verifier or historical salt-only record |
| Audit integrity | HMAC-SHA-512 | Existing 32-byte HMAC-SHA-256 tags can still be verified |
| Agent challenge | HMAC-SHA-512 | Restart older agents before use |
| Session lookup | SHA-512 digest of the bearer token | In-memory sessions expire on restart |

## Upgrading an existing repository

1. Back up the repository and its separate key file. Upgrade all clients and
   servers before writing new objects. Old clients can recompute a different
   ID during transfer and leave references pointing to missing objects.
2. Stop any old passphrase agent and start the upgraded one. The proof
   exchange rejects agents using the previous MAC.
3. Open existing repositories normally. IronVCS checks each object against
   the full ID recorded by its reference. A new commit can reference legacy
   parents and blobs. Transfers and unpacking preserve their IDs. No history
   rewrite is required. Re-adding unchanged content can give it a new ID.
4. Existing key files remain readable. New and rotated keys use version 2.
   Older releases cannot unlock these files. Key rotation does not rewrite
   history into a new hash format. A historical 17-byte record cannot check
   the passphrase until encrypted data is decrypted.

SHA-1 remains necessary for Git interoperability; both `import-git` and
`export-git` use IronCrypto's `ic_hash::Sha1Dc` collision-detecting SHA-1
implementation and abort immediately if a SHAttered-class collision attack is
detected. BLAKE3 remains necessary for legacy content and lease names. Existing
key path conventions are stable.

## Signing and self-tests

The [FIPS 204](https://csrc.nist.gov/pubs/fips/204/final) ML-DSA-87 primitive
uses a 2,592-byte public key, a 4,896-byte private key and a 4,627-byte
signature. Selecting it does not automatically sign commits. A signed tag
embeds a per-call public key. Verification alone cannot establish who created
the tag. A trusted association between a signer and a key is required for
authorship claims.

The CLI runs known-answer tests for SHA-512 and HMAC-SHA-512, retains tests
for legacy algorithms and checks the random generator at startup. A failed
startup check aborts the command. See [the FIPS notes](FIPS_140-3_COMPLIANCE.md)
for the distinction between testing and validation.
