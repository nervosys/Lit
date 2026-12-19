# Changelog

All notable changes to IronVCS (formerly Lit) will be documented in this
file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [4.3.0] - 2026-12-18

### Added

- **CAD assembly review (`ironvcs cad validate|compare|review|comment`):**
  Native, dependency-free support for the cad-ci v1 bundle contract: strict
  `review.json` v1 and GLB 2.0 parsing, 0.33 mm bounding-box reconciliation
  and a 0.05 mm exchanges gate, order-independent mesh signatures, pure-Rust
  surface-diff PNG rendering, and Markdown PR comments rebuilt behind a GitHub
  attachment allowlist. Exposed over MCP as `ironvcs_cad` (alias `lit_cad`),
  with GitHub Actions templates.
- **Shallow and targeted clone:** `clone --branch/-b`, `--rev` (detached
  checkout of a branch, tag or commit) and `--depth N` across local, HTTPS, SSH
  and `ironvcs://` transports. Shallow boundaries are persisted and honored by
  `log` and `verify`.
- **Machine tokens (`ironvcs server token create|list|revoke`,
  `server serve --tokens`, `/api/v1/admin/tokens`):** long-lived, revocable,
  role-scoped bearer tokens stored only as SHA-512 digests. A token can never
  hold admin, is capped at its owner's live role, and loses access immediately
  when revoked or when its owner is disabled or removed, without a restart.
- **REST admin routes** for user `disable`, `enable`, `unlock`, `role` and
  `password`. Disabling a user or rotating a password ends their live sessions;
  a role change updates live sessions in place. Every change is audited without
  logging plaintext passwords.
- **UCAN enforcement on write commands:** `ironvcs ucan delegate`, `verify` and
  `policy show|enable|disable|trust-key`. With a policy enabled or
  `IRONVCS_UCAN` (`LIT_UCAN`) set, `commit`, `snapshot`, `push`, `branch`,
  `merge`, `tag` and `reset` require a valid ML-DSA-87 proof chain, refusing
  with `AUTH_FAILED`. Revocations persist and cover copies of a token and its
  ancestor proofs.
- **Conflict-resumable rebase:** `rebase` pauses on conflicts with state in
  `<metadata_dir>/rebase/state.json`, checks out conflict markers, and resumes
  across multiple commits with `resolve` (`--strategy=ours|theirs`, deletions,
  `--continue`), `add`, and `rebase --continue`; `--abort` works mid-conflict.
- **`stack restack`:** cascading parent-before-child restack. Per-branch base
  heads in `stack.json` mean only each child's own commits are replayed;
  conflicts pause and the cascade resumes after `rebase --continue`.
- **`absorb`:** routes working-tree hunks into the ancestor commits that last
  touched those lines, verifying each hunk commutes to `HEAD` by 3-way merge
  before rewriting. Ambiguous, binary, new-file and out-of-range hunks stay in
  the working tree. `--dry-run` and `--base` are supported.
- **`reword --target <rev>`:** rewords an ancestor and replays linear
  descendants; refuses non-ancestors and intervening merges.
- **`gc --repack`** and incremental packing: `gc` packs only loose objects, uses
  collision-free pack names, and consolidates packs (automatically at 4) only
  after the consolidated pack's CRCs verify.
- **MCP parity:** 14 more tools (46 in all), including remote, bisect, LFS,
  Git import/export, transactions and swarm leases. The 11 commands that are
  deliberately not exposed are listed and pinned by tests so the ontology and
  MCP cannot drift apart silently.
- LFS migration honors per-content-type thresholds (`--threshold` > content
  type > `performance.lfs_threshold`), keeping magic-byte GGUF models natively
  chunked.
- Simplified Chinese README (`README.zh-CN.md`) with a language switcher (#23).

### Changed

- **DIDs and UCANs now use real FIPS 204 ML-DSA-87 signatures** in place of
  hash chains, with separate domain-separation contexts and issuer public-key
  binding. ML-DSA-87 is the default DID method. Ed25519 identities still load for
  inspection but refuse to sign or verify with `NOT_IMPLEMENTED`. Delegation now
  requires a valid, signed parent, a matching audience and a non-extending
  expiry, and preserves caveats. Identities and tokens made by 4.2.0 and
  earlier were SHA3 hash chains whose signatures could not be verified, so
  nothing that worked before stops working. Regenerate them with
  `did generate`, which now defaults to ML-DSA-87.
- **`cherry-pick` and `revert` 3-way merge** instead of overwriting files.
  Non-overlapping edits on `HEAD` are kept. Overlapping edits, add/add and
  modify/delete conflicts are refused, listing the paths, before `HEAD`, refs,
  the index or the working tree change. Previously these commands silently
  overwrote `HEAD`'s version.
- Rewritten commits (`amend`, `reword`, `rebase`, `cherry-pick`) keep the
  original timestamp, timezone, committer and metadata so re-exporting to Git
  reproduces the same hashes. `squash` merges commit metadata, newest key wins.
- GitHub Actions moved to Node 24 releases.

### Security

- `UserStore`, `TokenStore` and encrypted `refs.enc` now use cross-process
  advisory file locks with forced reloads and atomic replacement. This closes
  the concurrent-admin lost-update race (including concurrent last-admin
  removal) and lost branch updates under concurrent encrypted writes. PBKDF2 runs
  outside the lock, and account state is re-checked under it before lockout or
  login state is saved.
- UCAN resource matching is bounded (exact, `*`, or a delimited `*` suffix) and
  rejects `..` traversal.

### Fixed

- **Nested directories more than one level deep** are written as proper subtree
  objects by `commit`, `stash`, `snapshot`, `cherry-pick` and `revert`.
  Previously these commands wrote a one-level tree. `blame` still reads trees
  written in the old layout.
- `blame` follows nested paths and tracks lines shifted by insertions,
  deletions and uncommitted edits.
- `uncommit --discard` restores the parent commit's working tree and index,
  removing files the commit added and preserving untracked files. Keep-mode
  `uncommit` leaves the changes unstaged instead of reporting them as staged.
  Both refuse during an active rebase or merge.
- `snapshot` no longer produces an empty tree for repositories under a
  dot-prefixed directory (for example `~/.dotfiles`).
- `bisect`, `blame` and `search` report corrupt or unreadable history
  (`REPO_CORRUPT`, or `truncated: true`) instead of silently skipping it.
  Before, `blame` could attribute lines to the wrong commit.
- `workspace.json` writes are recorded in the transaction WAL.
- `LIT_UCAN` is bridged to `IRONVCS_UCAN`.

## [4.2.0] - 2026-12-16

### Added

- **AI model content-defined chunking (FastCDC):** New model manifests split
  weights into variable-size FastCDC chunks (64 KiB min, 256 KiB target, 512 KiB
  max) so front insertions and header edits preserve downstream chunk reuse while
  keeping every chunk inside the HTTP transfer limit. Existing v4.1.x fixed-size
  manifests remain readable and verifiable with identical object hashes.
- **GGUF & SafeTensors metadata and tensor-level diffs:** Bounded, zero-exec
  header parsers extract GGUF v2/v3 and SafeTensors key-value metadata,
  architecture, quantization/dtype, parameter counts, and tensor directories into
  `content-type detect` and `diff` (`ModelDiff` reports reused/added/removed
  chunks, `metadata_changes`, and `tensor_changes` in JSON and `--human` output).
- **Transaction WAL rollback (`tx begin` / `tx commit` / `tx rollback`):**
  Wired file-level write-ahead logging across index, refs, HEAD, oplog, stash,
  merge state, and working-tree writes/removals (with first-touch deduplication,
  atomic WAL writes, and at-rest encryption when repository encryption is on).
  `batch --atomic` now wraps execution in a WAL transaction and rolls back
  preceding operations on failure.
- **`init --encrypt`:** Initializes encryption before writing `.ironvcs/HEAD`
  and `.ironvcs/index` so encrypted repositories never start with a plaintext
  `HEAD`.
- **Non-interactive `rotate-key`:** Added `--new-passphrase`,
  `--new-passphrase-file`, `IRONVCS_NEW_PASSPHRASE` (`LIT_NEW_PASSPHRASE`),
  and `IRONVCS_NEW_PASSPHRASE_FILE` (`LIT_NEW_PASSPHRASE_FILE`). Rotation never
  reuses `IRONVCS_PASSPHRASE` as the replacement passphrase and refuses cleanly
  during an active transaction or when non-interactive without a new passphrase.

### Security

- **Ref-name path traversal protection:** Shared `is_valid_ref_name` validation
  in `core::refs` (also used by `serve.rs`) rejects empty, oversized, `..`, `.`
  segment, `//`, leading/trailing `/`, Windows backslash/drive-letter, and
  control/NUL ref names across all ref read, write, delete, list, and `HEAD`
  operations (HTTP 400 `INVALID_INPUT`).
- **SHA-1 collision detection in Git interop:** Replaced standalone `sha1` with
  IronCrypto's `ic_hash::Sha1Dc` across `import-git` and `export-git`. Imports
  abort immediately when a SHAttered-class SHA-1 collision is detected instead of
  downgrading it to a warning.

### Fixed

- Scoped GitHub Actions Cargo and GUI cache keys by `github.repository` so the
  `nervosys/Lit` → `nervosys/IronVCS` rename cannot restore stale pre-rename
  build artifacts with hardcoded paths.
- Completed remaining `github.com/nervosys/Lit` → `github.com/nervosys/IronVCS`
  URLs across `Cargo.toml`, `README.md`, `website/`, and `docs/`, removed unused
  manifest dependencies (`rayon`, `memmap2`, `sha1`, `shellexpand`), and replaced
  fallible tilde expansion so missing home directories refuse cleanly instead of
  creating a literal `~/` folder.
- Made `import-git` integration tests hermetic by passing
  `-c commit.gpgsign=false -c tag.gpgsign=false` to `git` invocations (#25).

## [4.1.1] - 2026-12-16

### Fixed

- Include the temporary file dependency on all platforms so Linux and macOS
  can build the model storage and Git export code. Use 4.1.1 in place of 4.1.0.

## [4.1.0] - 2026-12-16

### Added

- Native chunked versioning for model files including GGUF, SafeTensors, ONNX,
  ExecuTorch, LiteRT and PyTorch exports. Model diffs report byte counts,
  SHA-512 digests and changed chunk positions. Checkout verifies data before
  replacement. Git export streams the original weights into a standard blob.
- Upgrade all clients and servers before staging models. Existing files remain
  readable, but 4.0 cannot read the new model objects.

### Fixed

- Reject Windows drive paths and backslash traversal in Unix error reports.
- Restore the index when cloning a working tree.

## [4.0.0] - 2026-12-16

### Changed

- Native repository HTTPS now requires IronCrypto hybrid ML-KEM-1024 and
  P-384 key exchange, TLS 1.3 and AES-256-GCM. Configure P-384 certificates
  and upgrade both endpoints. The minimum Rust version is now 1.98.1.
- **Breaking change.** New objects and LFS pointers use SHA-512. New key
  files use a version 2 SHA-512 verifier. Upgrade all peers before writing
  new data and restart passphrase agents for HMAC-SHA-512 proofs. Legacy
  objects, key files and audit tags remain readable. See [compatibility](docs/CRYPTOGRAPHY.md).
- Upgraded all seven IronCrypto crates from 0.2.24 to 0.11.0. Median time
  for 600,000 iterations of PBKDF2-HMAC-SHA512 fell from 558 ms to 297 ms
  on the same Windows machine in release mode. The derived key matched
  the previous version and .NET for the new regression test vector.

## [3.0.0] - 2026-10-31

> **Lit is now IronVCS, and `lit` still works.** The project, the crate, the
> primary command, the metadata directory, the URL scheme, the DID method and
> the ontology namespace all changed name. Every one of them keeps answering to
> the old spelling, because each is a name that something *else* holds: a
> repository on disk, a remote URL in someone's config, a DID a peer signed
> over, an IRI in a triple store, a tool name in an agent's cached prompt.
> Renaming those is not a decision this project gets to make alone, so none of
> them is a flag day and there is no deprecation date set.
>
> **The one thing that is not backward compatible is deliberate**: a repository
> created by 3.0.0 uses `.ironvcs/`, which a 2.x binary cannot read. Use
> `init --compat-layout` or `IRONVCS_LAYOUT=lit` to create one an older binary
> can read, and `migrate-layout` to convert an existing repository when you
> are ready. Upgrading the binary migrates nothing.

### Added

- `log --oneline` and `branch --all` now do what they say; both were previously
  accepted and discarded (see Fixed).
- `schema` has an ontology entry, so it is discoverable and its MCP tool
  advertises its `command` argument rather than an empty schema.
- `ironvcs_undo` MCP tool, exposing `undo list`, `undo revert` and `undo redo`.
- **`handler_conformance_tests`**, which checks that every argument an MCP tool
  advertises is a key its handler reads, and that every key a handler reads is
  advertised or named as a deliberate alias. I had recorded this property as
  impossible to test, "because the handler is a `match` arm and nothing can
  introspect it from a test" -- right about runtime, wrong about the test: the
  arm's source text is available through `include_str!`. A throwaway script
  over exactly that text is what found the `branch` defect, so the script is
  now a test. A third test asserts the scanner still finds all eight arguments
  of the `ironvcs_tag` arm, because without it a rename of the accessors would
  make every tool read nothing and the other two would pass vacuously.
- **`batch_command_list_tests`**, checking the published `BATCH_COMMANDS` list
  against the dispatcher's own match arms in both directions, that a dry run
  refuses the three cases it used to accept, and that a wrongly typed argument
  is refused rather than defaulted or called missing.
- `batch --help` now lists the seven commands a batch may contain and states
  that `--atomic` does not roll back. The accepted set previously existed only
  in the source; no document listed it.
- **`documented_command_tests`**, which extracts every fenced `ironvcs ...`
  line from README.md, CONTRIBUTING.md and docs/*.md and runs it through
  clap. This is the test named in the previous entry as the highest-value one
  still undone; it immediately found a seventh phantom flag.

  Scoped deliberately to `UnknownArgument` and `InvalidSubcommand`, which is
  what all seven were. It tolerates missing required arguments and bad values,
  because documentation is written with placeholders and a test strict enough
  to fail on prose would be deleted rather than fixed. It also refuses to run
  on fewer than 150 extracted invocations, so the extractor silently ceasing
  to match cannot make it pass vacuously -- the same guard the MCP
  conformance scanner needed.

  Worth recording how it went, because the test was wrong three times before
  it was right. The first version reported 37 problems of which one was real:
  it matched `[` and `<` per token, so `[--intent <id>]` became two tokens and
  every multi-word group looked like an unknown argument. The second read the
  closing `>` of a placeholder as an output redirect and swallowed the
  following word. The third split pipelines on `|` before substituting
  regions, cutting `[--method ed25519|ml-dsa-87]` in half. Each round the
  cause was found by reading the reports rather than the count -- a 36:1
  false-positive ratio is how a test gets deleted, which is the failure this
  one had been written to avoid. Its companion test pins the nine shapes that
  produced those false reports.

- **`undo` works.** It had existed for a long time and done nothing:
  `record_operation` had no caller, so `undo list` was empty in every
  repository however much work was in it, and `undo revert` always failed.
  `commit` and `reset` now record an entry, and `undo revert` moves the current
  branch back to where it pointed before that operation.

  What it does **not** do is restore the working tree or the index, and the
  response says so outright rather than calling it a restore -- the lesson from
  `tx rollback`, which reported a restore it had not performed.

  The log is deliberately incomplete: a branch moved by `merge`, `rebase` or a
  direct ref write records nothing. An incomplete log is only safe if acting on
  it is guarded, so `undo revert` refuses in three cases rather than guess:

  - the entry was recorded on a different branch,
  - the branch has moved since by something that records no entry, or
  - the operation is the first commit on the branch, which has no prior state.

  The branch check exists because the first implementation did not have it.
  Checking the commit hash alone looked sufficient until a test run
  fast-forwarded a second branch onto the recorded commit: the hash matched,
  and `undo` moved a branch the entry had never touched. It was harmless only
  because both branches had reached that commit by the same route.

  `undo list` and `undo revert` are also now in the ontology, which did not
  list them. An agent had no advertised way to recover from its own mistake.

  The operation log follows the repository's encryption setting. The first
  version of it did not: it wrote branch names and commit hashes as plaintext
  JSON even in an encrypted repository, where refs are deliberately collapsed
  into a single encrypted file so that branch names are not readable as
  filenames. That handed back exactly what encryption was protecting, and was
  a regression introduced by this feature rather than a pre-existing one.

### Changed

- **The project is IronVCS.** The crate is `ironvcs` (was `litvc`), the library
  is `ironvcs` (was `lit`), and the primary command is `ironvcs`.

  `lit` is still installed, as a second `[[bin]]` target built from the same
  source rather than a wrapper. That distinction is the whole point: a shell
  alias does not survive a script or a non-interactive shell, and an exec-shim
  has to find the other binary on `PATH` — which fails exactly where the alias
  matters most, in a container with a trimmed `PATH` or on a direct `execvp`
  from another program, and `execvp` is how most tools and agents invoke a VCS.
  Two targets cost one extra link.

  Each binary reports the name it was invoked as: `lit --help` prints
  `Usage: lit ...` and `lit --version` prints `lit 3.0.0`. Help that renames
  the command the reader just typed cannot be pasted back into a shell, and for
  an agent reading `--help` to discover the interface it is worse than
  cosmetic — it would learn a command name that may not be on its `PATH`.

  The CLI moved from `src/main.rs` into `ironvcs::cli` so both binaries share
  one source. Its tests moved with it, so they now run as library tests.

- **The metadata directory is `.ironvcs/`, and `.lit/` is still read.** The
  rule is "whichever one exists", not "try the new name and fall back", and a
  repository holding *both* is a hard error rather than a guess — guessing
  would pick one and silently ignore the other's refs, which is the worst
  available outcome and indistinguishable from working. `.lit/` has no
  deprecation date.

  `src/core/layout.rs` is the one place that decides this. The 96 sites that
  had `join(".lit")` written out now go through it, including three skip lists
  — the stash, the sandbox's tree copy, the LFS scan — where missing a spelling
  would have copied repository metadata into a sandbox or stashed it as if it
  were the user's own files.

- **`ironvcs migrate-layout`** renames an existing repository's directory, with
  `--dry-run`, and `--user` for `~/.lit` to `~/.ironvcs`. It is a single
  `fs::rename`, which is atomic within a directory: either the repository is
  `.lit` or it is `.ironvcs`, and no observer sees a half-migrated one. A
  copy-then-delete would be interruptible in the middle, and that interrupted
  state is precisely the both-present case that cannot be resolved
  automatically. Nothing else moves the directory, and nothing moves it
  implicitly.

- **`~/.ironvcs/` for new installs; an existing `~/.lit/` is never
  abandoned.** This is the more dangerous of the two directory decisions and it
  resolves the other way round from a repository's: the user directory holds
  `encryption.key`, the audit signing key and the server's account store, so
  preferring the new name unconditionally would hand a machine a fresh empty
  directory while the keys that decrypt its repositories sat in the old one.
  That is data loss that presents as a passphrase problem.

- **`ironvcs://` is the native transport scheme; `lit://` still resolves.** The
  bytes on the wire are identical — only the spelling before `://` differs — so
  there is no negotiation. A remote URL lives in someone else's remotes file, a
  CI job or a wiki page, and a scheme that stops resolving breaks all of them
  at once with nothing to point at.

- **`did:ironvcs:` for new identities; `did:lit:` still resolves, and the two
  compare equal.** A DID names a key. The method segment changed with the
  project; the key did not. So `did:lit:X` and `did:ironvcs:X` are one
  identity, and `same_did` says so — anything comparing DIDs by string would
  otherwise have silently revoked every delegation granted to a `did:lit:`
  holder and reset every trust score recorded against one. Stored DIDs are not
  rewritten, because the stored string is what a peer signed over.

- **New ontology IRIs, with the old namespace still bound and `owl:sameAs`
  published.** `https://ironvcs.nervosys.ai/ontology/v1#` replaces
  `https://lit-vcs.dev/ontology/v1#`, and both prefixes are in the JSON-LD
  context. An IRI is a name other people's data points at: a triple store that
  ingested `lit-vcs.dev/ontology/v1#Commit` still holds it, and dropping the
  prefix would turn those statements into dangling references rather than
  renamed ones. The ontology also now reports `former_name`, so an agent
  working from a cached or trained-in name can confirm it is looking at the
  same tool instead of concluding the tool is missing.

- **`IRONVCS_*` environment variables, with every `LIT_*` name still read.**
  One bridge runs before anything reads the environment and copies each legacy
  variable into its new name when that is unset; the new name wins when both
  are set, and `LIT_*` is never unset, so a script that sets it and shells out
  to another tool still works. A unit test checks the bridge's list against the
  `IRONVCS_*` names actually read in the source, so a variable added to the CLI
  without being listed fails a test rather than silently losing its
  compatibility.

- **MCP tools and resources are `ironvcs_*` and `ironvcs://`, and answer to
  both prefixes.** A client may hold the old names in a cached tool list, a
  saved config or a prompt written months ago, and a tool that stops existing
  reads to a model as a capability the repository lacks rather than as a
  rename — so it works around the absence instead of reporting it.

- **`.ironvcsignore` and `~/.ironvcsconfig.toml`**, with `.litignore` and
  `~/.litconfig.toml` still read; the new name wins if both exist.

### Security

- **An identity's private key was written at default permissions.**
  `did.json` holds `private_key` as plaintext hex, and `save_identity` was a
  plain `fs::write`, so on a shared machine every other local account could
  read it. This is the same finding (I-1) that `restrict_to_owner` exists to
  close for encryption keys, in a file that had simply never been connected
  to it.

  The identity file is now written to a temporary path, restricted, then
  renamed, so the key never exists at its final name unprotected. Failing to
  restrict the file is **fatal** -- the alternative is reporting success after
  writing a world-readable private key -- while the directory is best-effort,
  matching `EncryptionKey::save` and `AgentEndpoint::save_to`. Verified
  against a control in the same repository:

  ```text
  did.json      Protected=True   HEIMDALL\adamm FullControl (inherited=False)
  identity/     Protected=True
  config.toml   Protected=False  HEIMDALL\adamm FullControl (inherited=True)
  ```

  Owner-only permissions are a mitigation, not encryption: they protect the
  key from other local accounts and not from a stolen disk or a backup. The
  entry below closes that half.

- **The identity's private key was the one secret a repository with
  encryption on still stored in the clear.** `migrate-encryption` walked
  objects, refs, HEAD, the index and packs, reported the repository as
  encrypted, and never touched `.ironvcs/identity/did.json` -- so turning
  encryption on left the signing key exactly as it was while saying the
  opposite.

  `save_identity` now seals the file with the repository's own key when
  `encryption.enabled` is true, and `migrate-encryption` migrates it along
  with everything else, reporting `identity_encrypted` in its response and
  naming it in its message. Nothing new is asked of anyone who has not opted
  into encryption: with it off the file stays plain JSON under the owner-only
  DACL above, and `did generate` now says so in `warnings` rather than
  leaving the reader to infer it.

  Both directions fail closed. With encryption on, the key is probed and the
  sealed bytes are checked to actually carry the encryption header before the
  rename, so a manager that silently passes data through -- which is exactly
  what `EncryptionManager::encrypt` does when `enabled` is false -- cannot
  produce a `did.json` that is plaintext while the caller is told it is
  encrypted. If the key cannot be used, *nothing is written*: no identity is
  better than a private key written in the clear in a repository configured
  not to allow one. Reading auto-detects, so a `did.json` written before this
  release is still read, and a file that cannot be parsed is left untouched
  rather than encrypted into unreadability.

  Each of those refusals also has an arm in `LitError::suggestions`, without
  which it would have been a message written for a log nobody reads: `Display`
  sanitizes every `General` to `Operation failed`, so a carefully worded
  internal message reaches no caller at all. The suggestions say that *nothing
  was written* -- the fact a caller most needs, because the obvious recovery
  from a bare failure is to look for a half-written identity to clean up --
  and name the environment variable or the config key that fixes it. Three
  tests assert on `suggestions()` rather than on the rendered message, for
  the same reason.

  Driven end to end against a control: encryption off gives first byte `0x7b`
  and the warning; a passphrase the policy rejects leaves no identity
  directory at all; encryption on gives first byte `0x01`, no `private_key`
  anywhere in the bytes, and a `did show` that round-trips; migrating a
  plaintext identity turns `0x7b` into `0x01`, preserves the DID, and reports
  no work on a second run.

### Fixed

- **`lfs track` created files under the old brand, and had no new name at
  all.** `.litattributes` is the one user-visible file this tool writes whose
  name the rename never reached: both `load_track_patterns` and
  `save_track_patterns` joined the literal `".litattributes"`, there was no
  `.ironvcsattributes` anywhere in the codebase, and `layout.rs` had no
  constant for it beside `IGNORE_FILES` and `USER_CONFIG_FILES`. A repository
  initialised by IronVCS and then given LFS patterns ended up with a committed
  file called `.litattributes`.

  There is now an `ATTRIBUTE_FILES` constant, new name first, and the read
  side goes through `first_existing` so an existing `.litattributes` keeps
  being honoured.

  **The write side could not just take the new name, and this is the part
  worth reading.** `save_track_patterns` rewrites the file whole. Writing
  `.ironvcsattributes` in a repository that already had `.litattributes` would
  have left two attributes files -- the new one holding the patterns, the old
  one still listing whatever it listed before -- and the loader reads only the
  first of the two. The patterns the user had written would have stopped
  taking effect without their file being changed or removed, which is the same
  silent substitution as the config-file case above, arriving by a different
  route. So the writer writes back to whichever name is already there, and
  creates `.ironvcsattributes` only when neither exists. A test pins that:
  with a legacy file present it asserts no second file appears, the new
  pattern lands in the existing one, and a non-LFS line the user wrote
  survives the rewrite.

  Also fixed while there: the write error hard-coded `Failed to write
  .litattributes` regardless of which file it had failed to write, and two
  `errors.rs` suggestions named `.litattributes` as though it were the only
  possibility. Both now defer to the path in the message.

- **The sample network policy could not be parsed by the code that reads it,
  and the installers copied it into place.** `NetworkConfig` kept
  `allowed_networks`, `allowed_hosts`, `audit_log` and `audit_log_path` as
  top-level fields. `.ironvcsconfig.example` -- then `.litconfig.example` --
  put them under `[network]` and `[security]`, which is also the shape
  `docs/QUICKSTART.md`, `docs/DEPLOYMENT.md`, `docs/PROJECT_SUMMARY.md` and
  `docs/EXAMPLES.md` all tell an operator to write, and the shape the dotted
  keys `config get` accepts (`network.allowed_hosts`,
  `security.network_audit_log`) have always implied. Deserializing a sectioned
  file into the flat struct cannot succeed, so `cp .litconfig.example
  ~/.litconfig` -- step one of the quickstart, and what `install.sh` and
  `install.ps1` did unprompted -- produced a file that made `remote add`,
  `config show` and `config get` fail with `missing field
  'allowed_networks'`: a field name that appears nowhere in the file the
  operator was handed.

  The struct is now sectioned, so the documented and shipped shape is the one
  that parses.

  **The dangerous direction was the other one.** The flat layout is the only
  shape that can be in service today, precisely because a sectioned file
  never parsed. Sectioning the struct the obvious way -- `#[serde(default)]`
  on the two new section fields -- would have made such a file parse
  *successfully*: its top-level keys become unknown fields, serde discards
  unknown fields by default, both sections are then missing, and the defaults
  fill them in. An operator who had narrowed `allowed_networks` or listed
  only specific internal hosts would have been silently moved to the default
  three RFC1918 ranges, with the file on disk still saying what they intended
  and nothing reported. `deny_unknown_fields` keeps it loud, and the parse
  failure now names the settings to move and the headings to move them under.
  The test that matters here asserts a flat file does **not** come back as the
  defaults, not merely that it errors.

- **A fresh install guaranteed the rename could never take effect.**
  `config_path` prefers `.ironvcsconfig` and falls back to `.litconfig` only
  when one already exists -- but `install.sh` and `install.ps1` both wrote
  `~/.litconfig` unconditionally, so every installed machine created the
  legacy name and then kept reading it forever. The new-name-first precedence
  was unreachable for anyone who ran the installer. They now write
  `~/.ironvcsconfig`.

  They also no longer write anything at all when `~/.litconfig` is present.
  Creating the new name beside an existing legacy file would take precedence
  over it, which would have replaced a policy someone wrote with the sample
  one, silently -- the same failure as above arriving by a different route.
  The installer says the legacy file was found, left alone, and how to move
  it.

- **The LAN policy loader had no tests, and could not have had any.**
  `config_path` builds on `dirs::home_dir()`, which on Windows resolves the
  Profile known folder and ignores `HOME` and `USERPROFILE`, so nothing
  reachable only through `load()` can be exercised without writing into the
  real user's home directory. That is why an unparseable sample config
  shipped: there was no way to write a test that fed a file to the parser.
  `load_from(path)` and `parse(content, path)` are now split out, and the
  cases that matter have tests: the documented sectioned layout, a flat file
  refused and not defaulted, a one-section file taking defaults for the
  other, an unrecognised key refused rather than ignored, a missing file
  yielding the defaults, and an unreadable file refused with its own name in
  the message.

- **`docs/NIST_800-171.md` credited a control to the wrong file.** Row
  03.04.01/03.04.02 read "Server configuration is explicit CLI flags plus
  `~/.litconfig`; both are checkpointable." `NetworkValidator::new` has
  exactly one call site in the crate -- `remote add` -- and no server route
  reaches it, so the LAN policy file is not an input to server behaviour at
  all; `GET /api/v1/config` reads it only to render it. Meanwhile the file
  that *does* supply defaults to served commits and merges, the general
  `~/.ironvcsconfig.toml`, went unmentioned. The row now distinguishes the
  three, and "both are checkpointable" is gone because nothing supported it.

- **Two "Global Configuration" headings sat above `[network]` blocks.**
  `docs/DEPLOYMENT.md` and `docs/ARCHITECTURE.md` each labelled the LAN policy
  file as the global configuration; they are different files with the same
  stem, distinguished only by a `.toml` extension. Both now name both.

- **`docs/EXAMPLES.md` told the operator to copy a file from a directory it
  has never been in** -- `cp ~/.litconfig.example ~/.litconfig`, when the
  sample ships at the repository root. Unrunnable as written, independently of
  the rename.

- **The sample config documented an environment variable that does not
  exist.** It listed `LIT_API_TOKEN` as the bearer token for the server. The
  variable is `IRONVCS_TOKEN`, and the legacy spelling `LIT_*` is a mechanical
  one-for-one prefix swap, so `LIT_API_TOKEN` is not a name under either
  scheme. The sample now lists the `IRONVCS_*` names and states the prefix
  rule once.

- **Every guess against a legacy key file reset the rate limiter meant to slow
  it.** A key file of 17 bytes -- salt and a version byte, the format before
  verification hashes -- has no stored material to compare a derived key
  against, so `EncryptionKey::load` cannot tell a correct passphrase from an
  incorrect one there. It nonetheless called `clear_failed_attempts`, under a
  comment reading "on successful load", and since every attempt reaches that
  line, every attempt DELETED the on-disk record `check_rate_limit` reads. The
  throttle was not merely absent on that path, it was reversed: an attacker's
  record got cleaner the more they guessed, while the five-attempt lockout and
  the exponential backoff both read from the file being deleted. Nothing is
  verified there, so nothing is cleared now.

  **The file is still accepted, deliberately.** Refusing it by length was the
  obvious fix and it would have been a bad one: `initialize` is the unlock path
  for every command and reaches `load` for any key file that exists,
  `rotate-key` -- the one command that rewrites the file in the current format
  -- goes through `initialize` with the OLD passphrase first, and
  `refuse_to_replace_a_lost_key` stops a fresh key being written over existing
  data. A refusal would therefore have failed every command on such a
  repository including the only one that could upgrade it, with no recovery
  path inside the tool. With the correct passphrase these repositories work:
  the derived key is the one the data was written with. The load now says, in
  the log, that a wrong passphrase cannot be detected here and will surface
  later as data that will not decrypt, and names `rotate-key` as the fix.

- **`docs/ENCRYPTION.md` documented the format that cannot authenticate as the
  current one.** It listed the key file as a 16-byte salt and a version byte
  and stopped there -- the 17-byte layout -- when a key file written by any
  version in years is 49 bytes and ends with a 32-byte verification hash. The
  entry now gives all three fields, says what the verification hash buys (a
  wrong passphrase reported as a wrong passphrase, rather than as unreadable
  data later), and names the 17-byte case as legacy with the upgrade path.

- **`Invalid passphrase` had no suggestion arm at all.** It is the commonest
  thing that goes wrong with an encrypted repository, and because
  `EncryptionKey::load` returns it as a bare string it fell past every guard in
  `errors.rs` to the fallback, so the caller got guidance derived from the
  error code and nothing about passphrases. Same for the two
  `Invalid key file format` messages. Both have arms now, and the useful line
  is the one about the legacy format: a caller who gets unreadable DATA instead
  of this error is not looking at corruption.

- **`migrate-encryption` named a step it had not taken.** On the unmigrated-refs
  refusal it said "The objects and HEAD have already been encrypted". HEAD is
  encrypted thirteen lines later, after that return. The message now says what
  is actually done by then -- the objects, and the refs under `heads/`, `tags/`
  and `remotes/` in the encrypted index -- and that re-running is safe because
  every step skips what is already encrypted.

- **Two smaller false statements.** The missing-key-file error told the caller
  to edit `key_file` in `.lit/encryption.toml`; the config is loaded through
  `metadata_dir`, which prefers `.ironvcs` and falls back to `.lit` only where
  one already exists, so a current repository was sent to a path that is not
  there. And `is_encrypted_payload`'s doc comment claimed a part-migrated
  repository "stays readable", when `ObjectStore::read` decrypts
  unconditionally and a not-yet-converted object is unreadable regardless --
  the comment's own next sentence named only refs and the index, which is the
  clue the broader claim was never what the code did.

- **`gc` deleted the only readable copy of every object without ever reading
  the pack it wrote.** `write_pack` is `fs::write` followed by `Ok`, and
  nothing between it and the deletion loop established that the file on disk
  was the file intended -- so a short write, a full disk or a bad sector was
  enough to destroy the loose objects and leave a pack that could not be read
  back. The pack's own checksums now gate the deletion: on any mismatch `gc`
  deletes nothing and says the repository is unchanged apart from an unused
  pack, which is safe to remove.

  The checksums already existed. `write_pack` computed a CRC32 per object and
  `write_pack_index` wrote it into the `.idx`, and then `load_pack_index` read
  it into `_crc32` and threw it away. A grep for `crc32` across `src/` found
  ten hits, all in `storage/pack.rs`, and not one of them was a comparison.
  The "CRC32 integrity" the ontology advertised for the pack format and for
  `gc` had never been checked once, in any code path, since the format was
  written.

  The check is a CRC over the stored bytes rather than a decode-and-compare,
  and that is a decision rather than a shortcut. The checksum covers the bytes
  after compression *and* encryption -- exactly what lands on disk -- so it
  needs no passphrase, no decompression, and not the encryption lock `gc`
  holds while packing. That is what lets `verify` use the identical check: a
  round trip through decryption would have made `verify` fail for any caller
  who does not hold the repository's key, turning a diagnostic into a gate.

- **`verify` called a fully packed repository valid after examining nothing.**
  `verify_objects` walks `objects/`; packs live in the sibling `packs/`. `gc`
  removes every loose object and the empty shard directories but leaves
  `objects/` itself, so a packed repository reached the end of verify with a
  count of zero, reported "All 0 loose objects verified", and was pronounced
  "Repository is valid" without a single object having been opened. Packs are
  now checked against their recorded checksums, a damaged pack is named, and
  packed objects are counted in `objects_checked`.

- **The check named `object_hashes` did not hash anything.** A successful
  `store.read` means the bytes decrypted, decompressed and parsed -- not that
  they are the object the name claims. The name an object is stored under *is*
  its hash, so the comparison was always available; `verify` now recomputes it
  with the same `Object::hash()` that `ObjectStore::write` names objects by.
  This catches the case content addressing exists for and the old code could
  not see at all: a *valid* object filed under a different object's name,
  which reads back without complaint and is simply the wrong object.

- **`verify` no longer claims more than it checked.** "Repository is valid"
  became a message that names what was examined and says what matching
  checksums do and do not establish -- that the bytes on disk are the bytes
  that were written, not that a pack holds everything the repository needs.
  Trees and blobs are reachability-checked through refs, the DAG and the
  index; their content is re-hashed only where it is loose. Five descriptions
  that called this a "full integrity check" are scoped to match: the ontology
  capability and command entries, the `verify-and-fix` workflow step, the
  `--help` text, and the MCP tool description an agent reads before choosing
  it.

- **The same overstatement in the documentation, including a compliance
  claim.** `docs/NIST_800-171.md` credited control 03.14.08 to "`ironvcs
  verify` checks the object graph and the audit chain" -- verify has never
  touched the audit chain, which is a separate command, `verify-audit`. The
  row now says what each command covers and states plainly that `verify`
  checks neither the audit chain nor signatures. `docs/DESIGN.md` listed
  verify as checking "all hashes, signatures, refs"; it checks no signatures
  at all, and `tag --verify` is what does. Also scoped: two rows and the LITP
  glossary entry in `docs/ONTOLOGY.md`, and the completed roadmap item in
  `docs/ROADMAP.md`.

  Worth stating because it is the reason this class of defect persists: the
  code claims and the documentation claims are written at different times by
  different passes, and fixing one half leaves the other half asserting the
  original. No `.md` file in this repository is compiled into the crate
  (`grep -rn "include_str" src/` finds only source files reading themselves),
  so nothing in the test suite could ever have caught the divergence.

- **`gc` reported a disk saving it could not know, and swallowed the failures
  that made it wrong.** Nothing removes the packs from earlier runs, and
  `store.list()` returns packed objects as well as loose ones, so a second
  `gc` re-packs the whole repository and leaves the previous pack in place;
  `bytes_saved` was never the change in repository size. It now reports loose
  bytes replaced by pack bytes, and says so in those words. A `remove_file`
  that failed was discarded by `.is_ok()`, leaving the file on disk counting
  against the saving just claimed -- those are now reported, with the reason
  in the server log.

- **`merge` and `converge` reverted every deletion on either side, cleanly and
  silently, whenever the merge base could not be found.** `find_merge_base`
  answers `Option`, and both commands wrote `None => None` and merged with no
  base at all. That is not a degraded merge, it is a different operation: with
  no base, `merge_trees` sees a file one side deleted as a file the other side
  added, marks it `Added`, puts it in the merged tree, and reports
  `merged: true, has_conflicts: false`. No conflict, no warning, no prompt --
  and `converge` does it on an agent's behalf with nobody looking at the
  result. Both now refuse, through a single `require_merge_base`.

  Two separate bugs produced the `None`, and only one of them is the obvious
  one. Unrelated histories -- a repository fetched or imported into another --
  genuinely have no base, and `rebase` already refused that case. The other is
  a **damaged object**, and it is the one that makes this reachable in an
  ordinary repository: both ancestry walks read parents with
  `if let Ok(Object::Commit(commit)) = store.read(hash)` and no `else`, so an
  unreadable commit was indistinguishable from a root commit. The walk stopped,
  reported no common ancestor, and the merge proceeded. Three lines below the
  swallow, the same function already returns an error for exceeding a depth
  limit -- a condition strictly less serious than a corrupt object graph.

  `is_ancestor` had the same swallow and the same consequence for
  fast-forward detection, and `converge --dry-run` called it through
  `.unwrap_or(false)`, so a repository whose ancestry could not be read at all
  was told its real run would be a 3-way merge. All three now propagate. There
  is no shallow clone or graft in this tool, so a parent that is absent or
  unreadable is damage rather than a boundary, and is reported as such.

- **`verify` reported "DAG is connected" over a walk that had stopped.**
  `walk_commit_dag` had the same unguarded `if let Ok(...)` read, and
  `verify_dag` concluded only from `missing_parents` -- a list that can only be
  populated by a commit which *was* read, since an unreadable commit names no
  parents. So a corrupt commit produced an empty findings list and a positive
  statement of connectivity, with a reachable-commit count covering just the
  part the walk got through. Driven against the unfixed binary, a repository
  with two commits and the first one corrupt reported
  `DAG is connected (2 commits reachable)`.

  The check now reports unreadable commits separately from missing parents,
  because the two call for different work, and says the reachable count is a
  lower bound rather than a total whenever the walk stopped early. The object
  check's "All N objects verified" is now "All N **loose** objects verified":
  it reads `objects/` and nothing else, so a packed object was never checked
  and never counted, and the old phrasing read as a whole-repository guarantee.

- **A suggestion arm promised a refusal that did not exist.** The advice for
  "share no common commit" ended with "`merge` is also refused between
  unrelated histories; there is no `--allow-unrelated` equivalent". It was
  written while only `rebase` refused. The claim is now true, and the arm is
  neutral about which command the caller ran, since `merge`, `converge` and
  `rebase` all reach it.

- **`identity::did` carried no warning that its signatures do not work,
  while `identity::ucan` documented the identical defect in thirty lines.**
  One half of the identity system disclosed the problem and the other was
  silent, so a reader of `did.rs` would reasonably believe
  `DidKeyPair::verify` worked. It does not, and cannot: `sign` computes
  `SHA3-256(private_key ‖ data)` while `verify` computes
  `SHA3-256(public_key ‖ data)`, and the public key *is* the hash of the
  private one, so verification fails for every genuine signature.

  Nothing is changed about the scheme here, deliberately. The one-character
  fix is the dangerous one: making `verify` hash the private key would make
  it succeed and would make this a MAC, where anyone able to verify can also
  forge. There is no asymmetry in a hash chain, and ML-DSA-87 already exists
  in `crypto::signatures` for whoever replaces it. `verify` has no callers at
  all, which is the only reason this is latent.

- **`test_sign_verify` never called verify.** It signed, asserted the result
  was non-empty, and carried a comment conceding that verification does not
  work -- a test whose name is the only thing claiming the round trip holds.
  Replaced by three tests that pin what is actually true, including one that
  asserts `verify` *rejects* a genuine signature and says in its failure
  message that whoever fixes the scheme must delete it deliberately.

- **`DidMethod` is a label that selects nothing**, now documented and pinned
  by a test. `generate` stores the method and derives the key identically
  whichever is passed; there is no Ed25519 implementation anywhere in the
  crate. Since `--method ed25519` is the CLI default, `did generate` reported
  an `Ed25519` key that is a SHA3 hash chain. The variants are kept because
  they are serialized into `did.json` files that already exist.

- **The DID document advertised a context URL that does not exist, and the
  wrong suite for post-quantum keys.** The JSON-LD context was spelled
  `ed2519-2020` rather than `ed25519-2020`, so a consumer resolving it got
  nothing; and the list was fixed, so an ML-DSA document declared the Ed25519
  suite. The context now follows the method, and the ML-DSA arm carries only
  the base DID context -- there is no registered suite URI for ML-DSA
  verification keys, and inventing a plausible one would be a new false claim
  rather than a fix for this one.

- **`agent.default_metadata` is now stamped on every commit this tool
  creates.** It had been accepted, validated and read by nothing, so an agent
  that configured it got unannotated commits and no indication why.

  `metadata` is now a required argument of `Commit::new` rather than a field
  defaulting to `None`. That is deliberate: the four rewrite paths destroyed
  metadata precisely because the set of preserved fields was a thing to
  remember, so a new commit-creating command could not be written without
  answering the question. The nine call sites were enumerated by the compiler
  rather than by grepping -- the previous survey of them, done by reading,
  missed three.

- **`merge.auto_resolve` is deprecated: it is accepted, has no effect, and
  warns.** This one is worth stating plainly, because "connecting" it would
  have been a serious regression. `docs/DESIGN.md` described it as "attempt
  auto-resolution before reporting conflicts", and that is already what a
  recursive merge does unconditionally -- `handle_content_conflict` runs
  `three_way_merge` on every conflicting file and reports `AutoResolved`
  whenever no edits overlap.

  So there was no behaviour left to select, and both available readings are
  wrong. Honouring the key literally would make `auto_resolve = false`
  *disable* line-level three-way merging, turning every cleanly mergeable file
  into a conflict -- and since the stored default is `false`, wiring it up
  would have broken merges for everyone who never set it. Reading it as "pick
  a side on conflict" silently discards one side's changes, which
  `merge.default_strategy = ours|theirs` already says explicitly for a caller
  who means it.

  The key stays parseable, because the key set is closed and removing the
  field would make one dead line reject a user's entire file.

- **The configuration blocks in `docs/DESIGN.md` and `docs/ONTOLOGY.md` did
  not parse.** Both were presented as `.ironvcs/config.toml`, and an
  unrecognised key refuses the whole file, so every setting in them was being
  discarded by anyone who copied them:

  ```console
  $ ironvcs status      # with the old DESIGN.md block as config.toml
  {"warnings":["The configuration file ... could not be parsed, so none of
   its settings are in effect: TOML parse error at line 5 ..."],...}
  ```

  `core.hash_algorithm`, `agent.batch_mode` and the entire `[server]` section
  do not exist anywhere in the crate. `agent.default_output` and
  `core.auto_sign` were under the wrong sections. `security.audit_log` was
  removed a release ago. `ONTOLOGY.md` additionally folded the airgap, network
  and encryption settings -- real keys, but in three *different* files -- into
  the same block, which is what made it unparseable from line 4.

  Both are rewritten from the verified README block, split by the file each
  section actually belongs to, and confirmed to load with zero warnings. The
  old blocks were confirmed to fail, and a deliberately reintroduced
  `hash_algorithm` was confirmed to break the new one, so the check is
  measuring what it claims to.

- **Amending, rewording, cherry-picking or rebasing a commit destroyed its
  metadata.** `snapshot --metadata` writes agent annotations onto a commit and
  `search --metadata` finds commits by them, so this is live data with a
  producer and a consumer -- and any rewrite silently dropped it:

  ```console
  $ ironvcs snapshot -m x --metadata '{"team":"infra"}'
  $ ironvcs search x --metadata team=infra
  {"total":1,...}
  $ ironvcs amend -m y
  $ ironvcs search x --metadata team=infra
  {"total":0,...}          # before this commit
  {"total":1,...}          # after
  ```

  The cause was structural rather than four separate oversights. `Commit::new`
  cannot express "like this commit, but with new content", so every command
  that replaces a commit called it and then hand-copied the fields it
  remembered -- `amend` message, author and parents; `reword` tree, parents and
  author; `cherry-pick` message only; `rebase` message and author. Each
  remembered a different subset and all four forgot `metadata`, which is what
  happens when the preserved set is a thing to remember rather than the
  default.

  `Commit::rewriting` now carries provenance forward for all six rewrite call
  sites, so there is one place to change when a field is added rather than
  six to remember. Two fields are deliberately **not** carried, and the
  reasons are on the constructor: a `pq_signature` covers contents that just
  changed, so copying it would produce a commit claiming to be signed that
  cannot verify; and `timezone` describes a particular instant, while a
  rewrite stamps a fresh UTC `timestamp`, so pairing the source's `-0700`
  with it would make `export-git` assert an offset that does not describe the
  time beside it. The existing code already dropped both -- correctly, but by
  accident rather than on purpose.

- **`merge.default_strategy` could not take effect no matter what it said.**
  `--strategy` carried clap's `default_value = "recursive"`, so `merge` was
  handed `Some("recursive")` on every single invocation and the branch that
  would have consulted the configuration was unreachable. This is the
  two-defaults shape again -- a default beside the reader and another beside
  the parser, with nothing forcing them to agree -- and the third instance
  this release after `fips_mode` and `IRONVCS_OUTPUT`. Here the two agreed on
  the word, which is why nobody had noticed and why removing clap's default
  changes nothing for a caller with no configuration file:

  ```console
  $ ironvcs merge feature                      # no config
  {"strategy":"recursive",...}

  $ ironvcs config set merge.default_strategy ours
  $ ironvcs merge feature                      # config now reaches it
  {"strategy":"ours",...}

  $ ironvcs merge feature --strategy theirs    # the flag still wins
  {"strategy":"theirs",...}
  ```

- **`performance.lfs_threshold` had a second default in `lfs migrate`**, a
  `10 * 1024 * 1024` literal next to the `unwrap_or`. The configured value
  and the literal happened to agree, which is the only reason this was not
  already a contradiction -- and would have stayed the only reason until
  someone changed one of them. `--threshold` still wins over both. Note that
  `lfs migrate` converts a file that is over the threshold **or** matches a
  tracked pattern, so an explicitly tracked pattern is unaffected by this
  setting, by design: typing `lfs track` is a stronger instruction than a
  size.

- **A configuration value no command could honour was accepted without
  complaint.** `merge.default_strategy` is a `String`, so `config set
  merge.default_strategy octopus` reported success and left a repository in
  which every `merge` would fail with an error that never mentioned the
  configuration. It is now refused at `set`, refused by the file writer on
  the same terms, and -- for a file written by hand, which never went through
  either -- reported once at load with the default used instead:

  ```console
  $ ironvcs config set merge.default_strategy octopus
  {"error":{"code":"INVALID_INPUT",
            "details":{"names":["merge.default_strategy"]}},...}

  $ printf '[merge]\ndefault_strategy = "octopus"\n' > .ironvcs/config.toml
  $ ironvcs status
  {"warnings":["merge.default_strategy is set to `octopus`, which no command
   can act on, so `recursive` is used instead: Unknown merge strategy:
   'octopus'. Valid: recursive, ours, theirs"],...}
  ```

  The check delegates to `MergeStrategy` itself rather than restating its
  vocabulary, which is why the message above can list the valid strategies
  without this module knowing them. A second list of the same words is the
  seam this release has already closed five times.

- **None of the fifteen `LitConfig` settings could be reached from the command
  that exists to serve them.** `config get core.default_branch` answered
  `{"code":"GENERAL_ERROR","message":"Operation failed"}`, and so did every
  other key in that space, because `lit config` served a disjoint eleven-key
  airgap and network space through its own tables and had never heard of the
  other one. Two configuration systems, one of them invisible, is worse than
  one: an agent that reads the documentation, sets a key and is told the key
  does not exist cannot tell a typo from an unwired feature.

  Both spaces are now served from one command surface, each from its own
  single source -- `KEYS` for the airgap and network settings and
  `LitConfig::KEYS` for the rest. Neither list is retyped, and a test asserts
  they are **disjoint**, because a key claimed by both would be read from one
  store and written to the other, so `set` then `get` would return the old
  value with no error anywhere.

- **`config set` wrote a key to a file nothing reads.** `save_global` always
  wrote `~/.litconfig.toml`, while `load` reads the first existing of
  `[".ironvcsconfig.toml", ".litconfig.toml"]` -- so on any machine carrying
  the current name, the write landed in a shadowed file: success reported, no
  effect. Nothing had called `save_global` yet, which is the only reason this
  was not already a live bug, and it would have become one the moment this
  commit wired `config set`. The target is now whichever accepted name exists,
  so a machine still holding the old file is edited in place rather than
  gaining a second file that loses to it.

- **`config set` would have pinned every default into the user's file.** Both
  save functions serialized the whole resolved `LitConfig`, so setting one key
  wrote all fourteen as explicit values -- turning a file that stated one
  thing into a file that states everything, and freezing that release's
  defaults for that user permanently. A later change to any default, including
  a security default like `security.fips_mode`, could never again reach anyone
  who had ever run `config set`. Writes now edit the document in place through
  `toml_edit`, touching one key:

  ```toml
  # why this repository pins the branch name   <- kept
  [core]
  default_branch = "trunk"                     <- kept

  [lfs]
  enabled = true                               <- the only thing written
  ```

  `toml_edit` was already in `Cargo.lock` as a dependency of `toml` itself, so
  this adds no crate and no supply-chain surface. Comments and layout survive,
  which a `toml::Value` round-trip would have destroyed.

- **An unparseable config file is no longer replaced.** A file with a syntax
  error is a file whose other settings the user still wants; rewriting it with
  one valid key to fix a typo nobody asked us to fix is data loss. The write
  is refused and names the file. Writes also go to a temporary file and are
  renamed over the target, so an interrupted write cannot truncate a
  configuration file.

- **The configuration's own warnings now reach the caller.** `load` returned
  them and `main` dropped them on the floor, so a user whose config file could
  not be read, could not be parsed, or named a removed key had no way to find
  out. Startup has no response of its own to attach them to, so they are
  published once and merged into whichever response the process emits:

  ```
  $ ironvcs status
  {"status":"ok","command":"status","warnings":["The configuration file
   .../config.toml could not be parsed, so none of its settings are in
   effect: TOML parse error at line 1, column 10 ..."],"branch":"main",...}
  ```

  A clean configuration adds no `warnings` key at all, so quiet output is
  byte-identical to what it was.

- **A typo in a key or a value was reported as `GENERAL_ERROR`.** Every
  refusal from this command now carries `INVALID_INPUT`, HTTP 400, and the key
  at fault in `error.details.names` -- the one channel the crate's disclosure
  policy does send to callers. `GENERAL_ERROR` told an agent "Operation
  failed" and suggested enabling debug logging; `INVALID_INPUT` tells it which
  field was rejected and that retrying the same request cannot succeed. The
  authored sentence still does not reach the caller, which is the crate's
  policy and not this commit's to change.

- **`security.audit_log` resolved for reads and not for writes.** The alias
  table was consulted inside `read_key` only, so `config get security.audit_log`
  worked while `config set security.audit_log true` reported the key
  unsupported. An alias that exists in one direction is a contract that half
  works, which is harder to discover than one that does not work at all.

- **`config set` reports which file it wrote**, and takes `--global` to choose
  the user-global file over this repository's. The same key can live in either,
  and "it worked" without naming the file leaves a caller unable to tell which
  one it just changed, or to undo it. The MCP `config` tool advertises `global`
  too; declaring the flag in the handler and not in the ontology would have
  been the schema drift this release has already fixed three times.

- **A value a configuration file cannot hold is refused instead of clamped.**
  TOML integers are signed 64-bit, so a `u64` above `i64::MAX` has no
  representation; it is now rejected at parse time, which keeps the writer
  total. A JSON null in `agent.default_metadata` is refused for the same
  reason -- TOML has no null, so `set` would have reported success for a value
  no later `get` could return. Metadata is written as TOML structure rather
  than as a JSON string, because a string reloads as `Value::String` and
  `{"a":1}` would come back as five characters instead of an object.

  **Still not read by anything.** `config get/set/show` serve these keys, and
  no command yet obeys them. Connecting each one has to be done against the
  default the code already applies, not on top of it -- `merge.default_strategy`
  for instance cannot take effect until clap stops supplying
  `default_value = "recursive"` ahead of it, which is the same two-defaults
  shape as the `fips_mode` contradiction fixed in the previous commit.

- **A configuration file that set one key was silently discarded in its
  entirety.** `LitConfig`'s fields were not optional, so `toml::from_str`
  required every one of them, and `load` then dropped the failure with
  `if let Ok(local) = ..`. Probed directly against the committed code, four
  realistic files:

  ```
  [core]    default_branch = "trunk"            -> ERR missing field `default_output`
  [core]    default_branch + default_output     -> OK
  [security] fips_mode = true                   -> ERR missing field `encryption`
  [performance] threads = 4                     -> ERR missing field `parallel_io`
  ```

  Three of the four parsed as nothing and were thrown away without a word, so
  a user who wrote a two-line config to turn FIPS mode on got a file that did
  nothing, including the key they wrote it for.

  There are now two types instead of one. `PartialConfig` is what a *file* can
  say -- every field `Option`, because a file that mentions one key is silent
  about the others -- and `LitConfig` is the resolved value, with an answer for
  everything. Layering is "each `Some` wins".

  That split also fixes the merge, which was the same confusion at the other
  end. `merge_with` had no way to know which keys a file had mentioned, so it
  used "differs from the default" as the proxy. For a `bool` that proxy can
  only ever express the non-default value: with `fips_mode` defaulting on, no
  file could have turned it off. And the hand-written list covered **11 of the
  15 fields** -- `security.encryption`, `security.audit_log`,
  `performance.auto_pack_threshold` and `performance.lfs_threshold` were
  absent, so those four were ignored even by a file that parsed.

- **`security.fips_mode` defaulted to `false` in the configuration while
  defaulting to `true` in all three places that act on it** --
  `crypto::CryptoConfig` (twice) and `crypto::encryption::EncryptionConfig`.
  Nothing read the config field, so the contradiction was inert; wiring it up
  without noticing would have silently turned FIPS mode off for every user
  without a config file. The default is now `true`, which is what the code
  already does. **This is the reason the config was not simply "wired up" as
  found: the literal reading of that instruction would have weakened a
  security control.**

- **`config set security.fips_mode flase` stored `false` and reported
  success.** Every boolean in the old `set` parsed as `value == "true" ||
  value == "1"`, so any other string -- a typo included -- meant `false`. A
  misspelling that turns a security control off and answers `ok` is the worst
  available behaviour. Booleans now accept `true/false`, `1/0`, `yes/no` and
  `on/off`, and refuse anything else without changing the value.

- **`get`, `set`, `entries` and the merge were four hand-written lists of the
  same 15 keys, and had drifted.** Besides the four fields missing from the
  merge, `agent.default_metadata` and `lfs.track_patterns` appeared in none of
  the three accessors, so they could be set in a file and neither read back
  nor written by `config set`. All four are now generated from one
  `config_table!` invocation; adding a key is one line, and `apply` names
  `partial.<section>.<field>` directly, so a key in the table with no field in
  the matching partial struct is a compile error rather than a key that
  quietly stops layering. Fourth instance of this seam in this release, after
  the MCP tool schema, the `ai` fallback and `config show`/`config get`.

- **A misspelled config key used to be a line that did nothing.** Every table
  is now `deny_unknown_fields`, and `load` reports the parse failure instead of
  swallowing it, so the file and the offending key are named. **This is a
  breaking change to the config format**: a file containing a key IronVCS does
  not recognise is now reported as unparseable rather than partly applied. The
  only key actually removed is `security.audit_log`, and it is still accepted
  and ignored with a warning naming its replacement, because turning someone's
  working config into a hard error would be worse than a key that does nothing
  and says so. Audit logging has always been `security.network_audit_log`,
  which is the one that is wired; `lit config` already accepts
  `security.audit_log` as its alias.

  `load` now returns `LoadedConfig { config, warnings }` rather than the config
  alone. A caller that is told nothing cannot know its configuration was
  discarded, which is the same lesson as the commit before this one.

  Nine tests, where there were none: a partial file parses, silence leaves a
  key alone, a file can turn off a setting that defaults on, all fourteen keys
  actually layer (the test asserts its own case list is the same length as
  `KEYS`, so a new key cannot be added without one), `get`/`set` cover exactly
  the declared keys, a typo'd key and a typo'd boolean are both refused, and a
  saved config reloads to the same values.

  **Nothing reads the resolved value yet.** The format underneath is now
  correct and the loader reports what it could not use, but `cli.rs` still
  discards it; connecting it is the next commit, and the binding says so
  rather than looking wired.

- **Twelve commands could not do part of what they were asked, said so only
  on stderr, and returned a response indistinguishable from success.** The
  previous commit added the channel; this one connects the producers, so there
  is now something to read.

  The one that matters most is `core::worktree::tracked_paths`. Seven commands
  call it -- `merge`, `rebase` (all three paths), `resolve`, `revert`,
  `cherry-pick` and `stash` -- to learn which files were tracked before they
  move the working tree, so they can delete the ones the target commit lacks.
  When the index will not parse it returns an empty list, which is correct:
  the index being unreadable is one of the states these commands exist to get
  out of, so they degrade to leaving the files on disk rather than refusing.
  What was wrong is that the only record of the degradation went to a terminal.
  These are exactly the commands whose silent data-loss defects this release
  has spent four commits fixing, and the fix was reporting to nobody.

  Driven against the real binary, with a control. A clean `reset --hard`:

  ```
  {"status":"ok","command":"reset","message":"HEAD is now at 0955d114... first",...}
  ```

  no `warnings` key, and `gone.txt` removed. The same reset with a present but
  unparseable index:

  ```
  {"status":"ok","command":"reset","warnings":["The index could not be read,
   so this reset cannot tell which files were tracked and did not remove files
   missing from the target commit; they are left on disk: Failed to parse
   index: expected value at line 1 column 1"],"message":"HEAD is now at ...
  ```

  and `gone.txt` is still there -- the warning is not only present, it is
  true. `IRONVCS_OUTPUT=human` prints the same text under `warning:` and
  prints nothing extra on the clean run.

  Also moved onto the channel: `checkout`'s `tracked_by_head`, whose three
  failure arms (unreadable HEAD, unreadable commit, unwalkable tree) each
  leave files on disk; the two operation-log failures in `commit` and `reset`,
  which mean `undo` will not offer the operation that just happened;
  `import-git`'s skipped loose objects and packs; `export-git`'s skipped
  objects; and `converge`'s unreleased leases, which block another agent until
  they expire. That last one's own comment said it "has nowhere to report" --
  which was true, and was the problem.

  `read_pack_entries` also had its message corrected. It said "skipping pack
  entry", singular, and then `break`s -- which abandons every remaining object
  in the pack. The `break` is right: `pos` is only meaningful if every
  preceding entry decoded, so once one fails there is no next entry to move
  to. But the message described a much smaller loss than the one that
  happened, and it now names the pack, the entry, and how many objects went
  unimported.

  One trap found while wiring it. `CommandOutput` flattens the response into
  its own JSON object, so a response struct that *also* serialized a
  `warnings` field would have put that key in the object twice -- a duplicate
  key, which parsers resolve differently and none of them wrongly. The field
  on the struct is `#[serde(skip)]`: it is how a command hands its warnings to
  the envelope, and the envelope is the single place the key appears.

  Two tests, which is two more than the channel had: one drives `reset --hard`
  over a corrupted index and asserts the warning is present, says what the
  consequence was, reaches the wire exactly once, and is accurate (the file it
  says was left on disk is on disk); one asserts a quiet `reset` emits no
  `warnings` key at all, so the common case is byte-identical to what callers
  parsed before the channel existed. The first fails against the prior code --
  verified by removing just the `ResetResponse::warnings` override, which
  reproduces exactly the old state: `exactly one warning was expected, got []`.

  The 32 response literals that needed a decision were enumerated by the
  compiler, not by me: adding the field to the twelve response types broke
  every in-crate construction of them. Each was then filled by hand with
  either the local sink or `Vec::new()`, because a site filled with an empty
  Vec by default is a site where a warning is silently dropped.

- **`reset --human` printed "HEAD is now at ..." twice.** `ResetResponse`'s
  `message` already begins with that sentence, and `human_readable` prefixed
  another copy of it, so one reset produced two near-identical lines. Found
  while driving the binary to check the warnings above -- a defect in the
  rendering of an otherwise correct response does not show up in any other
  way.

- **The write-ahead log's base64 decoder could not refuse anything, so
  `tx rollback` wrote corrupted bytes over the file it was restoring and
  counted it restored.** There were five copies of `base64_encode` and five of
  `base64_decode` in the crate. The five encoders were behaviourally identical
  (four byte-identical). Four of the decoders validated. The fifth, in
  `transaction.rs`, did not:

  ```
  _ => 0,                           // every unrecognized byte becomes zero
  if chunk.len() < 4 { break; }      // a truncated tail is silently dropped
  ```

  and its only return was `Ok(result)` -- a `Result` signature with no `Err`
  anywhere in the body. Reproducing that body exactly, on the WAL payload for
  `b"foobar"` (`Zm9vYmFy`):

  ```
  one corrupted character, Zm9v!mFy  ->  Ok(b"foo\x02ar")
  truncated by one, Zm9vYmF          ->  Ok(b"foo")
  ```

  Both would have been written over the user's file by `rollback` and counted
  in `restored`. A truncated payload is not an exotic input here: a crash
  part-way through a write is the event a write-ahead log exists to recover
  from.

  The sharpest part is at the call sites. `transaction.rs:186` and `:212` each
  already had the right error arm -- `Err(e) => rollback_errors.push("Failed
  to decode WAL for ...")` -- which could never run. The recovery path was
  written as though the decoder validated, because the signature said it did.
  **A `Result` is a claim about the body, and a caller cannot check it.** That
  is what makes this worse than an ordinary missing check: the correct handling
  was already there, waiting for an error that never came.

  There is now one `crate::base64` with one `encode` and one `decode`, and all
  eleven call sites use it; 10,302 characters of duplicated codec are gone.
  The shared `decode` keeps the *permissive* whitespace filter from the four
  validating copies rather than the narrower CR/LF-only one from the fifth,
  because unifying onto the stricter rule would have rejected input the network
  callers accept today -- a regression wearing a cleanup's clothes. There were
  also no tests for base64 anywhere in the crate; there are now six, covering
  every length 0-32, all 256 byte values, the known vectors, and the two cases
  the WAL copy got wrong.

  This defect was **not reachable**: `record_wal` has no callers, so the loop
  that decodes WAL entries runs zero times. It is recorded as a fix rather
  than a hazard because the decoder was reachable from the other four call
  sites the moment anyone reused it, and because the unification removes the
  possibility rather than the instance.

- **`stash push` left a file HEAD does not have sitting in the working tree,
  while reporting that it had saved the working directory.** `stash.rs` had a
  private `restore_to_commit` beside the shared `core::worktree` one. The
  private copy wrote the target tree's files and rebuilt the index, and never
  removed a path the target tree lacks -- so a newly added file was recorded
  in the stash and also left on disk.

  Driven against the old code, with a control: after `add sub/new.txt` and
  `stash push`, the response said "Saved working directory and index state"
  and `status` said `clean: false, untracked: ["sub/new.txt"]` -- the
  command's own report contradicted by the next command. After the fix the
  file is gone, `status` is clean, and `stash pop` brings it back with its
  contents intact.

  Now uses the shared helper, which is a strict behavioural superset: the same
  write loop and index rebuild, plus the deletion of previously tracked paths
  absent from the target and the pruning of the directories that empties.
  Ninth instance in this release of a private copy sitting beside a correct
  shared one.

- **Every command can now report a warning in its response, because stderr
  was never a disclosure channel for an agent.** A command that could not do
  part of what it was asked wrote the fact to stderr and returned a successful
  response: `merge` left files on disk and said nothing in its JSON; `commit`
  reported success with `agent.auto_sign` set and no signature on the commit;
  the server's audit recorder printed "the event above is not in the log" and
  carried on. The callers of this tool are agents reading JSON, so all of that
  went to nobody.

  `CommandOutput` and the msgpack envelope now carry `warnings: Vec<String>`,
  supplied by a defaulted `CommandResponse::warnings` and rendered in the one
  `format_response` function -- so the field is uniform across all 59 response
  types, the six response *enums* included, without touching any of the 289
  struct literals that construct them. Empty is skipped in serialization, so a
  quiet command's output is byte-identical to before, and `#[serde(default)]`
  is present because a `skip_serializing_if` without it is half a round trip.

  The human form prints them too. Rendering them only into the JSON would
  have inverted the very defect being fixed.

  This commit adds the channel. The producers -- `tracked_paths` and its seven
  callers, `reset --hard`, `checkout`, the two oplog sites, `auto_sign`, the
  import and export skip counts, and the audit failure -- follow.

- **Two agents could each hold the exclusive lease on the same file, and both
  were told so.** `swarm.rs` and `intent.rs` each had a private
  `lease_file_name`. When `swarm`'s was fixed earlier in this release to hash
  the path -- the old sanitizer mapped `/` to `_` and passed `_` through, so it
  was not injective -- `intent`'s kept the old one. From that commit onward the
  two halves of the lease system addressed *different files* for the same path,
  so neither could see the other's lease.

  Driven before the fix, in a fresh repository:

  ```
  intent create "work" --agent alice --scope src/main.rs
    -> "scope clear, and a lease was acquired on every scoped path"
  swarm lease-acquire --agent bob --path src/main.rs
    -> "Lease acquired on 'src/main.rs' for 300 seconds"
  swarm lease-list
    -> 2 lease(s): alice on src/main.rs, bob on src/main.rs, neither expired
  ```

  Both orders behaved the same way. `lease-list` is the witness: it reported
  the one thing a lease exists to prevent as ordinary output, because it reads
  the directory and both files were in it.

  `intent` also still carried the collision the `swarm` fix removed:
  `intent create --scope src_main.rs` while another agent held `src/main.rs`
  was refused with "already leased by another agent", naming the holder of a
  lease nobody held.

  There is now one `core::lease` module with one `FileLease`, one
  `lease_file_name` and one `leases_dir`, and both callers use them. `intent`
  also parses the file as `FileLease` rather than as an untyped `Value`; read
  untyped, a lease missing `expires_at` came back through `unwrap_or(0)`,
  which reads as expired, which reads as free.

  The shape is the one this release has hit repeatedly: **a second copy of a
  rule is created by the visibility of the first.** Both copies were correct
  when written. The divergence arrived later, from fixing one of them -- which
  means the fix is what broke the pair, and no amount of care at either
  original call site would have prevented it.

- **A lost transaction state file left a lock nothing could clear, and the
  refusal pointed at the command that could not help.** `tx begin` refuses
  while `transaction.lock` exists and says to run `tx rollback`. But both
  `commit` and `rollback` read `transaction.json` with `?` *before* the two
  `remove_file` calls that clear the lock, so an absent or corrupt state file
  made all three commands fail and left the lock in place. A crash between
  `begin`'s two writes is enough to produce it.

  Driven before the fix: `tx begin` then deleting `transaction.json` gave
  `begin` -> refused, `commit` -> error, `rollback` -> error, lock still
  present. There was no supported way out.

  `rollback` now reads the state best-effort and clears the lock regardless,
  because aborting is its entire contract. It reports `restored: 0` and says
  the write-ahead log was unknown rather than claiming a rollback happened --
  an unreadable log is not an empty one. `commit` still refuses, and should:
  committing asserts the transaction's work is accounted for, and an unreadable
  state file is not evidence of that. What changed is that the escape it names
  is real, and its `suggestions()` arm now names it. Driven after: `commit`
  refuses with that advice, `rollback` clears the lock, `begin` works again.

- **`status` compared HEAD and the index in only one direction.** The `staged`
  list iterates the index and asks whether HEAD disagrees, which finds
  additions and modifications. A path present in HEAD and *absent* from the
  index was never examined, so it was invisible.

  The omission was justified in a comment: nothing removes a path from the
  index, there is no `rm`, so a staged deletion could not arise. True of `rm`
  and false in general -- the case arises whenever something moves HEAD forward
  without updating the index, which is what `merge`, `rebase` and
  `resolve --finish` each did until the preceding commits fixed them, and which
  remains reachable with two ordinary commands: `reset --hard <old>` then
  `reset --soft <new>`.

  That is why those three defects were silent rather than merely wrong. The
  repository sat on a commit whose files were on neither the disk nor the
  index, `status` answered `clean: true`, and the next commit dropped them from
  history. New `staged_deletions` field, carried into `clean` and printed as
  `deleted:` in the human form, with `#[serde(default)]` so an older response
  still deserializes. With no `rm`, a non-empty value means a command moved
  HEAD and left the index behind, which makes this the canary for the whole
  class rather than only a reporting fix.

- **Two hand-rolled HEAD writes bypassed the repository's encryption.**
  `clone` and `stack push` wrote HEAD with a raw `fs::write` instead of
  `core::refs::update_head`, which routes through `write_ref_file` and is what
  applies encryption. In an encrypted repository that left HEAD, and so the
  checked-out branch name, in plaintext. Nothing failed, because
  `read_ref_file` deliberately reads an unencrypted ref as it stands so a
  repository predating encryption still works -- which is precisely what made
  it silent. `stack push` also wrote no trailing newline where every other
  writer does; harmless, since `read_head` trims, and the kind of divergence a
  single writer prevents.

  Both now call `update_head`. **Verified by source reading, not by driving an
  encrypted repository**: `migrate-encryption` needs setup this round did not
  get to, and it fails with a bare `GENERAL_ERROR`, which is recorded below as
  a missing `suggestions()` arm. `stack push` was driven on an unencrypted
  repository and switches HEAD correctly; `clone`'s HEAD path needs a running
  server, since `clone` of a `file://` URL is deliberately unimplemented.

- **A merge conflict wedged the repository: `merge` wrote a conflict list that
  `resolve` could not read.** `core::merge::FileMergeResult::conflicts`
  carried `#[serde(skip_serializing_if = "Vec::is_empty")]` and no
  `#[serde(default)]`. `merge` serializes that list to
  `<metadata>/merge/conflicts.json`, where every clean, added or deleted entry
  omits the field; `resolve` deserializes the same file at the top of
  `execute`, before dispatching any subcommand, and serde requires a field that
  has no default.

  So any merge with at least one non-conflicting file produced a conflict state
  that no `resolve` subcommand could open, and there was no way forward: a
  second `merge` is refused on sight of `conflicts.json`, correctly, which is
  what turned a broken command into a dead end. The only escape was deleting
  the merge state by hand, which the refusal's own suggestions named.

  Proven minimally before fixing: with `"conflicts": []` added to each entry by
  hand and nothing else changed, the same `resolve` invocation parsed and ran.
  `#[serde(default)]` is now on the field. **A `skip_serializing_if` is half of
  a round trip** -- the other half is the `default`, and the two have to be
  added together.

- **Finishing a conflicted merge discarded every file that existed only on the
  merged branch.** `merge`'s conflict path wrote `conflicts.json` and
  `MERGE_HEAD` and nothing else, so the index still held only our side.
  `resolve --finish` builds its tree from that index, which meant a file
  present only on the incoming branch was dropped from the merge commit --
  having been listed in `conflicts.json` as `"status":"added"` moments earlier.

  `merge_trees` had already computed the complete merged entry set, including
  those additions, and then threw the tree away whenever conflicts remained
  under the recursive strategy. It now always builds it: `has_conflicts`
  remains the signal that a merge is unfinished, and all four consumers already
  branch on that before reading `tree`. `merge`'s conflict path stages the
  result, so the index describes the whole merge while the conflicts are
  settled, and `resolve --finish` additionally writes the tree it commits --
  the same omission fixed in `merge` and `rebase`.

  Conflicted paths are staged holding our content, which is what they already
  had on disk; the conflict list, not the file content, records that a decision
  is outstanding. Verified that `resolve --finish` is still refused while any
  entry remains a conflict, and that both `--strategy=ours` and
  `--strategy=theirs` produce the chosen side.

  Driven end to end with no hand-editing: a conflicted merge now stages
  `theirs_only.txt`, `resolve --all --strategy=ours` settles the one conflict,
  `resolve --finish` reports `merge_complete: true`, and both the merge commit
  and the commit after it contain all three paths.

- **`rebase` replayed the entire shared history, duplicating every commit the
  two branches had in common.** `collect_commits_since` walked back from HEAD
  until it hit the stop commit *by identity*, and the stop commit it was given
  was the upstream **tip**. A tip is only an ancestor of HEAD when the branch
  has not diverged -- which is precisely the case where a rebase has nothing to
  do. For any genuinely divergent branch the walk never matched, ran to the
  root, and returned the whole history to be replayed on top of the upstream.

  Driven: three shared commits plus one commit unique to `feature`, rebased
  onto `main`. Reported `rebased_commits: 4` where 1 is correct, and produced
  an eight-commit history in which `shared1`, `shared2` and `shared3` each
  appeared twice under different hashes. A branch that was merely *behind* its
  upstream, with no commits of its own, had its shared commit duplicated too
  and was reported as a successful rebase of one commit.

  The stop is now the merge base, via a new `fork_point` that refuses when two
  histories share no commit at all. `collect_commits_since` also refuses when
  it reaches the root without finding the stop commit: that cannot happen with
  a merge base, which is the point -- the condition that used to produce a
  silently wrong answer now produces a refusal. Both refusals have
  `suggestions()` arms. The unrelated-histories one is defensive: `resolve_rev`
  rejects an unknown revision before `fork_point` is reached, so no caller
  observed it in testing.

  After the fix the same scenario reports `rebased_commits: 1` and a linear
  five-commit history. The two non-divergent cases were checked for regression:
  a branch ahead of its upstream still replays its own commits and nothing
  else, and a branch behind it reports "nothing to rebase".

- **`rebase` moved the branch ref without writing the working tree or the
  index, on all three of its paths.** Same defect and same consequence as
  `merge` above: the files stayed as they were while the branch pointed at the
  replayed commits, `status` reported clean because it compares the working
  tree against the index and both were stale together, and the next commit
  built its tree from that index and discarded everything the rebase had
  brought in. Driven: after rebasing onto `main`, `main.txt` was absent from
  disk and from the commit that followed.

  `rebase --abort` was the sharpest case. Its message reads "HEAD restored to
  original position", which was true of the ref and of nothing else -- the one
  command whose entire purpose is to undo left the abandoned rebase's files in
  place and reported success. All three paths now restore through
  `core::worktree::restore_to_commit`. The abort restore is a guarantee rather
  than a fix for an observed symptom: `rebase` refuses a conflict before moving
  any ref, so the reachable case is an interactive rebase that has already
  advanced the branch.

- **Two shared helpers, replacing copies written within a day of each other.**
  `core::worktree::commit_tree_hash` and `restore_to_commit`. `merge` had
  grown a private `get_commit_tree_hash` in the previous commit of this
  release, and `rebase` needed the same thing in this one; the test helper
  `paths_in_commit` went the same way and now lives in
  `tests/commands/test_helpers.rs`. Both copies existed because the original
  was private, not because anyone decided two were wanted.

- **`merge` never wrote the working tree, and the next commit dropped the
  merged branch from history.** Both writing paths moved the ref and returned
  `merged: true` without touching the working tree or the index. A
  fast-forward merge called `advance_current_ref` and nothing else; the
  merge-commit path wrote the merged tree into the object store, named it from
  a commit, and then put it nowhere a caller could see.

  Every surface reported success. `merge` answered
  `{"merged":true,"fast_forward":true}`. `status` answered `"clean":true` --
  because it compares the working tree against the index and both still held
  the pre-merge content. The divergence was between HEAD and the index, and
  nothing compares those two.

  The loss arrived one step later. `commit` builds its tree from the index, so
  the first commit after a merge wrote a tree with no trace of the merged
  branch. Driven end to end: on `main` with `base.txt`, a `feature` branch
  adding `feat.txt`, `merge feature` reported a fast-forward to the feature
  commit, `feat.txt` was absent from disk, `status` said clean, and the next
  commit's tree held `base.txt` alone. The control matters -- the same
  `checkout` command does produce `feat.txt` from the feature commit, so the
  absence is the tree's content and not a checkout failure.

  Both paths now call `core::worktree::restore_to_tree`, which `cherry-pick`
  and `revert` were migrated onto earlier in this release for the same defect.
  `merge` was not on the list of commands still to migrate, because nobody had
  noticed it never wrote files at all. The conflict path is unchanged and is
  honest: it writes `conflicts.json` and `MERGE_HEAD` and returns
  `merged: false`.

  This also makes `file_results` true for the first time. Every entry in it was
  computed by `merge_trees` and reported per path -- "merged", "ours",
  "theirs" -- describing writes that had never happened.

  Three tests were added, because the existing `test_merge_fast_forward`
  asserted `resp.merged`, `resp.fast_forward` and `!resp.has_conflicts`, and
  all three of those are literals in `merge.rs`. It asserted that `true` is
  `true`, and it passed for the entire life of the defect.

- **`add` counted files it had skipped, and could not stage anything at all
  from some locations.** `add_file` returned `Result<(), _>` and skipped
  metadata-directory paths with a bare `Ok(())`. Both callers read that as
  "staged" and incremented, so `add .ironvcs/config` answered
  `{"files_added":1}` having staged nothing. Driven: `files_added: 1`, and
  `status` listing only the file added before it.

  The same guard had a second defect behind it. It judged the components of
  the *absolute* path, so a repository that merely lived somewhere below a
  directory named `.lit` or `.ironvcs` matched on every file: `add` staged
  nothing, reported success for each file, and `status` went on calling them
  untracked. The tool's own user-level directory is `~/.lit`, so a repository
  kept under it was unusable for reasons no output mentioned. Driven at
  `E:/.lit/innerrepo`: `add real.txt` answered `files_added: 1`, `status`
  answered `untracked: ["real.txt"]`.

  `add_file` now returns whether it staged, both callers count only when it
  did, and the check reads the repository-relative path. A path named outright
  is refused rather than skipped: a walk such as `add .` skipping a file is a
  different situation from a caller naming that exact file, and for the latter
  a count of zero is true but easy to miss.

  The test that covered this contained `assert!(result.is_ok() ||
  result.is_err())`, which holds for every `Result` ever returned. It is now an
  assertion about the count, which is what was wrong.

- **`checkout` moved HEAD before writing the working tree on two of its four
  paths.** The local-branch switch and the create-from-remote path called
  `update_head` first; the two detached paths called `set_head_detached` after.
  Nothing marked the difference and nothing enforced either.

  The order matters for one case, and it is the case that happens: a
  working-tree write that fails partway. With HEAD already moved, HEAD names
  the target while the files are still partly the branch being left, so
  `status` reports the difference as the caller's *own uncommitted
  modifications*. It reads as local work, and a caller who believes it can
  commit a half-switched tree. With HEAD moved last, a failure leaves HEAD
  where it was and `status` describes the damage against the commit the
  repository is still on -- true, and recoverable by re-running the checkout.

  All four paths now move HEAD last. In the create-from-remote path the branch
  ref is still written first, deliberately: a ref nothing points at is inert,
  where a HEAD pointing at a half-written tree is not.

  This was a two-line change only because of an earlier fix in this same
  release: `checkout_commit` was changed to take the tracked set as a parameter
  instead of reading HEAD itself, so it is HEAD-independent and the ordering is
  a free choice. Driven afterwards on all four paths -- local switch, bare name
  matching one remote branch, `<remote>/<branch>`, and a raw hash -- each
  landing on the right branch or detached state with a clean `status` and the
  expected files present.

- **The LFS threshold help text said `10MB` for a default of 10 MiB.** A caller
  sizing a file against the documented number is off by 485,760 bytes. Now
  `10 MiB, 10485760`.

- **A misspelled AI provider sent the API key and the repository diff to the
  wrong vendor.** `call_ai_api` chose three things from `config.provider` --
  the endpoint, the request body shape and the authentication header -- and all
  three had a `_ =>` arm resolving to OpenAI's. Nothing validated the value.

  One transposed letter was enough. `provider: "anthropoc"` sent an Anthropic
  API key as `Authorization: Bearer` to `api.openai.com`, in a body built from
  the staged diff and the commit messages. The credential went to the wrong
  vendor and the repository content went with it, and the only report was
  whatever that endpoint answered.

  `AI_PROVIDERS` is now the list, `load_ai_config` refuses anything not on it,
  and the endpoint match has no `_` arm. Driven: `provider: "anthropoc"` is
  refused as `CONFIG_ERROR` naming both real providers and saying nothing was
  sent; `"anthropic"` and the no-config default both pass validation and fail
  only on the fake key, which is the correct place to fail.

  This is the same defect as the `ai.json` hardening earlier in this release,
  one level further in: that fix made an *unreadable* config refuse rather than
  fall back to the least private destination available. Here the file parses
  and the value inside it was the thing nobody checked. The note on
  `load_ai_config` already stated the principle; it was applied to the file and
  not to its contents.

- **`export-git` wrote a detached HEAD into every export, and sometimes no HEAD
  at all.** `read_head` resolves HEAD to a hash in both cases -- it follows the
  symbolic ref -- so it can never answer "which branch". The code tested
  `head.contains('/') || head.len() > 50` to decide whether the answer was a
  hash, and the answer is always a hash, so every export took the detached path.

  Driven, with git as the oracle: a source repository on `main`, with
  `refs/heads/main` exported correctly right beside it, produced an export in
  which `git rev-parse --abbrev-ref HEAD` answers `HEAD` -- git's own spelling
  of detached. The comment above the block read "Update HEAD to point to
  current branch". It never did, for any repository, since the feature was
  written.

  Two more defects in the same seven lines. When the hash could not be mapped
  the write was skipped entirely, leaving a destination with no HEAD file --
  not a git repository -- and `"status":"ok"`. And `unwrap_or_else(|_| "main")`
  was the *only* way the symbolic-ref branch could ever be reached, since
  "main" is the one plausible value under fifty characters with no slash: an
  unreadable HEAD was the sole path to the branch that wrote a ref name, and it
  wrote a name it had invented.

  Now `get_current_branch`, which answers the question and fails exactly when
  HEAD is detached. On a branch that was exported, HEAD names it; detached,
  HEAD is the mapped commit, which is what git itself writes; and if neither is
  possible the export refuses rather than leaving a directory that is not a
  repository. Driven both ways after: on a branch `git rev-parse --abbrev-ref
  HEAD` answers `main`, and from a detached source it answers `HEAD`.

  This is the twelfth site of the detached-HEAD class and the only one that
  writes into another tool's repository format.

- **A filesystem path containing `@` was treated as an SSH remote.**
  `is_ssh_url` was `url.contains('@') && url.contains(':') && !url.contains("://")`.
  Every Windows absolute path carries a `:` at index 1, so any Windows path
  with an `@` anywhere in it qualified; a POSIX path did too, since the `:`
  only had to appear somewhere.

  Driven: a real repository at `E:/ivtest-at@peer` was accepted by
  `remote add` and then failed `fetch` with `"message":"Operation failed"`,
  because the SSH transport had been handed a local path. After the fix the
  same remote fetches -- 3 objects transferred, 1 branch updated. A scoped
  package directory such as `node_modules/@scope/pkg` on a Windows drive hit
  the same path.

  The predicate was also written twice -- here and inline in `parse_ssh_url` --
  so narrowing one would have left the detector and the parser disagreeing
  about what an SSH URL is, invisibly, since the two are never called with the
  same input. They now share `is_scp_form`, and a test pins the agreement in
  both directions.

  Narrowed deliberately rather than rewritten: the `@` requirement that was
  already there is kept instead of adopting git's bare `host:path` rule, so
  this can only classify *fewer* strings as SSH than before and cannot newly
  break a remote that works today.

- **Any unrecognised URL scheme was treated as a local filesystem path.**
  `detect_transport` chose `TransportKind::Local` in its `else` arm, so a
  scheme the tool has no transport for was classified as a path:
  `resolve_path` then did `PathBuf::from("gopher://host/repo")` and
  `canonicalize()`.

  Driven: `remote add weird gopher://192.168.1.50/repo` returned
  `"status":"ok"` and `remote list` showed it. The first sign of trouble was at
  `fetch`, as `"code":"GENERAL_ERROR"`, `"message":"Operation failed"` and the
  two generic suggestions -- "Cannot resolve remote path" has no
  `suggestions()` arm. So a remote was recorded at one moment and found to be
  unusable at another, with nothing in between saying why, and a one-character
  typo took the same path: `htps://` and `ironvc://` were both accepted.

  `Local` is now chosen *positively* -- `file://`, or a string with no
  `scheme://` at all -- and anything else with a scheme is
  `TransportKind::Unsupported`. `remote add` refuses it at add time, naming the
  scheme it was given and every scheme that does work, and records nothing.
  Driven after: `gopher://`, `htps://` and `ironvc://` all refused with
  readable suggestions; `ironvcs://`, `lit://`, `https://`, `file://`, the SCP
  form and a bare path all still accepted. The bare-path case has a test
  listing five shapes, because that is what made the `else` arm hard to remove:
  `../other-repo`, `E:/repos/thing` and `\\server\share\repo` are real
  remotes and none of them has a scheme.

- **`GET /api/v1/diff` discarded `ref1`, `ref2` and `word_diff`.** The route
  passed `false, None, None` to a `diff::execute_at` that takes all three, so a
  request naming two commits was answered with the working-tree diff.

  Driven, and the reason this one is worse than the others in this family: in a
  repository with commits A and B and a dirty working tree,
  `GET /api/v1/diff?ref1=A&ref2=B` returned a response **byte-for-byte
  identical** to `GET /api/v1/diff` with no parameters -- `BBB -> UNCOMMITTED`,
  where `ironvcs diff <A> <B>` reports `AAA -> BBB`. Elsewhere in this release a
  discarded argument at least changed a field in the response, as with
  `POST /branch` falling through to `action:"list"`. Here there was nothing at
  all for a caller to compare against: same status, same shape, different
  question answered.

  All three are now read. `ref2` without `ref1` is refused rather than silently
  diffing the working tree, since a comparison with one side given is not a
  request anyone meant.

- **Every boolean GET parameter read `?x=1` as false, and every count read
  `?count=abc` as the default.** `oneline`, `staged`, `stat` and `messages`
  were `.map(|s| s == "true").unwrap_or(false)`, so `?oneline=1`,
  `?oneline=yes` and `?oneline=TRUE` were silently false; `count` and `max`
  were `.parse().ok().unwrap_or(default)`.

  Now `query_flag` and `query_count`. Booleans accept `true/false`, `1/0`,
  `yes/no` and `on/off`; absent is still false, which is the one case the caller
  cannot have meant otherwise. Anything else is refused, naming the parameter
  and what it accepts. Driven: `?oneline=1` now returns `"oneline":true`,
  `?oneline=banana` and `?count=abc` are refused with readable suggestions, and
  `?count=2` still returns two commits.

  This is the `HEAD~abc` defect in a different surface -- an absent value and
  an unparseable one becoming the same thing -- and it was recorded as
  known-open one round ago with the note "not driven". It is driven now.

- **Two machine-readable self-descriptions still named the product `lit`.**
  `GET /api/v1` reported `"name":"lit"` at `"version":"3.0.0"`, and the
  published ontology reported `protocols.cli.binary = "lit"`. Both driven.

  The ontology one is the consequential half: it is the single field in the
  whole contract that says *what command to run*, and an agent on an install
  carrying only the primary binary would have been told to run a name it does
  not have -- precisely the failure `src/progname.rs` exists to prevent, in the
  one document written to be read by something that cannot ask. Both now use
  `progname::DEFAULT`, the primary name rather than the invoked one, so a
  remote caller is not told a different product name depending on which alias
  the operator happened to type.

- **`remote add` refused `ironvcs://` and accepted `lit://`.**
  `NetworkValidator::validate_url` tested `url_parts.protocol != "lit"`, while
  `lit_protocol::is_lit_url` -- the function that decides whether that
  validator is consulted at all -- accepts both spellings. So the scheme this
  project writes was rejected by the one code path that exists to enforce a
  network policy, and the scheme kept for other people's config files was the
  only one that worked. The rename's compatibility story, inverted.

  Driven: in a fresh repository, `remote add legacy lit://192.168.1.50/repo`
  returned `"status":"ok"`, and `remote add new ironvcs://192.168.1.50/repo` --
  same host, same protocol, same everything but the spelling -- returned
  `"code":"GENERAL_ERROR"`, `"message":"Operation failed"` and the two generic
  suggestions. Nothing in the response named the scheme as the problem, and
  nothing hinted that the other spelling would go through.

  Both schemes are now accepted, from `lit_protocol::SCHEMES` rather than a
  literal. Stated precisely, because the first draft of this entry overstated
  it: `validate_url` has exactly one caller, and that call sits inside an
  `is_lit_url` test, so a non-native URL never reaches it. Its new refusal is
  defensive only -- correct, tested, and not on any path a caller can take
  today. The behaviour change that a caller does see is that `ironvcs://` is
  accepted. Refusing an unusable scheme is a separate fix, below.

  Two related findings in the same module, fixed in the same change. The LAN
  host allowlist loads from `~/.litconfig` -- no extension, so a third filename
  distinct from both entries of `core::layout::USER_CONFIG_FILES` -- and after
  the rename it had no new-name path whatsoever: the only file in which a
  network policy is written down was reachable under the old name alone. It now
  looks for `~/.ironvcsconfig` first and falls back to `~/.litconfig`, the same
  precedence the other user config already had, so an existing file keeps
  working. Two of the module's messages named the old file and now name both.

- **A malformed revision moved a ref to a commit nobody named, and said it
  worked.** `HEAD~N` and `HEAD^` were parsed in three places --
  `reset::execute_resolve`, public and already used by `revert`, and
  byte-identical private copies in `cherry_pick` and `rebase` -- all three doing
  `target[5..].parse().unwrap_or(1)`. An empty suffix and an unparseable one
  were indistinguishable, and both meant one commit back.

  Driven in a five-commit repository, before:

  | given | resolved to | git resolves to |
  | --- | --- | --- |
  | `reset HEAD~abc` | `HEAD~1`, reported `"status":"ok"` | refusal |
  | `reset HEAD^^` | `HEAD~1` | `HEAD~2` |
  | `reset HEAD^2` | `HEAD~2` | second parent of a merge |
  | `reset <16 hex chars>` | accepted, then `REF_NOT_FOUND` whose suggestions name `branch`, `tag` and `remote list` | refusal naming the length |

  The first line is the defect: a typo in a revision moved a branch to a commit
  the caller had not asked for, and reported success. The default was not
  wrong to exist -- bare `HEAD^` really does mean one commit back -- it was
  wrong to be reachable by a suffix that had been given and not understood.

  Now `core::revision::resolve`, one parser, called by all four commands.
  `HEAD~` and `HEAD^` alone mean one; `HEAD~N` means N; `^` repeated k times
  means k, which it did not before; `HEAD^N` for N above 1 is **refused**
  rather than silently given this tool's meaning instead of git's, and the
  refusal names both meanings and the `HEAD~N` form that is unambiguous. A
  revision beyond the start of history is refused with how far back history
  goes. Each refusal has a `suggestions()` arm added in the same change and
  verified through the binary, because `Display` sanitizes a message without
  one to "Operation failed".

  `ObjectHash::is_valid_hex` is the other half: the three copies accepted any
  16-or-more hex characters, so a short hash became a missing *reference* and
  the caller was told to go and look at branch names. `checkout` had fixed
  exactly this, with `is_object_hash`, private to `checkout.rs` -- the sixth
  instance in this release of a correct implementation sitting beside callers
  who wrote their own. `checkout` now calls the shared one too.

- **Committing on a detached HEAD moved `main` and orphaned its tip.** Ten
  commands resolved the branch to write with
  `get_current_branch(..).unwrap_or_else(|_| "main".to_string())`.
  `get_current_branch` fails *precisely* when HEAD is detached, so the fallback
  was never a neutral default -- it named a specific, real, usually important
  branch the caller was not on.

  Driven: four commits on `main`, HEAD detached onto the third, then
  `ironvcs commit`. It reported `"status":"ok"`, moved `main` to the new commit
  so `main`'s previous tip was unreachable from any ref, and left HEAD where it
  was so the new commit was not reachable from HEAD either. The most-used
  command in the tool, destroying a branch tip, reporting success.

  Eleven sites across ten commands: `amend`, `cherry_pick`, `commit`, `merge`
  (twice), `resolve`, `revert`, `reword`, `snapshot`, `squash`, `uncommit`.
  `rebase` was already correct. `reset::move_head` has had the right logic --
  the branch if on one, `set_head_detached` otherwise -- private, since before
  most of those sites were written; it is now
  `core::refs::advance_current_ref` and all twelve call it.

  `converge` and `undo` were fixed earlier in this release and the other nine
  left, which was fixing instances instead of the pattern.

- **`cherry-pick` and `revert` never wrote the working tree.** Both wrote a
  tree, a commit and a ref and stopped, so the working tree and index held the
  pre-operation content while HEAD held the new commit: `status` reported every
  affected file as staged in the opposite direction, and committing again would
  have undone the operation. The response said `files_changed: N` for files
  that had not changed anywhere a caller could see.

  Found as a red gate, not by a sweep. `test_cherry_pick_commit` asserts the
  picked file is on disk afterwards and had always passed -- because
  `checkout main` used to leave the other branch's files behind, so the file it
  found was one an earlier checkout failed to remove rather than one
  cherry-pick wrote. Fixing `checkout` removed the prop. Two defects cancelling
  inside a passing test for the third time in this release, and the only one
  where the test's own assertion settles the correct behaviour.

  Both now restore the working tree and index from the tree they committed, via
  a new `core::worktree::restore_to_tree`. Driven: the picked file is on disk
  and `status` is clean; the reverted file holds the restored content and
  `status` is clean.

- **A branch switch left the other branch's files behind.** `checkout main`
  from a branch holding a file `main` never had left that file on disk, so the
  working tree was the union of both branches. The leftover then became
  *untracked*, which is the part that made it stick: it survived `reset --hard`
  too, since that correctly leaves untracked files alone, and nothing offered
  to remove it. An `add .` on the target branch would commit the other
  branch's file into it, and `status` called a freshly checked-out branch not
  clean. There was no `fs::remove_file` in any working-tree restore path in
  `src/`.

  The guard is the substantive half of the fix.
  `refuse_if_work_would_be_lost` only ever walked the files a checkout would
  *write* -- a complete question while nothing was deleted, and an incomplete
  one the moment something was. It now also checks every path the current
  commit tracks that the target lacks: content matching HEAD is safe to delete
  because it is in history on the branch being left, content that differs is
  not, and the differing paths are named in `details.paths` alongside the
  overwrites. `--force` discards, as before.

  Only files the branch being left tracked are removed. Untracked files are
  never touched -- they are in no commit, so nothing else holds them -- and
  that has its own test, because it is the way this change could do harm.

- **`reset` corrupted the index it had just rebuilt, and the default mode did
  it.** Driven against the binary: `ironvcs reset HEAD~1`, no flags, reports
  `"status":"ok"` and `"HEAD is now at ..."`, and afterwards `ironvcs status`
  fails with `GENERAL_ERROR` and never recovers. `reset_index_to_tree` rebuilt
  the index from the root tree's entries keyed by `entry.name`, so a
  subdirectory was recorded as though it were a file -- `sub` carrying the
  subtree's hash -- and no blob beneath it got an entry. `status` then called
  `fs::read` on a directory. The recovery command left the most basic query
  permanently broken and reported success.

  `checkout_commit` carries a comment describing this mechanism exactly -- the
  name-keyed index, the subdirectory recorded as a file, the blobs with no
  entry, `status` failing outright -- as something already fixed in `checkout`.
  It was fixed there and left here, one file from the comment diagnosing it.

  `reset --hard` had a second copy in `reset_working_tree`, restoring only
  top-level files, so a nested file stayed at its modified content while the
  response said HEAD was at the target -- and the top-level file beside it was
  restored, which is what made it hard to see. That function's comment read
  "Remove tracked files that aren't in the tree" above code that removed
  nothing: the intended contract stated in a sentence, over an implementation
  that did not honour it, which reads to the next person as handled. It now
  removes them. That is right for this command specifically -- `reset --hard`
  is documented as "Discard all changes" and takes no `--force`, so there is no
  guard to add and nothing to escape. Untracked files are left alone, with a
  test, because a file that was never committed is not a change to tracked
  content. Which files were tracked comes from the index read before the
  rebuild; if the index cannot be read the reset proceeds without removing
  anything and warns, because an unreadable index is one of the states
  `reset --hard` exists to get out of.

- **`stash push` left nested changes in the working tree, and `stash pop` could
  not restore them.** Three more copies: `restore_to_commit` cleared the
  working tree one level deep, so `stash push` left a modified file inside a
  subdirectory exactly as it was while reporting "Saved working directory and
  index state"; `apply_stash_entry` could not restore one, in its working-tree
  walk or in the separate walk over the stashed index tree.

  Those two are why `a_nested_file_is_stashed_and_restored` passed, and had
  passed throughout: the file holds the right content after a pop because the
  push never reverted it. A test asserting the correct behaviour and passing
  for the wrong reason -- harder to see than one asserting the wrong thing, and
  the reason these walks were missed when `stash push`'s tree-building bug was
  fixed earlier in this release. The suite reported the nested case as covered.

  So the new tests are split by half, not by round trip:
  `stash_push_reverts_a_file_in_a_subdirectory` checks the half that was
  invisible, and the pop test overwrites the file with a sentinel first so it
  cannot pass by the pop doing nothing. A round-trip test proves the round trip
  and neither half; when the halves share a defect it proves nothing.

- **`rebase`, `cherry-pick` and `revert` dropped every subdirectory from the
  commits they wrote.** `rebase main` reported "Successfully rebased 2
  commit(s)" and the rebased commits no longer contained `sub/deep.txt`. Driven
  against the binary: afterwards `diff --staged` reported that path as *added*,
  which is to say HEAD's tree had lost it. The file stayed on disk and
  untouched, so nothing looked wrong until the branch was checked out
  elsewhere -- history loss with no symptom at the time it happened.

  One function written three times. `cherry_pick.rs`, `revert.rs` and
  `rebase.rs` each held a byte-identical private `load_tree_files` that walked
  `tree.entries` once and keyed a map on `entry.name`. A tree entry's name is a
  single path component, and a `"tree"` entry names a subtree object that must
  be read to reach the blobs beneath it, so the map held `sub` with a subtree's
  hash where a blob's belonged, and never held `sub/deep.txt`. All three then
  build their output tree by iterating that map, so a file the map never
  mentioned was absent from the tree, from the object written, and from the
  commit -- while the response counted it in `files_changed`.

  `core::diff::collect_tree_files` has recursed correctly the whole time, is
  public, and is already used by `diff`, `status`, `resolve` and `merge`. These
  three did not call it. So the fix is one walk rather than three corrections:
  `collect_tree_blobs` is now the only recursion over a tree in the crate,
  `collect_tree_files` is a projection of it, and `tree_files_by_path` is the
  keyed-by-path view these commands wanted.

  Checked before choosing the fix, because it decided whether the tree format
  had to change: `a/b/deep.txt` survives commit and checkout today, because
  entry names in this format already carry slashes -- `commit.rs` writes a
  subtree entry literally named `a/b`. A recursive read was therefore enough,
  and nothing about how trees are written needed touching.

  Four more sites of the same shape were found in the same survey, in `reset`
  and `stash`; they are listed below and fixed separately. Checked and **not**
  defects: `transport::walk_commit_graph` and `export_git::dependencies_of`
  push every entry hash onto a worklist, so they do reach subtrees;
  `export_git::serialize_git_tree` is correct because a git tree is also one
  level deep; `clone::checkout_tree_recursive` recurses. `blame` compares a
  bare `entry.name`, but blaming a nested file works when driven, so it
  resolves the path by another route.

- **A default chose where repository content was sent.**
  `ai.rs::load_ai_config` could not fail: an `ai.json` present but unreadable,
  or present and not valid JSON, became `AiConfig::default()` --
  `provider: "openai"`, `endpoint: None` -- which `call_ai_api` resolves to
  `https://api.openai.com`. An operator who had configured a self-hosted
  gateway had the staged diff and commit messages sent to a third party
  instead, silently, because the config failed to parse. The fallback was to
  the least private destination available, selected by code that had just
  failed to learn what the operator wanted. A config that exists and cannot be
  read is now an error; a missing file is still the default, and the airgap
  validator gates the request either way.

  Three more of the same shape, none of which write but each of which reports
  a number or a list a caller acts on. `export_git` read remote-tracking refs
  with `unwrap_or_default()`, so an unreadable ref store became zero refs,
  none were exported, and `refs_exported` counted only what it wrote -- a
  short export reported as a complete one, in the command whose purpose is to
  hand the repository to git. `cli.rs`'s sync-plan reported "0 objects wanted"
  when the want list could not be computed, telling the operator the peer
  needs nothing; the sentence around that number had already been made honest
  about not contacting the peer. `diff --staged` defaulted the HEAD tree to
  empty and then took its "New file" branch for every indexed path, reporting
  the whole index as newly added -- and here an empty map is genuinely correct
  in a repository with no commits, so the two cases are told apart by
  `LitError::code()`, which already classifies "not found" once, rather than
  by a second copy of that classification.

- **`stash pop` deleted the entry before applying it.** The list was saved
  with the entry already removed and `apply_stash_entry` ran afterwards, so
  any failure inside it -- an unreadable tree, a missing blob, a write that
  failed partway -- left the stash entry gone and the working tree partially
  restored, with nothing to retry from. The stashed trees survived in the
  object store, but their hashes were not in the response, so the content was
  unreachable in practice. `stash apply` never had this problem: it borrows
  the entry and does not save the list. Pop differs from apply only in
  removing the entry, and that is now the last thing it does.

  `apply_stash_entry` also read and wrote alternately, so a blob that could
  not be read stopped the restore with the files before it already
  overwritten -- a working tree that is half the stash and half what was there
  before, which is neither state a caller can reason about. It now reads every
  blob before writing any. The write phase is still not atomic: a disk error
  partway through leaves a partial restore, and only writing to temporary
  files and renaming them would fix that. What this removes is the failure an
  unreadable or partially-fetched object store actually produces.

- **`absorb` reported work it had never done, and `NOT_IMPLEMENTED` became a
  code a caller can see.** `absorb`'s two `if dry_run` arms were
  byte-identical: both appended to a vector, and nothing in the function wrote
  a tree, a commit or a ref. It then reported "Absorbed N file(s)", so a
  caller was told its uncommitted changes had been folded into named commits
  while they sat untouched in the working tree -- and an agent that believes
  that is one step from discarding them. The targeting was not real either:
  `let _tree_hash = &commit.tree;` discarded the tree without reading it and
  the loop broke on its first pass, so every file was attributed to the newest
  commit rather than the one that last touched it. Its doc comment described
  analysing hunks and amending the owning commit, none of which existed.

  The body is deleted rather than guarded. Real absorb needs a diff of
  adjacent trees and a commit rewrite -- a feature, not a repair -- and
  leaving the walk in place would preserve the appearance of an
  implementation. This follows `stack restack`, which reported every stacked
  branch as restacked without touching one.

  Both now return `NOT_IMPLEMENTED`. `errors.rs` had listed that code as never
  produced, so both refusals went out as `GENERAL_ERROR` -- which tells an
  agent a retry might work, when this is the one error in the crate guaranteed
  to recur for every caller until someone writes the feature. `recoverable()`
  was already false for it and `http_status` already 501; the distinction
  existed in the table and never on the wire. A variant rather than a guard on
  the message text, for the reason `InvalidInput` is one: the site that raises
  it knows exactly what it is saying.

- **Four ways to create a branch, and only one of them refused to replace
  one.** `branch <name>`, `checkout -b`, `stack push` and `workspace create`
  all end in a `write_ref` to `heads/<name>`, which writes unconditionally.
  `branch` had checked since it was written, with a comment explaining that
  without the check it "reported `Create` while repointing an existing branch
  at HEAD -- losing its tip from the ref, with the reflog as the only record".
  The other three had no check, so each of them did exactly that.

  `workspace create` is the instructive one: it *does* check for a duplicate,
  and checks the wrong thing -- the virtual-branch list in `workspace.json`,
  never the ref on disk -- so a branch made by any of the other three was
  invisible to it. The doc comment on `load_workspace` has noted the
  `write_ref` half of this since the metadata half was fixed, which is how
  long a known-but-unfixed note can sit next to the code it describes.

  The check is now `branch::refuse_if_branch_exists`, called by all four, and
  it carries the branch name in `details.names`. The inline version produced
  `General`'s "Operation failed", so even the one command that refused could
  not say what it was refusing.

- **`intent create` claimed leases it did not hold.** `auto_acquire_leases`
  returns the paths it could not lease, `execute_create` put them in
  `details.unleased`, and the message ignored them: it said "scope clear,
  leases acquired" whenever the separate scope-overlap check came back empty.
  A path lands in `unleased` when the lease directory cannot be created, when
  a lease file cannot be read or parsed, or when another agent holds a live
  lease on it. So an agent was told it held exclusive leases on paths another
  agent was actively holding, which is the one outcome the lease exists to
  prevent. The comment directly above the call says it: an intent is not
  holding what it was not given.

- **The `checkout` guard covered two of its four paths.** `execute_at` has
  four routes that reach `checkout_commit` and rewrite the working tree. When
  `refuse_if_work_would_be_lost` was added earlier in this release it was
  wired into the branch route and `Remote::Branch`; `Remote::Tracking`
  (`checkout origin/main`) and `Remote::None` (`checkout <hash>`) called
  `checkout_commit` directly. Both went on silently overwriting uncommitted
  work -- the behaviour that guard exists to prevent, with a `--force` flag
  already plumbed through and ignored.

  The release notes said otherwise. The entry describing the fix stated the
  policy as "refuse by default, with `--force` to discard", and the
  "still outstanding" entry about checkout was struck as answered. Both are
  corrected rather than rewritten: a premature strike is worse than an open
  item, because a reader who checks the list learns the wrong thing.

  The gap survived because the test added with the guard drives the branch
  route, and a branch name and a commit hash do not take the same path through
  `execute_at`. One test per guard is not one test per path that needs it, and
  the new test says so where the next person will read it. The guard's own doc
  comment now states that every caller of `checkout_commit` comes through it,
  and that `create_new` is the one legitimate exception because it does not
  call `checkout_commit` at all.

- **A fail-open default, and then something wrote.** Four more instances of
  the shape this release keeps finding: a value that could not be read becomes
  a default, the default is indistinguishable from a legitimate empty answer,
  and the next thing the code does is write.

  `undo redo` was the worst. It wrote `heads/<current branch>` to a stored
  snapshot without comparing the current branch to the one the entry recorded,
  and `get_current_branch(...).unwrap_or_else(|_| "main")` meant a detached
  HEAD silently targeted `main`. So redo moved whatever branch happened to be
  checked out to a hash from another branch's history, discarding every commit
  after it. `execute_undo` has both guards, with comments explaining why
  refusing is the only safe answer -- written once, for one of two callers.
  They now live in `branch_for_replay`, which both call, because the next
  replay path should get them without anyone remembering to copy them.

  `stack push` erased every stack relationship in the repository when
  `stack.json` was unreadable or unparseable: `load_stack_meta` returned an
  empty map, `execute_push` inserted one entry and saved it. `clean` used the
  same corrupt-to-empty map to decide what to *delete*, so a stacked branch
  sitting on the same commit as `main` lost its base, fell through to the
  default-branch comparison and had its ref deleted -- losing the metadata
  made the command delete more, not less. `clean` also read its branch list
  with `unwrap_or_default()`, so an unreadable ref store became zero branches
  and a clean report, the identical shape to the `verify` defect above.
  `converge` defaulted the same "main" guess into five `write_ref` calls.

  A missing file still means an empty map, because that is what it means. The
  distinction none of these could make was between "there is nothing" and "I
  could not find out", and only the first is safe to write over.

- **`tag verify` called an unsigned tag a bad signature.**
  `Tag::verify_signature` returns `Err("Tag is not signed")` when there is no
  signature, and the call site rendered that as "Bad signature on tag 'v1.0':
  Tag is not signed". Those are opposite findings: a bad signature means the
  tag may have been modified and an agent checking a release should refuse it,
  while an unsigned tag means no signature was ever made and the answer is to
  get one. A security event reported as interchangeable with a missing step.
  The question is now asked before verifying rather than inferred from the
  failure text.

  The same line also put the raw `String` from `verify_signature` on the wire
  -- authored text with serde interpolated into it, reaching stdout and an MCP
  caller through `ironvcs_tag`. The branches it collapsed (a malformed key, a
  malformed signature, a signature that does not verify) differ in cause but
  not in what a caller does, so the sentence says the tag cannot be shown to
  be intact and the cause goes to the log. The lightweight-tag arm stays an
  error -- `verify` must not report success for something it did not verify --
  but its sentence reached a caller as `LitError::General`'s "Operation
  failed", so it now names the tag in `details`.

- **`verify` reported integrity in text nobody had written, and in one place
  in text that said nothing.** `VerifyResult.details` is an authored channel:
  every sentence in `commands/verify.rs` was written there and reviewed --
  "All 1203 objects verified", "Points to non-commit object", "4 missing
  parent commit(s)". Four arms were the exception. Two passed a raw `String`
  up from `verify_objects` and `verify_refs`, two passed
  `e.internal_message()` from `list_refs` and `Index::load`, and all four
  reach a caller through `GET /api/v1/verify` and the `ironvcs_verify` MCP
  tool. So a `std::fs` message and an index parse error went to the network
  from the one command whose output an operator reads most carefully.

  Sanitizing them to `user_message()` was the obvious fix and the wrong one:
  an integrity checker that reports a repository as broken without saying what
  is broken has failed at its only job. The reason is now authored once per
  condition in `unreadable()`, which also logs the foreign text to stderr --
  the server log under `serve` and `mcp-serve`, where `commit` and `reset`
  already send theirs.

  The sentence has to carry the distinction a caller cannot recover for
  itself. "This check found nothing wrong" and "this check did not run" are
  both an absence of findings, and only one of them means the repository is
  sound; an earlier round in this release found an `unwrap_or_default` here
  reporting "All 0 refs valid" for a ref store it had failed to read. So the
  text says the repository is neither known to be valid nor known to be
  broken, and two new tests pin both halves: that the io text does not appear
  in `details`, and that a check which did not run cannot be read as one that
  passed.

  A fifth arm, inside `verify_objects`, was the one that looked least like
  the others and took two tries to read correctly. A corrupt object reported
  `format!("Corrupt object: {}", e)`. `ObjectStore::read` returns a `String`
  rather than a `LitError`, and that string is authored at the point of
  failure with flate2, crypto and io text interpolated into it -- "Failed to
  decompress object: ...", "Failed to acquire encryption lock: ..." -- so all
  of that went on the wire too.

  The conditions inside it are genuinely different, but they do not change
  what a caller does: an object enumerated from the directory cannot be read
  back, so the store is damaged there and the object has to be refetched or
  restored. That is what the detail now says, with the reason in the log.

- **The desktop GUI showed a category phrase where the reason had already
  been computed.** All 21 `#[tauri::command]` functions rejected with
  `e.to_string()`, which is `LitError`'s `Display`: one fixed phrase per
  variant. Nothing leaked -- `Display` is sanitized for exactly that reason --
  but the code, the suggestions and the details were dropped on the way to the
  window.

  The cost is sharpest at the refusal added earlier in this release. A checkout
  that would overwrite uncommitted work walks the working tree, collects the
  files at risk, puts them in `details.paths`, and names the three ways
  forward: commit, stash, or `--force`. Through `to_string()` a user clicking
  "checkout" in the window saw `Operation failed`. The whole of the warning
  was computed and then discarded one line later -- on the one refusal in this
  codebase whose purpose is to prevent data loss.

  Both the commands and the frontend had to change, and the frontend half is
  not optional: the Rust side now rejects with `errors::error_object`, the same
  builder the CLI, both HTTP servers and the MCP server share, and `errMsg` in
  `gui/src/lib/tauri.ts` renders the message, the subjects and the
  suggestions. `errMsg` already had a branch that read `.message` off an
  object, so the payload change alone would have compiled, passed, shown the
  same three words, and looked finished. The banner also needed
  `white-space: pre-wrap`, without which the newlines collapse and none of it
  is visible.

  The serialization arm changed too, from `e.to_string()` to the same object
  shape. A caller that must first ask whether this rejection is a string or an
  object is back to branching on the shape of a failure.

  Verified by `cargo clippy --all-targets -- -D warnings` and `cargo test` in
  `gui/src-tauri`, `svelte-check` (111 files, 0 errors) and `vite build`, plus
  two new tests pinning that a rejection carries more than the category phrase
  and that both arms reject in one shape. The one link no test here reaches is
  Tauri's own serialization, checked instead in the pinned source: tauri
  2.10.3 defines `InvokeError(pub serde_json::Value)` with a blanket
  `From<T: Serialize>` that calls `serde_json::to_value`, so a `Value` error
  arrives in the JavaScript `catch` verbatim.

- **`gui/src-tauri` had never been gated.** It is not a workspace member, so
  `cargo clippy --all-targets -- -D warnings` had never run against it; the
  first run failed on a redundant `use serde_json;` that predates this change.
  Its `Cargo.lock` had also drifted far enough to still pin `pqcrypto-*`,
  `sha3` and `pbkdf2`, which the library stopped using when it moved to the
  `ic-*` stack. Both are the same fact: a crate nothing builds is a crate
  whose contracts nobody checks, which is why the flattening above survived
  every round of this release. The lock is updated here and the lint fixed.

- **Every error from either HTTP server claimed to be the server's own
  fault.** `serve.rs` wrote `500` beside every error body it built, and in
  `route_request` every `?` on a `String` becomes `LitError::General` -- so
  "Missing 'message' field", "Invalid JSON", "Invalid object hash" and "the
  object store is corrupt" were one answer. The same validation got a 400 on
  the eight routes that hand-wrote one and a 500 on the twenty that did not.

  For an agent the 4xx/5xx split is the whole signal: 5xx means the server
  failed and the request may be worth sending again, 4xx means the request was
  wrong and sending it again cannot work. Reporting a missing field as 500
  tells a retrying client to keep trying forever, and nothing in the body
  corrected it -- the body said "Operation failed".

  The status now comes from the code, through a new `ErrorCode::http_status`,
  for the same reason the message does: so the two cannot disagree. Request
  parsing raises a new `LitError::InvalidInput`, which is a real variant rather
  than a guard on the message text -- the other codes are chosen by text
  because the conditions they match are raised from several layers that cannot
  agree on a phrase in advance, whereas this one is raised only where a request
  is parsed. 17 `?` sites and all 8 hand-written 400 bodies now go through it.

  **A refusal now names the field it is about.** With the statuses fixed, a
  `POST /api/v1/commit` with `{}` returned a real 400 carrying the guidance
  "the field or value at fault is named there" -- and nothing named it.
  `user_message` reduces the authored "Missing 'message' field" to "Invalid
  input", which is what sanitization is for, so there was nowhere for the name
  to go. Found by driving the server, not by reading it: each half was right
  and the defect was in the relationship between them. Seventeen refusals now
  attach the field to `error.details.names`, which is what that field was added
  for last round, and a test asserts it. Softening the sentence instead would
  have made the tool honest and useless.

  `INVALID_INPUT` was also documented as *not produced*, on the reasoning that
  argument errors come from clap. True of the CLI, false of the servers, which
  parse request bodies themselves -- so a caller that wrote no branch for it on
  that advice was wrong. It is in `ErrorCode::PRODUCED` now, which the ontology
  derives from.

- **The servers sent one error shape and the CLI sent another.** Four more
  copies of the error body, on top of the five found last round: the HTTP loop,
  the stdio loop, the `lit://` daemon and `server.rs`, each building
  `{"error":{"message": e.user_message()}}` and dropping the code, the
  suggestions and the details. All four now call `crate::errors::error_http`,
  which returns the status and the body together. `error.message` still says
  what it said, so this adds keys to the existing contract rather than
  replacing one.

- **The MCP server never used JSON-RPC's field for structured error data.**
  `JsonRpcError` has had a `data: Option<Value>` field, correctly serialized
  and skipped when absent, since it was written. Every one of the six
  construction sites passed `None`, so an MCP client got a one-line message
  with no code and no suggestions -- while the `tools/call` path a few lines
  away already had the whole `error_object` in hand. Nothing had to be built
  for this. `resources/read` now sends it.

  That path also answered `-32602`, "invalid params", for *every* failure,
  including an unreadable repository -- telling a client its parameters were
  wrong when they were fine. It is `-32602` only for `INVALID_INPUT` now, and
  `-32603` otherwise.

- **An oversized request body was answered as though it were empty.**
  `serve.rs` read the body with `read_body(&mut request).unwrap_or_default()`,
  which discarded the body-too-large refusal and then routed an *empty* body.
  A request over the cap was answered with whatever the route says about a
  missing field, so the caller was told its JSON was wrong rather than that its
  request was too big. `server.rs` already answered 413 for the same
  condition. This is the release's recurring shape once more: the refusal was
  written, correct, and made unreachable by a default.

- **The MCP server sent no response at all when it could not read a body.**
  `if request.as_reader().read_to_string(&mut body).is_err() { continue; }` --
  so a client waited on a reply that was never coming. It now answers
  `-32700`. A refusal is a worse answer than a good one and a far better
  answer than none.

- **The chunked-body cap bypass was fixed in one of its two copies.**
  `serve.rs::read_body` carries a comment explaining that `body_length()` is
  the *declared* Content-Length and is `None` for a chunked request, so
  trusting it alone lets a chunked body skip the cap entirely and be read into
  memory unauthenticated. `mcp_serve.rs` still had `body_length().unwrap_or(0)`
  beside its own `take(MAX_BODY_SIZE)`, which silently truncated an oversized
  body and left it to fail as a *parse* error -- telling the caller its JSON
  was malformed when the JSON was fine and too long. Both are fixed the way
  `read_body` is: declared length as an early reject, the real bound on the
  read, one byte of overshoot read so it is detectable.

- **SECURITY: the push route returned authored text from the ref and crypto
  layers verbatim.** `serve.rs` interpolated a raw `String` from
  `core::refs::read_ref` into a 500 body (`"...could not be read ({})..."`),
  where every other caller-facing path in the codebase returns a fixed phrase
  per code. The reachable texts are io and serde messages and a decryption
  failure; none of them carries an absolute path, because Rust's `fs::read`
  errors do not include the path -- so this is a contract violation rather than
  a path disclosure, and it is reported as the former. The guidance the
  sentence carried is not lost: it is the internal message in the secure log,
  and the branch name reaches the caller as a sanitized `details.names`.

  The non-fast-forward refusal on the same route was a hand-written 409. It is
  now a `LitError`, which makes it a 409 through the existing
  `code()` guard -- and that guard tests for lower-case `non-fast-forward`,
  while the sentence it replaced began "Non-fast-forward". Had it simply been
  passed through, the rejection would have become a 500.

- **SECURITY: the admin routes returned the account store's internal messages,
  and reported a failed disk write as a bad request.** `UserStore::add_user`
  and `remove_user` returned `Result<_, String>` mixing two kinds of failure:
  "Account 'x' already exists" and "Password must be at least 15 characters",
  which are the caller's own mistake and which an operator cannot act on
  without being told, and "Failed to write account store: ..." and "Account
  store is not valid JSON: ...", which are the server's and carry serde and io
  text. The HTTP handler could not tell them apart, because by the time the
  string arrived the distinction was gone -- so it sent **both** as a 400 with
  the text verbatim.

  Split into `AdminError::{Request, Store}`, so the boundary can answer 400
  with the text for the first and 500 with a fixed phrase for the second, with
  the internal text in the audit record and nowhere else. A variant rather
  than a predicate over the message text: the suggestions table in `errors.rs`
  already classifies these exact strings once, by prefix, and a second copy
  keyed on the same prefixes is the defect this release keeps finding.

  The six `UserStore` methods with mixed error sets are converted. Every CLI
  call site got *shorter* -- `.map_err(LitError::Config)?` became `?`, through
  a `From<AdminError>` that keeps both kinds as `Config`, which is right there:
  the CLI edits the store file directly, as the operator, and `Config` is where
  the suggestions for all of these strings already live.

- **SECURITY: `batch` returned unsanitized internal messages to its caller.**
  `batch.rs` set `error: Some(e.internal_message().to_string())` -- the
  authored text that `user_message` exists to withhold. Every other
  caller-facing path returns a fixed phrase per error code. Driven, against a
  file with read access denied:

      "error":"Failed to read file E:\\ivtest-batch4\\locked.txt: Access is denied. (os error 5)"

  An absolute filesystem path, through the one path that skipped the
  sanitization the rest of the codebase applies. `error` now carries
  `user_message()`, and a new `error_detail` field carries the full sanitized
  object, so closing the leak relocates the information rather than losing it:

      "error":"I/O operation failed",
      "error_detail":{"code":"IO_ERROR","message":"I/O operation failed",
                      "details":{"paths":["locked.txt"]},"suggestions":[...]}

  Reachability was checked rather than assumed. Of the six commands `batch`
  supports, only `add` carries a path in an authored message, and the leak
  needed a file that exists and cannot be read.

- **`LitError` can now carry a sanitized structured payload, so a refusal
  whose content is a list can say what the list is.** `user_message` returns a
  fixed phrase per code and `suggestions` returns `Vec<&'static str>`, so
  neither could carry runtime data -- which is why `checkout`'s refusal named
  the at-risk files in a message that was then sanitized away, leaving the
  caller to be pointed at `status` instead. Now:

      "error":{"code":"GENERAL_ERROR","message":"Operation failed",
               "details":{"paths":["a.txt","sub/b.txt"]},"suggestions":[...]}

  `ErrorDetails` is deliberately **not** a `serde_json::Value`, unlike the
  `with_details` on the success responses in `response.rs`. The reason
  `user_message` exists is that authored text leaks absolute paths, hostnames
  and key material; giving an error an arbitrary JSON blob would reopen that.
  It is two named fields -- `paths` and `names` -- whose constructors drop
  anything outside the repository root and anything containing `..`, with
  tests asserting that no rendered path is absolute, carries a drive letter or
  carries a traversal.

  Implemented as a decorator variant, `LitError::Detailed { inner, details }`,
  rather than a field on each of the eight tuple variants, which are
  constructed at several hundred sites. Every method delegates to the inner
  error, which is what keeps the `suggestions` arms -- all of which match on
  the inner variant and its message -- working unchanged. The sharp edge:
  `suggestions` ends in a catch-all that routes to `caller_guidance()`, so the
  delegating arm has to come *first* or a decorated error silently loses the
  arm it really matches. That is a test, not a comment.

  **Four copies of one contract, found on the way.** The caller-facing error
  JSON was built by three byte-identical `json!` blocks, in
  `formatter::format_error`, in `response.rs` and in the MCP server, and the
  human rendering by two more identical blocks. Adding `details` to some of
  them would have been another instance of the defect this release is mostly
  about. There is now one `error_object` builder and one `error_human`
  renderer, and all the output paths call them -- which is also why `details`
  reaches a person reading a terminal and not only a JSON caller.

- **`checkout` silently destroyed uncommitted work and reported success.**
  The worst defect in the release. `checkout_commit` wrote every blob of the
  target tree over whatever was on disk, with no check of any kind. Driven:

      $ echo "PRECIOUS UNCOMMITTED WORK" > a.txt
      $ ironvcs checkout feature
      {"status":"ok","command":"checkout","target":"feature"}
      $ cat a.txt
      v1 committed content

  Because the content had never been staged, no blob for it existed in the
  object store. Unlike the `stash` defect above, it was recoverable by nothing
  at all.

  `checkout` now refuses, naming the files, and takes `--force` to proceed.
  The test is whether the bytes on disk exist in history: a file whose content
  matches the committed version is replaced harmlessly, and one matching neither
  HEAD nor the target holds work that exists only on disk.

  **Staging is deliberately not enough to lift the refusal**, and a first
  version of this guard got that wrong. `add` does write a blob, so the content
  survives as an object -- but `checkout_commit` rebuilds the index from the
  target tree, which destroys the only reference to that hash. Recoverable by a
  hash recorded nowhere is not recoverable, and `git` refuses this case too.

  Two further changes. **`checkout -b` no longer rewrites the working tree**: the
  new branch starts at the current HEAD, so the write accomplished nothing
  except putting HEAD's version over every locally modified file. Moving the ref
  and HEAD is the whole operation. And **`batch`, the MCP server and the HTTP
  server pass `force: false` and have no way to set it** -- an agent driving the
  tool cannot see the working tree it is about to overwrite, so `--force` stays
  something a human types.

  One existing test asserted the old behaviour as correct -- it modified a file,
  checked out the current branch and required the modification to be gone. It
  now asserts the refusal and then passes `--force` to get the restore it was
  really describing. A test that encodes the defect as the specification is
  noted in HANDOFF.

- **`datacenter register-node` computed a shard range that did not exist.**
  `compute_shard_ranges` took the node's position from
  `position(..).unwrap_or(active_nodes.len())` but the divisor from
  `active_nodes.len()`. Registration computes the range for a node it has not
  saved yet, so the position was *always* `total` and the range always began at
  or past the end of the shard space. With the default 256 shards and three
  existing nodes it produced `255..340`, which the `% 256` then wrapped onto
  shards 0..83 -- already owned by the first node.

  This was reported as a consequence of a corrupt node file being skipped
  (`load_all_nodes` drops unparseable records). It is not: the arithmetic is
  wrong unconditionally, with every node file readable. The fix counts the
  cluster as it will be once the node joins, and drops the modulo, which
  aliased distinct shards onto one name whenever `shard_count` exceeded 256.

  **Scope, stated rather than inflated.** `shard_ranges` is written once and
  read only to report its length, so nothing routes data by it. This is a wrong
  reported value, not a live routing fault. Registration also still does not
  rebalance the nodes already in the cluster, so the cluster-wide partition is
  not guaranteed disjoint; the response now says so outright, as `tx` does
  about the WAL.

- **`stash push` saved only the top level of the working tree.**
  `collect_files_to_tree` handled `path.is_file()` and had no branch for a
  directory, so it never recursed. An edit anywhere below the repository root
  was neither written into the stash nor reverted from the working tree, and the
  response said "Saved working directory and index state".

  On its own this loses nothing -- the files stay on disk. It becomes loss in
  the ordinary workflow: stash, believe the tree is clean and the work is held,
  then run anything that overwrites the working tree, and `stash pop` cannot
  give it back. `checkout` overwrote without a dirty-tree check when this was
  written; that is fixed later in this release, so the remaining exposure is
  whatever else rewrites the tree.

  The tree format already supported this -- entries are keyed by the full
  relative path, and `restore_to_commit` joins that onto the root and creates
  the parent directories -- so the fix is the missing recursion and nothing
  else. Tested by clobbering the nested file after stashing, so a pass cannot
  come from the file having been left alone.

- **`workspace create` could erase every virtual branch and report success.**
  `load_workspace` mapped both an unreadable and an unparseable
  `workspace.json` to `WorkspaceMeta::default()`; `execute_create` pushes one
  branch onto that and calls `save_workspace`, which rewrites the whole file.
  Every virtual branch and every per-branch file assignment was replaced by the
  one just created, under the message "Virtual branch created and applied to
  workspace".

  The duplicate-name check reads the same empty metadata, so it also stopped
  firing: creating a virtual branch whose name already existed then passed the
  guard and `write_ref` reset that branch's ref to HEAD. An absent file is
  still an empty workspace; a present one that cannot be read is now a refusal.

- **`migrate-encryption` could delete every branch and tag and report a
  successful migration.** `crate::core::list_refs(&repo, prefix)
  .unwrap_or_default()` turned a read error into zero refs, so nothing was
  written into the encrypted ref index -- and the loop immediately after it
  deleted every loose file under `refs/` **unconditionally**, because the loose
  files are what leak branch names once the index exists. Nothing checked that
  the refs had been written first. This is the most destructive default found in
  the release: the whole ref namespace, with `"status": "ok"`.

  `list_refs` now propagates, so zero-refs-by-error cannot happen. Separately,
  the deletion walks all of `refs/` while only `heads/`, `tags/` and `remotes/`
  are migrated, so a loose ref under any other subdirectory would have been
  deleted having never been copied anywhere; that is now refused by name before
  any ref is removed. `files_under` also propagates `WalkDir` entry errors, which
  previously left an unreadable directory's objects in plaintext while the
  response reported the repository as encrypted.

- **`lfs track` discarded the user's `.litattributes` and reported success.**
  `fs::read_to_string(&attrs_path).unwrap_or_default()` in `save_track_patterns`,
  which rewrites that file whole. An existing file that could not be decoded read
  as empty, so every line the user had written -- LFS and non-LFS alike -- was
  replaced by the single new pattern, and the response returned the new list as
  the full tracked set. This is the only defect in the release that destroys
  user-authored content rather than repository metadata.

  A plausible trigger needs no corruption: PowerShell's `>` and `Out-File` write
  UTF-16 by default, and `read_to_string` rejects it. Both the load and the save
  path now distinguish an absent file from an unreadable one, and the refusal
  names UTF-16 as the likely cause.

- **A corrupt agent profile was reported with the built-in's trust level.**
  `if let Ok(p) = serde_json::from_str::<AgentProfile>(&json)` with no `else`.
  A registered profile overrides the built-in with the same id, so dropping an
  unparseable override left the built-in in place -- and `agent-profile show`
  then returned `trust=<built-in>` as this profile's trust level, with
  `status: ok`. Where an operator had registered an id such as `dba` with a
  *lower* trust level than the built-in, the failure overstates what the agent
  is permitted. Of the audit findings this round it is the mildest in terms of
  data and the sharpest in terms of what the tool asserts.

  Also fixed in the same file: three `find_repo_root().unwrap_or_else(|_|
  PathBuf::from("."))` calls, which made `list`, `show` and `capabilities`
  succeed outside a repository and present the built-in set as the full list.

- **`rotate-key` declared the old passphrase invalid after silently skipping
  files, and never re-encrypted the undo log.** Three `WalkDir` walks used
  `.filter_map(|e| e.ok())`: the loose-ref collection in `encrypted_blobs`, the
  objects walk, and the pack-removal walk. A directory that cannot be listed
  contributes nothing to the rotation, and the command then copies the key file
  aside, writes the new key, **deletes the backup**, and returns "Passphrase
  rotation complete! ... Old passphrase is no longer valid." Whatever was
  skipped is left encrypted under a key that no longer exists anywhere on disk.

  The two read walks now refuse before the new key is derived, so nothing has
  changed when they do. The pack-removal walk runs past the point of no return
  and cannot refuse; it reports what is left on disk instead, in the same shape
  as the rename failure beside it, and says that removing those packs loses
  nothing because their objects have already been written out loose.

  **Scope, stated precisely.** This is about `WalkDir` *entry* errors --
  unreadable directories -- not unreadable file contents. The objects walk
  already propagated decrypt and read failures through `plaintext_of(...)?`, so
  a file it could open but not decrypt always failed the whole rotation. The
  audit's phrasing suggested the broader problem; the narrower one is what the
  source supports.

  Separately and with a test: **`oplog.json` was not in `encrypted_blobs`**, so
  the undo log stayed under the retired passphrase. `undo`'s `load_oplog` maps a
  decrypt failure to `Vec::new()`, so the symptom was `undo list` reporting
  "Showing 0 operation(s)" for a repository whose history was intact -- and the
  next `commit` would have written a one-entry log over it. `refs_rotated` no
  longer counts the oplog, which is not a reference.

- **CORRECTION to the `push` entry below: the server had the same hole, so the
  scope stated there was wrong.** That entry says the client-side fix mattered
  only for `file://` remotes, because "the server performs its own
  fast-forward check when `force` is false". The server's check was
  `if let Ok(current) = read_ref(...)` with no `else`, so it was skipped in
  *exactly* the circumstance the client fix was about -- a ref present but
  unreadable -- and the update then went through with `"updated": true`. For
  an unreadable remote ref neither side checked, on every transport.

  Both sides now use the same classification. `serve.rs` distinguishes absent
  (allowed: there is no tip to fast-forward from) from unreadable (refused
  with 500, naming the branch and the cause). The earlier entry is left as
  written with this correction above it, because the way it was wrong is
  instructive: it was reassuring, and it was reassuring because it was derived
  by reading one side of a protocol and assuming the other.

- **`stack restack` rebased nothing and reported every branch as restacked.**
  The body read both refs into `let _base_hash` and `let _branch_hash`,
  discarded them, pushed every branch name onto a `restacked` list and
  returned "All stacked branches restacked". Its own comment said "In a full
  implementation, this would rebase branch onto base". No failure was needed
  to trigger this; the claim was unconditional. An agent that amended a base
  commit and ran `stack restack` was told its stack was consistent when
  nothing had moved. It now refuses, naming the stacked branches it is not
  rebasing -- the same call made for `rebase` on a real conflict.

- **`verify` reported "Repository is valid" for a repository whose refs it
  could not read.** Three `list_refs(...).unwrap_or_default()` calls turned an
  unreadable ref store into zero refs, and zero refs verify clean: "All 0 refs
  valid", "DAG is connected (0 commits reachable)", `valid: true`. For a
  verification command that is the worst available failure mode.

  This is the cleanest instance of the pattern this whole release is about:
  the `Err` arm at each call site was **already correct** -- it set
  `all_valid = false` and recorded the check -- and `unwrap_or_default()` was
  what made it unreachable. The fix is three `?`. Driven by denying read
  access to `refs/heads` with `icacls`: the command now reports "Repository
  has errors" with the `refs` and `dag_connectivity` checks carrying
  "Access is denied. (os error 5)".

- **`log` reported an empty history as success, and silently truncated a real
  one.** Every error from `read_head` returned `commits: []` with
  `status: ok`, which conflates "no commits yet" with "HEAD could not be
  read"; and the walk ended in `Err(_) => break`, so an unreadable object
  truncated the log and the short list was returned as the history.

  Both driven. A three-commit repository with one mid-history commit object
  removed reported `commits: 1` and nothing else -- a caller cannot tell that
  from a one-commit repository. `LogResponse` now carries `truncated`, which
  names the object and the reason, and the human format says the history is
  incomplete in all three of its branches, including the one that used to
  print "No commits yet". An unreadable HEAD now refuses.

  Worth recording how this was found: not by the audit, which only grepped
  `log.rs`, but by driving a *different* fix. Confirming the encryption change
  below needed a repository whose config was corrupt, and `log` in that state
  returned `{"status":"ok","branch":null,"commits":[]}` for a repository with
  a real history.

- **`resolve --continue` committed a merge as resolved without checking.**
  `serde_json::from_str(&data).unwrap_or_default()` on the conflict list meant
  a corrupt `conflicts.json` counted zero conflicts, so the
  unresolved-conflict guard was skipped and the merge commit was written with
  the message "Merge commit (conflicts resolved)". A conflict list that cannot
  be read is not an absence of conflicts.

- **A corrupt `encryption.toml` was read as "encryption off".**
  `EncryptionConfig::load(p).unwrap_or_default()` in `core/refs.rs` and
  `storage/objects.rs`, where the default has `enabled: false`. `load` returns
  `Ok` for an *absent* config, so an `Err` from it means the file is present
  and unreadable -- which is to say the repository **has** an encryption
  config. `ObjectStore::new_with_encryption` already used `?`, so these two
  were the inconsistent ones.

  `EncryptionManager::for_repo` now fails closed, with no signature changes
  anywhere: a manager that is `enabled` with no engine already makes `encrypt`
  and `decrypt` return `Err(locked_reason())`. Driven on an encrypted
  repository whose config was replaced with invalid TOML -- `add` refuses and
  no object is written.

  **Scope, corrected after driving it.** This was first written up as "refs
  and objects went to disk in the clear". That is not demonstrated. Reverting
  `objects.rs` to the old shape and re-running `add` showed the old code
  refusing too, because `index.rs` loads the same config with `?` and fails
  first on the write paths. The fail-closed change is still right -- an
  unknown must not resolve to "off", and the inconsistency with
  `new_with_encryption` was real -- but no plaintext write has been observed,
  and the delegated audit had flagged exactly that caveat before it was
  glossed over. What the state *did* produce is the `log` defect above.

- **The lost-key guard failed open on an unreadable index.**
  `fs::read(lit.join("index")).map(...).unwrap_or(false)` in
  `refuse_to_replace_a_lost_key` meant an index that existed but could not be
  read counted as "not encrypted"; with no `refs.enc` that returned `Ok(())`
  and a fresh key was minted -- the precise outcome the function's own doc
  comment says it exists to prevent. An absent index is the normal first-time
  case and still is; a present-but-unreadable one now refuses.

- **Four more refusals reached callers as "Operation failed" with an empty
  suggestion list**, including one written in this same change. See the
  HANDOFF entry: this is the third occurrence of this defect in one release,
  and the dead-guard test cannot catch it because it checks the opposite
  direction. One of the four was pre-existing and found by accident -- the
  passphrase complexity refusal in `migrate-encryption` printed its real
  reason to stderr and gave an agent reading JSON nothing at all.


  commands, and neither exists.** `bisect start <bad> <good>` takes no
  positional arguments at all -- driving it gives
  `error: unexpected argument 'HEAD' found` -- and there is no
  `bisect status`; `bisect` with no subcommand is the status command. So an
  agent that hit this refusal was handed two wrong instructions, one of which
  was its only way forward. Both corrected against the real interface:
  `bisect start`, then `bisect bad <commit>` and `bisect good <commit>`, and
  bare `bisect` for progress.

  Found by a new test, `every_command_named_in_a_suggestion_exists` in
  `src/cli.rs`. `documented_command_tests` checks the documentation and
  nothing checked `suggestions()`, which is the gap the previous commit
  recorded as the next thing worth closing. It matters more than the
  documentation: `LitError`'s `Display` reduces a `General` message to a fixed
  phrase, so for most refusals **the suggestion list is the entire content
  that reaches the caller**. The scanner pulls backticked spans out of
  `errors.rs`, keeps those whose first token is a real subcommand -- taken
  from clap via `CommandFactory`, so it cannot drift from the CLI -- and runs
  each through `Cli::try_parse_from`.

  It shipped broken, and the way it was broken is worth recording. The first
  version passed every span to `invocations`, which requires the binary name
  as its first token; suggestions write `ai commit-message`, not
  `ironvcs ai commit-message`. So every span was dropped, nothing reached
  clap, and the test reported success. Its vacuity guard did not catch this
  because it counted *spans found* rather than *argv lists parsed* -- it was
  guarding the wrong number. There is now a guard on each, and the second one
  is the one that means anything. This was caught by the negative test
  failing to fail: reintroducing `ai commit-message --local` left the test
  green.

  One real limitation, deliberately kept narrow: a span can name a command in
  order to say it does not exist -- "There is no `merge --abort`" -- and the
  scanner reported that string, which is telling the truth. A span whose
  preceding words end in "no" or "not" is skipped.


  branch", and the push overwrote it.** `push` took
  `remote_repo.read_branch_ref(&branch).ok()`, which collapses every error into
  `None`. `None` is how `push` represents "the remote does not have this
  branch yet", and that case skips the fast-forward check entirely. So a remote
  ref that was present but unreadable -- corrupt, non-UTF-8, undecryptable, or
  a transport error -- was treated as absent, the check was skipped, and the
  ref was overwritten with the local tip.

  Driven on a `file://` remote whose `refs/heads/main` held the bytes
  `ff fe 00 "garbage"`. `read_ref` fails with "Reference is not valid UTF-8";
  the old code reported `"status":"ok"` and `"[new branch] -> main"` and
  replaced the ref with the local hash. It called it a new branch, which is a
  false claim on top of the overwrite. The fixed binary refuses and leaves the
  remote ref byte-for-byte unchanged.

  Scope, stated precisely because it is narrower than it first looks: for
  `https`, `ssh` and `lit://` remotes the server performs its own
  fast-forward check when `force` is false (`serve.rs`, the `PUT
  /api/v1/transport/refs/heads/` arm), so there the client's skipped check
  costs a round trip and a clear error, not history. For a `file://` remote
  there is no server: `RemoteRepo::update_branch_ref` passes `force` to the
  other three transports and **drops it entirely** for `File`, so the check in
  `push` was the only protection that existed.

  `read_branch_ref_optional` now returns `Result<Option<String>, String>` --
  absence in the type, errors propagated -- and `push` uses it. Absence is
  classified by `ref_error_means_absent`, because all four transports report a
  missing ref as an `Err(String)` and each words it differently. That is the
  release's recurring seam again, so the four wordings are pinned by an
  `absence_wording_tests` module **in each transport's own file**: rewording
  the SSH 404 fails in `ssh.rs`, where the wording lives, rather than silently
  turning unreadable refs back into new branches. Verified by doing exactly
  that -- changing `"SSH transport error ({})"` to `"SSH transport error
  status {}"` failed that one test and printed the drifted string.

- **`clean` reported branches as removed that it had not removed.** The
  deletion was `let _ = crate::core::delete_ref(...)`, and the response's
  `removed` list was the list of branches `clean` had *intended* to delete.
  `human_readable` prints "Removed: <name>" for each, so a branch whose ref
  could not be deleted was reported as gone while still being there.

  `removed` now holds only what was actually deleted, and a failure refuses,
  naming both the branches that could not be deleted and -- because the
  deletions already applied are not rolled back -- the ones that were. Driven
  by denying delete permission on one of two ref files with `icacls`: the old
  code would have reported `"Removed 2 empty branch(es)"` with both names;
  the fixed binary refuses and the undeletable branch is still listed by
  `branch`.

- **`intent` granted a lease over another agent's when the lease file could
  not be read, and claimed leases it did not hold.** This is the same defect
  as the `swarm lease-acquire` one fixed earlier in this release, in a second
  file. `auto_acquire_leases` guarded the conflict check with
  `if let Ok(data)` and `if let Ok(existing)`; both fall through to the write,
  so an unreadable or unparseable lease file was read as absent and the lease
  was written straight over the top. The write was itself
  `let _ = fs::write(...)`, so a lease that was never written looked exactly
  like one that was, and a scope already held by a live lease was skipped with
  no mention anywhere in the response.

  `auto_acquire_leases` now returns the paths it could not lease, each with
  the reason, and `intent create` reports them in `details.unleased`.
  `auto_release_leases` returns what it could not release, because
  `intent close` said "leases released" unconditionally after discarding
  `fs::remove_file`'s result -- a lease left behind blocks another agent until
  it expires. `mark_converged` returns an `Intent` and has nowhere to report,
  so it warns.

  Driven, three cases. A live lease held by `agent-one`:
  `unleased: ["src/auth/** (already leased by another agent)"]`, and the file
  still names `agent-one`. The same file replaced with `not json at all`:
  `unleased: ["... whether another agent holds it is unknown: expected ident
  at line 1 column 2"]`, and the file untouched -- previously this was
  overwritten and the lease granted. And `intent close` with the lease file
  made undeletable by `icacls`: it now names the lease that still blocks
  others instead of reporting "leases released".

  **This is the lesson in docs/HANDOFF.md §6 going unlearned twice in one
  release.** That section says: when a class of bug is fixed, grep for the
  pattern rather than fixing the instance. `swarm.rs` was fixed last round and
  `intent.rs` was not grepped for, and it holds the identical shape four lines
  apart. The `let _ =` enumeration below is now the place to look for the rest
  of it, not a list of curiosities.

- **An AI response in an unrecognised shape became the generated text.** The
  extractor tried the OpenAI shape, then the Anthropic shape, then
  `.unwrap_or("Failed to generate text")` -- so a provider that answered with
  a well-formed body of any other shape produced
  `Ok("Failed to generate text")`, indistinguishable from success. For
  `ai commit-message` that string was the commit message. A response carrying
  no text is an error, not a text, and it now refuses.

  Driven against a stub on `127.0.0.1` returning
  `{"result":{"completion":"..."}}`. Nothing was sent to a third-party API:
  `ai commit-message` posts the staged diff, and sending repository content to
  an outside service to test an error path is not a trade worth making.

- **A failed save discarded the login lockout.** `authenticate` ended both
  branches with `let _ = self.save()`. The save on the failure branch is what
  makes a lockout durable, so an account store that could not be written lost
  the failure count with nothing anywhere saying so, and a restart handed an
  attacker a fresh allowance of attempts. Both saves now warn on failure,
  matching the `eprintln!("WARNING: ...")` convention already used three times
  in that file for the account store. The lockout was already enforced in
  memory and still is; what was missing was durability and any sign of its
  absence. Pinned by a test that removes the store's directory and asserts
  both halves: `save` reports the failure, and the account still locks in the
  running process.

  This is reported as a hardening fix, not an exploitable bypass: it needs the
  account store to be unwritable, which is itself a broken deployment.

- **`agent.auto_sign` was documented as signing every commit and did
  nothing.** README.md, docs/DESIGN.md and docs/ONTOLOGY.md all described the
  key as signing all commits with post-quantum signatures; docs/ONTOLOGY.md
  named the algorithm. No code outside `config.rs` reads the field, so no
  behaviour could depend on it, and a repository with
  `[agent] auto_sign = true` produced a commit with no signature in the
  response and none in the stored object. Commit signing is not implemented at
  all -- `crypto::signatures` is reached only from `tag` and from object
  storage.

  This is a security claim, and silence is the wrong failure mode for one: a
  user who sets the key believes their history is signed. Implementing commit
  signing changes the commit object format, which is not a change to make
  inside a bug-fix round, so the key now **warns on load** that commits are
  not signed and points at `tag --sign`, and the four documents say what is
  true. Warned rather than refused because the key has never done anything, so
  no existing configuration depends on its behaviour and failing startup over
  it would be worse than saying so. **Deciding whether to implement commit
  signing is still open**, and it is a format decision.

- **docs/AIRGAP.md told high-security users to run `commit --sign`**, which
  has never been a flag -- `error: unexpected argument '--sign' found`. It now
  shows the tag form, which works. docs/CRYPTOGRAPHY.md's "enable ML-DSA
  signing for all commits" advice had the same problem and is corrected to
  name tags.

- **Five user- and agent-facing messages carried runs of literal spaces.** A
  `\` at the end of a line in a Rust string literal removes the newline *and*
  the next line's leading whitespace. A generator that rewrites such a string
  without re-applying the continuation leaves that indentation behind, so the
  message arrives with a fourteen- to twenty-space gap mid-sentence. The
  source still looks correctly indented; only the output is wrong, which is
  why review does not catch it.

  Fixed in `cli.rs` (the "no password supplied" help), `migrate_layout.rs` (a
  refusal), `ontology/mod.rs` twice (including the encryption setup
  description that agents read), and `swarm.rs` (a message added in this same
  round). The four pre-existing ones had been in released text for some time
  with nothing able to see them.

  This is the third and fourth time this has happened in this release -- twice
  before in the suggestion text in `errors.rs`. The pattern is always the
  same: a backslash passing through one escaping layer too few. So it is now
  `literal_whitespace_tests` rather than attention, which has lost to it
  three times. The test refuses to run on fewer than thirty source files, so a
  wrong working directory cannot make it pass vacuously, and it skips lines
  using a `
` escape, where indentation is deliberate formatting.

  Worth recording that the test itself was wrong twice before it was right,
  in the same way it exists to catch: once with an unescaped backslash in its
  own failure message (caught by the compiler) and once comparing against a
  real newline where a literal backslash-`n` was meant, which made it flag
  twelve lines of deliberate output indentation. Both were found by reading
  its output rather than its exit code.

- **A corrupt lease file granted the lease.** `lease-acquire` read the
  existing lease with `if let Ok(existing) = ...` and no `else`, so a lease
  file that would not parse was indistinguishable from no lease at all.
  Verified by driving it: agent A acquires `f.rs`, agent B is refused,
  overwrite the lease file with `not json at all`, and B acquires the same
  path and is told "Lease acquired" -- after which `lease-list` reports B
  holding it with A's `acquired_at`, a record belonging to neither. The one
  state a lease must not read as "available" is the one it cannot read, so it
  now fails closed and says why.

- **The lease-conflict refusal explained nothing.** A legitimate conflict
  arrived as `"Operation failed"` with an empty `suggestions` array, so an
  agent could not tell it from any other error -- and the right response to a
  conflict (wait, or take another path) is specific. The suggestions now name
  `lease-list`, say that an expired lease does not block, and state plainly
  that the lease is advisory and nothing enforces it.

- **`stash apply --index N` and `stash drop --index N` are documented in four
  places and `--index` is not a flag.** `index` is a positional, so
  `stash apply 1` is the working form. Found by the new documentation test
  below, not by hand -- and missed by a manual cross-check of the same
  surface, which saw the `index` field exist without noticing it was
  positional.

- **Six flags the documentation shows do not exist.** Each was confirmed by
  running it; all six returned `error: unexpected argument`.

  | documented | where | the real spelling |
  |---|---|---|
  | `remote -v` | QUICKSTART, EXAMPLES, TESTING (5 places) | `remote list -v` |
  | `tag -a -s -m` | QUICKSTART, EXAMPLES | `--sign` (long-only) |
  | `reset --mixed` | README | mixed is the default; there is no flag |
  | `serve --auth-token` | DESIGN | `--token` |
  | `ucan issue --expiry` | FEDERATION | `--duration` |
  | `log --encrypted` | KEY_DISTRIBUTION | no such flag |

  Each replacement was also confirmed by running it. Nothing checks that a
  documented invocation parses, which is why six accumulated; the cheapest
  guard would be a test that extracts fenced `ironvcs ...` lines from the docs
  and runs each through clap's parser without executing it. That is not
  written yet and is the single highest-value test left undone.

- **README.md documented five Prometheus metric names that do not exist.**
  The list gave `lit_objects_total`, `lit_objects_size_bytes` and
  `lit_cluster_nodes_healthy`; the code emits `ironvcs_`-prefixed names. An
  operator writing scrape rules from the README would have matched nothing.
  Corrected, with the fact that there is no scrape endpoint at all stated in
  the same line -- `metrics-port` is stored and never listened on.

- **`ironvcs_branch` listed remote-tracking refs as local branches, always,
  and its advertised `all` did nothing.** `branch::execute`'s third parameter
  was renamed from `list` to `all` earlier in this release; the MCP handler's
  local `let list = name.is_none() && !delete` stayed. Both are `bool`, so
  nothing failed to compile, and the tool passed "am I a list request" into
  "do you want remotes". Driven against a repository with one local branch and
  one `refs/remotes/origin/master`: `{}`, `{"all":true}` and `{"all":false}`
  all returned both refs, while the CLI returned one. So an agent asking what
  branches exist was told about branches the repository does not have, and
  could not turn it off. The `ironvcs://branches` resource had the same `true`
  hardcoded and now passes `false`, which is what "the branches" means.

  This was a regression introduced in this release by the commit that added
  `--all`. It is the fifth instance of two pieces of code deriving one
  contract separately, and the first one a test caught -- see
  `handler_conformance_tests` under Added.

- **`peer sync` reported a sync it never attempted.** Against a peer whose
  endpoint was a closed port, and which `peer list` itself reported
  `"reachable": false`, it returned `{"status":"ok","action":"sync",
  "message":"Sync with <did> -- 0 objects wanted"}`. No socket is opened
  anywhere on that path: the want list is computed from the local repository
  and the peer record is loaded only for an existence check, then discarded.
  It now reports `action: "sync-plan"`, `peer_contacted: false`,
  `transferred: 0`, the peer's last known reachability, and says in the message
  that object exchange is not implemented.

- **`serve --token` was silently dropped for two of its three transports.**
  Only the default HTTP form checks a bearer token; `execute_stdio` and
  `execute_daemon` take none and have no authentication of their own. Because
  `--token` also reads `IRONVCS_API_TOKEN`, exporting that variable once and
  running `serve --daemon` served an unauthenticated TCP daemon with no
  warning. The combination is now refused, with suggestions naming which
  transport checks the token and what to do instead for the other two.

- **`commit --intent` did not report whether the attachment worked.**
  `attach_commit`'s result was discarded with `let _ =`, so
  `commit -m x --intent does-not-exist` returned an ordinary `status: ok`
  commit response that never mentioned the intent -- verified with `intent
  list` showing none. The commit being genuinely real is what made the silence
  convincing: an agent that asked to commit *and* link was told only about the
  half that worked. Both reasons the attachment can fail are knowable before
  anything is written, so the check moved ahead of the commit; a request that
  cannot be honoured in full is refused before it is half-done.

- **`mcp-serve --stdio` was accepted and discarded** (`let _ = stdio`), so
  `--stdio --port 8080` served HTTP and reported success, ignoring one of the
  two flags it was given. The combination is now refused.

- **`batch --atomic` named a rollback that does not exist.** Remaining
  operations were marked `"Skipped due to atomic rollback"`; nothing is rolled
  back and there is no code on that path that could. Run as
  `[add, commit, checkout(no target), add]`, the add and the commit stayed
  applied and the commit was still `HEAD` afterwards, while the response said
  `status: ok`. The per-operation message now says that the earlier operations
  were applied and have **not** been rolled back, and carries
  `rolled_back: false`. The flag's own help text claimed atomicity and now
  says it stops at the first failure.

- **`batch --dry-run` validated nothing.** Every parsed line was marked `"ok"`
  without calling anything, so an unknown command, a `commit` with no
  `message`, and a `checkout` whose `target` was the number `12345` came back
  together as `succeeded: 3, failed: 0`. A dry run that cannot fail answers no
  question worth asking -- and it is the one feature whose entire purpose is
  to predict whether the real run will work. `--dry-run` and the real path now
  go through one `validate` function, so they cannot disagree about what a
  valid operation is.

- **A batch in which every operation failed exited 0 and reported
  `status: "ok"`.** So `ironvcs batch < ops.jsonl && deploy` ran the deploy
  after a batch that did nothing it was asked to. The per-operation results
  were accurate and carried `failed: N`; nothing that reads an exit code or
  the top-level status could see it. `batch` now exits non-zero when any
  operation failed, and still prints the full per-operation results first,
  because those are the useful part. The JSON `status` field still reads
  `"ok"`, which is deliberate: it reports that the batch ran, and the outcome
  of the work is `failed` plus the exit code. If that distinction turns out to
  mislead, the field is the thing to change, not the exit code.

- **A malformed line in a batch was dropped silently.** Three lines in, with
  the middle one unparseable, gave `total: 2, succeeded: 2, status: ok` -- an
  operation vanished and the summary never mentioned it. A batch is a unit; a
  line that cannot be read now refuses the whole batch, naming the line number
  and the accepted commands. The same applies to a line over the size cap,
  which was also skipped; the cap itself is unchanged, so an unbounded line
  still cannot exhaust memory.

- **Every argument read in `batch` was lax**, in exactly the way all 58 MCP
  reads were earlier in this release -- the same
  `.and_then(|v| v.as_bool()).unwrap_or(false)` shape, in a second file.
  `{"command":"branch","args":{"all":"true"}}` read `all` as `false`; a
  wrongly typed required argument was reported as *missing*, so a caller would
  add the argument it had already sent and be refused again. All reads are now
  strict and name the argument and the expected type.

- **The documented batch examples could not work.** README.md and
  docs/DESIGN.md both showed `{"op": ...}` with arguments at the top level;
  the code reads `command` with arguments nested under `args`. DESIGN.md also
  gave `branch` a `create` field that only `checkout` has. Copying either
  example hit the silent-drop path above and produced `"Operation failed"`
  with an empty `suggestions` array. Both examples are corrected and the
  parse failure now explains the shape, including that the field is `command`
  and not `op`.

- **The `ironvcs_init` MCP tool described itself as initializing "a new Lit
  repository"** -- the one remaining stale product name in agent-facing text.
  `docs/DESIGN.md` also still explained the name "Lit" in the present tense
  directly beneath an IronVCS heading.

- **A test assertion could never match the string it named.**
  `tests/network_integration_test.rs` asserted
  `err.contains("not appear to be a Lit repository")` in three places, while
  the emitted message says "an IronVCS repository". The assertions passed on
  one of their two other disjuncts, so they were green while pinning nothing
  of what they claimed to pin.

- **`ironvcs_diff` answered a different question than the one asked.** The
  ontology advertises `ref1` and `ref2`; the handler passed `None` for both, so
  `{"ref1":"main","ref2":"side"}` returned the working-tree diff and reported
  success. An agent comparing two branches was given an unrelated answer and
  told it was the right one -- worse than an error, because an error would have
  been noticed. Both refs now reach the command, as does `word_diff`.

- **`undo` had no MCP tool.** It is in the ontology, including the `undo list`
  and `undo revert` entries added in this release, and the MCP server published
  no tool for it. An agent reading the ontology learned the capability existed
  and had no way to reach it -- and `undo` is specifically the command an agent
  needs in order to recover from its own mistake. `ironvcs_undo` is now
  published, with a `command` selector of list, revert or redo, no acting
  default, and a strictly read `id`: `None` means "the most recent", so a wrong
  type must not become `None`.

  A refusal from any tool with a subcommand selector now carries advice. The
  two existing arms named their tools explicitly, so a third selector would
  have reached the agent as "Operation failed"; there is a fallback now, and a
  missing arm is no longer silent.

- **`undo list` advertised a default of 10 entries and used 20.**

- **Every MCP argument of the wrong JSON type was silently replaced by a
  default, and the tool reported success.** All 19 boolean flags used
  `as_bool().unwrap_or(false)`, all 3 counts used `as_u64().unwrap_or(N)`, and
  all 36 string arguments dropped a non-string value. A JSON string `"true"` --
  which several MCP clients produce, since they stringify everything -- became
  `false`, and the tool ran a different operation than the one asked for.

  Confirmed by driving the stdio server:

  - `ironvcs_tag` with `{"name":"v1","sign":"true","annotate":"true"}` returned
    `{"action":"create","annotated":false}` and a hash. The tag was lightweight
    and unsigned, and `tag --verify v1` then failed. An agent that asked for a
    signature was told it had one.
  - `ironvcs_reset` with `{"target":"HEAD~1","hard":"true"}` performed a mixed
    reset, left the working tree dirty, and reported success.
  - `ironvcs_rebase` with `{"base":"side","abort":"true"}` ignored the abort and
    ran a rebase onto `side`.

  All 58 reads now go through four strict accessors that refuse a wrongly typed
  value and name both the argument and the type expected. Absent and `null`
  still mean "not given". Doing silently less than asked is not the safe
  direction when the caller is a program that will act on the claim of success.

  The accessors take the tool name the agent actually sent, rather than a
  literal repeated 58 times. The first version of this change did repeat the
  literal, and got one of them wrong -- `ironvcs_checkout` reported its errors
  as `ironvcs_branch` -- which is the argument for not having the option.

- **`ironvcs_checkout` advertised a flag it did not read.** The ontology
  advertises `b`, after git's `-b`; the handler read only `create`, which the
  ontology does not list. So `{"target":"new","b":true}` came back "That name is
  not a local branch", while the flag that worked was one no conforming caller
  would send. Same seam as the stash selector, caught before it could write.
  Both keys are now accepted.

- **`branch --all` and `log --oneline` did nothing.** Both were accepted by the
  CLI, passed through the MCP handler, and discarded inside `execute` as `_all`
  and `_oneline`. `branch --all` returned the local list; `log --oneline`
  returned the full format. Both reported success. They are now implemented:
  `--all` appends `refs/remotes/*`, which `checkout` already searched, and
  `--oneline` selects the short human format. The JSON form is unchanged, since
  it always carried the whole entry.

- **A swarm lease file could be shared by two different paths.** The name was
  built by mapping every character outside `[A-Za-z0-9-_.]` to `_` and letting
  `_` through, so it was not injective: `src/main.rs` and `src_main.rs` both
  became `src_main.rs.json`. Three wrong answers followed, depending on who
  asked -- a second agent refused a lease on a file nobody held and told it the
  holder's id; one agent silently replacing its own earlier lease, with
  `lease-list` showing only the later one; and `lease-release` on either name
  deleting the other's lease and reporting success, because release matched on
  the file name and the agent id and never checked the path it had been asked
  about. The name now carries a hash of the path, release checks the stored
  path, and acquire treats a lease whose stored path differs as not a lease on
  this path at all.

- **`schema` was a command no agent could discover.** It exists on the CLI and
  is published as an MCP tool, but had no ontology entry -- so an agent reading
  the ontology never learned it exists, and because the MCP schema is generated
  from the ontology, the tool advertised an empty properties object. No
  conforming caller would send `command`, which made the per-command branch the
  handler implements unreachable. The same generator/consumer seam as the stash
  selector, in the other direction: the consumer was right and the generator
  had nothing.

- **Stale product name and mangled text in the ontology.** Four agent-facing
  command descriptions still said "Lit", as did the JSON Schema title and
  description, and the JSON-LD namespace note carried a run of twenty literal
  spaces mid-sentence from an earlier generated edit -- as did two of the
  air-gap suggestions added in this release. The note now reads as prose, and
  `lit://` in the `serve` description is given as `ironvcs://` with the old
  spelling noted as still accepted.

- **`ai` reported a model that was never called.** All three subcommands
  (`commit-message`, `branch-name`, `pr-description`) have a local fallback
  that runs when no API key is configured, which is the default. All three
  filled the response's `model` field from the *configuration* rather than
  from what happened, so every fallback result came back as
  `"model":"gpt-4o-mini"`. An agent asking for a commit message was told a
  model wrote it when a dozen lines of string handling did.

  The response now carries `source` (`"model"` or `"local-fallback"`), `model`
  is `null` when none was called, and the human-readable form says so too.

- **The local commit-message fallback returned the entire diff as the subject
  line.** It took the *serialized* diff and scanned it for lines containing
  `"path"`. `serde_json::to_string` writes the whole document on one line, so
  `.lines()` matched exactly once in every real case, the file count was
  always 1, and the "commit message" was the whole serialized diff -- every
  hunk, every content line, both blob hashes -- with quotes and commas
  stripped.

  Verified by driving the binary on a one-line change: an 1,100-character
  subject, which an agent piping it into `commit -m` would have written into
  history. It now reads the typed diff response and returns `Add f.txt`,
  `Remove f.txt` or `Update 2 files`, with the verb following what actually
  happened and no verb claimed when the statuses are mixed. A test pins the
  result to one line of at most 72 characters.

  `pr-description`'s fallback said only "- See diff for details"; it now lists
  each path with its added and deleted counts.

- **`config show` listed keys that `config get` could not read.** The two were
  separate match arms written independently and had drifted: `show` reported
  `security.network_audit_log`, `security.network_audit_log_path`,
  `security.airgap_audit_log` and `security.airgap_audit_log_path`, none of
  which `get` accepted, while `get` accepted `security.audit_log` and
  `security.audit_log_path`, which `show` never printed. An agent that used
  the documented discovery command to find a key and then read it the
  documented way got `{"code":"GENERAL_ERROR","message":"Operation failed"}`.

  `get`'s own suggestion text named the two keys that do not appear in `show`
  and omitted the four that do, so the advice pointed the agent back at the
  same dead end.

  Both now read a single `KEYS` list, so the two surfaces cannot disagree.
  The previous `get` spellings are kept as aliases. An unset value reads as
  `(none)` rather than an empty string, so "configured to nothing" is
  distinguishable from a blank field.

- **An air-gap refusal reached the caller as "Operation failed".** The error
  carries the blocked protocol in its text, but the sanitizing layer reduces
  messages to a fixed phrase per code, and there was no `suggestions()` arm
  for air-gap refusals. The practical consequence was concrete: while
  verifying the `ai` gate above, the refusal was indistinguishable from an
  unrelated failure on the same command, and the gate could not be confirmed
  from outside the binary at all. A refusal that cannot be told apart from a
  bug is not a usable guarantee. It now explains what was blocked and how to
  check whether air-gap mode is on.

- **An MCP `stash` request that asked only to list destroyed uncommitted
  work.** The tool schema an agent receives is generated from the ontology's
  parameter list, which names the subcommand selector `command`. Two handlers
  read `action`. Nothing connected the two, so every conforming call fell
  through to the handler's default -- and for `stash` the default is `push`,
  which moves the working tree into a stash and resets it.

  Verified by driving the stdio server: a `{"command":"list"}` call, read-only
  as advertised, reverted an uncommitted file and returned success. `pop`,
  `apply`, `drop` and `list` were all unreachable through the published schema.
  `ironvcs_config` had the same mismatch, where it made `set` a silent no-op
  that returned the `show` output -- the agent believed the value was written.

  Both handlers now read `command`, still accept `action`, and treat a missing
  or unrecognized value as an error. There is no default: a default that writes
  is what made this dangerous.

  Relatedly, stash's `index` was read with `as_u64().map(..)`, so a wrongly
  typed value became `None` -- and `None` means "the most recent entry". An
  agent that sent `"2"` as a string and meant to drop entry 2 dropped the top
  of the stash and was told it succeeded. A wrong type is now an error.

- **`branch <name>` silently moved an existing branch.** `write_ref` writes
  unconditionally, so `branch main` run from another branch repointed `main` at
  HEAD and reported `Create` -- losing that branch's tip from the ref, with the
  reflog as the only record. Git refuses this outright. It now refuses too; all
  six callers in the tree create new branches, so nothing depended on it.

- **`ai` sent repository content to a third party in air-gap mode.** The same
  invocation that prints "AIRGAP MODE ENABLED - Network protocols blocked" and
  refuses to contact the user's own remote would `POST` a prompt built from
  diffs and commit messages to `api.openai.com` or `api.anthropic.com`. An
  air-gapped repository is usually air-gapped because its contents must not
  leave, which makes this the worst possible place for the gate to be missing.
  The call now goes through the air-gap validator.

- **`remote add` ignored air-gap mode when it was set in the config.** The
  check tested a process-global flag that is set either by `--airgapped` at
  startup or inside the validator's constructor -- so with only
  `airgap.enabled = true` and no flag, nothing had built a validator yet, the
  global was false, and an http or ssh remote was recorded without complaint in
  a repository configured to be air-gapped. It now asks the validator
  unconditionally, as `fetch` and `push` do.

- **Four capabilities claimed guarantees the code does not provide.** These are
  what an agent reads to decide what it may rely on, so each is corrected to
  describe what actually happens:

  - *Signatures.* `tag --sign` generates a throwaway keypair on every call,
    never stores it, and embeds the public key in the tag; verification reads
    that same embedded key and consults no trust store. So "Good signature"
    means the tag matches the key it carries -- tamper-evidence, not proof of
    authorship -- and the `tagger` field is just `$USER`, covered by nothing.
    Commit signing is implemented and has no caller.
  - *Air-gap mode* said "blocks all network protocols". It gates outbound
    transports for six commands and prevents no listener from binding.
  - *Encryption at rest* said "AES-256-GCM encryption for all repository
    objects and refs" without mentioning that it is off by default, that `init`
    cannot enable it, and that enabling it means hand-editing a config file and
    then running `migrate-encryption`.
  - *Swarm leases* claimed "exclusive write access". No write path consults a
    lease -- `add`, `commit`, `snapshot`, `checkout`, `reset`, `merge` and
    `push` all proceed regardless -- and acquire is a check-then-write race the
    code itself flags. It is advisory, and now says so. Its stated precondition
    "Agent must be registered" was also not enforced and has been removed
    rather than left as a promise.

- **The encrypted-repository workflow could not be followed.** Step 2 was
  `config set`, which cannot enable encryption, while steps 3 to 5 carried on
  as though the repository were now encrypted. It never was. The step now names
  `migrate-encryption` and states the hand-edit it requires, and
  `migrate-encryption` has been added to the command list, since the workflow
  was sending agents to a command the list did not contain.

  A test now checks that every workflow step names a command that exists.

- **`tx begin` still claimed a write-ahead log.** The `transactions` capability
  and the `tx rollback` entry were corrected earlier in this release and this
  one was missed, so the same false claim was still being published from a
  different field. `tx commit` likewise said it was "finalizing all operations
  within it" when it finalizes nothing -- commands write as they run.

- **Two commands shared a title, and two examples did not run.** Renaming
  `tx commit` and `tx rollback` to describe what they do left both titled
  "Clear Transaction Marker", so an agent choosing between them by title had
  two identical options for commands with opposite intent. The ontology's
  example for `log` was `log -n 5`, and `-n` is rejected outright -- the flag is
  `-c`/`--count`; the example for `config get` used `core.bare`, which is not a
  configuration key. One example still named `lit` after the rename, in a
  pipeline where the binary name was not at the start of the string.

  All four were invisible because the list is written by hand beside the thing
  it describes -- the shape this release has now corrected four times. Two tests
  now check the list itself: ids and titles must be unique, and every example
  must invoke the command it is an example of. The second one failed on its
  first run and found the stale `lit` pipeline.

- **Eight effect strings still described `.lit/`.** The default metadata
  directory has been `.ironvcs/` since the rename; `.lit/` is what
  `--compat-layout` produces. An agent reading these would have looked for
  files that are not there.

- **`config get` with an unknown key returned no suggestions.** The accepted
  keys are a closed set in `config.rs`, so the answer is simply to list them,
  and to say which of them can be written -- only the two airgap keys can.

- **A second `merge` discarded the first one's unresolved conflicts.** Nothing
  checked for a merge already in progress, so `merge <other>` overwrote
  `conflicts.json` and `MERGE_HEAD` with the new merge's, losing whatever the
  caller had already settled. The worse path was a second merge that conflicted
  with nothing: it skips the state-writing branch entirely, so it moved the
  branch while leaving the first merge's conflict list and `MERGE_HEAD` in
  place -- after which `resolve --continue` would commit a merge naming a second
  parent unrelated to the conflicts it had been given. `merge` now refuses
  while a merge is waiting on conflicts, and the refusal says how to finish or
  abandon the one in progress.

- **The ontology's 66 examples all showed `lit`.** The ontology is the document
  an agent reads to learn how to call this tool, and every example in it named
  the alias rather than the primary command. They now show `ironvcs`; `lit`
  keeps working, and the prefix bindings and `owl:sameAs` for the old namespace
  are unchanged.

- **`--continue` did not exist.** `rebase` and `resolve` both declared it as
  `#[arg(long, name = "continue")]`. `name` sets clap's internal argument id
  and leaves the flag itself derived from the field, so the binary accepted
  `rebase --cont` and `resolve --finish` -- while the help text, the doc
  comments, the ontology and this changelog all said `--continue`. An agent
  following the documentation got `error: unexpected argument '--continue'
  found`, which reads like the feature is absent rather than renamed, and the
  spelling that worked was documented nowhere.

  Both now take `--continue`, with `--cont` and `--finish` kept as aliases
  since those are what the binary has accepted until now. Pinned by
  `flag_name_tests::continue_is_spelled_continue`, because the mistake is
  invisible: the attribute reads as though it names the flag, compiles without
  complaint, and produces a different flag.

- **`rebase --abort` could not be typed.** `base` was a required positional and
  neither `--abort` nor `--continue` reads it, so escaping a stuck rebase meant
  naming a base the command ignores -- which a caller that has lost track of
  the rebase may not know. `base` is now optional, the two forms that need no
  base work without one, and a plain `rebase` with no base is refused with a
  message saying so rather than defaulting to anything. The same fix was
  applied to the `ironvcs_rebase` MCP tool, which required `base` too.

- **About fifty-five error sites had no suggestions, and said only "Operation
  failed" or "Configuration error".** Three groups are now covered:

  - *Names the caller got wrong* -- a remote, reference, branch, tag, sandbox
    or repository that does not exist, or already does. These are the most
    recoverable errors in the tool, and each suggestion names the command that
    lists the available names. The guards are anchored with `starts_with` and
    `ends_with` rather than `contains`, because a substring like "not found"
    matches half the errors in the codebase; they are also ordered before the
    generic `Repository`/"not found" arm, which would otherwise answer a
    missing remote with advice about `init`.
  - *Multi-step operations caught mid-flight* -- rebase and merge state, an
    unreadable todo or conflict list, unresolved conflicts, an unknown rebase
    action. What each says about getting unstuck was read out of the code: that
    there is no `merge --abort`, that an interactive rebase supports only
    pick/reword/drop and has no `edit`, and that editing a conflicted file by
    hand does not resolve it.
  - *Account-store refusals from `server user ...`* -- `LitError::Config` had
    no arm at all, so every one of them surfaced as the single phrase
    "Configuration error", in the one area where a mistake can lock an operator
    out of their own server.

- **Suggestions named `lit` even when the caller had run `ironvcs`.** Five
  suggestion lines and six error messages hardcoded a binary name. An agent
  told to run a command under a name it was not given has to work out whether
  that is the same tool. These now use the invoked name, via a `hint!` macro
  that wraps the `OnceLock` pattern already used for one of them -- the
  function returns `&'static str`, so the text cannot be built per call, and
  `Box::leak` would leak once per call in a server that stays up for weeks.

- **`rebase` silently discarded a committed change when three versions
  disagreed.** `apply_commit_onto` builds the rebased tree from the new base
  plus the diff the commit introduced. When a path had been changed both by the
  commit being replayed and on the new base, the match arm for "modified in the
  commit" fired and took the commit's version, dropping the base's change with
  nothing reported. A path *added* by both failed the other way: the arm for
  "no change" kept the base's version and dropped the commit's.

  That is a conflict, and the only wrong thing to do with a conflict is resolve
  it quietly in favour of one side. There is no conflict resolution in `rebase`
  yet, so it now refuses, naming the path and the commit, and leaves the branch
  where it was for `rebase --abort`. Refusing is not a merge algorithm, but a
  caller can see it happened; the previous behaviour produced a history that
  was missing a change nobody was told about.

- **Demoting or removing an already-disabled admin was refused.** The three
  last-admin guards in `UserStore` tested the target's *role* and the count of
  enabled admins, but never whether the target was one of those enabled
  admins. With one working admin and one disabled one, every operation on the
  disabled account was refused as acting on "the only enabled admin account" --
  a sentence describing a different account, about a change that would have
  stranded no one. The guards now test the account being acted on, and the last
  enabled admin is still protected.

- **`rebase -i` told the caller to run a command it may not have.** The
  message hardcoded `ironvcs rebase --continue`; invoked through the `lit`
  alias that names a binary the caller was not using. It was the last literal
  binary name left in a user-facing message.

- **`resolve --continue` is documented as what it does.** The doc comment said
  "finalize merge after manual resolution", which invites editing the
  conflicted file and then continuing. That does not work and should not:
  `finalize_merge` refuses while `merge/conflicts.json` exists, and only a
  `--strategy` run removes an entry from it. The refusal was correct and
  unexplained.

- **`tx rollback` reported success for a rollback it did not perform.** This is
  the worst defect found in this release, because it is a safety guarantee that
  a caller acts on. `tx begin`, then a commit, then `tx rollback` returned
  `{"status":"ok","message":"Transaction rolled back"}` while both the commit
  and the working-tree change survived untouched.

  The replay loop in `execute_rollback` is correct. The problem is that nothing
  fills the log it replays: `record_wal` has no caller anywhere in the tool or
  its tests, so `state.wal` is always empty, the loop runs zero times, and
  `rollback` reduces to deleting two marker files. It then reported the same
  sentence it would have reported after restoring a hundred paths.

  An agent asked to try something risky under a transaction would have taken
  the risk on the strength of that sentence and been told afterwards that the
  attempt was undone. A wrong error is a nuisance; a false guarantee of
  reversibility invites exactly the action it claims to make safe.

  No write-ahead log is implemented here -- doing it properly means deciding
  what a transaction covers and recording before-images on every write path,
  which is a feature, not a correction. What is corrected is the claim:

  - `tx begin` says the marker only prevents a concurrent transaction and that
    a rollback cannot restore anything.
  - `tx rollback` says the marker was cleared, nothing was recorded under it,
    and the working tree is unchanged.
  - `TransactionResponse` gains `restored: Option<usize>`, so a caller can
    branch on a count instead of parsing prose. It is `0` today, always.
  - The `transactions` capability in the ontology no longer advertises "write-
    ahead log for crash recovery", and the `tx rollback` command entry no
    longer lists "Restores pre-transaction state" as an effect. This was the
    same class of false claim as the ML-KEM one removed earlier in this
    release, and reached agents by the same route.
  - The suggestion text for a transaction that is already open said "the
    write-ahead log makes a rollback safe". That sentence was written in this
    release and was false when written.

- **`undo` records nothing, so `undo list` is always empty and `undo revert`
  always fails.** `record_operation` has no caller either. `undo revert`
  returned `GENERAL_ERROR` / "Operation failed" with no suggestions, which
  reads like a defect in `undo` rather than a feature with nothing behind it.
  It now explains that the log is empty by construction and points at
  `revert <hash>`, which does work, and at `reset --hard` for moving a branch
  back by hand.

- **A fetched branch could not be checked out by name.** `checkout <name>`
  consulted only `refs/heads/`, so after a `clone` or `fetch` the branches that
  arrived were reachable only by hash -- the caller had to read the
  remote-tracking ref itself, which is the kind of step an agent gets wrong.
  A name that matches exactly one remote now creates a local branch tracking
  it; `<remote>/<branch>` checks out detached, as the explicit form should; a
  name several remotes claim is refused with the remotes named, rather than one
  being picked silently; and a name that is neither a branch nor a full hash now
  says so instead of being tried as a hash and failing obscurely.

- **The error code taxonomy advertised eighteen codes and could emit ten.** The
  ontology's error list is what an agent reads to write its error handling, and
  four of the codes in it -- `NO_COMMITS`, `NOTHING_STAGED`, `TX_IN_PROGRESS`,
  `LEASE_HELD` -- were not variants of `ErrorCode` at all, so no condition could
  ever produce them. Five more were real variants that nothing reached. A
  handler written from that list would have been mostly dead code, and nothing
  would have said so.

  The list is now derived from `ErrorCode::PRODUCED` rather than written out
  beside it, so the taxonomy cannot claim a code the code cannot emit, and a
  test fails if the two drift. The five unreachable variants are kept -- removing
  a variant from a published taxonomy is worse than declaring one that is
  currently unreachable -- but they are no longer advertised, and each now
  documents why nothing produces it.

- **`REPO_NOT_FOUND` was unreachable, so the most common error in the tool
  reported `GENERAL_ERROR`.** The guards that selected it tested for
  `"No .lit directory"` and `"find_repo_root"`, neither of which any message has
  said for a long time. "Not in an IronVCS repository" matched none of them and
  fell through to the generic code with the message "Operation failed" -- so the
  one condition that code exists to name never produced it.

  `AUTH_FAILED` was likewise unreachable: HTTP 401 and 403 both became
  `TRANSPORT_DENIED`, which told a caller its role was insufficient when it only
  needed to log in again. A rejected non-fast-forward push now produces
  `REF_CONFLICT` rather than `GENERAL_ERROR`; reported generically it was
  indistinguishable from a network failure, which invites a retry that cannot
  ever succeed, while the caller believes its commits are pushed.

- **`user_message()` and `error_code()` each kept their own copy of the same
  guards, and the copies disagreed.** Both still tested for the pre-rename
  `"No .lit directory"`. The message is now derived from the code, so there is
  one decision rather than two that drift, and a repository that cannot be found
  says so instead of saying "Operation failed".

- **Every failing command reported `"command": "<error code>"`.** The shared
  `run!` macro passed `e.error_code()` where the command name belongs, so the
  one field telling a caller *which* of its requests failed carried no
  information and duplicated the field beside it. The subcommand path is now
  captured from clap's matches, so nested commands read `server user add`.

- **`checkout <name>` could not check out a branch a clone had just fetched.**
  It tried `refs/heads/<name>`, and on a miss fell straight through to treating
  the name as a commit ID -- `ObjectHash::from_hex` validates nothing, so
  `feature` became an object ID and the checkout failed with a missing object.
  The caller had to read the remote-tracking ref itself and check out the raw
  hash, which means every automated consumer needed to know the ref layout to
  do the most ordinary thing after a clone.

  A bare name now resolves against the remote-tracking refs. One match creates
  the local branch at that tip and switches to it, which is the only outcome
  that leaves the caller able to commit. The explicit `<remote>/<branch>`
  spelling checks out detached, deliberately: a remote-tracking ref is not
  somewhere commits can go. A name that several remotes claim is **refused**
  rather than resolved -- either choice would look like a successful checkout,
  and the wrong one puts the caller on another history's code with nothing to
  indicate it.

- **`checkout <typo>` reported a missing object.** Any string at all was
  wrapped as an object ID, so a misspelled branch name arrived as "object not
  found", which reads as a corrupt object store and sends the reader to verify
  the repository rather than to check the spelling. A target that is neither a
  branch nor the full hex form of a hash now says so. The full form is required
  because the object store resolves no prefixes, so a short hash was never
  found by this path.

- **Nested ref names came back with backslashes on Windows.** `list_refs` built
  each name from a relative path through `to_string_lossy`, which yields the
  platform separator -- so a branch created as `feature/foo` was reported as
  `feature\foo`:

  ```
  ironvcs branch feature/foo && ironvcs branch
  -> {"branches":[{"name":"feature\\foo",...}]}
  ```

  A ref name is `/`-separated by definition rather than as a rendering choice,
  so this was wrong in the JSON a caller reads, not equal to the name the
  caller passed in, and not portable across a fetch between platforms. It also
  blocked the remote-tracking lookup above, which has to split a ref name.

- **Five recoverable states reported only "Operation failed".** The authored
  message never reaches a caller -- `user_message()` returns a fixed phrase per
  error code -- so unless `suggestions()` has an arm matching the message, the
  actionable text is dropped. "There is no such remote", "a transaction is
  already open", "no bisect is running" and both `checkout` refusals each named
  the command that fixes them, and none of those messages reached a caller.
  Each is one command away from resolved, which for an agent is the difference
  between continuing and abandoning the task.

  A conflicted merge was **not** one of them, contrary to what an earlier draft
  of this entry said: it is `Ok(MergeResponse)` with `has_conflicts: true` and
  the message in a successful response, so it was always visible. The
  suggestions arm added for it was dead code and has been removed.

- **`ObjectHash`'s documented length was wrong by a third.** The comment said
  "128 hex chars (64 + 64)", conflating bytes with characters in the first term:
  SHA3-512 produces 64 bytes, which is 128 hex characters, and BLAKE3 adds 64,
  for 192. The length is now published as `ObjectHash::HEX_LEN` and pinned by a
  test against a hash the code actually produces, since the first attempt at the
  `checkout` validation above took the number from that comment and rejected
  every real hash.

- **`ironvcs status` reported a clean repository as dirty, and always had.**
  `staged` was computed as every entry in the index, with no comparison against
  HEAD, and `commit` does not clear the index. So:

  ```
  ironvcs init . && echo a > a.txt && ironvcs add a.txt && ironvcs commit -m one
  ironvcs status --json
  → {"clean":false,"staged":["a.txt"],...}
  ```

  There was no sequence of commands that produced `clean: true` in a
  repository with any content in it. A path is now staged when the index
  disagrees with HEAD about it — a different blob hash, or no entry in HEAD —
  which is the question "what would the next commit change". The index set is
  still used, correctly, to decide what counts as untracked.

  This was found because a peer integration reported a dirty tree after a
  branch checkout and diagnosed it as a checkout bug. Checkout was not the
  cause: it rebuilds the index from the tree, which is correct and was a
  deliberate earlier fix. Reporting every index entry as staged was the cause,
  and it was visible immediately after any commit. Six instances of this
  repository's recurring pattern have now been recorded in the handoff notes,
  and this is the one where the measurement itself was wrong rather than
  missing: `clean` was a field every consumer could read, and it was never
  right.

- **A repository holding both metadata directories said only "Operation
  failed".** `LitError`'s `Display` is deliberately sanitized, so the
  explanation of which directory to keep — the only thing that makes the
  refusal useful — never reached the caller, and the obvious recovery of
  deleting one to see what happens is the one that loses history. The
  ambiguity now carries suggestions naming `refs/heads` and `HEAD` as what to
  compare.

### Breaking

- **The ontology no longer claims ML-KEM, and the FIPS capability is renamed.**
  `ironvcs ontology` advertised "ML-KEM (Kyber) key encapsulation" as a present
  capability. There is no ML-KEM dependency and no key-encapsulation code
  anywhere in the project; `docs/SECURITY.md` has always listed it as planned.
  A capability the tool does not have is worse in the ontology than in prose,
  because the ontology is what an agent reads to decide what the tool can do --
  so it plans against the claim rather than merely believing it.

  `fips-compliance` is now `fips-approved-algorithms`, with a description
  stating that this is not a CMVP-validated module and that object IDs also use
  BLAKE3, which is not approved. The id was itself a claim and the wrong one:
  using approved algorithms is a different thing from being a validated module,
  and only the second satisfies a control requiring FIPS cryptography. Anything
  keying on the old id needs updating.

- **A 3.0.0 repository is unreadable by a 2.x binary.** `.ironvcs/` is not a
  name 2.x knows, so it reports "not a repository" rather than anything
  diagnostic. `init --compat-layout` and `IRONVCS_LAYOUT=lit` create `.lit/`
  for exactly this case; `IRONVCS_LAYOUT` is honoured by `clone` too, since
  `clone` initializes the target. Migration in the other direction is
  `migrate-layout`.

- **Prometheus metric names are renamed with no alias.** `lit_objects_total`,
  `lit_objects_size_bytes`, `lit_refs_total`, `lit_cluster_nodes_total` and
  `lit_cluster_nodes_healthy` are now `ironvcs_*`. Unlike tools and resources
  these have no dispatch point, so accepting both would mean emitting every
  series twice for the lifetime of the alias. Dashboards and alert rules
  scraping these need updating. This is the one rename in this release with no
  compatibility path.

- **`ironvcs status`'s `clean` and `staged` now mean something different**,
  because they previously meant nothing usable. Anything that treated
  `clean: false` as normal, or read `staged` as "files in the index", will see
  different values. This is a fix, but it is a behaviour change in a field
  consumers read.

- **The library is `ironvcs`.** `use lit::...` becomes `use ironvcs::...`. The
  crate on crates.io is `ironvcs`, not `litvc`.

- **The GUI's bundle identifier changed** from `com.nervosys.lit` to
  `com.nervosys.ironvcs`, so the OS treats a 3.0.0 build as a different
  application and installed 2.x builds will not upgrade in place.

### Still outstanding

- ~~**`checkout` overwrites the working tree with no dirty-tree check.**~~
  **FIXED** later in this release, but not when this strike was first written:
  the guard reached two of the four paths that rewrite the working tree, and
  `checkout <hash>` and `checkout origin/main` went on overwriting modified
  files for two more commits. See "the checkout guard covered two of its four
  paths" above. Struck rather than deleted because the entry shipped, and
  quietly removing a published claim that a destructive behaviour exists is
  worse than marking it answered -- which applies with more force to a strike
  that turned out to be premature.

- ~~**The Tauri GUI flattens every error through `to_string()`.**~~ **FIXED**
  later in this release -- see "the desktop GUI showed a category phrase where
  the reason had already been computed" above. The reason this entry gave for
  not fixing it was wrong: `gui/src-tauri` builds in about forty seconds with
  its own target directory, and `cargo check --all-targets` on it passes. It
  is not that the crate could not be verified; it is that nothing had asked.

- **`checkout` and `reset` have not been migrated onto
  `core::worktree::restore_to_tree`.** Three commands now make the working tree
  match a tree object and only `cherry-pick` and `revert` use the shared
  function. The read half is shared by all of them
  (`core::diff::collect_tree_blobs`); the write half is not.

  Their removal policies genuinely differ: `reset --hard` decides what to delete
  from the index it is replacing, `checkout` from the commit being left, because
  a branch switch has two commits in play and a reset has one. Collapsing them
  means choosing an argument shape that serves both, and that was not worth
  doing to two tested destructive commands while the suite was red for a third.

- **The HTTP server drops wrong-typed arguments, and one case reports success
  for an operation nobody asked for.** `mcp_serve.rs` and `batch.rs` parse
  request fields through typed accessors -- `flag`, `text`, `required_text`,
  `count` -- which return a `wrong_type` error naming the field and what was
  expected. `serve.rs` parses the same fields with raw
  `.and_then(|v| v.as_bool()).unwrap_or(false)` and
  `.and_then(|v| v.as_str())`, so a value of the wrong JSON type is discarded
  and replaced by a default. The accessors exist, are in the same crate, and
  `serve.rs` does not use them -- the fifth instance in this release of a
  correct shared implementation sitting beside callers who wrote their own.

  Driven against a running server, and the ranking is the opposite of what
  reading the code suggested. The dropped booleans are the safe ones:

  - `POST /checkout` with `"create": "true"` (the string) drops the flag, so the
    checkout looks for an existing branch by that name and **refuses**. Safe,
    but the refusal says "That name is not a local branch, not a branch on any
    remote, and not a full commit hash" -- true, and the wrong problem. The
    caller asked to create that name; they are told it does not exist.
  - `POST /branch` with `"delete": "true"` drops the flag, falls through to
    branch *creation*, and is refused by `refuse_if_branch_exists` -- the guard
    added earlier in this release. Safe, and again misdiagnosed: a delete
    request is answered with a name-already-taken refusal.

  The dropped *string* is the dangerous one. `POST /branch` with `{"name": 42}`
  returns:

  ```json
  {"status":"ok","command":"branch","action":"list","branches":[...]}
  ```

  The non-string name becomes `None`, which is also how "no name given" is
  spelled, so the command switches from creating a branch to listing them and
  reports success. A caller that asked to create a branch gets `"status":"ok"`,
  a different `action`, and no indication its argument was discarded. The MCP
  server refuses the same request with `wrong_type`.

  So the shape is not "a flag is ignored" but "a defaulted `None` is
  indistinguishable from an argument that was never sent" -- the same shape as
  the `HEAD~` parser above, where an empty suffix and an unparseable one both
  become 1.

  The GET endpoints have a related problem, since a query string has no types:
  `oneline`, `staged`, `stat` and `messages` are all
  `.map(|s| s == "true").unwrap_or(false)`, so `?oneline=1` and `?oneline=yes`
  are silently false, and `?count=abc` is silently 10. Not driven.

- **The typed request accessors exist twice and are used on two of three
  surfaces.** `mcp_serve.rs` and `batch.rs` each hold their own `wrong_type`,
  `flag`, `text`, `required_text` and `count` -- same crate, same purpose,
  separate code. They have already drifted: `batch::wrong_type` interpolates
  the caller's *value* into the error message, where `mcp_serve::wrong_type`
  interpolates only the value's *type*. `serve.rs` holds neither copy and
  parses the same fields with raw `.and_then(|v| v.as_bool()).unwrap_or(false)`,
  which is the divergence recorded below.

  Whoever collapses these should know that both existing `suggestions()` arms
  for these errors tell the caller to use `tools/list`, which exists only over
  MCP. Sharing the messages without first making those arms surface-neutral
  would start telling HTTP and batch callers to run a method their transport
  does not have -- so the error text, not just the parsing, is part of the
  change.

- **An error message is invisible by default, and the arm list has grown to
  110 guards.** `Display` sanitizes `LitError::General` to "Operation failed"
  unless `suggestions()` has an arm whose guard matches the message, so the
  default outcome for a newly written error is that no caller ever reads it.
  This release has shipped that defect, found it, and then shipped it again
  inside the same session.

  Swept: of 424 authored error messages across `src/` (excluding tests and
  `errors.rs` itself), 303 match no guard. The per-directory split is
  `src/commands` 284 sites / 223 unmatched, `src/identity` 32 / 30,
  `src/network` 24 / 16, `src/crypto` 18 / 15, `src/core` 16 / 8. The sweep did
  not hand-verify each site and many are not `LitError` at all -- a bare
  `Err(format!(..))` takes whatever error type the function returns -- so 303 is
  an upper bound on the problem, not a defect count. It is recorded because the
  *ratio* is the finding: in the directory holding every command, four out of
  five authored messages are unreadable, and nothing about writing one tells you
  so.

  The arm list is also now 110 guards matched by `contains`, `starts_with`,
  `ends_with` and exact equality, several of them broad enough to catch
  messages they were not written for -- `Repository` with `contains("not
  found")`, for one. Adding arms one at a time has reached the point where the
  mechanism costs more than it returns.

  What this wants is the opposite default: an error carries its own
  caller-facing text and sanitization is opt-in for the cases that genuinely
  leak internals, rather than every message being hidden until someone
  remembers to add a guard for it. That is a change to the error type touching
  every construction site, so it is recorded rather than attempted here.

- **The HTTP surface validates less than the MCP surface for the same
  operations.** With the GET parameters now strict, what remains is the POST
  bodies, where a wrongly typed value is still replaced by a default rather
  than refused: `commit.author`, `snapshot.author`, `merge.strategy` and
  `branch.name` become `None`, and `checkout.create` and `branch.delete` become
  `false`. The MCP server refuses all six. `POST /api/v1/branch` with
  `{"name": 42}` is still the worst of them -- `None` is also how "no name
  given" is spelled, so the command switches from creating a branch to listing
  them and returns `"status":"ok"` with `action:"list"`.

  Two smaller asymmetries from the same inventory. `serve.rs` does not read
  `branch`'s `all` flag at all, where MCP and batch both do. And `serve.rs`
  calls the search limit `max` where MCP calls it `max_results`, so the same
  logical argument has two names depending on the transport; renaming either is
  a breaking change to a published surface and is left for a decision rather
  than taken here.

  Three further findings recorded without being fixed, all from driving or from
  the inventory rather than from reading:

  - `POST /api/v1/add` with a wrongly typed `files` answers `Missing 'files'
    array`. The field was not missing. This is the same misdiagnosis shape as
    the `checkout`/`branch` refusals: the guard fires correctly and then
    describes a different problem.
  - `POST /api/v1/transport/objects` writes each object inside the loop, so a
    malformed entry halfway through returns an error with the earlier objects
    already written. The batch is partially applied and the response does not
    say how far it got.
  - `batch::wrong_type` interpolates the caller's JSON *value* into the error
    message with no length cap, where `mcp_serve::wrong_type` interpolates only
    the value's type via `json_type`. The two copies have drifted, and the
    `batch` side will echo an arbitrarily large submitted value back into an
    error string.

- **Forty-three loops apply side effects per iteration and can exit partway.**
  Surveyed across `src/`: 34 in `src/commands`, 7 in `src/network`, 2 in
  `src/core`. Recorded as a survey rather than a defect list, because most of
  them are not defects and it is worth writing down which.

  The large majority write to the object store (`store.write` inside an import,
  a rotate, a pack unpack, a tree build, an object download). Those are
  content-addressed and idempotent: a run that stops halfway leaves
  unreferenced objects that `gc` collects, and re-running writes the same
  hashes. The same goes for the per-chunk upload loops in all three transports,
  where objects are sent before refs, so an interrupted push leaves a remote
  holding objects nothing points at.

  Already honest about themselves, and left alone: `rotate_key` writes
  `.rotating` temp files and renames, with a comment saying plainly that past
  the key write "there is no way back to a consistent repository by unwinding
  -- what recovers it is finishing"; `migrate_encryption` refuses before
  deleting any ref and says so; `clone` removes the target directory on any
  error; `core::worktree::restore_to_tree` and `stash`'s apply both read every
  blob before writing any and document that the write phase is still not
  atomic.

  What the survey leaves genuinely open is the ref-writing loops, where partial
  application is not idempotent: `import_git` writes branch refs and then tag
  refs one at a time, and `migrate_encryption` rewrites refs per prefix. A
  failure part-way leaves some refs updated and some not, and neither reports
  how far it got. Fixing that properly means a ref transaction, which does not
  exist -- `transaction.rs` has a rollback replay that no command feeds, as its
  own comments note.

  Also open, and the one case where the ordering rather than the atomicity is
  the problem: `checkout` calls `update_head` *before* `checkout_commit` on two
  of its four paths and after it on the other two. On the first two, a
  working-tree write that fails leaves HEAD naming the target while the files
  are partly the old branch, so `status` reports the difference as the caller's
  own uncommitted changes. HEAD-last is the safer order and two paths already
  use it; `checkout_commit` reads no HEAD, so this is a reordering rather than a
  redesign.

- **`migrate-encryption` fails with a bare `GENERAL_ERROR`.** On a fresh
  repository with `IRONVCS_PASSPHRASE` set it refuses with no specific code and
  only the two generic suggestions, so a caller cannot tell what setup is
  missing. It needs a `suggestions()` arm, and probably a precondition check
  that says which one failed. This blocked driving the HEAD-encryption fix
  above end to end.

- **`swarm lease-list` can report a state the lease system forbids.** It
  counted two unexpired leases on one path, held by different agents, as
  `2 lease(s)` -- the condition that produced the divergence fixed above. The
  cause is gone, but the reporter still has no notion of an impossible state,
  so the next way to produce one will be just as quiet. Same shape as `status`
  answering `clean: true`: the canary has to be able to say "this cannot be".

- **The transport HEAD endpoint reads HEAD without decrypting it.**
  `serve.rs:697` reads `<metadata>/HEAD` with a raw `read_to_string`. The raw
  symbolic form is the right *contract* here -- `clone.rs:141` parses the
  `ref: refs/heads/` prefix, so `core::refs::read_head`, which resolves to a
  hash, would be wrong -- but the read bypasses `read_ref_file`, so an
  encrypted repository serves ciphertext. `transport.rs:300`
  (`read_remote_head`, the `file://` path) has the same read. Not yet driven;
  driving it needs an encrypted repository, which `migrate-encryption` still
  blocks (below).

- **`clone` silently substitutes `main` for a remote HEAD it cannot read.**
  `clone.rs:141-147`: anything not starting with `ref: refs/heads/` falls to
  `"main"`. That is a default colliding with a real value -- the ciphertext
  case above lands here, and so does a detached remote HEAD. If the remote
  happens to have a `main`, `clone` checks it out and reports it as the
  remote's default branch; if it does not, `head_branch` stays `None`, which
  is the separately listed count-truthfulness item.

- **`clone` writes the `remotes` file as an ad-hoc JSON value.**
  `clone.rs:117` builds it with `serde_json::json!` while `remote.rs:19` reads
  it back as a typed `Remotes`. Same shape as the HEAD writes fixed above:
  correct today by coincidence of layout rather than by construction.

- **Four more counts are reported for work that can be skipped.** From the same
  sweep that found the `add` and `merge` defects, verified in source but not
  driven:

  `resolve` pushes a path onto `resolved_files` at `resolve.rs:115` while the
  working-tree write at `:111` sits inside `if let Ok(Object::Blob(blob)) =
  store.read(hash)` at `:106`. An unreadable or non-blob object means the file
  is not written, the path is still counted, and the command returns `Ok`. The
  index entry at `:103` is inserted either way, so this is the `merge` shape in
  miniature.

  `stash` pop and apply both count the entry while `apply_stash_entry` skips
  non-blob tree entries with `_ => continue` at `stash.rs:324` and still
  returns `Ok`.

  `push` reports `objects_transferred` from the remote's own self-report:
  `total += resp.get("written")...unwrap_or(0)` in all three transports. A
  remote that omits the field yields 0 with no error, so a successful push can
  report having sent nothing.

  `clone` leaves `head_branch` and `head_commit` as `None` when the remote's
  HEAD branch is not among the branches it listed (`clone.rs:153-155`), with no
  error and no mention in the message.

- **`batch` reports `total` as the number of operations planned, not run.**
  With `atomic`, the first failure marks the rest "skipped" and breaks
  (`batch.rs:178-198`), while `total` still counts them. The per-operation
  statuses are accurate, so this is a summary field disagreeing with the detail
  beside it rather than a hidden skip.

- **`add .` silently omits every dot-prefixed path.** `is_hidden` filters any
  entry whose name starts with `.` at depth greater than zero, so `.gitignore`,
  `.github/`, `.cargo/config.toml` and the like are never staged by `add .`,
  and the reported count is correct for what it did. Naming such a file
  explicitly works. The filter predates the metadata-directory check that now
  does the job it was standing in for, and narrowing it to the metadata names
  plus `.git` is the obvious change -- left for a round that can drive what a
  repository with real dotfiles does across `add`, `status` and `commit`.

- **`stash` does not remove files absent from the stashed tree.** `checkout`
  and `reset --hard` were both fixed in this release; `stash` was not.
  `stash push` leaves a file created since HEAD on disk, and `stash pop` leaves
  a file created since the stash. Lower consequence than the other two were,
  because neither leaves the file untracked and both are recoverable, but it is
  the same gap and `stash` is reachable over MCP.

- **`stash apply` and `stash pop` overwrite uncommitted work with no check
  and no `--force`.** Both reach `fs::write` over the working tree without
  comparing it against the index, HEAD, or the stash tree, so a local edit to
  a file the stash also contains is replaced without a word. `checkout` has
  `refuse_if_work_would_be_lost` for exactly this, and `stash apply` is
  reachable over MCP as well as the CLI.

  Not fixed here because, unlike `checkout`, `stash` has no `--force` flag to
  escape the guard: adding one means changing the CLI subcommand, the library
  `StashCommands` enum and the MCP tool schema, which is a wider change than
  the rest of this round. It would also break
  `a_nested_file_is_stashed_and_restored`, which overwrites the stashed file
  with "clobbered" before popping in order to prove the restore comes from the
  stash rather than from the file having been left alone. That test is not
  asserting that clobbering is correct -- the overwrite is its instrument --
  but it does mean the guard has to arrive together with a `--force` and an
  updated test, as one piece of work.

- **A failed `apply_stash_entry` can still leave a partial write.** Reading
  every blob first removes the unreadable-object failure, but a disk error
  midway through the write loop leaves some files from the stash and some not.
  Fixing it properly means writing to temporary files and renaming them into
  place, which is the same mechanism the index and ref writes want and do not
  have either.

- **`reset --hard` does not remove files the target commit does not have.**
  `reset_working_tree` carries the comment "Remove tracked files that aren't
  in the tree", immediately followed by "(simple approach: write all files
  from tree)" and no removal. So `reset --hard <older commit>` writes every
  blob of that tree and leaves files introduced by later commits on disk;
  since the index was reset too, they become untracked residue and the working
  tree does not match the commit. Not fixed here because correct removal needs
  the set of files tracked *before* the reset, and `reset_index_to_tree` has
  already replaced it by the time the working tree is written -- deleting on a
  guess is how this class of defect starts. Note that `reset --hard` having no
  dirty-tree check is *not* a defect: its documented purpose is "Discard all
  changes", and it takes no `--force`.

- **`undo` after `reset --hard` does not restore the working tree.** The
  op-log entry records the branch move only, so the undo moves the ref back
  and leaves the overwritten files as the reset left them. Consistent with
  what `undo` claims -- its message says the working tree and index were not
  touched -- but it means the oplog is not a safety net for the one command
  that discards uncommitted work by design.

- **The pre-authentication error bodies carry no code.** The rate-limit (429),
  unauthorized (401), forbidden (403), too-large (413) and locked (423)
  responses in both servers are hand-written fixed strings with a `message` and
  nothing else. This is deliberate: they answer callers who have not
  authenticated, and `server.rs` documents the reasoning at `error_body` --
  they should say what to do without saying why it failed. The cost is that a
  caller cannot branch on `error.code` uniformly, because for these it is
  absent. Worth revisiting only with a decision about which codes are safe to
  disclose before authentication.

- **`error_envelope`'s `command` field never reaches an HTTP caller.** The
  servers use `error_http`, which omits it, because a route is not a command
  name and inventing one would be worse than leaving it out. A caller
  correlating a response to a request still has to use its own identifier.

- **The MCP parse errors echo serde's text.** `-32700` responses carry
  `format!("Parse error: {}", e)`. The text is serde's own and names no path,
  but it is authored text reaching a caller, which is the pattern the rest of
  this release removed. Left because the alternative -- a fixed phrase -- makes
  a malformed-JSON report genuinely harder to act on, and unlike the cases
  fixed above there is no sanitized channel carrying the offset.

- **`reflog::append_reflog` has the read-then-rewrite defect but no callers.**
  It parses the existing file with `unwrap_or(ReflogFile { entries: vec![] })`
  and then writes the whole file back with one entry, so a corrupt reflog would
  be replaced rather than appended to. Nothing under `src/` calls it today, so
  it is latent; it becomes live the moment a command does. Fix it before wiring
  it up, not after.

- **`LitConfig::load` fails open to defaults, and `save_local` has no callers.**
  `load` uses `if let Ok(content)` and `if let Ok(global)`, so a present but
  unreadable or unparseable config silently becomes the default config. That is
  survivable only because nothing writes it back: `save_local` is defined and
  never called, and `save_global` does not exist outside its definition. A
  `load()` followed by `save_local()` anywhere would overwrite a corrupt config
  with defaults, which is the same shape as the eight defects fixed above.

- **`export_git` exports fewer refs than it has and reports success.**
  `list_refs(&repo_root, "remotes").unwrap_or_default()` means an unreadable
  remote-ref store exports without those refs. Nothing in the source repository
  is touched, so this is an incomplete export described as a complete one rather
  than data loss. Also `let _ = fs::copy(..)` for `.gitignore` is silent.

- **`stash pop` removes the entry from the list before applying it.** If
  `apply_stash_entry` then fails the command returns an error with the entry
  already gone. The blobs remain in the object store, so the content is
  recoverable by hash, but not through any command the tool offers.

- **Several commands silently drop records that will not parse.** Confirmed by
  inspection in `datacenter.rs:251` (a corrupt node vanishes from `status`,
  `health` and the shard-range computation rather than being reported
  unhealthy), `content_type.rs:2058`, `delegate.rs:216`, `issue.rs:125` and
  `events/subscription.rs:218`. None of these feeds a write or a delete, so
  none can destroy anything; each makes a count or a list smaller than the
  truth. They are the weaker tail of the same class and worth a pass, but the
  destructive instances are now closed.

- **The swarm lease is still advisory, and acquire is still a race.** The
  lease file can no longer be taken by two different paths, release can no
  longer delete the wrong one, and the capability description no longer claims
  exclusive write access -- so the reported behaviour is now the actual
  behaviour. What remains is the feature: no write path consults a lease, and
  `lease-acquire` is a check-then-write that two agents can pass together
  (FINDING-005). A correct version needs atomic create-exclusive or an OS lock,
  and then the write paths have to ask. Until both exist, two agents can hold
  what they each believe is an exclusive lease.

- **Two CLI features have no MCP equivalent.** `commit --intent` and
  `init --compat-layout` both work on the CLI and neither is reachable through
  the MCP server: `tools/list` gives `ironvcs_commit` exactly
  `{message, author}` and `ironvcs_init` exactly `{bare, path}`. So an agent
  working through MCP cannot attach a commit to an intent or create a
  compat-layout repository at all. (An earlier draft of this entry said both
  were "advertised and not implemented", which was wrong in both directions --
  they are advertised nowhere and implemented on the CLI. It was written from
  memory rather than from `tools/list`.)

- **`commit --intent` does not report whether the attachment worked.** The
  commit itself is recorded correctly, and `attach_commit`'s result is then
  discarded with `let _ =`, so naming an intent that does not exist produces
  an ordinary success response with no mention of the intent. The commit is
  real; the attachment may not be, and nothing says which.

- **`batch` is still not atomic, and `--atomic` is still the only name it
  has.** The documentation gap is closed -- the seven commands and their
  arguments are in `batch --help`, the response no longer claims a rollback,
  and `--dry-run` checks what it says it checks. What remains is the feature:
  stopping at the first failure is not a transaction, and making it one needs
  the same storage `tx` is waiting on. Until then the flag's contract is
  "stop early", which is what it now says. A caller that needs all-or-nothing
  has to compose it from `snapshot` and `undo`.

- **`batch` has no MCP tool.** It is in the ontology and on the CLI, and
  `TOOL_COMMANDS` has no entry for it, so the one interface built for agents
  cannot reach the one command built for batching agent work. This is a
  missing capability, not a false claim -- nothing advertises it over MCP.

- **`clone` has no `--branch`, `--rev` or `--depth`.** A clone is always the
  whole default branch, which makes a shallow or pinned checkout impossible.

- **A discarded-`Result` audit is recorded and mostly unverified.** The
  `commit --intent` defect above is one instance of a shape that an
  enumeration found roughly two dozen more candidates for: a fallible call
  whose failure is dropped with `let _ =`, `.ok()`, or `unwrap_or_default()`,
  while the command reports success. Most are legitimate -- cleanup on a path
  that is already failing, display fallbacks, transport writes -- and the
  enumeration separated those out. The candidates worth driving first, in the
  order I would do it:

  1. ~~`clean.rs:90`~~ -- **driven and fixed**; see Fixed above.
  2. ~~`server/auth.rs:637,644`~~ -- **driven and fixed**; see Fixed above.
  3. ~~`swarm.rs:140` and `intent.rs:170-180`~~ -- **both driven and fixed**,
     `swarm.rs` in the previous commit and `intent.rs` in this one.
  4. ~~`ai.rs:310`~~ -- **driven and fixed**; see Fixed above.
  5. ~~`push.rs:29`~~ -- **driven and fixed**, and the worst of the five; see
     Fixed above.

  All five were real, and all five were worse in detail than the one-line
  summary above suggested -- `push.rs:29` overwrote remote history on a
  `file://` remote while reporting `"[new branch]"`, which the summary did not
  say because reading had not got that far.

  **What is still unverified is the rest of the enumeration**: roughly twenty
  further candidates, triaged only by reading. The five above were the ones
  ranked most likely, so the remainder is the weaker tail by construction, and
  the hit rate there should be expected to be lower rather than five for five.
  Reading has also been wrong in the other direction this release -- a
  delegated audit reported a `rebase` call as history-rewriting and running it
  showed a rebase that found nothing to do. Treat the remainder as places to
  point the binary at, not as findings.

- **The `ic-kdf` pin is still 0.2.24**, carrying the PBKDF2 regression
  described in the 2.0.0 entry: 614 ms against 298 ms for the 600,000
  iterations used here, paid on every unlock and every login. IronCrypto has
  committed the fix for 0.2.25, which is not published. Bump the pin and
  re-measure before tagging.

- **Cloning from a server still requires an admin account.**
  `required_role` has no `/api/v1/transport/` arm, so all four transport routes
  fall to the fail-closed admin default. A clone only reads, and a Reader can
  already read objects through `/log` and `/show/`, so Reader is the defensible
  mapping — but widening authorization is a decision about the server's threat
  model and it is not made here.

- **Transactions still have no storage behind them.** `record_wal` is written,
  tested by nothing, and called by nothing, so `tx rollback` restores nothing.
  The commands now say so rather than implying otherwise, which stops the harm
  but does not deliver the feature.

  `undo` was the same defect and has been implemented instead (see Added),
  which is the precedent for what is left: either record the data or withdraw
  the command. For transactions, recording means choosing what a transaction
  covers -- the working tree only, or refs and objects too -- and writing a
  before-image on every write path, including the ones added later, which is
  the part that rots. Withdrawing means `tx` stops existing, which is honest
  and loses nothing that works. What should not persist is the third state,
  where the commands exist, succeed, and do nothing.

- **`ironvcs.nervosys.ai` must serve two documents.** The ontology namespace
  (`/ontology/v1#`, and `/ontology/vcs#`) and the JSON-LD API context
  (`/api/v1/context.jsonld`) are both published in output as of this release,
  and a strict JSON-LD consumer dereferences them. `lit-vcs.dev`, which carried
  the 2.x ontology namespace, should keep resolving or redirect, for as long as
  responses written by 2.x are still being read.

  Both now sit under the company domain rather than a project-specific one. An
  IRI is a name, and the thing most likely to outlive this project's branding
  is the organization that holds the domain — a namespace under a per-product
  domain has to be migrated again the next time the product is renamed, and
  each migration leaves another prefix that can never be unpublished.

  The JSON-LD context is the exception, and it was already broken before this
  release: 2.x emitted `https://lit.nervosys.com/api/v1/context.jsonld`, on
  `nervosys.com` rather than the company's `nervosys.ai`. Nothing can be done
  to make that URL resolve from here, so unlike every other renamed name it has
  no compatibility path — a consumer that dereferenced a 2.x context got a
  failure then and still will.

## [2.0.0] - 2026-10-12

> **Lit's cryptography is now the IronSecurity stack, and no stored byte
> changed.** Every primitive was cross-checked against the crate it replaced,
> in both directions, before the old one was removed: PBKDF2-HMAC-SHA512,
> SHA3-512, SHA3-256, SHA-256, SHA-512, HMAC-SHA256 and HMAC-SHA512 all produce
> identical output; AES-256-GCM produces an identical `ciphertext || tag` and
> each library opens the other's; and ML-DSA-87 verifies across the boundary
> three ways — PQClean signs and IronCrypto verifies, IronCrypto signs over a
> PQClean key and PQClean verifies, and IronCrypto generates, signs and PQClean
> verifies. So existing object IDs, key files, encrypted blobs, audit-log HMAC
> chains, server password records and commit and tag signatures all still work.
> The measurements are in the entry below rather than left as a claim.
>
> **This is a major because callers must change code**, not because of a
> technicality. Eight public functions became fallible, `PQKeyPair`'s key
> fields are no longer public, every response struct is now
> `#[non_exhaustive]`, and the MSRV moved from 1.82 to 1.87. Each is listed
> under *Breaking* with what to write instead.

### Changed

- **Cryptography is now IronCrypto, the IronSecurity stack** — `ic-core`,
  `ic-hash`, `ic-mac`, `ic-kdf`, `ic-cipher`, `ic-drbg` and `ic-mldsa` replace
  `sha2`, `sha3`, `aes`, `aes-gcm`, `hmac`, `pbkdf2`, `pqcrypto-mldsa`,
  `pqcrypto-traits` and `subtle`. The dependency tree lost 26 crates and gained
  7, a net 264 → 245, and `pqcrypto-internals`' C build script left the
  cryptographic boundary with them: IronCrypto implements every primitive
  itself in pure Rust with no C and no third-party dependency of its own, so
  the code inside the boundary is now the code in one workspace. What it is
  **not** is CAVP validated — neither were the crates it replaced, and
  `docs/FIPS_140-3_COMPLIANCE.md` previously ran "implements an approved
  algorithm" and "is a validated module" together as if they were one claim.
  That document now separates them.

  Two crates deliberately stay. `blake3` is the second half of every object ID
  Lit has ever written (`sha3_512(data) || blake3(data)`) and IronCrypto has
  BLAKE2 instead, so substituting would rename every object in every existing
  repository. `sha1` stays because a Git object ID *is* a SHA-1 digest, and
  `lit import-git` and `lit export-git` cannot interoperate without computing
  one; IronCrypto declines to implement SHA-1 at all, which is the right call
  for a library and not one Lit can make for Git's format.

  Measured on this machine, release build, against what it replaced:
  AES-256-GCM is faster (4.1 ms vs 5.2 ms per 4 MiB), SHA-512 is faster
  (890 vs 589 MiB/s), SHA3-512 is level (20.6 vs 20.3 ms per 4 MiB), and
  PBKDF2 at 600,000 iterations was 2.06× slower — 614 ms against 298 ms —
  because `ic-kdf` re-keyed its HMAC on every iteration rather than cloning a
  pre-keyed state, four compression calls per iteration where two are needed.
  That is a 0.6 s pause on every repository unlock and every server login, so
  it was reported upstream with the benchmark rather than shipped as a
  regression or worked around here. IronCrypto applied it and measured 1.75×
  there (354–361 ms down to 198–228 ms, output byte-identical, and its
  `matches_the_prf_xor_chain` test shown to reach the changed code). It is
  committed for IronCrypto 0.2.25.

  **0.2.25 is not published yet**, and its release needs an export-notice
  determination that is not Lit's to make. So `Cargo.toml` still requires
  `ic-kdf` 0.2.24, which builds and is correct but carries the 2.06×. Bumping
  that pin to 0.2.25 and re-measuring is a blocking step before this version is
  tagged; it is recorded in `docs/HANDOFF.md` as such. If you are reading this
  from a published 2.0.0, the pin was bumped.

- **Random bytes come from an SP 800-90A DRBG** — new `crypto::random`: one
  HMAC_DRBG per process, OS-seeded, reseeding before its interval, behind a
  mutex. Every nonce, salt, session token and signing seed draws from it.
  `crypto::fips` had claimed "DRBG (NIST SP 800-90A Rev. 1)" in its header
  while the code called the OS CSPRNG directly for every byte — a fine entropy
  source, but not an SP 800-90A construction and running none of the health
  tests that specification asks for. The DRBG also refuses a seed whose bytes
  repeat and puts the whole module into its error state when that happens, so a
  dead entropy source fails loudly instead of quietly producing predictable
  nonces.

- **AES-GCM's tag is now written by Lit rather than by the cipher** —
  IronCrypto's AEAD keeps the tag separate where RustCrypto's appended it to
  the ciphertext. Lit's on-disk layout is unchanged — `version || nonce ||
  ciphertext || tag` — which is why data written by either version reads back
  under the other, and `decrypt` now rejects a body too short to hold a tag
  instead of handing a truncated one to the cipher.

- **`CloneResponse` reports what was checked out** — new `head_branch` and
  `head_commit`, both `None` when the remote's default branch was not among
  the branches it offered, which is the case that leaves a clone with no
  checkout. A caller recording what it cloned can now tell that from a
  successful clone without reading `.lit/HEAD` itself. This is the first
  additive change `#[non_exhaustive]` makes safe rather than breaking.

- **Two places described transports Lit does not have** — the README showed
  `lit clone https://github.com/org/repo` under Standard Mode, but Lit's HTTPS
  transport speaks its own REST API to a `lit serve`, not Git's smart-HTTP, so
  that example could only fail; and `lit clone --help` said the URL "must be
  LAN", which nothing enforces — outside airgap mode every transport is
  allowed, and inside it the restriction is to physical transports, which is a
  different claim. Both now say what the command accepts, and that a Git remote
  is not one of the things it accepts.

### Fixed

- **A failed clone left a repository behind that blocked the next attempt** —
  `lit clone` created the target directory and ran `init` inside it before any
  object moved, so a clone that failed part way — a refused connection, a 403
  from the remote, a bad object — left a `.lit/` with nothing in it. That is
  not a usable repository, but it is enough of one that the next attempt
  refused the target as already existing, which turned a transient failure into
  a permanent one. `execute` now decides the target without creating it and
  removes what it made if the clone does not finish; a removal that itself
  fails is reported, since the next attempt would otherwise refuse the target
  for an invisible reason.

- **A remote's refusal was indistinguishable from a network failure** —
  `LitError`'s `Display` is deliberately sanitized, so an `HTTP 403:
  Insufficient privilege` from a remote arrived as `Operation failed` with no
  suggestions: the same output as an unreachable host, and the same with a
  valid token as with none. A remote's status is the remote's answer rather
  than this process's internal state, so 401 and 403 now carry suggestions
  naming what each means and pointing at `LIT_DEBUG=1` for the remote's own
  message. The status cannot be interpolated into them — `suggestions()`
  returns `&'static str` — so this names the class, not the instance.

- **`lit did generate` produced a guessable key on Windows and could produce
  the same key twice on Unix** — it read 32 seed bytes from `/dev/urandom`,
  which does not exist on Windows, and fell through to hashing a timestamp, a
  thread id and a process id. Anyone who knows roughly when an identity was
  created can search that space. On Unix a failed read left the seed all
  zeroes, which would give every identity on the machine the same key; nothing
  checked, because a test that only asserts the DID is non-empty passes either
  way. Both paths are gone: the seed is the module's DRBG, and a seed that
  cannot be obtained is an error rather than a weak key.

- **The audit log's HMAC comparison went through an error type** —
  `verify_signature` called `verify_slice`, which reports a length mismatch as
  an error distinct from a tag mismatch. It now uses `ic_core::ct::verify`,
  which is constant-time and answers `false` to both: a wrong-length signature
  is a failed verification, not a malformed call.

- **A hand-edited server account could be checked under parameters the
  standard forbids** — `UserStore::derive` fed whatever `iterations` and `salt`
  a record contained straight into PBKDF2. IronCrypto enforces SP 800-132's
  floors — at least 1000 iterations, at least a 128-bit salt — so a record
  edited below them is now refused, and `authenticate` reads that refusal as a
  failed authentication. A credential stored under parameters the module will
  not accept cannot be checked, which is not the same as being correct.

### Breaking

Eight signatures became fallible. In each case the operation needs random bytes
or a cryptographic module that is not in its error state, and there is no safe
value to return when it cannot have them — a predictable salt, a guessable
bearer token or a keypair from a known seed would all *work*, and mean nothing.

| Was | Is | At the call site |
| --- | --- | --- |
| `EncryptionKey::generate_salt() -> [u8; 16]` | `-> Result<[u8; 16], String>` | add `?` |
| `PQKeyPair::generate() -> Self` | `-> Result<Self, String>` | add `?` |
| `PQKeyPair::sign(&self, &[u8]) -> PQSignature` | `-> Result<PQSignature, String>` | add `?` |
| `Commit::sign(&mut self, &PQKeyPair)` | `-> Result<(), String>` | add `?` |
| `Tag::sign(&mut self, &PQKeyPair)` | `-> Result<(), String>` | add `?` |
| `SessionStore::create(..) -> String` | `-> Result<String, String>` | add `?` |
| `DidKeyPair::generate(DidMethod) -> Self` | `-> Result<Self, LitError>` | add `?` |
| `AuditLog::get_or_create_key` (internal) | propagates the DRBG error | — |

Three more breaks:

- **`PQKeyPair`'s fields are private.** `public_key` and `secret_key` were
  public fields holding `pqcrypto-mldsa`'s opaque key types, which no longer
  exist. Read the public key with `keypair.public_key() -> &[u8]`; the secret
  key is held in a zeroizing buffer and is not reachable from outside the
  module, because nothing in Lit read it and a signing key anything can copy is
  one more place for it to be left behind in memory.

- **Every response struct is `#[non_exhaustive]`.** All 68 in `src/response.rs`
  plus `AbsorbResponse`, `AiResponse`, `CleanResponse` and `OpLogResponse`.
  1.8.0 added two public fields to `SandboxResponse`, disclosed that as a break
  shipped in a minor, and said marking these was the fix and belonged in a
  major; this is that major. An external crate can no longer build one with a
  struct literal, and so can no longer be broken by a field arriving later.
  Reading every field, matching with `..` and deserializing are all unaffected,
  which is what these types are for. Ten of them — `Did`, `Ucan`, `Trust`,
  `Issue`, `Pr`, `Subscribe`, `Delegate`, `Federation`, `Ontology` and
  `Schema` — gained `new(action, message)` with `.with_details(..)` and one
  identifying setter, because `src/main.rs` is a separate crate from the
  library and was building them with literals in 36 places. Those 36 sites read
  better for it: `action` and `message` are always present and everything else
  was `None` spelled out.

- **The MSRV is 1.87**, up from 1.82, which is what IronCrypto's workspace
  requires.

### Verified

- `cargo test` green end to end: **549 tests pass, 0 fail, 1 ignored** — 189 in
  the library, 283 in `command_tests`, and 77 across the binary's own tests,
  `adversarial_test`, `concurrency_test`, `feature_integration_test`,
  `network_integration_test` and `performance_benchmarks`.
  `clippy --all-targets -- -D warnings` clean, and it recompiled `litvc 2.0.0`
  rather than replaying a cache, which is the only way to tell those two apart.
  `cargo fmt --check` clean.
- **1.8.0 and 2.0.0 binaries read each other's repositories.** Built 1.8.0 from
  a worktree at the previous commit and ran both against the same working
  trees: 2.0.0 encrypted a repository and 1.8.0 read its log, status and
  encrypted index out of it; 1.8.0 encrypted another and signed an annotated
  tag, and 2.0.0 read the repository and reported `"valid": true` on that
  signature — an ML-DSA-87 signature produced through PQClean and verified by
  `ic_mldsa::sign87`. Then the reverse: 2.0.0 signed a tag and 1.8.0 verified
  it. Timed in release, the whole `migrate-encryption` command takes 0.661 s,
  which is where the 0.6 s quoted above comes from rather than an extrapolation
  from a microbenchmark.
- The primitive-by-primitive cross-check described at the top of this entry,
  run against both libraries in one binary before either was removed. It is the
  reason this release claims no data migration rather than hoping for none: two
  implementations of the same standard agreeing on paper is not the same as
  agreeing byte for byte, and ML-DSA-87 in particular has a context-string
  framing that a conforming implementation can get right in two incompatible
  ways.

### Still outstanding

- **TLS is the one piece of cryptography this release did not move.** Lit
  terminates TLS through `tiny_http`'s `ssl-rustls` feature, which pins
  `rustls` 0.20 — four years before rustls grew the `CryptoProvider` interface
  that `ic-rustls` plugs into. So `ring` 0.16 is still in the tree, with its C
  and assembly, and it is now the only C left in anything cryptographic that
  Lit links. Moving it means replacing the HTTP server's TLS termination or
  moving to IronSocketLayer, which is a larger change than swapping a
  primitive, and `docs/SELF_HOSTING.md`'s proxy pattern remains the answer for
  a deployment that must demonstrate validated cryptography in transit.

## [1.8.0] - 2026-09-27

> **One technically breaking change, disclosed rather than buried.**
> `SandboxResponse` gains two public fields, `controls_enforced` and
> `controls_unenforced`. Adding a public field to a struct with all-public
> fields breaks struct-literal construction, which strictly calls for a major
> bump. It ships as a minor because the practical blast radius is nil — only Lit
> constructs this type, and anything deserializing it is unaffected thanks to
> serde defaults — but that is a judgement, not a technicality we satisfy, and
> it should not be discovered by whoever hits it. The project has 68 all-public
> response structs and no `#[non_exhaustive]` among them, so this will recur;
> marking them is the fix, and belongs in a major.

### Added

- **`lit sandbox run` now confines, and says how much** — the command previously set a working directory, called `env_clear()`, and made no confinement syscall at all, while the README advertised "process isolation with filesystem, environment and network fences" and invited readers to run untrusted code in it. It now runs through [`hv2-sandbox`](https://crates.io/crates/hv2-sandbox), which enforces what the host supports and **reports what it does not**. Every run fills `controls_enforced` and `controls_unenforced` on the response, the latter carrying the host's own reason for each gap — on Windows, for instance, "a job object does not isolate the network; use the microVM sandbox". `--strict` refuses the run rather than proceeding with less confinement than was asked for, and `--allow-network` opts out of network denial deliberately. On Windows that means job-object memory, process-count and CPU-time caps and no network or process isolation; on Linux, namespaces, `pivot_root`, cgroup v2 and `no_new_privs`, except that an unprivileged user with no writable cgroup v2 hierarchy is *told* the memory and process-count caps are missing rather than left to assume them. Filesystem isolation is deliberately not requested on any platform: it needs a root to pivot into plus a read-only mount set, and a sandbox directory is a copy of the working tree, not a root filesystem. The environment scrub and tree copy remain as hygiene, which is what they always were

### Fixed

- **A malformed remote ref panicked the federation want list** — `generate_want_list` sliced `&hash[..2]` and *then* checked `!hash.is_empty()`, so the guard protected nothing: an empty ref file panicked, a one-character file panicked, and a multi-byte first character panicked on a char boundary. It is reached from the federation CLI, where a truncated `.lit/refs/remotes/*` is an ordinary state, and the `unwrap_or_default()` at that call site catches an `Err` rather than an unwind. Now validated before slicing, with a test that panicked before the fix and passes after
- **A strict sandbox refusal explained nothing** — `LitError`'s rendered message is deliberately sanitized, so the refusal that is the whole point of `--strict` arrived as "Operation failed". It now carries suggestions, following the pattern already used for the encryption cases that hit the same wall

## [1.7.0] - 2026-09-22

> **Validated on all three platforms.** CI is green across ubuntu, windows and
> macos — fmt, clippy, the full test suite, the ignored test, release build and
> docs — as of `ad5d98d`. That is the first time this repository has had the
> whole matrix pass at once.

### Added

- **`lit server serve` — a server actually meant to be hosted** — `lit serve` binds loopback, speaks plaintext HTTP, and accepts one shared bearer token. A shared token cannot say *who* acted, which means no audit record it produces can satisfy NIST SP 800-171r3 03.03.02, and audit is what every investigation rests on. The new command is a separate one rather than flags on the old: named accounts with four ordered roles (`reader`, `contributor`, `maintainer`, `admin`), authorization decided in exactly one place so an unlisted route fails closed, sessions with idle and absolute lifetime limits, windowed account lockout, TLS termination, an operator-supplied system use notification served before authentication, and an HMAC-chained audit record for every authentication and authorization decision. Two commands, not one flag, because conflating them is how a development server ends up on a routable address
- **`lit server user`** — `add`, `list`, `role`, `password`, `disable`, `enable`, `remove`, `unlock`. There is deliberately no `--password` flag: a command-line argument is visible in the process table to every other account on the host, which would undo the point of having accounts. Passwords come from `--password-file`, `--password-stdin`, or `LIT_SERVER_PASSWORD`, are held to 15 characters minimum, and are stored as PBKDF2-HMAC-SHA512 at the same 600,000 iterations the repository key derivation uses
- **The server refuses to start serving plaintext on a non-loopback address** unless `--allow-plaintext` is passed, and records that override in the audit log. The failure it prevents — a server working perfectly while publishing every session token to the network — is silent, and by the time it is noticed the credentials are already out
- **`docs/NIST_800-171.md`** — a requirement-by-requirement mapping across all 17 families, with an explicit gap list. It states up front that no software is "800-171 compliant", that Lit's TLS is *not* FIPS-validated, and that Lit implements neither multi-factor authentication nor CUI marking. **`docs/SELF_HOSTING.md`** covers deployment, including the validated-proxy pattern for both of those gaps

### Fixed

- **The request body size cap could be bypassed entirely** — `read_body` took the declared `Content-Length` via `body_length().unwrap_or(0)`, and that is `None` for a chunked request, so a chunked body was treated as zero-length, passed the 1 MB check, and was then read into memory without any limit — unauthenticated, since the body is read before the caller is identified. The declared length is now only an early reject; the real bound is on the read itself. Present in `lit serve` too, where loopback-only binding kept it harmless, which is why it survived
- **The account store's atomic replace repeated two bugs the repository had already fixed elsewhere** — `UserStore::save` used a fixed `users.json.tmp`, so two processes administering one store (a case the refresh work above deliberately supports) would overwrite each other's half-written file and race on the rename; the name now carries the process id. It also never called `allow_replacement` before renaming, though that helper exists for precisely this and `EncryptionKey::save` calls it — Windows refuses to rename onto a file it considers read-only, which is exactly what the previous save's restriction leaves. A failed rename now also removes the temporary file rather than leaving every password verifier sitting in it
- **The rate limiter grew without bound** — one `HashMap` entry per distinct source address, never trimmed, so traffic from many addresses exhausted memory: the rate limiter becoming the denial of service it exists to prevent. Entries whose window has closed are now pruned once the table crosses a threshold. `serve.rs` had no tests at all; it now has three
- **Account changes made while the server ran were invisible to it, and were then erased** — the server loaded the account store once at startup and wrote its in-memory copy back on every successful login, to update `last_login`. A `lit server user disable bob` run against a running server therefore reported success, left Bob logging in, and was overwritten the next time anyone authenticated. The store now re-reads whenever the file's modification time or length has changed — before authenticating, before listing, and before every mutation. Length is checked alongside the timestamp because filesystem timestamp granularity is coarse enough that two edits in one tick can look identical. A store that has been *deleted* keeps the accounts in memory rather than emptying them, so losing the file cannot become a way to switch authentication off

### Security

- **A directory restricted to its owner made its own contents unreachable** — `restrict_dir_to_owner` set a PROTECTED DACL carrying a single ACE at NO_INHERITANCE. PROTECTED keeps no inherited entries and NO_INHERITANCE hands none down, so every file created in such a directory afterwards received an empty DACL: openable by nobody, the owner included. In production this was masked, because key files under `~/.lit/keys` are each explicitly restricted after creation and so get a DACL of their own; anything written there without that follow-up would have been lost to it. Directories now grant `SUB_CONTAINERS_AND_OBJECTS_INHERIT` so their contents inherit the same owner-only access, which is what the function always claimed to do. Files keep NO_INHERITANCE, having no children. Found because four `core::refs` encrypted-ref tests failed on Windows CI — they set their key file inside their own scratch directory, so `EncryptionManager::initialize` restricted the very tree they then tried to write to
- **`--trusted-proxy` makes the audit source address true behind a reverse proxy** — Lit identifies a client by the TCP peer address, so behind the proxy these docs recommend for FIPS-validated TLS, every audit record named the proxy and the per-address rate limiter collapsed into one bucket shared by every user. Naming the proxy addresses makes `X-Forwarded-For` believable on connections from them, and the client address it reports is what the limiter buckets on and the audit log records. Without the flag the header is ignored entirely, which is the default and the safe one: it is caller-supplied, and believing it from anyone would let every client choose its own 03.03.02 source address and rate-limit bucket. The chain is walked from the right, stepping over addresses that are themselves trusted proxies and stopping at the first that is not, so a client cannot get entries of its own invention used; a malformed entry stops the walk rather than being skipped, since skipping would let one hide a hop behind junk
- **An anonymous caller could write arbitrary text into the audit log** — a failed login recorded the attempted username verbatim, and with the body cap at 1 MB and the rate limiter at 100 requests per minute, that was enough to fill the disk the audit trail depends on. It also meant a password typed into the username field — the commonest way that field is wrong — sat in a log that is retained, forwarded to a SIEM and read by administrators. Oversized credentials are now rejected before any work is done on them, and the audited subject is the attempted name only when it is shaped like an account name. The name still belongs in the record, so this narrows what is stored rather than dropping it. Successful logins were never affected: that username comes from the account store
- **A session no longer outlives the authority it was issued under** — a session carried the role it was minted with and was never re-checked against the account behind it, so an account disabled, demoted, or removed kept its open session working until that session happened to expire: up to eight hours on the defaults. Revocation has to bite now rather than eventually, so every request re-checks that account against the store. A session whose account has gone or been disabled is terminated on the spot and the request refused; a demoted account's session drops to its current role rather than the one it was minted with. The cost is a `stat` and a map lookup per request

### Changed

- **The server serves the repository it was handed, not the one its working directory happens to point at** — `route_request` resolved the repository two ways: twelve places honoured the `repo_root` passed to it, while every route delegating to `commands::*` called `find_repo_root()` on the process's working directory. Through `lit server serve` those always agreed, so nothing was visibly broken; through the `bind()` entry point they did not, and half the routes would act on each. Fourteen commands gained an `execute_at(repo_root, …)` and `execute(…)` now delegates to it, following the `serve::execute_at` pattern already in the tree. This is additive — no existing signature changed, so nothing breaks for library consumers. `config::execute` is unchanged, having never read the repository. The invariant is held by an integration test that serves a scratch repository deliberately elsewhere from the test process's working directory, so a regression fails rather than going unnoticed

### Testing

- **The hardened server is now driven over a real socket** — its security surface had unit tests for the pieces and nothing that made a request, which is a gap that matters: every control in `docs/NIST_800-171.md` is a claim about what happens to a request, and a route wired to the wrong check would have passed everything. Binding is now split from serving, so a test can bind port 0, learn the port, drive real HTTP and stop the server cleanly; `execute_serve` is three lines on top of it, and the same split is what a supervisor needs to report readiness rather than guess. 21 tests in `tests/commands/server.rs` cover the banner, forged and expired tokens, role enforcement, fail-closed routes, lockout, the account lifecycle and audit attribution. Revocation is asserted by both routes it can travel, with their distinct status codes: an API delete runs in-process and terminates the session (401 thereafter), while a CLI revocation is caught by the per-request re-check (403)

### Known open

- `disable`, `enable`, `role`, `password`, and `unlock` have no API equivalent; only create, list, and delete are exposed. The CLI covers them and now works against a running server
- A residual lost-update race remains between two processes administering the same store simultaneously. Closing it needs file locking
- The server handles one request at a time

## [1.6.0] - 2026-08-06

### Fixed

- **`lit rotate-key` could not succeed, and had never been run** — it built the manager for the new passphrase by calling `initialize`, which reads the key file; that file still held the old salt and verification hash, so rotation stopped at `Invalid passphrase` before writing anything. Each attempt also counted toward the brute-force lockout. Had it got past that, the key it derived would have used the *old* salt while the key file it then saved recorded a new one, leaving the repository unreadable by any passphrase. The new key is now derived directly and used through `EncryptionManager::from_key`, never through the file it is about to replace. The command had one test, covering the case where encryption is switched off; the path that does the work is now driven end to end by `rotate_with_passphrases`, which takes both passphrases instead of prompting
- **Rotation now covers packed objects and the encrypted ref index** — it walked `.lit/objects` and loose `.lit/refs` only. Objects inside `.lit/packs` were left encrypted under a key that no longer existed anywhere, and `refs.enc` — the single encrypted file that holds every branch and tag once refs stop being loose — was never touched, so the whole ref namespace was lost. Packs are expanded to loose objects under the new key, as `migrate-encryption` already did; run `lit gc` afterwards to pack them again
- **A file left in the clear no longer fails the rotation** — `lit init` writes `HEAD` before `encryption.toml` can ask for it to be encrypted, so an encrypted repository legitimately contains one plaintext file until something moves HEAD. Rotation passes it through and writes it back encrypted

### Changed

- **Each repository gets its own encryption key file** — `key_file` defaulted to `~/.lit/encryption.key`, and every example in the documentation named that same path, so in practice one file served every repository on the machine. A key file holds a single salt and a single verification hash, so the second repository to use it had to adopt the first one's passphrase or fail with `Invalid passphrase` for a passphrase that was perfectly correct. Leaving `key_file` unset now resolves to `~/.lit/keys/<repository>-<digest>.key`, and the path chosen is written back into `.lit/encryption.toml` so moving the repository keeps it pointing at the same key. Existing configurations name their key file explicitly and are unaffected. Key files stay outside the working tree: they carry the salt and the verification hash that make offline passphrase guessing possible, which should not travel with the data they protect
- **A missing key file is reported rather than replaced** — `initialize` created a fresh key whenever the file was absent, which is right the first time and wrong every time after: a deleted or unreachable key file produced a new one that opened nothing, and the failure surfaced as a complaint about encryption headers. A repository that already holds encrypted content now says its key file is missing and stops. A repository still holding plaintext — what `migrate-encryption` exists to fix — is unaffected
- **The reason a repository could not be unlocked reaches the user** — `new_auto` cannot return an error, so it printed the reason to stderr and the first read failed with `Encryption not initialized`, naming the symptom instead of the cause. The reason is now carried and reported

### Security

- **The agent's endpoint file is restricted before it takes its name** — `~/.lit/agent.json` was written and then restricted, leaving a window in which the token sat at a known path with whatever permissions it was created with. That token is the entire boundary between another account on the machine and a held passphrase, and an attacker watching the path does not have to be lucky to catch the window. It is now written to a temporary file, restricted, and renamed — the same shape `EncryptionKey::save` uses, and for the same reason
- **`~/.lit` and `~/.lit/keys` are restricted to their owner** — the key files inside are named after the repositories they open, so the listing is worth keeping private even though each file is already restricted
- **`lit agent stop` no longer orphans a live agent** — it removed the endpoint file whatever happened, including on a timeout. An agent that was merely busy would then still be running and still holding a passphrase, with nothing able to reach it again. The file is now removed when the agent confirms it stopped, or when nothing that can prove it is the agent is there; any other failure leaves it in place and says so
- The module documentation no longer claims the agent answers nothing without a token. `Hello` is unauthenticated by necessity — it is how a client checks the server before trusting it — and any local account can use it as an HMAC oracle under the token and learn that an agent is running. Neither leads to the token or a passphrase, but the stronger claim was not true

## [1.5.1] - 2026-08-06

### Security

- **The agent client now verifies the agent before sending it anything** — 1.5.0 sent the request, passphrase included, to whatever was listening on the port named in `~/.lit/agent.json`. A port outlives the process that held it: if the agent was killed, crashed, or was lost to a reboot that left the endpoint file behind, that port is free for anything else to bind — on Windows, including a process belonging to another user. The next `lit agent unlock` would have handed that process the passphrase, defeating the cross-user boundary the agent is for. The client now sends a nonce and requires a MAC over it under the token before sending anything else. A peer that answers wrongly, answers with something that is not a proof, or does not answer at all gets nothing
- The refusal says what actually happened and what to do — a failed handshake is not a wrong passphrase, and suggesting the user check their passphrase would send them to the one thing that is not the problem

## [1.5.0] - 2026-08-06

### Added

- **`lit agent` — a passphrase agent, so commands can stop asking twice** — the in-process cache cannot help the command line, because every `lit` command is a new process that starts with an empty one. The agent is a single long-lived process that holds the passphrase; `lit agent unlock` gives it one and later commands find it with no prompt and no environment variable. `start`, `unlock`, `lock [--all]`, `status` and `stop`. Entries expire after a configurable idle period rather than at a fixed age, so a repository in active use does not start prompting in the middle of the work it is being used for
- The agent is **off unless started**: nothing listens on a port, writes a token, or holds a secret until `lit agent start` is run
- **What it protects, stated plainly.** It listens on loopback and authenticates with a token in a file only its owner can read, which keeps out other users on the machine. It keeps out nothing running *as you* — such a process can read the token file and ask the agent for the passphrase. A Unix socket or named pipe restricted to the owner would grant exactly the same set of processes, so this is not a transport shortcoming. Against a same-user attacker the agent is no stronger than `LIT_PASSPHRASE`; it is better only in that the secret is not in an environment block, where it appears in process listings and is inherited by every child, and in that it expires

## [1.4.1] - 2026-08-06

### Security

- **The brute-force throttle now survives between commands** — the failed-attempt counter lived in a process `static`, and every `lit` command is a new process, so each one started from zero. The exponential backoff never grew past its first step and the five-attempt lockout could not be reached at all by a script that reran the binary, which is precisely the case it was written for. The count is now kept next to the key file as `<key_file>.throttle`, restricted to its owner, and read back on each attempt. This raises the cost of guessing rather than ending it: an attacker who can delete the state file is already inside the same directory as the key, and PBKDF2 at 600,000 iterations remains the defence that does not depend on that assumption. Corrupt or unreadable state is treated as a clean slate, so a damaged file cannot lock you out of your own repository

### Fixed

- **`docs/ENCRYPTION.md` no longer documents passphrase caching that cannot happen** — it showed `lit commit` followed by `lit status` answering `✓ Using cached passphrase`. The cache is process-local, and those are two processes, so the second command always prompted. `cache_timeout_secs` has effect where one process performs several operations — the GUI, the daemon, an embedder using the library — and none at all for ordinary command-line use. The page now says so, and points at `LIT_PASSPHRASE_FILE` for the case the example was reaching for

## [1.4.0] - 2026-08-06

Renumbering only — identical in content to 1.3.3, which was published as a
patch by mistake. `crypto::fips::ensure_self_tests()` is an addition to the
public API, and an addition is a MINOR bump. 1.3.3 works and is not yanked;
anything resolving `^1.3` moves here on its own.

## [1.3.3] - 2026-08-06

### Security

- **FIPS power-on self-tests now precede cryptography for every consumer, not just the CLI** — closes finding I-2. `main()` ran the known-answer tests at startup, which covered the `lit` binary and nothing else. The Tauri GUI links the library directly and has no startup path of its own, so every repository operation it performed ran with no power-on test having executed — FIPS 140-3 §4.9.1 asks that the tests precede cryptographic use, not merely that they exist. The guarantee moved onto the crypto entry point: `crypto::fips::ensure_self_tests()` runs the KATs once per process behind a `OnceLock`, and `EncryptionEngine::new` gates on it. Every AES-GCM operation in the crate goes through an engine, so no consumer can skip the tests by forgetting to ask for them. Later calls read the stored result, so the cost is one run per process

## [1.3.2] - 2026-08-06

### Security

- **Owner-only permissions on Windows, and on files that already exist** — closes finding I-1. The Windows path used the read-only attribute, which stops writes and does nothing about reads: the HMAC signing key that makes the audit log tamper-evident was readable by any local account, and anyone who could read it could forge entries. `restrict_to_owner` now builds a DACL granting only the current user's SID and applies it with `SetNamedSecurityInfoW`, marked `PROTECTED_DACL_SECURITY_INFORMATION` so the parent directory's inherited entries are dropped rather than surviving alongside it. SYSTEM and Administrators lose access too; Administrators can still take ownership, so this is not a barrier to them, but software running as SYSTEM will no longer be able to read these files
- **The restriction is applied on load, not only at creation** — restricting at creation is no help to a key already sitting on disk from an earlier version, which keeps its original permissions for the life of the installation. On the machine this was developed on, `~/.lit/audit.key` dated from October 2025 and `~/.lit/encryption.key` from March, both still carrying the directory's inherited ACL. The load paths now re-apply the restriction, so an upgrade corrects them
- **The airgap transport log is restricted too** — `~/.lit/airgap_audit.log` had no permission handling at any point and had grown to 162 KB world-readable. Every line is a filesystem path the user moved data through, which is a record of what they have and where they keep it

## [1.3.1] - 2026-08-05

### Security

- **The encryption key file is restricted to its owner** — it had no permission restriction on any platform and was written world-readable (0644), while `audit.rs` and the debug log already set 0600. It stores no key material, only the PBKDF2 salt and a verification hash, but that hash turns the 49-byte file into an offline oracle: anyone who can read it can test passphrase guesses without touching the repository. Now 0600 on Unix, applied to the temporary file before the rename so the key is never briefly readable under its real name. On Windows it is the read-only attribute, which stops writes and not reads — restricting reads there needs an explicit DACL, still open as finding I-1 in `docs/SECURITY_AUDIT.md`

### Added

- **CI runs the ignored test** — one test is ignored for runtime rather than correctness: it exercises the passphrase throttle, and each attempt that reaches verification costs a 600,000-iteration PBKDF2. Skipping it everywhere meant a real test that nothing ever ran. CI now runs `cargo test -- --ignored` on one platform, buying the coverage without paying for it three times

## [1.3.0] - 2026-08-05

### Security

- **Branch and tag names are no longer exposed on disk** — an encrypted repository keeps all refs in a single encrypted index (`.lit/refs.enc`) instead of one file per ref. A ref name is a filename, so the directory leaked every branch and tag name however well the contents were encrypted. The cost is granularity: refs become read-modify-write as a unit, so two processes updating different branches can race where separate files could not — which is why this applies only when encryption is on, leaving an unencrypted repository its directory and its concurrency
- **Refs and HEAD are now encrypted** — `write_ref` and `update_head` stored them in clear text, so every commit hash a branch or tag pointed at was readable off disk even when the objects themselves were encrypted: the whole commit graph was exposed. Both sides now go through the same cipher as the object store and index. Reads stay tolerant of un-migrated refs, so a repository part-way through conversion still works, and `migrate-encryption` converts them. A branch *name* is a filename and remains visible — encrypting contents cannot hide directory entries, and hiding names would mean one encrypted index in place of a file per ref

### Fixed

- **The GUI had not compiled for two months** — `gui/src-tauri/Cargo.toml` asked for `lit = { path = "../.." }`, but that package was renamed to `litvc` on 2026-06-01. Nothing noticed because CI built the Rust crate and nothing else

### Added

- **CI builds the GUI backend and the website** — 62 tracked files across `gui/` and `website/` had no verification at all, which is how the GUI stayed broken. The Tauri backend is checked on Windows so it needs no system libraries; the website runs `npm ci && npm run build`

## [1.2.1] - 2026-08-05

### Fixed

- **`lit --version` did not exist** — the clap derive carried no `version` attribute, so `--version`, `-V` and `version` were all rejected as unknown arguments, and a released binary could not report which release it was. Found by installing the published crate from crates.io and smoke-testing that, rather than testing the local build

## [1.2.0] - 2026-08-05

### Added

- **`lit migrate-encryption`** — encrypts a repository created before encryption was switched on. Previously this could not be done at all: the existing index and objects carry no encryption header, so setting `enabled = true` left every command failing with no way forward. The command encrypts the loose objects and the index in place, and expands any pack into encrypted loose objects for `gc` to re-pack. It is idempotent, so an interrupted run is finished by running it again rather than leaving the repository half-converted

### Fixed

- **Cross-pack delta bases depended on directory order** — a `REF_DELTA` names its base by hash, and a thin pack leaves that base outside the file, usually in a sibling pack. Packs were resolved one at a time and folded into the discovered set afterwards, so a base in another pack was only found when `read_dir` happened to return that pack first: the same repository could import or fail depending on filesystem order. All packs now resolve together, keyed by pack and offset, so a base is found wherever it lives. A thin pack whose bases are absent from the source entirely is still reported — there is nothing to rebuild from

### Documentation

- **Refs and HEAD are not encrypted** — `write_ref` and `update_head` store them in clear text, so branch and tag names and the commit hashes they point at stay visible on disk even in an encrypted repository. Object contents, commit messages and the index are encrypted; the shape of the history is not. The README now says so rather than leaving it to be discovered

## [1.1.0] - 2026-08-05

### Security

- **AES-GCM nonces could repeat across processes** — the nonce was an engine-local counter in its top 8 bytes plus 4 random bytes, documented as guaranteeing uniqueness. The counter restarted at zero for every engine, meaning every process and every store or index opened within one, so the first encryption after each start reused counter 0 and only 32 random bits separated two nonces — a birthday collision over roughly 65,000 encryptions. A repeated nonce under one AES-GCM key leaks the XOR of the plaintexts and exposes the GHASH key, permitting forgery. The nonce is now 96 random bits (NIST SP 800-38D §8.2.2). Data written under the old scheme still decrypts, since the nonce travels with the ciphertext. A regression test simulates 64 process starts and fails if the leading bytes repeat — under the old construction all 64 began with eight zero bytes

### Added

- **At-rest encryption is connected to the commands** — AES-256-GCM object encryption was implemented and unit-tested but unreachable: every command built its store with `ObjectStore::new`, which read `.lit/encryption.toml` and never supplied a passphrase, and `Index::load`/`save` did the same. Setting `enabled = true` made `add` and `commit` fail rather than encrypt. The passphrase is now taken from `LIT_PASSPHRASE`, `LIT_PASSPHRASE_FILE` or the cache — never by prompting — and `gc` packs through the same cipher, so packing an encrypted repository does not put its contents on disk in the clear

### Fixed

- **`gc` no longer makes a repository unreadable** — it packed loose objects, deleted the loose copies and reported success, but nothing could read a pack back: `ObjectStore::read` looked only at the loose path, `list()` walked only the loose shards, and no pack reader was wired in. After a `gc`, `show`, `diff` and `checkout` failed and `export-git` reported "Exported 0 objects" with an ok status. `ObjectStore` now falls back to the pack indexes for reads, existence checks and listing
- **`checkout` corrupted the index in any repository with subdirectories** — the index was rebuilt from the root tree's entries alone, keyed by entry name, so a subdirectory was recorded as though it were a file and the blobs beneath it got no entry. `status` then called `fs::read` on a directory and failed outright. The index is now filled by the same recursion that writes the files
- **`lit show HEAD` reported the object as missing** — `HEAD` had no case in the resolver, so it fell through and was treated as a literal hash. The same resolver gated its hash branch on a length of 64 while a Lit hash is 192 characters, so that arm never ran and hashes worked only by falling through unchanged
- **Enabling encryption on an existing repository now explains itself** — it surfaced as `Unsupported encryption version: 123` internally (123 being the `{` of the plaintext index) and a bare "Operation failed" to the user, since rendered messages are deliberately sanitized. Both this and a locked repository now carry suggestions saying what to do
- **`.gitignore` re-included secret file types under `docs/`** — the secrets block ended with `!docs/**`, and a negation re-includes what it matches, so `docs/anything.key` was committable. Narrowed to markdown

### Changed

- **The encryption key is derived once per process** — a command opens several stores and each one ran PBKDF2's 600,000 iterations, so one `lit status` paid the cost several times over. Successful derivations are now held in memory for the life of the process, keyed by key file and passphrase together: a second initialization drops from 9.15s to 64µs in a debug build. The cache never touches disk, and because only successful derivations are stored a wrong passphrase still meets the rate limiter
- `cargo test` runs **420 tests** (plus 2 ignored), the six added here covering the pack reader, the checkout index, `show HEAD`, the encrypted lifecycle, the migration failure and AES-GCM nonce uniqueness

## [1.0.2] - 2026-08-04

### Added

- **Git pack delta resolution** — `import-git` reconstructs `OFS_DELTA` and `REF_DELTA` pack entries instead of discarding them, so packed repositories import in full. Delta chains resolve to any depth, and resolution is order-independent
- **Annotated tag import** — `import-git` converts Git annotated tags into Lit tag objects, keeping their tagger, message and own identity; previously they were stored as opaque blobs and could not be re-exported
- **Hash-preserving Git round-trip** — a repository taken through `import-git` and back out through `export-git` now reproduces every object under its original SHA-1 — blobs, trees, commits and annotated tags alike — and the result passes `git fsck --strict`. Verified by tests that build delta-compressed and tag-carrying repositories with the Git CLI and compare object sets
- Referential-integrity tests for both directions of Git interop, walking the converted graph from every ref and asserting that each referenced object resolves
- Unit tests for the delta decoder, covering copy and insert instructions, the 64K zero-size encoding, and each malformed-input rejection

### Fixed

- **Git interop no longer writes unresolvable hashes** — `export-git` and `import-git` converted objects in filesystem order, so a tree could be written before the blobs it names. Both sides filled the gap with a fabricated hash (the first 40 characters of the Lit hash on export, a zero-padded Git hash on import), silently producing repositories whose trees and commits pointed at objects that were never stored. Both now convert the object graph in dependency order and report an incomplete graph instead of encoding one
- **`export-git` could hang while serializing a tree** — the SHA-1 padding loop in `serialize_git_tree` never terminated for a hash shorter than 20 bytes, growing the output buffer until memory was exhausted
- **Commits survive a Git round-trip unchanged** — `import-git` dropped the author's timezone offset and the message's trailing newline, so `export-git` rewrote every commit with `+0000` and no final newline, changing its hash. The timezone is now retained and the message is preserved byte for byte
- **A truncated pack no longer panics** — the entry loop computed `data.len() - 20` on a pack under 20 bytes, underflowing the subtraction
- **Encryption tests wrote to the operator's key file** — `test_rate_limiting`, `test_encryption_manager_with_cache` and `attack_brute_force_passphrase` read, wrote and finally deleted real paths under `~/.lit`. All three carried `#[ignore]`, so a plain `cargo test` was unaffected, but `cargo test -- --ignored` destroyed whatever key the machine had. Each now uses a per-test path in the temp directory
- **A security test that had never run** — `attack_brute_force_passphrase` asserted a brute-force attack takes 10+ seconds, but the throttle refuses rather than sleeps, and its guesses were dictionary words the complexity rule rejects before the throttle is ever consulted. It now exercises both gates in order and is enabled
- **CI never ran the test suite** — the workflow invoked `cargo test -- --test-threads=1 --verbose`, which hands `--verbose` to the libtest harness rather than to cargo. The harness has no such option, so it exited with `Unrecognized option: 'verbose'` before running a single test, and the step failed on every push. Corrected to `cargo test --verbose -- --test-threads=1`. This is why formatting drift and three cross-platform clippy errors had accumulated on `master` unnoticed
- **Three clippy errors that only fire off Windows** — an `unused_variables` and a `dead_code` in `airgap.rs`, both from bindings and a stub that only the Windows-gated paths use, and a `suspicious_open_options` in `errors.rs` where the debug log was opened with `create(true)` and no truncate behaviour. The log now uses `create_new(true)`, which also stops a file appearing between the existence check and the open from being truncated
- **Flaky `identity::trust` unit tests** — the module's tests shared a single on-disk scratch directory, so trust scores persisted by one test leaked into another's assertions
- **Flaky performance benchmarks** — wall-clock budgets written for an optimized build were asserted verbatim under `cargo test`, which builds unoptimized and runs the suite in parallel, so failures tracked machine load rather than any regression. The budgets are now enforced only in release builds, where they are meaningful; an unoptimized run still executes every benchmark and prints its timing. `LIT_BENCH_SCALE` widens the budgets for slow release runners

### Changed

- `Commit` and `Tag` gain an optional `timezone` field, carrying the offset of an object imported from Git. It is skipped when absent, so objects Lit created itself serialize and hash exactly as before
- `lib.rs` now exports `identity`, `federation`, `events` and `api`, which previously existed only inside the binary — so DID identity, UCAN delegation, trust scoring, federation and event subscriptions are reachable from the published crate, not just the CLI. Purely additive; no existing path changes
- **The CLI consumes the library instead of recompiling it** — `main.rs` declared the same modules `lib.rs` does, so every one was compiled a second time into the binary and its unit tests ran twice. It now imports from `lit::`, converting the four clap subcommand enums to their library counterparts at the call sites. This also retires the blanket `#![allow(dead_code)]` the duplication required, so dead code in the CLI is visible again
- `cargo test` now runs **414 tests** (plus 2 ignored), up from 382 at 1.0.0, and all 414 are distinct — the same suite previously reported 508 by running 94 unit tests in both targets. Two suites that had been disabled rather than fixed are running again

## [1.0.1] - 2026-06-02

### Added

- **Universal content-type registry expanded to ~100 built-in types** — Lit is now a one-stop VCS for modern engineering, versioning CAD, EDA, CAM, 3D modeling, simulation, and AI/ML model files alongside source code, each with domain-appropriate diff, merge, and storage strategies
- **New content domains** — `cam`, `simulation`, and `ml-model` join the existing software/cad/eda/manuscript/database/scientific/media/geospatial/legal/financial/config domains
- **CAD & 3D** — Siemens NX, Siemens Solid Edge, SolidWorks, CATIA, Autodesk Inventor, Fusion 360, PTC Creo/Pro-E, Rhino 3DM, SketchUp, FreeCAD, OpenSCAD, Blender, AutoCAD DWG/DXF, Parasolid, ACIS, JT, OBJ, FBX, glTF/GLB, COLLADA, USD/USDZ, PLY, and Alembic
- **EDA** — KiCad (PCB & schematic), Altium (schematic/PCB/project), EAGLE, OrCAD, Gerber, Excellon drill, GDSII, OASIS, IPC-2581, Touchstone, LEF/DEF, SPEF, SPICE, Verilog, and VHDL
- **CAM** — G-code, STEP-NC, APT, and Mastercam
- **Simulation / FEA / CFD** — Nastran (bulk & OP2), Abaqus (input & ODB), ANSYS (CDB & DB), LS-DYNA, OpenFOAM, COMSOL, Gmsh, VTK, CGNS, Exodus, Modelica, Simulink, and FMU
- **AI/ML models** — ONNX, SafeTensors, PyTorch, TensorFlow, Keras, GGUF, TensorRT, Core ML, TFLite, NumPy, pickle, checkpoint, joblib

## [1.0.0] - 2026-04-01

### Security

- **Security audit** — comprehensive multi-framework audit (CVE, MITRE ATT&CK, NIST FIPS 140-3, CMMC 2.0 Level 2) with 9 findings, all remediated
- Gate test-passphrase bypass with `#[cfg(test)]` — compiled out of release builds
- Sanitize error messages in daemon, MCP, and HTTP error handlers (`user_message()` vs `internal_message()`)
- Add 1 MB line length limit to `lit://` daemon and stdio readers to prevent memory exhaustion
- Document lease TOCTOU race condition and Windows DACL limitation with security advisories

### Added

- **50 CLI commands** — full Git-equivalent workflow plus agent-native extensions (init, add, commit, status, log, diff, show, branch, checkout, merge, resolve, tag, stash, reset, revert, cherry-pick, rebase, blame, bisect, reflog, remote, push, pull, clone, fetch, batch, serve, mcp-serve, tx, snapshot, search, watch, ontology, schema, lfs, verify, gc, import-git, export-git, rotate-key, config, sandbox, swarm, did, ucan, trust, issue, pr, subscribe, delegate, peer)
- **30 MCP tools** — LLM agents interact via Model Context Protocol tool calls
- **4 transport protocols** — HTTPS, SSH, `lit://` (custom TCP), stdio pipe
- **Structured JSON output** — all commands emit machine-readable JSON by default
- **Post-quantum signatures** — ML-DSA-87 (NIST FIPS 204, Security Level 5)
- **FIPS 140-3 compliance** — AES-256-GCM, PBKDF2-HMAC-SHA512 (600K iterations), automatic Known Answer Tests at startup
- **Sandboxed execution** — process isolation with filesystem, environment, and network fences; symlink protection
- **Swarm coordination** — multi-agent registration, file leasing, and conflict-free concurrent access
- **Airgap mode** — complete network isolation for classified environments (USB, file shares only)
- **Atomic transactions** — begin/commit/rollback for multi-operation sequences
- **Large File Storage** — LFS tracking and migration for binary assets
- **Git interop** — bidirectional import/export with existing Git repositories
- **Command ontology** — machine-readable type graph for agent discovery and SDK generation
- **JSON Schema** — auto-generated draft 2020-12 schemas for all command inputs/outputs
- **Per-IP rate limiting** — sliding window throttle (100 req/60s) on all server endpoints
- **Tamper-evident audit logs** — HMAC-SHA256 signed, append-only operation logs
- **3-way merge** with structured conflict objects and programmatic resolution
- **REST API server** with bearer token authentication
- **MCP server** with stdio and HTTP transports
- **`lit://` TCP daemon** for LAN deployments
- **382 tests** — unit, command, integration, performance, adversarial, concurrency, and network suites
- **CI/CD** — GitHub Actions for testing (Linux/macOS/Windows), nightly security, and release builds (5 targets)
- **Cross-platform** — Linux (x86_64, aarch64), macOS (x86_64, aarch64), Windows (x86_64)
- **Documentation website** — Next.js 14 static site with 18 documentation pages, dark mode
- **Install scripts** — `install.sh` (Linux/macOS) and `install.ps1` (Windows)

[1.0.2]: https://github.com/nervosys/Lit/releases/tag/v1.0.2
[1.0.1]: https://github.com/nervosys/Lit/releases/tag/v1.0.1
[1.0.0]: https://github.com/nervosys/Lit/releases/tag/v1.0.0
