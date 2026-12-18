# Handoff

State of the repository as of **2026-08-06**, after a run of security work that
took it from 1.0.2 to 1.5.1, and a follow-up pass on the three items in §6.
Written for whoever picks this up next, including a future me who has forgotten
all of it.

§0 was added **2026-09-17** and is about work that came after all of that.
§-1 was added **2026-10-12** and is later still — it is first because it
records the PBKDF2 regression resolved on 2026-12-16.
§-2 was added **2026-10-30** for the rename to IronVCS. It is before §-1
because the compatibility contract in it is the thing another project is most
likely to need.
§-3 (**2026-11-03**) and §-4 through §-6 (all **2026-11-04**) came out of a
pass over the places this tool states something it has not checked. Each
describes a *shape* rather than a single bug, and gives the grep that
enumerates it, so they are first: they are the four patterns most likely to
still be present somewhere nobody has looked. §-5 and §-6 are a pair worth
reading together -- both are about which way a check that cannot be performed
should fail.

---

## -6. The config file nobody could test, and the shape nobody checked (2026-11-04, 3.0.0)

`NetworkConfig` in `src/network/validator.rs` held four top-level fields.
`.litconfig.example`, shipped at the repository root, put those same fields
under `[network]` and `[security]`. The two had disagreed for as long as both
existed, so the sample network policy could not be deserialized by the struct
that reads it -- and `install.sh`, `install.ps1`, `docs/QUICKSTART.md`,
`docs/DEPLOYMENT.md`, `docs/PROJECT_SUMMARY.md` and `docs/EXAMPLES.md` all
told the operator, or simply arranged, for exactly that file to be copied into
place.

### Why nothing caught it

```
grep -rn "dirs::home_dir" src/
```

`config_path` builds its path from `dirs::home_dir()`. On Windows that
resolves the Profile known folder and **ignores `HOME` and `USERPROFILE`**, so
a test cannot redirect it. Anything reachable only through `load()` is
therefore untestable without writing into the real user's home directory, and
no test did. An untestable loader and a sample file drifted apart with nothing
in between them.

I confirmed the redirection the expensive way. Trying to settle the question
by driving the binary, I pointed both variables at a temporary directory and
put deliberately malformed TOML at `<temp>/.ironvcsconfig`. The command
returned rc=0 and the default value: the file was never read. **The malformed
control is the only reason I knew the probe was worthless.** A probe that had
only tried the valid file would have come back looking like a clean pass, and
I would have banked a conclusion drawn from a file nothing opened.

### The shape

A config loader whose path is not injectable has no tests by construction, and
the file it loads is then free to drift from the struct it loads into. Look for
the pair: a `load()` that both resolves a location and parses, with no
`load_from`/`parse` seam, and a sample or documented file somewhere else in the
tree. The fix is the seam, and it has to come first -- changing the format
without it means shipping the next mismatch just as blind.

### The trap in fixing it, which is worse than the bug

Sectioning the struct the obvious way makes the bug silent instead of loud:

```rust
#[serde(default)] pub network: NetworkSection,
#[serde(default)] pub security: SecuritySection,
```

A file in the old flat layout then parses *successfully*. Its top-level keys
are unknown to the sectioned struct, serde discards unknown keys by default,
both sections are missing, and `default` supplies them. An operator who had
narrowed `allowed_networks` or listed only specific internal hosts would be
running the permissive three-RFC1918-range default, with the file on disk
still saying what they intended and nothing reported.

The flat layout is the *only* shape that can be working in service today,
because a sectioned file never parsed -- so that is not an edge case, it is
every existing deployment. `#[serde(deny_unknown_fields)]` is what keeps it
loud. It is load-bearing, not tidiness, and the doc comment on the struct says
so, because the obvious tidying-up removes it.

The general point, and it is the same one as §-5: when a security control
cannot be evaluated, the question is which way the unevaluated case fails.
Here the choice was between a refusal an operator can act on and a silent
widening of their allowlist. Prefer the refusal, and make it name what to
change.

### The compatibility fallback was being fed by the installer

`config_path` prefers `.ironvcsconfig` and falls back to `.litconfig` only
when one already exists. Both installers wrote `~/.litconfig`
unconditionally. So every installed machine created the legacy name and then
read it forever: the new-name-first precedence was unreachable for anyone who
ran the installer, and the rename had quietly not happened for them.

Worth generalising. A "new name first, legacy if present" fallback is only a
migration if nothing keeps creating the legacy name. Check the writers, not
just the reader -- an installer, a template, a doc example or a test fixture
that writes the old name pins the whole system to it. The greps:

```
grep -rn "litconfig\|\.lit/" install.sh install.ps1
grep -rn "LEGACY\|CONFIG_FILES\[1\]\|USER_CONFIG_FILES\[1\]" src/
```

And the reverse hazard, once the installer is fixed: writing the new name
beside an existing legacy file silently takes precedence over it. The
installer now refuses to write anything in that case and says why.

### The second instance, found by applying the rule

`.litattributes` turned out to be the same shape and worse: not an installer
writing the legacy name, but the tool itself. `lfs track` both read and wrote
a hard-coded `".litattributes"`, with no new-name support on either side and
no constant in `layout.rs`, so a repository created by IronVCS acquired a
committed file under the old brand.

The lesson for the next rename in this tree: **separate the renamed files the
tool only READS from the ones it WRITES.** For a read-only file, "new name
first, legacy if present" is the whole fix. For a file the tool creates, that
precedence is only half of it, and the obvious other half is wrong -- writing
the new name in a repository holding the old one leaves two files where the
loader reads one, and the user's file stops taking effect without being
touched. The writer has to write back to the name that is already there.

To enumerate which is which:

```
grep -rn "fs::write\|File::create\|create_dir_all" src/ | grep -i "attribut\|ignore\|config"
```

Anything that both appears in a `*_FILES` constant and shows up in that grep
needs the write-back rule, not just the fallback.


## -5. A security control that ran backwards on the one path it was needed on (2026-11-04, 3.0.0)

`EncryptionKey::load` handles a key file of 17 bytes -- a 16-byte salt and a
version byte, the layout before passphrase verification hashes existed -- by
deriving a key and returning it. There is nothing in such a file to compare a
derived key against, so that branch cannot tell a correct passphrase from an
incorrect one. It nonetheless ended with:

```rust
// Clear failed attempts on successful load
clear_failed_attempts(&key_file_str);
```

`clear_failed_attempts` is `fs::remove_file(throttle_state_path(..))`, and
`throttle_state_path` is `format!("{}.throttle", key_file)` -- the file
`check_rate_limit` reads to decide whether to apply the five-attempt lockout
and the `2^min(count,5)`-second backoff. Every attempt against a legacy key
file reached that line, because derivation succeeds for any passphrase that
clears the strength filter. So the throttle was not missing on that path, it
was **inverted**: the record an attacker was accumulating got deleted by the
attacker's own next guess, and the two defences that read it never saw a count
above zero.

### The shape

A guard whose state lives somewhere a *reset* also reaches, where the reset is
placed on a path that cannot establish the thing it is rewarding. The comment
is the tell. "On successful load" was written by someone thinking about the
verifying branch twenty lines down; in this branch there is no success to
speak of, only a return. Nothing was false in isolation -- the throttle worked,
the derivation worked, the reset worked -- and the defect lives entirely in
which path the reset was on.

What makes it survive review is that it reads as a courtesy. A line that
clears a penalty looks like the considerate thing to do, so the question "what
did we just confirm that justifies clearing it?" never gets asked.

### The grep that enumerates it

```
grep -rn "clear_failed_attempts\|remove_file(throttle" src/
grep -rn "on success" src/ | grep -i "clear\|reset\|remove"
```

More generally: for any function whose name contains `clear`, `reset` or
`forget`, list its call sites and ask of each what was verified before it. The
three call sites here were the legacy branch (wrong), the branch after
`ic_core::ct::verify` succeeds (right), and a unit test. One in two.

### Why the fix is not a refusal

The obvious repair is to reject a 17-byte key file outright: a file that
cannot authenticate must not authenticate. Do not do this without reading the
unlock path first. `EncryptionManager::initialize` is how every command
reaches an encrypted repository and it calls `load` for any key file that
exists; `rotate-key` -- the only command that rewrites the file in the current
49-byte format -- goes through `initialize` with the **old** passphrase before
it can write the new one; and `refuse_to_replace_a_lost_key` stops a fresh key
being written over existing data. A length refusal therefore breaks every
command on such a repository *including the only one that could upgrade it*,
with no recovery inside the tool, while today those repositories work
correctly for whoever has the right passphrase. The throttle reset was the
part that was both exploitable and fixable; it is gone, and the load now logs
that a wrong passphrase cannot be detected there and names `rotate-key`.

The general point for the next person: a check that cannot be performed is not
the same as a check that fails, and the second is not always the safe default.
Ask what the refusal locks out before writing it.

## -4. A checksum written for eight months and never once compared (2026-11-04, 3.0.0)

`grep -rn "crc32\|Crc32" src/` returns ten hits. All ten are in
`src/storage/pack.rs`. The tenth is line 243:

```rust
let _crc32 = cursor
    .read_u32::<BigEndian>()
    .map_err(|e| format!("Read error: {}", e))?;
```

That underscore is the whole finding. `write_pack` computed a CRC32 over every
object's stored bytes, `write_pack_index` wrote each one into the `.idx`, and
`load_pack_index` -- the only reader of that field in the crate -- parsed it
and dropped it. No code anywhere compared a CRC to anything. Meanwhile
`ontology/mod.rs` advertised "CRC32 integrity" twice, once for the pack format
and once as a feature of `gc`, to the agents that read the ontology to decide
what this tool can do.

**This is the most expensive shape in the codebase and it is not a swallowed
error (§-3).** It is a value that is computed, persisted, and never read. A
swallowed error at least has a failure path you can grep for; an unread field
has no failure path at all, because nothing ever asks it a question. The
greppable form of this one is a bound name that starts with an underscore in a
parser:

```bash
grep -rn "let _[a-z_]* = cursor" src/
grep -rn "let _[a-z_]* = .*read_u" src/
```

### Why it mattered rather than being merely untidy

`gc`'s order of operations was: write the pack, write the index, stat both for
sizes, then delete every loose object. `write_pack` is `fs::write` followed by
`Ok(index_entries)` -- so between writing the only new copy and destroying the
only old copy, nothing read the new file back. A short write, a full disk, or a
bad sector was sufficient to lose objects, and the one instrument that would
have caught it was being computed and discarded in the same module.

Then `verify` could not see the result either, for a reason that is pure
directory layout: `verify_objects` walks `metadata_dir/objects`, and packs live
in `metadata_dir/packs`, a sibling. `gc` deletes the loose objects and the empty
shard directories but leaves `objects/` itself, so a fully packed repository
arrived at verify with an empty directory to walk, counted zero, reported
"All 0 loose objects verified", and was pronounced "Repository is valid" having
opened nothing. The two defects composed: `gc` destroyed the originals without
reading the copy, and `verify` then certified the result without looking at it.

### Why the check is a CRC and not a round trip

The checksum covers `stored` -- compressed **and then encrypted**, exactly the
bytes on disk (`pack.rs:98-104`). That makes it checkable with no passphrase,
no decompression, and without the encryption lock `gc` already holds while
packing. Both callers need that property for different reasons:

- `gc` is inside the lock scope at the point of the check.
- `verify` must work for a caller who does not hold the repository's key. A
  decrypt-and-compare would have made `verify` fail on an encrypted repository
  for want of a passphrase -- turning a diagnostic into a gate, and failing for
  a reason that has nothing to do with whether the repository is intact.

So the message says "stored bytes match their recorded checksums" and not
"integrity verified". It establishes that the bytes on disk are the bytes that
were written. It does **not** establish that a pack holds the objects the
repository needs, and nothing in this commit claims otherwise.

### The reason it survived: there was no door

There is no pack fixture anywhere in this repository. `find tests src -iname
"*.pack" -o -iname "*.idx"` returns nothing, the only call site of `write_pack`
in the whole crate is `gc.rs:67`, and no test calls `write_pack` or
`write_pack_index` directly. **Every lit pack in the suite is a by-product of
running `gc`** -- which means no test could produce a pack that was wrong,
because the only available pack generator was the thing under test. Three gc
tests existed and all three asserted on counts and readability, which a
correctly-written pack satisfies trivially.

This commit adds the first direct pack manipulation in the suite
(`tests/commands/gc.rs`, helpers `sole_pack` and `flip_last_byte`).

### One guarantee is not covered by a test, deliberately

That a *failed* read-back deletes nothing cannot be driven through
`gc::execute` from outside: the window between writing the pack and deleting
the loose objects is internal, and a test has no way to corrupt the pack inside
it. That is the argument for making the check a shared function rather than an
inline block -- `verify_pack_crcs` is tested directly against an intact pack
and a byte-flipped one, and `gc` returning `Err` before its deletion loop is a
two-line consequence. The test file says this in as many words. Asserting a
promise the suite cannot keep would be a smaller lie than the one being fixed,
but it would be the same kind.

### Also in this commit

- The check named `object_hashes` now hashes. A successful `store.read` means
  the bytes decrypted, decompressed and parsed -- not that they are the object
  the name claims. The name an object is stored under *is* its hash, and the
  object is already in hand, so `object.hash()` (the same function
  `ObjectStore::write` names objects by) makes the existing name true. It
  catches a *valid* object filed under another object's name, which reads back
  without complaint.
- Five "full integrity check" descriptions scoped to what verify does, across
  the ontology capability and command entries, the `verify-and-fix` workflow
  step, `--help`, and the MCP tool description. Two `errors.rs` hints too
  (`:1630`, `:1928`). **`errors.rs:1007` was left alone** -- it already
  enumerates "objects, refs, DAG and index" and claims no completeness.
- `bytes_saved` is not a disk saving and never was: nothing deletes earlier
  packs, and `store.list()` returns packed objects as well as loose ones, so
  every `gc` re-packs the entire repository and leaves the previous pack. It
  now reports loose bytes replaced by pack bytes.

### Resolved on 2026-12-17: incremental packing, pack retirement, and collision-free pack naming

Previously `objects_packed` counted the whole repository on every run, old packs
were never removed, and pack filenames used 1-second resolution
(`pack-%Y%m%d%H%M%S`), overwriting earlier packs when two runs happened within
the same second.

Now resolved and pinned by five regression tests in `tests/commands/gc.rs`:

- `ObjectStore::list_loose()` enumerates loose objects separately from packed
  objects, so `gc` packs incrementally (skipping already-packed objects unless
  their containing pack fails CRC verification, and returning cleanly with 0
  packs created when no loose objects exist).
- `unique_pack_paths` uses millisecond UTC timestamps plus a 32-bit random
  suffix (with on-disk collision probing), eliminating sub-second overwrites.
- `gc --repack` (`gc::execute_with_options(true)`) and automatic consolidation
  at `PACK_CONSOLIDATION_THRESHOLD` (4 packs) consolidate all existing packs
  into one freshly CRC-verified pack and retire superseded packs (removing
  `.idx` before `.pack`) only after verification succeeds; if any existing pack
  is corrupt/unreadable, consolidation aborts and leaves every existing pack
  untouched.

---

## -3. The swallowed read, and why it is a shape rather than a bug (2026-11-03, 3.0.0)

Walks over the object graph in this codebase come in two kinds. Some read a
commit with `match`/`?` and propagate a failure. The rest decline the error
channel, in one of exactly two idioms -- `if let Ok(Object::Commit(c)) =
store.read(..)` with no `else`, or `match store.read(..) { Ok(Object::Commit(c))
=> .., _ => break }` -- and **so far every one of those has turned out to carry
a defect, while none of the propagating ones has.** The defect is not near the
swallow, it is the swallow: a traversal that cannot report an unreadable node
cannot distinguish "I finished" from "I stopped", and each of these functions
returns a value whose meaning depends entirely on that distinction.

The two idioms are greppable, which is the useful part -- this is a shape you
can enumerate rather than a bug you have to find:

```bash
grep -rn "if let Ok(Object::Commit" src/
grep -rn -B3 "_ => break" src/commands/
```

### What it cost in `merge`

`find_merge_base` returns `Option<ObjectHash>`. Both of its BFS frontiers read
parents through `if let Ok(Object::Commit(commit)) = store.read(hash)`. An
unreadable commit therefore looked exactly like a root commit: no parents, walk
over. The frontier drained, the function returned `Ok(None)`, and `merge` and
`converge` both wrote `None => None` and merged **with no base at all**.

That last step is the one worth stating plainly, because it is not a degraded
merge. With no base, `merge_trees` reaches `merge_file_entry`'s
`(None, None, Some(_))` arm for a file one side deleted -- which is
indistinguishable, without a base, from a file the other side added -- marks it
`Added`, and `merge_trees` pushes it into the merged tree. The result is
`merged: true, has_conflicts: false`. **Every deletion on either side is
reverted, and the command reports a clean merge.** `converge` does it on an
agent's behalf with no human in the loop.

Three lines below the swallow, the same function already returns `Err` for
exceeding a 10,000-deep search -- a condition strictly less serious than a
corrupt object graph. The error channel was there and in use.

### What it cost in `verify`

Same read, worse irony. `verify_dag` concluded only from `missing_parents`, and
that list can only be populated by a commit that *was* read, because an
unreadable commit names no parents. A corrupt commit therefore produced an
empty findings list and the sentence `DAG is connected (2 commits reachable)` --
driven, not inferred, against the unfixed binary in a two-commit repository
whose first commit had been overwritten. An integrity checker reporting
connectivity from a walk that stopped.

### Three things this cost me, recorded because the reasoning was the expensive part

**1. Tracing the arm I expected instead of the arms that exist.** I first
ranked this tier 2, having traced `merge_file_entry`'s
`(None, Some(o), Some(t))` arm to `handle_content_conflict` and concluded
"add/add conflict on every differing file: loud and wrong, not quiet and
wrong." The disconfirming arms -- `(None, Some(_), None)` and
`(None, None, Some(_))`, both returning `Added` with no conflicts -- were two
lines above the one I read, in my own grep output. A match on three `Option`s
has eight arms and the dangerous ones are where something is *absent*. An
unanchored review caught it; a review handed my conclusion would have returned
it confirmed.

**2. The obvious reproduction does not reproduce.** The intersection check in
`find_merge_base` compares **hashes before reading**, so corrupting the merge
base itself returns it anyway -- both frontiers enqueue that hash, side B finds
it in side A's visited set -- and `get_commit_tree` then fails loudly on it.
That path was always correct. The hole has to be on *one* branch's path with
the real base behind it, so that side's walk dies before reaching it:

```
c0  {a.txt, gone.txt}          <- the true merge base
 | | c1  c3  (feature: adds f.txt)  <- c1 is corrupted
 |
c2  (main, HEAD: deletes gone.txt)
```

Had I written the obvious fixture, it would have passed, and the honest
conclusion from a passing test would have been that the bug was not real.
**Trace the control flow to the specific state before building the fixture
meant to produce it.** The detail that inverted the whole test design was four
lines long.

**3. A test that looks in the wrong place is worse than no test.** My first
`converge` test asserted `gone.txt` was absent from disk -- the shape `merge`'s
own test uses, because `merge` restores the worktree. It went **green against
the bug**, because `converge` writes the merge commit and never touches the
worktree. The resurrected file was in HEAD's tree the whole time: real damage,
invisible to the assertion, surfacing at the next checkout. The assertion now
reads the committed tree. This was caught only by running the test against the
unfixed code first, which is the entire argument for doing that every time:
a check is only evidence once something in the same harness has been made to
fail.

### A suggestion arm that promised a refusal nobody had implemented

`errors.rs` has carried advice for "share no common commit" since before this
commit, ending: "`merge` is also refused between unrelated histories; there is
no `--allow-unrelated` equivalent." It was written when only `rebase` refused.
`merge` and `converge` merged happily. The arm is now neutral about which
command the caller ran, and the claim is true.

This is the second time this release a documented guarantee turned out to be
documentation only. **A suggestion arm that makes a checkable claim about what
a command accepts or refuses is an untested assertion** living in a string
literal, and it should have a test pinning it -- which both of these now do.

### What is left of the shape

Fixed originally: `find_merge_base` (both frontiers), `is_ancestor`,
`walk_commit_dag`, and `converge --dry-run`'s `.unwrap_or(false)`.

Resolved on 2026-12-17 (zero code hits remain for either grep across `src/`):

| Site | Resolution | Regression tests |
| --- | --- | --- |
| `bisect.rs` (`collect_commits_between` & `bisect_mark`) | Refuses with `REPO_CORRUPT` on any unreadable/non-commit object (including marked commits and intermediate ancestors), detects cycles, and refuses with `INVALID_INPUT` when `good` is not an ancestor of `bad`. | `tests/commands/bisect.rs` |
| `blame.rs` (3 sites: head walk, parent read, redundant root re-read) | Adds `truncated: Option<String>` to `BlameResponse` (with `--human` warning), stops on unreadable/non-commit objects and cycles, and reuses the already-read root `commit`. Note that the swallowed parent read turned out worse than unattributed lines: treating an unreadable parent as `None` misattributed the file's lines to the child commit; stopping before attributing prevents that. | `tests/commands/blame.rs` |
| `search.rs` (message & metadata walks + both `read_head` paths) | Adds `truncated: Option<String>` to `SearchResponse` (matching `LogResponse`) on unreadable/non-commit objects and cycles, and propagates non-absent `read_head` failures instead of returning `total: 0`. | `tests/commands/search.rs` |

Also open and worth saying out loud: **`converge` had no tests at all** before
this commit, and it is the only merge path in the tool with no human looking at
the result. It now has two.

---

## -2. The rename to IronVCS, and the compatibility contract (2026-10-30, 3.0.0)

This section exists mostly to write down one thing that is otherwise only in a
commit message and in the heads of two sessions that have since ended: **what
3.0.0 promises to keep reading.** An integration was being built against the
old names while this landed, and the useful half of that conversation was the
contract, not the rename.

### What keeps working, and why each one had to

Every item below is a name that something *other than this repository* holds.
That is the whole reason none of them is a flag day.

| Old | New | Kept because |
| --- | --- | --- |
| `lit` command | `ironvcs` | Both installed, same source. Scripts, CI jobs and `execvp` from other programs name the binary. |
| `.lit/` | `.ironvcs/` | It is on disk, in repositories this project does not own. |
| `lit://` | `ironvcs://` | Remote URLs live in other people's config, CI jobs and wiki pages. |
| `did:lit:` | `did:ironvcs:` | A DID is a name for a key, written into commits, tags, UCANs and delegations, and signed over by peers. |
| `LIT_*` | `IRONVCS_*` | Variables are set by scripts and CI, often far from here. |
| `lit_*` MCP tools, `lit://` resources | `ironvcs_*`, `ironvcs://` | Cached tool lists and prompts written months ago. |
| `.litignore`, `~/.litconfig.toml` | `.ironvcsignore`, `~/.ironvcsconfig.toml` | Checked into repositories. |
| `https://lit-vcs.dev/ontology/v1#` | `https://ironvcs.nervosys.ai/ontology/v1#` | An IRI is what other people's triples point at. Old prefix still bound, `owl:sameAs` published. |

Two of these are subtler than "accept both":

- **`did:lit:X` and `did:ironvcs:X` compare equal.** Use `same_did`, never
  `==`. They name one key. String comparison would have revoked every
  delegation granted to a `did:lit:` holder and reset every trust score
  recorded against one, silently, and the symptom would have been "my
  permissions stopped working" with nothing in any log.
- **A repository holding both `.lit` and `.ironvcs` is an error, not a
  choice.** `layout::require` refuses; `migrate-layout` refuses and says to
  compare `refs/heads` and `HEAD`. Picking one would ignore the other's refs
  while appearing to work, which is the worst outcome available.

### The one thing that is not backward compatible

**A 3.0.0 repository is unreadable by a 2.x binary.** 2.x joins `".lit"`
literally and reports "not a repository". For a tool that must hand a
repository to an older consumer:

```
ironvcs init --compat-layout <dir>     # creates .lit
IRONVCS_LAYOUT=lit ironvcs clone ...   # honoured by clone, which runs init
```

`migrate-layout` goes the other way, when you no longer need it.

Also not compatible, and with no alias at all: **Prometheus metric names**.
`lit_objects_total` and four others are `ironvcs_*` now. Metrics have no
dispatch point, so aliasing would mean emitting every series twice forever.
Dashboards need updating.

### Four bugs this found, and the one it caused

The rename itself was mechanical. What it cost was finding these, three of
which are instances of the pattern this document keeps recording.

- **`status` reported a clean repository as dirty, always.** `staged` was every
  index entry with no comparison against HEAD, and `commit` does not clear the
  index — so no sequence of commands produced `clean: true` in a repository
  with content in it. This is the sixth instance, and the first where the
  measurement itself was wrong rather than missing: `clean` was a field every
  consumer could read, and it was never right. An external integration had
  already worked around it by not reading `clean`, and had diagnosed it as a
  checkout bug; checkout was not the cause.
- **`status` reported zero untracked files for any repository in a
  dot-prefixed directory.** `walkdir`'s `filter_entry` is applied to the walk
  root as well as its contents, and the predicate rejected anything starting
  with `.`. The seventh instance, and the most instructive one here: **no test
  caught it because `tempfile` names its directories `.tmpXXXXXX`**, so every
  status test in the suite walked nothing — and the assertions, which only
  checked that the call returned `Ok`, passed. The test harness was
  constructing the exact condition that hid the bug. If you add a test that
  depends on a filesystem walk, check that the walk is actually visiting
  something.
- **`add` skipped only the current metadata directory**, so `add .lit/x` in an
  `.ironvcs` repository staged the legacy directory's objects and refs as
  content. `layout::is_metadata_dir_name` exists so this class of check has one
  answer; `add` was not using it.
- **Cloning needed an admin account.** `required_role` had no
  `/api/v1/transport/` arm, so all four routes fell to the fail-closed
  `_ => Admin`. The table's doc comment predicted exactly this ("adding a route
  without considering its authorization makes it unreachable rather than
  public") and that is what happened — the fail-closed default worked, and the
  consequence was that every automated cloner held an admin credential for
  every server it touched. Now Reader for reads, which grants nothing new since
  a Reader already reads objects through `/log` and `/show/`. **Verified
  end-to-end (2026-12-17)** by `a_reader_can_clone_over_http_and_is_refused_on_push`
  in `tests/commands/server.rs` against a live `TestServer`.

And the one I caused, which is the reason `migrate-layout` is shaped the way it
is:

- **`migrate-layout` used to search upwards** for a repository root, like every
  other command. A test meaning to assert "a non-repository is refused" called
  it from a temporary directory; the walk reached `C:\Users\<user>`, which had
  a `.lit`, and renamed it. Nothing was lost — a rename loses nothing, and the
  directory was intact under the new name — but a destructive command acting a
  long way from where it was invoked is a property to remove, not to document.
  It now acts only on the directory it is given or the working directory, and
  refuses with the nearest repository above named rather than acting on it.
  Pinned by `no_action_at_a_distance_tests`.

### The ninth instance, and a correction to the eighth

The pattern this document keeps recording -- a measurement that is wrong rather
than missing -- turned up again in the error contract, and this time it had
been wrong for long enough that the codes themselves had rotted:

- `REPO_NOT_FOUND` was selected by guards matching `"No .lit directory"` and
  `"find_repo_root"`. Neither string has appeared in a message for a long time,
  so the most common error in the tool reported `GENERAL_ERROR`. `AUTH_FAILED`
  was never produced at all. The ontology advertised eighteen codes, four of
  which were not even `ErrorCode` variants.
- `user_message()` and `error_code()` each carried a copy of the same guards,
  and both copies had rotted the same way. The message is now derived from the
  code. **When two functions decide the same thing from the same input, expect
  them to disagree eventually; derive one from the other.**
- The taxonomy is now generated from `ErrorCode::PRODUCED` and pinned by
  `ontology_categories_match_the_produced_codes`. A hand-maintained list beside
  the thing it describes is the shape that failed here, twice.

**A correction to what the eighth instance said.** The previous entry, and the
3.0.0 changelog, claimed a conflicted merge was among the states whose message
no caller could read. That was wrong. A conflicted merge is
`Ok(MergeResponse)` with `has_conflicts: true` and the message in a successful
response, so it was always visible; I added a `suggestions()` arm for it that
could never fire, and an `error_code()` guard likewise. Both are removed. The
real count was five, not six. I had reasoned about the merge path from the
message text without checking whether it was returned as an error -- the same
mistake as taking a length from a comment, one layer up.

### The tenth instance, and it is a different shape from the other nine

Every instance before this one was a *measurement* that was wrong: a length
taken from a comment, a code selected by a rotted guard, a list maintained
beside the thing it described. This one is a *guarantee* that was wrong, which
is worse, because a caller does not merely report it -- it acts on it.

`tx rollback` returned `{"status":"ok","message":"Transaction rolled back"}`
having restored nothing. Verified against the real binary: `tx begin`, edit a
file, `commit`, `tx rollback` -- and the commit and the edit both survive while
the response says they were undone.

The code reads as though it works. `execute_rollback` replays the write-ahead
log in reverse, handles `write`, `create` and `delete`, and collects per-entry
errors. The replay is correct. It is simply never given anything to replay:

```
$ grep -rn "record_wal" src/ tests/
src/commands/transaction.rs:159:pub fn record_wal(
```

One hit: the definition. No caller, in the tool or in its tests. The same is
true of `undo::record_operation`. Two advertised safety features, both
implemented at the consuming end only, both reporting success.

**What makes this shape hard to catch.** A dead guard is invisible but inert --
the error still surfaces, just generically. A dead *producer* is invisible and
the consumer's success path looks identical to real success: zero entries
restored cleanly is indistinguishable, from inside, from a hundred restored
cleanly. A unit test of `execute_rollback` with a hand-built `TransactionState`
would pass and prove nothing about whether anything fills that state. The only
thing that catches it is driving the command end to end and then looking at the
repository rather than at the exit code -- which is how it was found.

**The rule.** For any feature with a recording half and a replaying half, the
test that matters asserts on the recording: that an ordinary operation leaves an
entry. Testing the replay tests the half that was never broken.

**What was done, and what deliberately was not.** No write-ahead log was
implemented. Doing it properly means deciding what a transaction covers and
recording before-images on every write path, including ones added later, and
guessing at that in a session that found the bug by accident is how the next
false guarantee gets written. What was fixed is the claim: `begin` states that
rollback cannot restore anything, `rollback` states that nothing was recorded
and the tree is unchanged, `TransactionResponse` carries `restored:
Option<usize>` so a caller branches on a count rather than on prose, and the
ontology capability and the `tx rollback` command entry no longer advertise
crash recovery or "Restores pre-transaction state".

Note that one of the false sentences -- "the write-ahead log makes a rollback
safe", in the suggestion text for an already-open transaction -- was written
*in this session*, two sections above this one, while fixing the invisible
messages. I read the WAL type, the state struct and the replay loop, and
concluded the feature existed. Reading the consumer is not evidence that the
producer runs.

**The decision this leaves.** Either implement the recording or withdraw `tx`
and `undo`. Withdrawing them is honest and loses nothing that works today. The
state that must not persist is the current one made permanent: commands that
exist, succeed, and do nothing.

### The eleventh instance: the documentation was right and the code was wrong

Every other instance in this document is the code being right and the
description being stale. This one is the reverse, and it went unnoticed for
longer because of it.

`rebase` and `resolve` both declared their continue flag as:

```rust
#[arg(long, name = "continue")]
cont: bool,
```

`name` sets clap's internal argument id. The flag is still derived from the
field, so the binary accepted `rebase --cont` and `resolve --finish`. The help
text, the doc comments, the ontology, the suggestions and the changelog all
said `--continue`. Every human-readable description of this tool agreed with
every other one, and none of them agreed with the binary.

It was found by running the command. `resolve --continue` answered `error:
unexpected argument '--continue' found` -- which, to an agent, reads as though
the feature does not exist rather than as though it is spelled differently.
The spelling that did work appeared in no document.

**Why this shape is worth a name.** The attribute compiles, reads as though it
names the flag, and produces a different flag. There is no warning, no stale
comment to notice, and no test that disagrees -- the only artifact that knew
the truth was the binary's own `--help`, and nobody diffs `--help` against the
docs. Both flags now take `--continue` (with `--cont` and `--finish` aliased,
since those are what the binary has accepted until now) and
`flag_name_tests::continue_is_spelled_continue` parses the documented spelling
so the next person to touch the attribute finds out immediately.

**The rule, and it is the same rule as the tenth instance.** Drive the command.
Reading the declaration tells you what the author meant; running it tells you
what the user gets. Four of the defects found in this release -- the invisible
messages, the `command` field full of error codes, the rollback that rolled
nothing back, and this -- were all invisible from the source and obvious from
one invocation.

### `undo` was implemented, and the first version of it had the same bug class

`undo` was the other half of the tenth instance: `record_operation` had no
caller, so the log was empty in every repository. Unlike the write-ahead log,
this one was cheap to make real -- an entry is a branch name and two commit
hashes, and undoing is a ref write -- so it was implemented rather than
withdrawn. `commit` and `reset` record; `merge`, `rebase` and direct ref writes
do not.

**An incomplete log is only safe if acting on it is guarded**, so `undo revert`
refuses when the entry names another branch, when the branch has moved since by
something unrecorded, or when the operation is the first commit. Recording from
everything would be better, but refusing is correct whether or not that happens,
and it does not rot as write paths are added.

**The near-miss, which is the part worth keeping.** The first version guarded
only on the commit hash: if HEAD is where the entry left it, replay is safe.
That reasoning is wrong, and the test run that found it is worth repeating:

```
commit on main        -> entry{before: X, after: Y}
checkout side         (side is at X)
merge main            -> fast-forward, side is now at Y
undo revert           -> hash matches, so side is moved to X
```

`side` was moved by an entry recorded for `main`. It was harmless only because
both branches had reached Y by the same route; had `side` arrived at Y any other
way, its history would have been discarded silently -- the exact harm the guard
existed to prevent. **A commit hash is not a unique key for a branch
operation.** The entry now records its branch, and `OpLogEntry.branch` is
`#[serde(default)]` for forward compatibility even though no log with entries
has ever existed in the wild.

This is the second time in this release that a guard which read as sufficient
turned out not to be, and both times the gap showed up only when the command
was driven rather than read. The aliasing case -- two names for one value -- is
the one to probe first.

### The capability audit, and the worst defect in the release

Four capabilities were checked against the code that is supposed to back them.
All four overstated, and one of the MCP handlers turned out to be actively
destructive. Taken together these are the same failure as the ML-KEM claim, at
a larger scale: **the documents an agent reads to decide what it may rely on
were written from intent rather than from behaviour.**

**The destructive one.** The MCP tool schema is generated from the ontology's
parameter list, which names the subcommand selector `command`. The `stash` and
`config` handlers read `action`. Nothing tied them together, so a conforming
call matched no key and fell through to the handler's default -- and `stash`
defaulted to `push`, which moves the working tree into a stash and resets it.
Driving the stdio server:

```
{"command":"list"}  ->  {"action":"push", "message":"Saved working directory..."}
```

An agent asked to list stashes, was told it had succeeded, and lost its
uncommitted work. `pop`, `apply`, `drop` and `list` were all unreachable.
There is now no default: a missing or unknown selector is an error, because the
default was the defect and the default wrote.

**The lesson, which is new.** The previous instances in this document were a
description drifting from code. This one is two pieces of code drifting from
each other with a *generated* document in between, which made the mismatch
invisible from either side: the ontology was right, the handler was
self-consistent, and only an actual call exercised the seam. **When a schema is
generated from one place and consumed in another, the generator and the
consumer need a shared constant or a test that round-trips a real call.**
Neither existed.

**The other three.** Air-gap mode claimed to block all network protocols; it
gates outbound transports in six commands and prevents no listener from
binding -- and until this release it did not gate `ai`, so the invocation that
printed "Network protocols blocked" would post diffs and commit messages to a
third-party API. Encryption at rest claimed to cover all objects and refs
without saying it is off by default, that `init` cannot enable it, and that
enabling it means hand-editing a file and running `migrate-encryption` -- which
the ontology's own workflow did not name, sending agents to `config set`
instead, a command that cannot do it. Swarm leases claimed exclusive write
access when no write path consults them and acquire is a documented race.

**A regression of my own, found by the same audit.** The operation log added
for `undo` this release wrote branch names and commit hashes as plaintext JSON
even in an encrypted repository -- where refs are deliberately collapsed into a
single encrypted file so branch names are not readable as filenames. The new
feature handed back what encryption was protecting. It now goes through the
same encryption path as the index. Worth noting the shape: a new file added to
a repository format does not inherit the format's guarantees, and nothing
reminds you.

**What is still a decision rather than a defect.** Each of the four claims is
now accurate, which removes the harm. Making the guarantees real is separate
and larger: a persistent signing identity with a trust store, air-gap
enforcement in the transport layer rather than per call site, encryption on by
default at `init`, and leases consulted by the write paths. Those are features.
Describing them accurately was not optional.

### The seam, three times

The MCP `stash` defect above was described as a new shape: two pieces of code
deriving the same contract separately, with no shared source and nothing that
drives both. Two more instances turned up in the same pass, which makes it the
dominant failure mode of this codebase rather than an incident.

1. **MCP tool schema vs. handler.** The schema said `command`; the handlers
   read `action`. Fixed with a shared constant and a test.
2. **`ai` response vs. what `ai` did.** The `model` field was filled from the
   config, and the fallback re-derived file names by scanning the *JSON* of a
   typed value it already held. Both are the same mistake: deriving a fact
   from a representation instead of from the thing itself.
3. **`config show` vs. `config get`.** Two match arms over the same key space,
   drifted apart, with the suggestion text drifted from both.

In every case the individual piece was internally consistent and looked
correct on reading. The mismatch existed only *between* them, which is why
reading the code did not find any of the three and driving the binary found
all three in an afternoon.

**The fix that generalizes.** For (1) and (3) the repair was one list that both
sides read -- not a test comparing two lists, which is a second contract to
keep in step. For (2) it was passing the typed value instead of its JSON. The
rule worth carrying forward: *when two surfaces must agree, make agreement
structural; when a fact is already in hand, do not re-derive it from a
rendering of itself.* A test is the fallback for when neither is possible, and
it should assert the property, not the contents.

**What this says about the release.** Every defect found this round was
agent-facing and every one of them took the form of the tool stating something
that was not so: a model that did not run, a key that cannot be read, a
rollback that restored nothing, a stash that listed by destroying. None was a
crash, none would fail a unit test written from the same misunderstanding, and
a human driving the tool would have caught most of them in minutes. **The
coverage gap is not in the test suite, it is that almost nothing in this
project had been run.**

### What an audit of the whole argument surface turned up

The seam section above counted three instances. Auditing every MCP argument
rather than the ones that had already misbehaved turned the count into
something more like a property of the file: **58 of 58 argument reads accepted
a wrongly typed value and substituted a default.** Not a few oversights -- the
uniform house style.

The reason this went unnoticed is worth stating. Each site read correctly in
isolation: `as_bool().unwrap_or(false)` is idiomatic Rust and looks careful.
The defect is not in any one read, it is in the *default*. Nineteen flags all
defaulted to false, which means every one of them silently did less than asked
and said it had succeeded. For a human at a terminal that is close to
harmless, because the human looks at the result. For an agent it is the worst
available behaviour, because the agent takes the success at its word and moves
on. `ironvcs_tag` with `{"sign":"true"}` is the clean example: the response
said ok and carried a hash, and the tag was unsigned.

**Two process notes, both mine.**

First, the fix originally repeated the tool name as a literal at all 58 call
sites, and one of them was wrong -- `ironvcs_checkout` reporting its errors as
`ironvcs_branch`. I had just finished writing, in this file, that two places
holding the same fact will drift. Then I created 58 of them. The repair was to
pass the name `call_tool` already receives, which also reports the name the
agent actually sent rather than the canonical one. *If a fact is already in
scope, do not write it down again.*

Second, the two subagent audits that found these were useful and were not
reliable as written. One asserted that `rebase` with `{"abort":"true"}` would
rewrite history; driving it showed a real rebase that found nothing to do,
because the test branches had not diverged -- the direction was right, the
claim was not demonstrated. Another listed severities that inverted once I ran
them: `reset hard` coercing to false is *less* destructive, and the harm is the
false report, not the write. **Delegated audits are good at enumerating
candidate sites and bad at saying what happens. Keep the enumeration, re-derive
the consequence by running it.**

### The fourth instance, which I wrote myself

`ironvcs_undo` was added in this session because the ontology advertised `undo`
and no MCP tool exposed it. The tool entry maps a tool name to an ontology
command id, and I mapped it to `undo list`, whose only parameter is `count`.
The published schema therefore advertised `count` and not the `command` the
handler requires, so an agent reading `tools/list` would send `{}` and be
refused.

That is the stash defect exactly, committed in the same session as the fix for
it, in a tool written specifically to close a gap of the same kind. I had just
written two sections of this document about generated schemas drifting from
their handlers. It is the strongest evidence available that **this is the
default outcome of the design, not a lapse of attention** — attention is what I
had the most of at that moment, and it was not enough.

So the mapping is no longer only reviewed. `TOOL_COMMANDS` is lifted out of
`get_mcp_tools` and two tests read it:

* `every_published_tool_maps_to_a_real_ontology_command`, which fails on the
  `schema` case: a tool published while mapping to no ontology entry, so the
  generator fell back to an empty properties object and every argument the
  handler read was unreachable from the advertised schema.
* `a_tool_with_a_subcommand_selector_advertises_it_as_required`, which fails on
  the `undo` case above, and additionally checks that the advertised
  description of `command` names every value the handler accepts.

Neither test is clever. Both would have caught a defect that careful reading
did not, twice, in one sitting.

**What I said could not be tested, and was wrong about.** I wrote here that
the general property — every parameter a tool advertises is a key its handler
reads — could not be covered by a test, "because the handler is a `match` arm
and nothing can introspect it from a test". That reasoning was right about
runtime and wrong about the test. The arm's *source text* is available to a
test through `include_str!`, and a throwaway Python script over exactly that
text is what found the next instance a day later. So the script is now a test:
`handler_conformance_tests` in `src/commands/mcp_serve.rs` reads the published
schemas from `get_mcp_tools()` and the accessor calls from the source, and
fails on any argument advertised and unread, or read and unadvertised.

It is text matching, not analysis: it knows the four accessors and the three
fixed-key readers, and three handlers that read an argument some other way are
named in `READS_ANYWAY` with the reason. A third test,
`the_scanner_can_still_see_the_handlers`, asserts the scanner finds all eight
arguments of the `ironvcs_tag` arm — without it, a refactor that renames the
accessors would make every tool read nothing and both conformance tests pass
vacuously. That failure mode is the one worth guarding, because a decorative
test is worse than no test: it reports the property as held.

**Two claims in the old version of this paragraph were false**, and are worth
recording as a caution about writing down an open item from memory rather than
from the binary. `ironvcs_commit`'s `intent` and `ironvcs_init`'s
`compat-layout` were said to "remain advertised and unread". Neither is
advertised: `tools/list` gives `ironvcs_commit` exactly `{message, author}` and
`ironvcs_init` exactly `{bare, path}`. And both are read on the CLI —
`--compat-layout` reaches `layout_for_new`, and `--intent` reaches
`intent::attach_commit`. The real gap is narrower and in the other direction:
the MCP surface is smaller than the CLI, so an agent working through MCP cannot
attach a commit to an intent or create a compat-layout repository at all. That
is a missing capability, not a false claim, and it is recorded as one.

### Two more ways one contract gets derived twice

**A renamed parameter rewired a caller in silence.** `branch::execute`'s third
parameter changed from `list` to `all` when `--all` was implemented. The MCP
handler still computed `let list = name.is_none() && !delete` and passed it
positionally. Both are `bool`, so the compiler had nothing to say, and the
tool began answering "do you want remote-tracking refs?" with "is this a list
request?" — which is `true` for every ordinary call. The advertised `all` was
read by nobody. An agent asking what branches exist was told about refs the
repository does not have, with no way to turn it off.

Two same-typed `bool` parameters in positional order is the trap, and the
general fix is not attention — it is to stop having adjacent same-typed
parameters that mean different things. Until that refactor, the conformance
test catches the specific case where the unread argument is one the schema
advertises, which is the case that lies to agents.

**"All 58 MCP argument reads" was one of two surfaces.** Last round's commit
said the tool now refuses wrongly typed arguments instead of quietly doing
something else. That was true of `mcp_serve.rs` and false of the tool: every
argument read in `batch.rs` had the identical
`.and_then(|v| v.as_bool()).unwrap_or(false)` shape, so
`{"command":"branch","args":{"all":"true"}}` still read `false` and reported
success. I had counted the instances in the file I was editing and written the
number as though it were the surface.

The lesson is about how to scope a claim. "58 reads" sounds like a census and
reads like one; what it actually described was one file. When the next audit
turns up a pattern, the thing to grep for is the *shape* across the whole
crate, not the instances in the file that prompted it — and the claim should
name the file it covers, or cover everything.

### What `batch` looked like under the binary

Worth recording as a method note rather than a bug list. `batch` had four
defects and all four came out of four one-line invocations, none of which
needed any knowledge of the code:

* Run it with a failing operation in the middle and read what it says about
  the others — `"Skipped due to atomic rollback"`, with the earlier commit
  still `HEAD`.
* Run `--dry-run` over operations that are obviously invalid — an unknown
  command, a missing required field, a field of the wrong type — and see
  whether it notices. It reported `succeeded: 3, failed: 0`.
* Send one more line than the response counts. Three lines in, `total: 2`.
* Copy the example out of the README and run it. `"Operation failed"`, no
  suggestions.

The last of those is the cheapest test in this document and found a defect in
two docs and the error contract at once. It is worth running against every
documented example in `README.md` and `docs/` before the next tag, because
nothing else checks that a documented example is a working one.

### Verifying a fix is a good place to find the next defect

Five more defects after the twenty in `e80f03b`. Three of them came out of
confirming an earlier fix rather than out of looking for anything new.

- **`stash apply --index` and `stash drop --index` do not exist.** Documented
  in four places as a flag; `index` is positional. Found by a test, not by
  reading -- a delegated audit of the CLI flag surface read the `index` field,
  saw that it existed, and reported the flag as fine.
- **A corrupt lease file granted the lease.** `swarm lease-acquire` parsed
  `.ironvcs/swarm/leases/<path>.json` and, on a parse error, fell through to
  the branch that means "no lease exists". A lease file that cannot be read
  must not be read as absent. It now refuses and says why.
- **`lease-list` reported "0 lease(s)" with an unreadable lease file present.**
  Found while confirming the fix above: the same parse error, in the other
  command, swallowed per entry. It now counts unreadable files separately and
  names them in `details.unreadable`.
- **The lease-conflict refusal had no `suggestions()` arm**, so it reached the
  caller as "Operation failed" with an empty suggestions array -- another
  instance of the pattern in the Loose ends entry below, in a message written
  after that entry was written.
- **Five messages carried runs of literal spaces.** Rust's `\`-continuation
  strips the newline *and* the next line's leading whitespace, so a string
  rewritten without re-applying the continuation keeps that indentation as
  literal spaces. The source reads as correctly indented; the output does not.
  One of the five was a message I had written an hour earlier in this same
  release, after fixing the same bug twice.

Two things worth carrying forward:

- **Verifying a fix is itself a good place to look.** The `lease-list` defect
  was not turned up by an audit. It was turned up by `swarm lease-list` being
  the command I ran to confirm that `lease-acquire` now refused. Code adjacent
  to a bug tends to derive the same thing the same wrong way -- which is the
  general shape of this whole release, two pieces of code deriving one contract
  separately with nothing driving both.
- **Every generator bug here was an escaping layer.** The documented-flag test
  reported 37 findings, then 8, then 4; the first two rounds were its own
  extractor, not the documentation. The whitespace test shipped with two bugs
  of its own: an unescaped backslash in its own failure message, which rustc
  caught, and a generated `line.contains("\n")` where `line.contains("\\n")`
  was meant, which compared against a real newline and so flagged twelve lines
  of deliberate output indentation. **A test that scans source text is a
  program about escaping, and is not trustworthy until it has been run against
  a real defect put back on purpose.** All three new test groups were, and each
  named the exact file, line and literal.

Those three groups are `documented_command_tests` in `src/cli.rs` (every
documented invocation names a real subcommand and real flags),
`literal_whitespace_tests` in `src/errors.rs`, and `batch_command_list_tests`
in `src/commands/batch.rs`. As of this batch: 632 tests across nine targets,
`fmt` clean, `clippy --all-targets -D warnings` clean.

### The `let _ =` enumeration was right five times out of five

The previous round left a list of five discarded-`Result` candidates with
"**None of these five has been driven**" written against it. All five were
driven. All five were real, and each was worse in detail than the line that
described it.

- **`push` overwrote remote history and called it a new branch.**
  `read_branch_ref(&branch).ok()` collapsed every error into `None`, and
  `None` is how `push` says "the remote does not have this branch yet", which
  skips the fast-forward check. A remote ref that was present but unreadable
  was therefore pushed over. On a `file://` remote that check is the only
  protection that exists, because `update_branch_ref` passes `force` to the
  other three transports and drops it for `File`. The HTTP, SSH and `lit://`
  paths are covered by the server's own check in `serve.rs`, so the blast
  radius is file remotes -- narrower than the list implied, and worse where it
  lands.
- **`clean` named branches in `removed` that it had not removed**, because the
  list was what it intended to delete.
- **`intent` granted a lease over a live one** when the lease file could not be
  parsed. See below; this is the one worth the most attention.
- **An unrecognised AI response became the commit message**, via
  `.unwrap_or("Failed to generate text")` returning `Ok`.
- **A failed account-store save discarded the login lockout**, so a restart
  returned an attacker's allowance of attempts. Hardening rather than a
  bypass: it needs an unwritable store, which is a broken deployment already.

`read_branch_ref_optional` now carries absence in the type. Absence has to be
classified from four differently-worded transport errors, which is this
release's recurring seam, so each wording is pinned by a test **in the file
that writes it** -- `absence_wording_tests` in `https.rs`, `ssh.rs`,
`lit_protocol.rs` and `transport.rs`. Rewording the SSH 404 fails in
`ssh.rs`. Verified by doing it.

### The §6 lesson went unlearned twice in one release

§6 of this document says: **when a class of bug is fixed, grep for the pattern
rather than fixing the instance.** `swarm lease-acquire` was fixed last round
for reading an unparseable lease file as "no lease exists". `intent.rs` holds
the identical shape -- `if let Ok(data)`, then `if let Ok(existing)`, both
falling through to the write -- and was not grepped for. It was found a round
later, in the course of writing up the *other* four fixes, which is the second
time this release that the pattern-grep was skipped and the second time it
cost a round.

Both are now the same shape: an unreadable lease is an unknown, an unknown is
not an absence, and the acquire reports what it could not take rather than
taking it. `intent create` gained `details.unleased`, which also closes a
quieter hole: a scope already held by another agent was skipped with
`continue` and nothing in the response said so, so an agent was told `ok` for
a lease it did not have.

Two habits worth keeping from this round, beyond the grep:

- **Drive the defect, not just the fix.** For `push` I reverted the one line,
  rebuilt, and watched the old binary print `"status":"ok"`,
  `"[new branch] -> main"` and replace the remote ref with the local tip. That
  took one rebuild and turned "this looks wrong" into a fact with a transcript.
  The three claims in the CHANGELOG about scope -- which transports are
  covered by the server, which are not -- came out of reading `serve.rs`
  *after* seeing it fail, and they made the entry narrower and truer than the
  one I would have written from the enumeration.
- **Check a suggestion's own claims before shipping it.** The new `ai` refusal
  advises unsetting the API key to compose locally. I drafted it also advising
  `ai commit-message --local`, which does not exist -- the subcommand takes
  only `--context`. `documented_command_tests` would not have caught it,
  because it scans the documentation and not the suggestion strings. That is a
  gap: the suggestions are the part an agent actually reads.

Order of work for whoever is next: the remaining ~20 `let _ =` candidates are
the weaker tail of that enumeration by construction, so do not expect five for
five again. The higher-value target is the gap in the paragraph above -- a test
that extracts the `ironvcs ...` invocations out of `suggestions()` strings and
runs them through clap, the way `documented_command_tests` does for the docs.

### A vacuity guard has to count the thing that matters

The gap named at the end of the previous section got closed, and closing it
immediately found a defect: the refusal an agent receives when no bisect is
running told it to run `bisect start <bad> <good>` and `bisect status`.
Neither exists. `bisect start` takes no positional arguments and bare
`bisect` is the status command. An agent that hit that refusal was handed two
wrong instructions, one of which was its only way forward.

**Suggestions matter more than documentation here, and that is a property of
this codebase specifically.** `LitError`'s `Display` reduces a `General`
message to a fixed phrase, so for most refusals the suggestion list is the
entire content that reaches the caller. The documentation had a test for two
rounds before the suggestions did.

The test is `every_command_named_in_a_suggestion_exists` in `src/cli.rs`. It
takes the subcommand list from clap through `CommandFactory` rather than
writing one down, which is the same reason the transport wordings are pinned
in the files that write them.

**It shipped broken, and the shape of that is the thing to carry forward.**
The first version handed every backticked span to `invocations`, which
requires the binary name as its first token -- suggestions write
`ai commit-message`, not `ironvcs ai commit-message`. Every span was dropped,
nothing reached clap, and the test passed. The vacuity guard did not catch it
because it counted *spans found* rather than *argv lists parsed*: there were
fifty-odd spans, so the guard was satisfied, while the number that decided
whether the test checked anything was zero.

**A vacuity guard must count the last step, not the first.** Counting what
the scanner found proves only that it found something; what matters is how
much survived to the assertion. Both counts are now guarded and the second is
the real one.

Two process notes:

- **The negative test is what caught this**, by failing to fail.
  Reintroducing `ai commit-message --local` left the test green. The first
  attempt at that negative test was itself worthless -- the `sed` matched zero
  lines, because the string I was editing had been rewritten earlier in the
  session, and I read the resulting "pass" as a pass. **Check that a negative
  test actually changed the source before believing its result.** A
  substitution that matched nothing and a defect that was not detected look
  identical from the test output.
- **Scanners over source text keep needing a negation rule.** "There is no
  `merge --abort`" is a true sentence that names a command that does not
  exist, and the scanner reported it. The rule is narrow on purpose: skip a
  span whose preceding words end in "no" or "not". A broader rule would start
  hiding real defects, which is the opposite of the point.

### Reading one side of a protocol and assuming the other

The `push` fix was written up as affecting only `file://` remotes, because the
server performs its own fast-forward check. The server's check was
`if let Ok(current) = read_ref(...)` with no `else` -- skipped in exactly the
circumstance the client fix was about. For an unreadable ref neither side
checked, on every transport.

**The way that was wrong is the thing to carry forward: it was reassuring, and
it was reassuring because it was derived by reading one end of a protocol and
assuming the other end was sound.** The correct move, when a fix's scope
depends on a second implementation, is to go and read that implementation --
and the cost of not doing so is a published claim that makes a defect sound
smaller than it is. The CHANGELOG entry is left as written with a correction
above it, for the same reason §1 of this document is left struck through.

### A verification command that verifies nothing still says "valid"

`verify` reported "All 0 refs valid", "DAG is connected (0 commits reachable)"
and `valid: true` for a repository whose refs it could not read. Three
`list_refs(...).unwrap_or_default()` calls did it.

This is the cleanest example in the release of the shape everything else has
been an instance of: **the error path was already written correctly, and a
default made it unreachable.** Each call site already had an `Err` arm that
set `all_valid = false` and recorded the failed check. The fix was three `?`.
When looking for more of these, the tell is not a missing error path -- it is
a correct error path with a `.unwrap_or_default()` upstream of it.

### Driving a fix is a better bug-finder than auditing for one

Four delegated audits enumerated the whole `let _ =` / `.ok()` /
`unwrap_or_default()` surface. They were useful, and every high-severity item
was verified against the source before being believed -- one claim was
refuted outright (the REST boolean coercion turns out to be lax input
handling, not a false report, because `branch --delete` coerced to false takes
the create path and the response correctly says "Created branch").

But the best find of the round came from somewhere else. Confirming the
encryption fix needed a repository whose `encryption.toml` was corrupt, and
`log` in that state returned `{"status":"ok","branch":null,"commits":[]}` for
a repository with real history. `log.rs` was in the set one audit explicitly
said it had "checked by grep only". **Setting up the conditions to confirm one
fix puts the system into exactly the unusual states that expose others**, and
no amount of reading produces that.

The same exercise also corrected me. The encryption entry was first written as
"refs and objects went to disk in the clear". Reverting `objects.rs` to the
old shape and re-running `add` showed the old code refusing too: `index.rs`
loads the same config with `?` and fails first. The fix is still right, but
the claim was not demonstrated -- and the audit had flagged that caveat
before I glossed it. **Drive the defect, not only the fix**, which is the
habit recorded two sections down, and when a subagent hedges a consequence,
that hedge is usually the part worth testing.

### The third missing-`suggestions()` arm, and why discipline is not the fix

`LitError`'s `Display` reduces a `General` message to a fixed phrase, so a
refusal without a matching `suggestions()` arm reaches the caller as
"Operation failed" with `suggestions: []`. This release has now shipped that
defect three times: six pre-existing states, then the `checkout` refusals in
the same session that fixed those, then the lease-conflict refusal, and now
the encryption refusal written in this very change. Four separate occasions of
being told the lesson and repeating it.

The dead-guard test (`errors::suggestion_guard_tests`) cannot catch it. It
scans for `msg.contains` literals that match nothing -- an arm with no
message. The defect is the **inverse**: a message with no arm. One pre-existing
instance was found this round only by accident, because driving something else
happened to trigger `migrate-encryption`'s passphrase complexity refusal,
which printed its real reason to stderr and handed an agent reading JSON
nothing.

**Three repeats means the discipline is not working and only a test will.**
The shape it needs: extract the string literals passed to `LitError::general(`
and `format!(...).into()` across `src/`, and assert each has some
`suggestions()` arm whose `msg.contains` literal is a substring of it. That is
the next thing to build, and it is a better use of a round than the remaining
`let _ =` tail. Note that it is a source-scanning test, so the rules from the
section on those apply: negative-test it against a real refusal with its arm
removed, and guard the count that reaches the assertion rather than the count
the scanner found.

### Ask what else goes through the same door

`rotate-key` has now been fixed three times, each time for omitting something
from the set of things it re-encrypts: first `refs.enc`, which left the whole
ref namespace under the old key; then the pack files, which left every packed
object readable only by a retired key; and now `oplog.json`. The file's own
comments record the first two, which is how the third was found -- not from an
audit, but from reading those comments and asking the obvious next question:
**what else in this repository writes through the cipher?**

`grep -rn 'encrypt' src/commands/` answers it in one command. That question is
worth asking of every set a program maintains by hand, because a hand-maintained
set of "all the X" is wrong the moment someone adds an X somewhere else, and
nothing fails at the time. The durable fix is not a fourth entry in the list; it
is that the list should be derived, and it still is not. Recorded as an
outstanding item.

The undo log also shows why these are quiet. `undo`'s `load_oplog` maps a
decrypt failure to `Vec::new()`, so the consequence of missing the oplog was not
an error -- it was `undo list` saying "Showing 0 operation(s)" about an intact
history, and the next commit overwriting it with a single entry. **Two
independent defects compose into data loss: one omits a file from re-encryption,
the other reads a decrypt failure as an absence.** Neither alone would lose
anything.

### A severity phrase is a hypothesis, not a finding

The audit that flagged these walks described them as silently skipping
unreadable entries, and that phrasing invited the write-up "rotation skips
unreadable files". It does not. The objects walk calls
`plaintext_of(&path, &old_manager)?`, so a file it can open but not decrypt
fails the whole rotation -- correctly. The exposure is specifically `WalkDir`
*entry* errors: directories that cannot be listed.

This is the second time in two rounds that an audit's framing of a consequence
was broader than the source supported, after the encryption entry had to be
corrected from "went to disk in the clear". Both times the defect was real and
the severity was not what was first written down. **The part of a delegated
finding to verify hardest is not whether the code does what it says -- it is the
sentence describing what follows from it**, because that sentence is the one that
ends up in the CHANGELOG, and a defect described as worse than it is costs the
same credibility as one described as better.

### Read-modify-write is where a fail-open default turns destructive

Most of this release has been about defaults that make a tool *report* something
untrue. Four defects in these two rounds destroyed data instead, and they share
one signature:

| read | default on failure | then |
| --- | --- | --- |
| `list_refs` for three prefixes | `unwrap_or_default()` -> no refs | delete every loose ref file |
| `.litattributes` | `unwrap_or_default()` -> empty text | rewrite the file whole |
| `oplog.json` | `Err(_) => Vec::new()` | rewrite the log whole |
| rotation's file walks | `filter_map(|e| e.ok())` -> fewer files | delete the old key |

**A fail-open read is survivable until something writes back over what it
failed to read.** The default is then not a degraded answer, it is an erasure,
and because the write succeeds the command reports success. None of these needed
two things to go wrong -- one unreadable file was enough.

That makes a searchable rule for whatever is left: find the writes first, not
the reads. For each place that rewrites a whole file or deletes a set, ask what
produced the set it is writing or deleting, and whether that producer can fail
quietly. `grep -n 'remove_file\|fs::write\|truncate' src/` is a much shorter
list than the `unwrap_or_default()` list, and it is the half that costs data.

Two further notes on these:

- **The worst one was in a file already fixed twice.**
  `migrate_encryption.rs` and `rotate_key.rs` are the same job in two
  directions, both had been through a round of exactly this, and both still had
  it. A file that has been fixed for a class of defect is not evidence that the
  class is gone from it -- if anything the opposite, because whoever wrote the
  first instance wrote the rest of the file too.
- **The negative test worked better than it was designed to.** Removing
  `oplog.json` from the rotation list made the test fail on
  `execute_list(...).unwrap()` rather than on its own `assert_eq!`, because the
  `undo` half of the fix now refuses by name instead of returning an empty log.
  The two fixes interlock, which is the behaviour wanted -- but the assertion
  message still described the old silent-zero symptom, so it was rewritten to
  cover both. **A test whose failure message describes a symptom the codebase no
  longer has will mislead the next person to see it fail.**

### A test can hold the defect in place

The `checkout` guard broke exactly one existing test, and that test was
`test_checkout_restores_files`: modify a file, check out the current branch,
assert the modification is gone, with the message "File should be restored to
committed version". It asserted the data loss as the intended behaviour.

So the gate failure was not evidence the fix was wrong. **When a safety fix
fails a test, the question is which of the two is wrong, and the test is a
candidate.** This one had taken `git checkout -- <file>` semantics -- restore
this path -- and applied them to a branch switch. The restore it describes is
real and still tested; it is now opt-in behind `--force`.

What makes this worth recording is that the test had passed through every gate
in this release. A green suite is evidence that behaviour has not changed, not
that the behaviour is right, and the tests that encode a defect are invisible
precisely because they pass. Changing a test's expectation needs saying out
loud, which is why the CHANGELOG entry says it and the test now carries a
comment explaining what it used to assert.

### "Recoverable" needs to mean recoverable by something the tool offers

The first version of the `checkout` guard drew its line at whether the content
existed in the object store, so a staged-but-unmodified file did not block a
switch: `add` had written a blob, so nothing was lost. That reasoning is wrong.
`checkout_commit` rebuilds the index from the target tree, which destroys the
only record of that hash -- and there is no command that lists dangling blobs.
The content survives in a form reachable by nothing.

Caught by driving the fix rather than by reading it: case two of the manual run
succeeded when it should have refused. The general form is worth keeping:
**when a safety argument depends on data being recoverable, name the command
that recovers it.** If that sentence cannot be finished, the data is lost.

### Verifying a delegated finding can produce a better bug than the finding

The `datacenter` shard issue arrived as "a corrupt node file is skipped, so the
shard partition is computed from an incomplete membership view", with worked
arithmetic. Checking the arithmetic against the source showed the conditional
framing was wrong: `register` computes the range for a node that is not yet in
the list, so `position(..).unwrap_or(active_nodes.len())` returns `total`
*every time*, and every registration produced an out-of-range or wrapped
range. No corrupt node needed.

That is the third time in this release that verifying a report changed the
finding -- once refuting it outright, once narrowing a consequence, and now
widening one. The common thread is that **the subagent reliably located the
code and less reliably characterised what follows from it**, so the economical
split is to delegate the search and keep the consequence. Going the other way
produced both of this release's published inaccuracies.

### A refusal whose content is a list has nowhere to put it

`checkout`'s refusal names the files at risk, and the caller never sees them.
`user_message()` reduces a `General` error to a fixed phrase by design, and
`suggestions()` returns `Vec<&'static str>`, which cannot carry a runtime list
however the arm is written. The guard therefore points at `{cmd} status`, which
already publishes exactly those paths under `staged`, `modified` and
`untracked` -- so nothing is being protected here, it is simply unreachable
through the error channel.

That patch is adequate and the gap is not closed. Any refusal whose actionable
content is a dynamic set -- which files, which branches, which refs -- can
currently only gesture at another command. **If one thing is worth building
next in `errors.rs`, it is a sanitized structured `details` field on
`LitError`**, carrying repo-relative paths and names but never absolute paths,
hostnames or key material. Note what the design already assumes: the first
suggestion in several arms is "Nothing was changed", which is the other half of
what a caller needs and does fit in a `&'static str`.

### `is_absolute()` is not the test for "is this path safe to publish"

The sanitizing constructor for `ErrorDetails::paths` kept anything that
`Path::is_relative()` reported as relative. On Windows that is not the same
question. `is_absolute()` requires both a root *and* a prefix, so
`/etc/shadow` -- root, no drive letter -- is reported **relative**, and the
first version of the sanitizer published it, along with
`/home/someone/.ssh/id_ed25519`. For a field whose entire purpose is that it
cannot carry a path outside the repository, that was the one bug that mattered.

The right test is by component: reject any path containing `Component::RootDir`
(`/x`, `\x`), `Component::Prefix` (`C:`, a UNC share) or
`Component::ParentDir` (a `..` that climbs out), and keep only `Normal` and
`CurDir`. That is one check, platform-independent, and it subsumes the
separate `..` string scan the first version also needed.

**The test caught it, and that is the whole point of having written it first.**
The assertion was `no_rendered_path_is_absolute` over a list including
`/etc/shadow` and a Windows `C:` path, and it failed on the first full gate.
Three things follow. A security property stated as a doc comment is a hope; the
same property stated as a test over hostile inputs is a check. Cross-platform
path predicates do not mean what their names suggest -- `is_absolute`,
`is_relative` and `has_root` are three different questions on Windows and two
on Unix. And the inputs to a sanitizer test should be the things you are afraid
of by name, not a generic "outside" path: had the list only held
`/elsewhere/d.txt` the failure would have looked like a test artifact rather
than a disclosure of an SSH key path.

### Five copies of one contract

The caller-facing error JSON was built by three byte-identical `json!` blocks
(`formatter::format_error`, `response.rs`, the MCP server) and the human
rendering by two more. Adding `details` to the ones that were convenient would
have been another instance of the defect most of this release is about: two
pieces of code deriving one contract separately, with nothing driving both.

The thing worth noticing is which copy would have been missed. Wiring the JSON
and stopping there is the natural move -- `details` exists for agents, and
agents read JSON. But the suggestion the field was written to replace is
`{cmd} status` lists the files this refers to, and that line was written for a
person at a terminal, who reads the human format. **A duplicated contract
punishes you in the copy you were least thinking about**, so the fix is one
`error_object` and one `error_human`, with every path calling them.

Still flattening when this was written, and all fixed since: `serve.rs` (HTTP,
stdio and daemon) and the MCP `resources/read` path sent only `user_message()`,
dropping the code, the suggestions and the details; the Tauri GUI dropped
everything through `to_string()`. Those lost information rather than leaking
it, which is why they ranked below the `batch` disclosure. The servers were
fixed in the round below, the GUI in the one after that.

### The status code is part of the error contract, and it was the part nobody filled in

Last round ended with `details` reaching the CLI and the MCP `tools/call` path
but not the HTTP servers, and "wire up the remaining output paths" looked like
the job. It was the smaller half. Both servers also sent **500 for every
error**, because `serve.rs` wrote the status beside each body it built and
every `?` on a `String` becomes `LitError::General`.

A caller branches on the status before it parses anything, often in a generic
HTTP layer that never sees the body at all -- a retry wrapper, a load balancer,
an agent framework's transport. So the richest body in the world cannot undo a
wrong status: "Missing 'message' field" reported as 500 tells a retrying client
that the server is broken and the request is worth sending again, and it will
send it again forever. The body said "Operation failed", which corrected
nothing.

What makes this worth writing down is that the body was the visible problem and
the status was the expensive one. The fix is the same move as the message: one
`ErrorCode::http_status`, derived from the code, so the two cannot disagree.
The same validation had been getting a 400 on the eight routes that hand-wrote
one and a 500 on the twenty that did not, which is what a contract authored at
each call site always converges to.

### A guard cloned, found, documented, and fixed in one of its two copies

`serve.rs::read_body` carries five lines of comment explaining that
`body_length()` is the *declared* Content-Length, is `None` for a chunked
request, and that trusting it alone lets a chunked body skip the size cap and
be read into memory without limit, unauthenticated. That was found and fixed.

`mcp_serve.rs` still had `body_length().unwrap_or(0)`, on the same server
binary, reachable by the same unauthenticated request. The comment explaining
the hazard was already written -- in the other file. Whoever fixed it had the
whole analysis in hand and fixed the copy they were looking at.

**When a defect is found in duplicated code, the duplicate is the finding.**
Searching for the *pattern* rather than the instance costs one grep, and the
grep here was `body_length()`. The same round also found the MCP server
silently truncating an oversized body with `take(MAX_BODY_SIZE)`, so an
over-long request failed as a *parse* error -- telling the caller its JSON was
malformed when the JSON was fine.

### The field was already there

`JsonRpcError` has had `data: Option<serde_json::Value>` since it was written,
with `skip_serializing_if` so it vanishes when absent -- JSON-RPC 2.0's own
slot for structured error information, declared, serialized, and correct. All
six construction sites passed `None`. Meanwhile the `tools/call` arm a few
lines away already built the full `error_object`.

Nothing had to be designed or added to carry the code and the suggestions to an
MCP client. The capability was complete and unused, which is a different thing
from missing and does not show up in a search for what is absent. The same
path also answered `-32602`, "invalid params", for *every* failure including an
unreadable repository -- a wrong answer that is harder to spot than no answer,
because it parses.

### Driving it caught a sentence I had written one tool call earlier

With the statuses fixed, `POST /api/v1/commit` with `{}` returned a real 400
and this body:

    {"error":{"code":"INVALID_INPUT","message":"Invalid input",
              "suggestions":["...","Read error.suggestions: the field or value
              at fault is named there. ..."]}}

The field at fault is not named there. I had written that suggestion in the
same session, and it was false the moment it shipped: `user_message` reduces
the authored "Missing 'message' field" to "Invalid input", which is exactly
what sanitization is for, so there was nowhere for the name to go.

Two things follow. The first is that **reading the code would not have caught
this**: each half was right, and the defect lived in the relationship between
a string in `errors.rs` and a sanitizer in another function. Only the rendered
output showed it. The second is which way to fix it. Softening the sentence to
stop promising the name would have made the tool honest and useless; the right
fix was to make the promise true, which is what `ErrorDetails::names` had been
built for a round earlier. Seventeen refusals now name their field, and a test
asserts it, because a suggestion that describes a field the caller cannot see is
the same class of defect as a status that describes a failure that did not
happen.

### "Not produced" was true of one caller

`ErrorCode::InvalidInput` was documented as unreachable, with a reason:
argument errors come from clap, which exits before a code is chosen. That is
true, and it is true only of the CLI. Both servers parse request bodies
themselves, had no way to say "your request is malformed", and so said
`GENERAL_ERROR`.

The note was load-bearing: `PRODUCED` is what the ontology advertises, and an
agent that read it and wrote no branch for `INVALID_INPUT` was following
documentation that was wrong. A claim about what a program *cannot* do has to
be quantified over every entry point, and this one had been checked against the
entry point its author was working in.

### Two kinds of failure in one `String`

`UserStore::add_user` returned `Result<(), String>` mixing "Account 'x'
already exists" with "Failed to write account store: ...". The HTTP admin
route sent both as a 400 with the text verbatim, which is two defects in one
line: the store's io and serde text went to the network, and an operator whose
disk was full was told they had made a bad request.

The tempting cheap fix -- route the string through `LitError::Config`, which
already has suggestions for every one of these prefixes -- closes the leak and
keeps the guidance, and turns a rejected weak password into a 500. That is a
regression in exactly the dimension the rest of the round is about, so it was
not worth taking. `AdminError::{Request, Store}` costs more and answers both
questions.

Worth recording for the next one of these: the type change looked expensive and
was not. Of ~95 call sites, all but about ten are `.unwrap()` in tests, and
`.unwrap()` compiles unchanged against any `E: Debug`. Counting call sites
overestimates the cost of a signature change by a wide margin; what matters is
how many sites *use* the error, and that was six.

### What a default defaults *to* is the whole severity

Nine fail-open defaults have been fixed in this release and they were all the
same shape -- a `Result` turned into a value by `unwrap_or_default()`, `.ok()`
or `unwrap_or_else`. I had been ranking them by what the command did next:
whether it wrote, how much it could destroy. That ordering missed the worst one.

`ai.rs::load_ai_config` writes nothing. It returns a config. But
`AiConfig::default()` is `provider: "openai"`, `endpoint: None`, and
`call_ai_api` resolves that to `https://api.openai.com`. An operator who had
configured a self-hosted gateway had the staged diff and commit messages sent to
a third party, silently, because their config file failed to parse. The default
was the *least private destination available*, chosen by code that had just
failed to find out what the operator wanted -- and that is not a coincidence of
this one struct. A `Default` impl is written to be the sensible thing for a user
who has configured nothing, so it is biased toward the most permissive, most
reachable, most public option. That bias is correct for a missing file and
exactly backwards for an unreadable one.

So the question to ask of a fail-open default is not "does this path write?" but
"what does the default *say*, and to whom?" The two cases also need telling
apart, and `ai.rs` now does: a missing `ai.json` is still the default, because
configuring nothing is a choice; a present-but-unparseable one is an error.

`diff.rs` is the same distinction in a different register. `unwrap_or_default()`
on the HEAD tree hid two failures, and an empty map is genuinely right for one
of them -- a repository with no commits yet, where every staged file really is
new. With an unreadable commit or tree, the same empty map makes
`diff --staged` report the whole index as newly added. The two are now told
apart by `LitError::code()` rather than by a second text classification, because
`code()` already classifies "not found" once and §"Five copies of one contract"
is about what happens when it is classified twice.

### Record the removal after the work it pays for

`stash pop` saved the stash list with the entry already removed and then called
`apply_stash_entry`. Any failure inside the apply -- an unreadable tree, a
missing blob, a partial write -- left the entry gone and the working tree half
restored, with nothing to retry from. The stashed trees were still in the object
store, but their hashes were not in the response, so the content was
unreachable in practice.

What makes this one instructive is the control: `stash apply` does not have the
bug, and not because anyone guarded against it. Apply borrows the entry and
never saves the list, so there is nothing to undo. Pop differs from apply in
exactly one respect -- it removes the entry -- and the defect is entirely in
where that one difference was placed. The fix is to put it last.

The same function also read and wrote alternately, so an unreadable blob stopped
the restore with the files before it already overwritten: a working tree that is
half the stash and half what was there before, which is neither state a caller
can reason about. Reading every blob before writing any makes a damaged stash a
refusal with the working tree untouched. It does *not* make the write phase
atomic -- a disk error partway through still leaves a partial restore -- and the
comment in the code says so, because the honest claim is "this removes the
failure a corrupt object store actually produces", not "this is safe now".

### Facts, not verdicts, from a delegated sweep

The stash ordering came back right because the brief asked for line-exact
ordering of reads, writes and saves, not for a judgement about whether the
command was correct. The before/after question then had one answer and no room
for a plausible-sounding wrong one.

Two sweep verdicts in the same batch needed overriding, both with the facts
correct underneath. One reported that `reset --hard` has no dirty-tree check and
no `--force` flag and concluded it needs a guard; both facts hold, and the
conclusion is wrong, because the command's documented purpose is "Discard all
changes" -- a guard would break the one command whose contract is to destroy
uncommitted work. (The real defect there is that it does not *remove* files the
target tree lacks, which is in `CHANGELOG.md` unfixed.) The other said
`a_nested_file_is_stashed_and_restored` "passes only because pop overwrites the
clobbered content silently", implying the test specifies clobbering; its own
comment shows the overwrite is instrumentation, written to prove the restore
comes from the stash rather than from the file having been left alone. The
correction matters in one direction only: the test is not asserting that
clobbering is right, but adding a pop guard would still break it, so the guard
has to arrive with a `--force` flag and an updated test as one change. That is
why the missing `stash apply`/`pop` dirty-tree check is recorded and not fixed
-- it touches the CLI subcommand, the library `StashCommands` enum and the MCP
tool schema.

**A sweep is most useful when its brief cannot be answered with an opinion.**
Ask for ordering, call sites, signatures, line numbers; derive the verdict here,
where the contract is known.

### Six copies of a walk, and the correct one was public the whole time

The worst defect in this release: `rebase main` reported "Successfully rebased
2 commit(s)" and the rebased commits had lost every file in a subdirectory.
`cherry-pick` and `revert` did the same to the commits they write. Nothing was
visible at the time -- the files stay on disk, untouched -- so the loss only
surfaces when the branch is checked out somewhere else.

The cause was one function written three times. `cherry_pick.rs`, `revert.rs`
and `rebase.rs` each held a byte-identical private `load_tree_files` keyed on
`entry.name`, which is a single path component, so the map held `sub` with a
subtree's hash where a blob's belonged and never held `sub/deep.txt`. All three
build their output tree by iterating that map. A survey found four more sites of
the same shape in `reset` and `stash`, for six in total.

**`core::diff::collect_tree_files` recursed correctly the whole time. It is
public. It was already being used by `diff`, `status`, `resolve` and `merge`.**
That is the part worth keeping. This is the "one contract derived twice" shape
again, but it is not the usual version of it -- there was no ambiguity about
what correct meant, no second interpretation to reconcile, and no missing
helper. A correct, public, widely-used implementation sat in the tree while six
callers wrote their own broken one next to it. Having the right abstraction
available does not make anyone call it, and the existence of a correct copy is
not evidence that the other copies are correct. The copies are found by grepping
for the *shape* -- iteration over `.entries`, `object_type == "blob"`,
`entry.name` as a key -- never by reading the good one.

So the fix was a shared walk rather than three corrections: `collect_tree_blobs`
is now the only recursion over a tree in the crate, with `collect_tree_files`
and `tree_files_by_path` as views of it. Each `load_tree_files` survives as a
one-line delegation, deliberately, so that the comment recording what it used to
do stays where the next reader of that command will be.

### The brief that asked for ordering, and the three verdicts it saved

The survey was delegated with an explicit instruction to report facts only --
file, line, enclosing signature, whether a `"tree"` branch exists, whether
anything recurses, how the path is built, what the body does, and every caller
-- and *not* to say whether any of it was a bug. It came back with fourteen
sites in that form. I supplied the verdicts, and three of the fourteen would
have been wrong had the agent supplied them:

- `transport::walk_commit_graph` and `export_git::dependencies_of` push every
  entry hash onto a worklist, so they reach subtrees without recursing. The
  "no tree branch, no recursion" facts are true and mean nothing here.
- `export_git::serialize_git_tree` has no tree branch and is correct, because a
  git tree object is also one level deep. The shape is the whole point.
- `blame::get_file_at_commit` compares a bare `entry.name` against a full path,
  which looks fatal. **Blaming `sub/deep.txt` works when driven.** It resolves
  the path some other way. I would have "fixed" a working command.

That last one is the argument for driving rather than reading, in its cleanest
form: the code says the feature cannot work, and the feature works. See also
§"Driving a fix is a better bug-finder than auditing for one" -- this is the
same claim from the other direction, that driving also stops you fixing what is
not broken.

### Two defects cancelling inside one test

`a_nested_file_is_stashed_and_restored` passes. It has passed throughout. Both
halves of what it exercises are broken: `stash push` does not revert a nested
file (its walk is non-recursive), and `stash pop` cannot restore one (same).
The test writes a nested file, pushes, pops, and finds the right content --
because the push never changed it. The second bug is invisible precisely
because the first one happened.

This is worse than having no test. The suite reported the nested case as
covered and working, which is an active claim, and it is the reason the `stash`
walks were not found when the `stash push` tree-building bug was fixed earlier
in this release. §"A test can hold the defect in place" was about a test that
asserts the wrong behaviour; this is a test that asserts the *right* behaviour
and passes for the wrong reason, which is harder to see, because there is
nothing wrong with the assertion.

**A test that exercises a round trip proves the round trip, not either half.**
When the two halves share an implementation -- and here they share a defect --
it can prove neither. Where that matters, assert against the stored artifact
in the middle: these new tests check the committed tree rather than the working
tree, because the working tree is exactly where the defect was invisible.

**Fixed 2026-11-01**, in the commit after the one that added this section. Both
`stash` walks recurse now, and the two halves have a test each rather than one
round trip between them: `stash_push_reverts_a_file_in_a_subdirectory` checks
the half that was invisible, and the pop test writes a sentinel over the file
before popping so it cannot pass by the pop doing nothing. Re-check with
`cargo test --test command_tests nested_paths`. The round-trip test is still
there and still passes -- now for the right reason, which is the point: it was
never wrong, it was just not evidence.

### `reset` had the fix next door, with a comment describing the bug

`checkout_commit` carries a long comment explaining that the index used to be
rebuilt from the root tree's entries keyed by name, that a subdirectory was
therefore recorded as though it were a file, that the blobs beneath it got no
entry, and that `status` then called `fs::read` on a directory and failed
outright. All of that is still true of `reset`, in `reset_index_to_tree`,
unchanged, one file away from the comment describing it.

Driven: `ironvcs reset HEAD~1` -- **the default mode, no flags** -- reports
`"status":"ok"` and leaves `ironvcs status` failing with `GENERAL_ERROR`
permanently. The recovery command bricks the most basic query, and says it
succeeded.

Which sharpens the earlier lesson, §"when a class of bug is fixed, grep for the
pattern rather than fixing the instance". That is already in this document, and
whoever wrote that comment did the hard part -- they diagnosed the mechanism
precisely and wrote it down. They then fixed the instance. **Writing the
diagnosis down is not the same as searching for it**, and a comment this good is
a grep pattern someone chose not to run.

**Fixed 2026-11-01**, in the commit after the one that added this section. Both
`reset` walks use the shared recursion, and `reset --hard` now removes files the
target commit does not have -- which its own comment had claimed it did, above
code that removed nothing. Re-check with `ironvcs reset HEAD~1` in a repository
with a subdirectory, then `ironvcs status`; `a_plain_reset_leaves_status_working`
asserts it.

The paragraph above is left in the present tense it was written in, with this
note under it, for the reason §6 gives: this document has twice misled a reader
with a status sentence that was true when written. A lesson is worth keeping
after the bug is gone; a claim about the state of the world is not, unless it
carries a date and a way to re-check it.

### I wrote the release's favourite bug into the fix for it

Adding removal to `checkout` needed to know what the branch being left tracked.
I read HEAD inside `checkout_commit` and wrote a comment saying the caller moves
HEAD afterwards, so HEAD still named the old branch. That is true of one of its
three callers. The other two run `update_head` first, so HEAD already named the
target, the removal set was identical to the tree being written, and nothing was
ever removed -- including in the plain branch-switch case, which is the entire
point of the change.

Two things about how it was caught.

**The guard half worked.** The same commit extended
`refuse_if_work_would_be_lost` to cover deletions, and that half was correct, so
driving the refusal case produced exactly the right refusal naming exactly the
right file. A command that correctly refuses to delete something it was never
going to delete looks indistinguishable from a working feature. Had I checked
only the interesting case -- the guard -- I would have shipped a no-op with a
convincing test around it.

**Only driving all four cases caught it.** Removal, refusal, `--force`, and
untracked-left-alone. Two passed and two did not, and the two that failed were
the boring ones. §"Driving a fix is a better bug-finder than auditing for one"
already says this; the refinement is that it has to be *every* case the change
claims, not the one that was hard to write. The cases that need no cleverness
are where an ordering mistake hides, because nothing about them draws attention.

And the bug itself is the shape this release has found more than any other: an
assumption about call order that holds for one caller. §"A guard cloned, found,
documented, and fixed in one of its two copies" and §"The §6 lesson went
unlearned twice in one release" are the same thing. I have written that lesson
down three times in this document and then committed the bug. Writing it down
is not a defence.

The fix is structural rather than a corrected comment: the tracked set is
captured once in `execute_at`, above every path that switches, and passed in as
an argument. A requirement that is an argument is checked at each call site by
the compiler. A requirement that is a comment is checked by whoever reads it.

### A guard's question goes stale when the operation grows

`refuse_if_work_would_be_lost` walked the files a checkout would write and
compared each against the target and against HEAD. That was a complete and
correct question for as long as a checkout only ever wrote. The moment it also
deleted, the same correct code was answering half the question -- and it kept
reporting success, because every file it did examine really was safe.

Nothing about the guard changed or decayed. Its scope was defined by what the
operation did at the time, that definition was never written down as an
assumption, and the operation grew. This is a different failure from a guard
with a bug in it, and it is worth separating: a buggy guard gives a wrong answer
to the right question, and this gave a right answer to a question that had
quietly become the wrong one.

**When you widen what an operation touches, the guards over it are part of the
change, not context around it.** The practical test, which is cheap: list the
ways the operation can now lose data, and check each one appears in the guard.
Here that list went from one (overwrite) to two (overwrite, delete) and the
guard covered one.

### A fallback that names a real branch is not a default

Ten commands wrote the current branch with
`get_current_branch(..).unwrap_or_else(|_| "main".to_string())`. Read quickly
that is the most ordinary line in the file: a lookup, a sensible default. It is
the worst line in the release.

`get_current_branch` has exactly one failure mode -- HEAD is detached -- so the
fallback never ran in a neutral situation. It ran in the one situation where
the caller is deliberately not on a branch, and it answered by naming a
specific, real, usually-important branch. `ironvcs commit` on a detached HEAD
reported `"status":"ok"`, moved `main` to the new commit, and left HEAD alone:
`main`'s old tip reachable from nothing, the new commit reachable from nothing.

The generalisation is narrower and more useful than "avoid `unwrap_or_else`".
**A default is only a default if the value it supplies is inert. Ask what the
fallback value *is* in the world, and ask it in the case where the lookup
actually fails** -- not in the common case, where the fallback never runs.
`"main"` as a `String` is inert; `"main"` as a ref to move is a branch someone
else's work is on. This is the same shape as `§ What a default defaults *to* is
the whole severity`, two rounds earlier, and it was not recognised in time
because the earlier instance was a number and this one is a name.

The fix was already in the repository. `reset::move_head` -- the branch if on
one, `set_head_detached` otherwise -- had been private and correct since before
most of the eleven broken sites were written. That makes **five** instances this
release of a correct implementation sitting beside callers who wrote their own,
and in four of the five the correct one was reachable: public, or one `pub`
away. The pattern is specific enough to search for directly: when a defect is
about *how* to do something rather than *whether*, grep for the operation
before writing the fix, because the odds are better than even that this
codebase already contains it.

### A red gate is a finding, not a setback

`test_cherry_pick_commit` asserted the picked file is on disk after a
cherry-pick, and had passed since it was written. It passed because `checkout`
left the other branch's files behind: the file it found was one an earlier
checkout had failed to remove, not one cherry-pick wrote. `cherry-pick` and
`revert` had never written the working tree at all -- they wrote a tree, a
commit and a ref and stopped.

Fixing `checkout` removed the prop and the gate went red. That red gate is the
most valuable result of the round: no sweep had found this, and no reading of
`cherry_pick.rs` would have, because what is missing there is a call that was
never written.

Two notes for the next session. First, this is the **third** time in this
release that two defects cancelled inside a passing test, and the only one
where the test's own assertion settled the correct behaviour -- the test was
right and the code was wrong on both sides of it. Second, and the practical
part: **when a fix turns an unrelated test red, the first hypothesis is that
the test was passing for the wrong reason, not that the fix is wrong.** The
cost of getting that order backwards is high, because the cheap way to make the
gate green again is to revert the fix.

### A severity ranking taken from reading came out backwards

`serve.rs` parses request fields with raw
`.and_then(|v| v.as_bool()).unwrap_or(false)` while `mcp_serve.rs` and
`batch.rs` use typed accessors that refuse with `wrong_type`. Reading that, I
ranked the dropped *booleans* as the danger -- a silently-ignored `delete` or
`create` flag reads like a destructive operation waiting to happen.

Driven, the booleans are the safe ones. A dropped `create` makes `checkout`
look for an existing branch and refuse; a dropped `delete` falls through to
branch creation and hits the already-exists guard. Both refuse. Both then
misdiagnose: the caller is told the name does not exist, or that it is taken,
for a request that was neither.

The dangerous one is a dropped *string*. `POST /branch` with `{"name": 42}`
returns `{"status":"ok","command":"branch","action":"list"}` -- the non-string
name becomes `None`, which is also how "no name given" is spelled, so the
command switches to listing branches and reports success for an operation
nobody asked for. **A wrong type is only as dangerous as what the default
collides with.** `false` collided with a guard; `None` collided with another
valid request shape. I had the ranking from reading and the correction from
driving, which is now the fourth round in a row where that was the order.

### The duplication is easy to recreate while removing it

`prune_empty_parents` was written for `reset` in one round and copied into
`checkout` in the next -- by me, in the same release whose entire theme is
finding copies of correct code. Not from forgetting it existed: from it being
private to `reset.rs`, two files away, and a copy being four lines.

It is now `core::worktree::prune_empty_parents` and both call it. The lesson is
not "do not copy": it is that **the second use is the moment to move it, and
the second use is also the moment that feels least worth the detour.** Four
lines is below everyone's threshold for extracting a function, which is exactly
how the six copies of the tree walk got there.

### One string, two meanings, and the parser picked one silently

`HEAD^2` means the second parent of a merge commit in git. It meant two commits
back here. Both are defensible readings of the characters; what is not
defensible is choosing between them without saying so, because a caller who
copied the string out of git documentation gets a different commit and a
`"status":"ok"`.

This is worth separating from the ordinary parser bug it sat next to.
`HEAD~abc` resolving to `HEAD~1` is a defect on its own terms -- nobody wants
a typo to move a branch -- and any reviewer would call it one. `HEAD^2` is not:
the code does something precise and documented-in-its-own-terms, and it is
still wrong, because the string already had an owner. **When a syntax is
borrowed, the borrowed meaning is the specification, and a divergence is a
defect even when the local behaviour is self-consistent.** The repair is a
refusal rather than a reinterpretation: `HEAD^N` for N above 1 now names both
meanings and points at `HEAD~N`, which the two tools agree on. Guessing the
caller meant git would have been the same mistake in the other direction.

The practical test, cheap enough to apply every time: for each syntax this tool
accepts because git accepts it, write down what git does with it, and diff.

### The compatibility contract was only ever driven from the old name

`remote add origin ironvcs://192.168.1.50/repo` was refused. The same command
with `lit://192.168.1.50/repo` -- the same host, the same protocol, the
pre-rename spelling -- was accepted. `NetworkValidator::validate_url` tested
`url_parts.protocol != "lit"`, while `is_lit_url`, the function that decides
whether that validator is consulted at all, accepted both spellings.

So the rename's compatibility story was not merely incomplete, it was
inverted: the name the project writes was rejected and the name kept for
other people's config files was the only one that worked. And the refusal
reached the caller as `"message":"Operation failed"` with the two generic
suggestions, so nothing in the response identified the scheme, let alone
mentioned that the other spelling of the same protocol would go through.

The reason this survived is the useful part. A rename gets tested by asking
"does the old name still work" -- that is the thing felt to be at risk, it is
what the compatibility table in `§ -2` is a list of, and every one of those
checks passes while a path like this one is wrong. **A compatibility check has
two directions and only one of them is the one you worry about.** For each
entry in that table, the new name has to be driven through the same code path
as the old one, and preferably through the path that *enforces* something,
because that is where a name is compared rather than merely carried.

Two more things in the same module, found by looking once the first was known.
The LAN host allowlist loads from `~/.litconfig` -- no extension, so a third
filename distinct from both entries of `core::layout::USER_CONFIG_FILES` -- and
after the rename it had no new-name path at all: the one file in which a
network policy is written down was reachable only under the old name. Two of
its messages pointed the reader at that name as well. The fix gives it
new-name-first precedence, the way the other user config already had.

### The sixth and seventh copies, and the one that was already found

The release's running theme reached seven. `checkout::is_object_hash` -- full
hex length, with a comment explaining that the object store resolves no
prefixes, so a short hash is never found -- was private to `checkout.rs` while
the three revision resolvers accepted any sixteen-or-more hex characters and
then failed with `REF_NOT_FOUND`, whose suggestions send the caller to look at
branch and tag listings for what was plainly a commit prefix. It is now
`ObjectHash::is_valid_hex` and `checkout` calls it too.

The seventh is still open and is the clearest case yet, because neither copy is
hidden: `mcp_serve.rs` and `batch.rs` each hold their own `wrong_type`, `flag`,
`text`, `required_text` and `count`, in the same crate, written for the same
purpose. They have already drifted -- `batch::wrong_type` interpolates the
caller's *value* into the error where `mcp_serve::wrong_type` interpolates only
its *type*. `serve.rs` has neither copy and parses the same fields raw.

A note for whoever collapses them, because it is the kind of thing that turns a
tidy-up into a regression: both existing `suggestions()` arms for these errors
tell the caller to use `tools/list`, which exists only over MCP. Sharing the
messages without making those arms surface-neutral would start telling HTTP and
batch callers to run a method their transport does not have.

### The `else` arm is where a fail-open default hides

`detect_transport` had four branches and an `else`. The four tested for a
scheme; the `else` returned `Local`. So "I did not recognise this" and "this is
a filesystem path" were the same answer, and `gopher://192.168.1.50/repo` was
handed to `PathBuf::from` and `canonicalize()`.

What makes this worth a section rather than a line in the changelog is how
ordinary it looks. There is no wrong comparison, no missing check, no stale
assumption. Every branch is correct. The defect is the *shape*: one of the four
possible answers was also serving as "none of the above", so the two could
never be told apart. The repair is one line of classification -- `Local` is now
chosen for `file://` or for a string with no `scheme://` at all -- plus a fifth
variant for the case that previously had nowhere to go.

**When a classifier's last arm is a value rather than an error, check whether
that value is a real answer somewhere else.** If it is, the classifier cannot
fail, which sounds like robustness and means every unrecognised input is
silently relabelled as whatever that arm says. `Local` was a real answer. So
was `"main"` in the detached-HEAD class, and `1` in the `HEAD~` parser, and
`None` in `POST /branch`. That is four instances this release of the same
sentence: *the default collided with a meaning something else already had.*

The cost of the collision is paid somewhere else, too, which is why it survived
so long. `remote add` reported success; the failure surfaced at the first
`fetch`, as an opaque `GENERAL_ERROR`, in a different command on a different
day. A guard that refuses at the moment of the mistake is worth more than a
correct failure later, and the fix refuses at `remote add`.

### A refusal that no caller can reach is not a fix, and I wrote that down wrong

The `validate_url` scheme fix is correct and tested, and nothing reaches it.
`validate_url` has exactly one call site, and that call sits inside an
`is_lit_url` test, so a non-native URL never arrives. The useful half of the
change is that `ironvcs://` is now *accepted*; the new refusal is defensive.

I had written the changelog entry as though a caller would see that refusal --
"names both accepted spellings and has a `suggestions()` arm", true of the code
and misleading about the behaviour. It was corrected only because driving a
`gopher://` URL to check the refusal returned `"status":"ok"` instead, which is
how I learned the path was unreachable. **Verifying a fix is the cheapest way
to find out whether the thing you fixed was on a path at all** -- the same
lesson as `§ Driving a fix is a better bug-finder than auditing for one`, one
step further back: driving did not find a new bug here, it found that my
description of the old one was wrong.

The general form, for a codebase with this much defensive code in it: a guard's
reachability is part of the claim. "I added a check" and "callers now get a
better error" are different statements, and only the second one needs a call
path.

### Identical responses to different questions

`GET /api/v1/diff?ref1=A&ref2=B` returned a response byte-for-byte identical to
`GET /api/v1/diff` with no parameters. The route passed `false, None, None` to a
function taking `word_diff, ref1, ref2`, so the two named commits were
discarded and the working-tree diff came back with `"status":"ok"`.

This is the worst member of a family this release has found repeatedly, and the
ranking is worth keeping. When `POST /branch` dropped a wrongly typed `name` it
at least returned `action:"list"` -- a different field, something a careful
caller could notice. Here there was nothing: same status, same shape, same
field set, different question answered. **An argument that is dropped silently
is bad; an argument whose dropping leaves the response indistinguishable is
worse, because no amount of care at the call site can detect it.** Worth asking
of any defaulted argument: if this default is used, does the response differ
from the one the caller expected in any way they could see?

### A sweep whose ratio is the finding

The error-message sweep returned 424 authored messages with 303 matching no
`suggestions()` guard, and was candid that it had not hand-verified them and
that many were not `LitError` at all. Three hundred unverified sites is not a
work queue, and treating it as one would have been the trap.

The number that matters is the ratio in `src/commands`: 284 messages, 223
unreadable. Four out of five authored messages in the directory holding every
command cannot be read by a caller, and nothing about writing one tells the
author so. That reframes the recurring `suggestions()` defect from "people keep
forgetting the arm" into "the mechanism's default is wrong" -- and a default
that is wrong four times in five is not a discipline problem, which is the
conclusion `§ The third missing-suggestions() arm, and why discipline is not
the fix` reached about three instances and did not follow far enough.

So the entry in `CHANGELOG.md` proposes inverting it: an error carries its own
caller-facing text, and sanitization becomes opt-in for messages that really do
leak internals. That touches every construction site, which is why it is
recorded rather than done. **A delegated sweep that returns a number too large
to act on has still earned its cost if the number changes what you think the
problem is.**

### A predicate built from `contains` is a guess about a format

`is_ssh_url` tested `contains('@')`, `contains(':')` and `!contains("://")`.
Read as English it is reasonable: an SCP-form remote has a user, a host and a
colon, and no scheme. Read as a predicate over real strings it is a sieve with
the wrong holes, because `E:/repos/my@project` satisfies every clause.

The lesson is not "test more carefully". It is that **`contains` asks whether a
character occurs anywhere, and a format cares where it occurs.** Every clause
in that expression was positional in intent and non-positional in code. The
replacement says the positions out loud -- the `@` before the colon, nothing
path-like in the user part, no drive prefix -- and is longer for it, which is
the honest cost of describing a format instead of sampling it.

Two practical notes from fixing it. First, the same predicate existed twice,
here and inline in `parse_ssh_url`, and the two are never called with the same
input, so narrowing one and not the other would have left the detector and the
parser disagreeing with nothing to reveal it. A test now pins both directions:
anything the detector calls SSH, the parser accepts, and anything it refuses,
the parser refuses. Second, the fix is a deliberate *narrowing* of the existing
clause rather than a rewrite to git's rule, so it can only ever classify fewer
strings as SSH. For a predicate guarding a transport choice, a change that can
only reject more is reviewable in a way that a change which might accept more
is not.

### The survey I was right not to act on

The partial-application sweep came back with forty-three loops that apply a
side effect per iteration and can exit partway. Treating that as a work queue
would have been a mistake, and the reason is worth keeping because the next
sweep will look similar.

Most of those loops write to the object store, and the object store is
content-addressed. A run that stops halfway leaves unreferenced objects that
`gc` collects; re-running writes the identical hashes. That is not a partial
application in any sense a caller can observe -- it is a resumable one. The
same holds for the per-chunk upload loops in all three transports, which send
objects before refs, so an interruption leaves a remote with objects nothing
points at: untidy, harmless, and the correct order.

So the shape "side effect in a loop with an early exit" is not the thing that
matters. **What matters is whether re-running is equivalent to never having
run.** Content-addressed writes pass that test; ref writes do not, which is why
the only genuinely open items in the survey are `import_git` writing refs one
at a time and `migrate_encryption` rewriting them per prefix. Forty-three down
to two, and the two need a ref transaction that does not exist.

Three of the forty-three were already honest in their own comments --
`rotate_key` saying that past a certain line "there is no way back to a
consistent repository by unwinding, what recovers it is finishing", and
`worktree`/`stash` both documenting that reading every blob first does not make
the write phase atomic. Finding those reassuring rather than alarming was the
useful part of reading all forty-three: a known non-atomic operation that says
so is in a different category from one that does not.

### An ordering that is right on two paths and wrong on two

`checkout` has four paths to a switched tree. Two call `update_head` before
`checkout_commit`; two call `checkout_commit` and set HEAD after. Nothing marks
the difference and nothing enforces either.

The order matters for exactly one case: a working-tree write that fails
partway. HEAD-first leaves HEAD naming the target with files still partly the
old branch, so `status` reports the difference as the caller's own uncommitted
modifications -- it looks like local work, and a caller acting on that reading
could commit a half-switched tree. HEAD-last leaves HEAD where it was and
`status` describes the damage against the commit it is actually still on.

Two things make this worth recording beyond the fix. It is in code I changed
earlier this same session, and I did not notice: the four paths are far enough
apart in one function that the inconsistency reads as detail rather than
disagreement. And it is a two-line change *only because* of the earlier
structural fix -- `checkout_commit` was made to take `previously_tracked` as an
argument rather than read HEAD itself, so moving the HEAD write is now safe by
construction. **A fix that removes a hidden dependence on call order pays for
itself the next time the order turns out to be wrong**, which here was an hour
later.

### Three test modules, three wrong guesses

`transport.rs`, `ssh.rs` and `ai.rs` have test modules named
`absence_wording_tests`, `absence_wording_tests` and `local_fallback_tests`. I
wrote `mod tests {` as the patch anchor for all three and all three failed.

Trivial on its own, and worth a line because of what the habit costs: each
failure was a patch script that applied some hunks and then stopped, leaving
the file half-edited until I re-ran the remainder. The count-asserting patch
helper makes that safe -- nothing is written unless the anchor matched -- but
safe is not free when the anchor is in the middle of a sequence. There are
thirty-odd test modules in `src/` and roughly half carry a descriptive name
rather than `tests`. **Read the module name before writing the anchor**, or
anchor on something that does not vary.

### The test was wrong, not the fix

Driving the AI-provider refusal, the first run returned `GENERAL_ERROR` with
the generic suggestions, which looks exactly like a `suggestions()` arm that
does not match -- the defect this release has shipped repeatedly. I had already
started reasoning about match-arm ordering when the simpler explanation
surfaced: my test repository had no staged changes, so `ai commit-message` was
failing before it ever read the provider. With a staged change the refusal
arrives as `CONFIG_ERROR` with all four suggestions.

**When a verification fails, the fixture is a likelier suspect than the fix** --
the fixture is newer, was written in one pass, and nothing has tested it. The
tell here was available and I missed it for a minute: a provider defect should
not produce the *same* error for a valid provider, and the valid-provider run
in the same batch had also failed. Two runs failing identically for different
configurations is a fixture problem, not a behaviour problem.

### An explanatory comment is code with no test, and mine rotted in an hour

This release's comment style is unusual: long notes that name call sites, count
them, and explain what used to be wrong. They have been worth it -- several
defects were found by reading them against the code. They also create a failure
mode the terse style does not have, and a sweep for it caught me twice in the
same session.

Two comments in `checkout.rs` said "three callers" and "one of the three
paths". There are four. I wrote both, earlier in this same session, and then
wrote a third saying "one of its three callers" in the fix for the very
ordering problem the miscount was describing. The count was right when the
first comment was written and a later change added a path; nothing connects the
two, because a comment that counts things has no compiler.

The lesson is not to stop writing them. It is that **a comment making a
checkable claim is code with no test**, and the claims most likely to rot are
exactly the ones that make the comment useful: counts of call sites, names of
callers, assertions about what runs before what. Three mitigations, in order of
how much they cost:

- Prefer a claim the compiler keeps honest. `ObjectHash::HEX_LEN` interpolated
  into a message cannot drift; "192 hex characters" written out can, and did.
- Prefer "every caller" to "two of the three callers". The quantifier survives
  a new call site; the count does not.
- When a count really is the point, make the sentence say why, so a reader who
  finds it wrong knows what the right repair is. "Two of four move HEAD first"
  is a fact about today; "HEAD must move after this, and here is what breaks
  otherwise" is a rule, and a rule can be checked against any number of paths.

The third is what the fixed comment now does, and it is also why the fix was
worth making uniform rather than documenting the split: after the change all
four paths move HEAD last, so the comment has no count in it to go stale.

### A unit in a help string is a claim about bytes

`--threshold` was documented as "Size threshold in bytes (default: 10MB)" for a
default of `10 * 1024 * 1024`. That is 10 MiB, which is 10,485,760 bytes, not
10,000,000. A caller sizing a file against the documented figure is off by
485,760 bytes -- enough to put a file on the wrong side of the threshold and
have the tool disagree with its own documentation about why.

Small, cheap to fix, and recorded because the class is not small: this is the
same shape as the `ObjectHash` comment that said 128 characters for a 192
character hash, and in both cases the prose was the thing a reader would build
against. **In a help string, write the number the code uses, not a rounded name
for it.** The fix is `10 MiB, 10485760` -- the unit for humans and the integer
for anything that has to match.

### I edited source while a gate was running

Mid-way through gating the `checkout` reordering I applied two text edits -- a
help string and a comment -- to files the running suite had already compiled.
Nothing broke, because both were comment-level, but the gate that completed
does not cover the tree I was about to commit, and `cli.rs` has a test module
that asserts on documented command surface, so "comment-level" was not as safe
as it felt.

The rule I had been following all session and broke here: **the tree that gets
committed is the tree a gate ran on, start to finish.** An edit during a gate
silently converts a green result into a green result for something else. The
cost of getting it right is one more gate; the cost of getting it wrong is a
commit whose evidence does not apply to it.

### A test that asserts a literal passes forever

`test_merge_fast_forward` checked three things: `resp.merged`,
`resp.fast_forward` and `!resp.has_conflicts`. All three are written as
literals in `merge.rs` -- `merged: true`, `fast_forward: true`,
`has_conflicts: false`, on the line that builds the response. The test asserted
that `true` is `true`, and it passed for the entire life of a defect in which a
fast-forward merge changed no files whatsoever.

This is the finding of the vacuous-test sweep, and it is sharper than the
headline count. The sweep reported 107 tests in `tests/commands/` whose only
assertions are `is_ok`, `is_err` or a liveness check. Treating that as a work
queue would be wrong -- `is_err` on a refusal is often exactly the contract,
and a command that returns `Ok` has, at minimum, not panicked. **What makes a
test vacuous is not the shape of the assertion, it is the assertion's
relationship to the code: a field read from a source literal cannot fail, so
asserting it tests the compiler.** By that rule the three merge assertions were
worth nothing, and `assert!(result.is_err())` on a refusal is worth something.

The two sweeps of this round intersect at exactly one point and the pair is the
lesson. One sweep traced every count and boolean in a response back to the
write that was supposed to justify it, and found that merge's did not exist.
The other asked which tests could not fail, and found the test for that same
command. **One sweep found the defect; the other explained why 726 passing
tests did not.** Neither question would have found it alone.

The practical rule for this codebase, since so many responses are built from
literals: a test for a command that writes something must assert on the thing
written -- bytes on disk, an index entry, a path in a commit's tree -- and not
on the response's description of it. The response is the claim under test.

### A guard that declines must not return what a guard that passed returns

`add_file` skipped metadata-directory paths with `return Ok(());`. Its
signature was `Result<(), LitError>`, so "I declined" and "I staged it" were
the same value, and both callers incremented a counter on it. `add
.ironvcs/config` answered `files_added: 1` having staged nothing.

The fix is a type change, not a logic change: `Result<bool, LitError>`, and the
callers count when it is true. Worth recording because the broken version reads
perfectly well -- a guard clause with an early `Ok(())` is an idiom, and the
caller incrementing after a `?` is an idiom, and the defect is only in the
space between them. **When a function can decline, the decline has to be
visible in its return type**, or every caller is free to invent what silence
meant.

This is the sixth kind of false claim this release has fixed and the cheapest
to prevent: the count was not computed wrongly, it was computed from a value
that could not carry the answer.

### A predicate on an absolute path judges the machine, not the repository

The same guard checked `file_path.components()` for a metadata directory name,
where `file_path` is absolute. So a repository at `E:/.lit/innerrepo` matched
on every file it contained: `add` staged nothing, reported `files_added: 1` for
each file, and `status` went on listing them as untracked. Nothing in any
output mentioned the path.

The location is not contrived. This tool's own user-level directory is `~/.lit`
or `~/.ironvcs`, so a repository kept anywhere under it was bricked by its own
address. A vendored checkout or a test fixture inside such a tree does the
same.

**A path predicate has to name the root it is relative to.** The relative path
is the one that describes the repository; the absolute path describes the
machine, and the machine is not what the rule was about. The fixed version
strips the repository prefix first, which also moves the only failing operation
in the function to its top.

Same shape as the `is_ssh_url` lesson earlier in this release, one level up: the
`contains` predicate asked whether a character occurred anywhere when the
format cared where, and this one asked whether a component occurred anywhere
when the rule cared which root it was under. Both read correctly as English.

### A stop condition that is right exactly when the work is a no-op

`rebase` walked back from HEAD until it reached the stop commit by identity,
and was handed the upstream *tip* as that stop. Read as English this is
reasonable: replay everything since the upstream. The tip is an ancestor of
HEAD only when the branch has not diverged -- and a branch that has not
diverged is a branch with nothing to rebase. So the stop condition was correct
in precisely the cases where the loop had no work, and wrong in every case
where it did.

That is a shape worth naming, because it defeats the ordinary defence. A
smoke test passes: rebase a branch that is simply ahead of its upstream and the
answer is right. The defect appears only on divergence, which is the entire
reason the command exists. **When a guard is correct on the degenerate input,
testing the degenerate input tells you nothing.**

The failure mode was also the worst available. Not an error, not a refusal: the
walk ran to the root and returned the whole history, which was replayed on top
of the upstream and committed. Three shared commits came back as six, each
duplicate a real commit with a real hash and a plausible message. There is no
later check that would notice, because duplicated history is well-formed
history.

Two things in the fix are deliberate. The stop is now the merge base, so it is
an ancestor by construction rather than by luck. And `collect_commits_since`
refuses when it reaches the root without finding the stop -- a condition that
can no longer occur, which is the point of adding it: **the input that used to
yield a silently wrong answer now yields a refusal**, so if the invariant is
ever broken again it surfaces as an error instead of as corrupt history.

### `--abort` was the one command that had to restore, and restored a pointer

`rebase --abort` wrote the branch ref back to its original commit and reported
"HEAD restored to original position". The ref was restored. The working tree
and index were not, so the files the abandoned rebase had produced stayed
exactly where they were.

Worth recording separately from the other three tree-write omissions in this
release because of the asymmetry in cost. A missing restore in `merge` or
`rebase` leaves a caller in a state they did not ask for. A missing restore in
`abort` leaves them there *after they asked to be returned*, and the message
told them they had been. An undo that reports success and undoes a pointer is
worse than no undo, because no undo is honest about what the caller still has
to clean up.

The general form: **a command whose contract is "put things back" has to be
tested against the thing, not the bookkeeping.** The ref was the bookkeeping.

### The duplicate gets written because the original is private

Three times in two days, in this release: `core::diff::collect_tree_files` had
a hand-rolled twin; `merge` grew a private `get_commit_tree_hash` and `rebase`
needed the same function one commit later; the test helper `paths_in_commit`
was written for `merge`'s regression tests and wanted by `rebase`'s within the
hour.

None of these was a failure of discipline. In each case the author needed a
four-line function, looked for one, did not find one in a public place, and
wrote it -- which is the correct local decision every single time. The second
copy is created by the *visibility* of the first, not by the care of the person
writing it.

So the cheap intervention is not "search harder before writing a helper". It is
**to put a helper somewhere public the first time, even when there is exactly
one caller.** A private four-line function in a command module is a near-certain
future duplicate; the same function in `core::worktree` costs one `pub` and a
doc comment. The two added this round, `commit_tree_hash` and
`restore_to_commit`, were both extracted on their second caller, which is one
caller later than it should have been.

The expensive version of this lesson is already recorded above: the
`collect_tree_files` twin and the `reset::move_head` copies drifted apart
before anyone noticed they were copies, and drift is what turns a duplicate
from redundancy into a defect.

### `skip_serializing_if` is half of a round trip

`FileMergeResult::conflicts` had `#[serde(skip_serializing_if =
"Vec::is_empty")]` and no `#[serde(default)]`. That is a type which can be
written and cannot be read: the writer omits the field, the reader requires it.
`merge` wrote `conflicts.json` and `resolve` could not open it, so a merge
conflict made the repository unusable -- and because a second `merge` is
refused while that state exists, correctly, the broken command became a dead
end rather than a nuisance.

The attribute is not wrong. Omitting an empty list is a reasonable thing to
want. What is wrong is adding half of a symmetric pair, and the asymmetry is
easy to miss because **each attribute reads as a complete thought on its own.**
`skip_serializing_if` says "leave it out when empty" and that sentence is
finished; nothing in it suggests a second attribute is outstanding. The rule
worth keeping is mechanical: `skip_serializing_if` and `default` go in
together, and a `skip_serializing_if` with no `default` is a defect on sight,
without needing to know who reads the file.

Two things about how it was found. It did not show up in any sweep of counts or
claims, because nothing lies here -- the refusal `resolve` produced was
accurate and its suggestions were good. It showed up by *driving the workflow
to its end* instead of to its first success, which is also how the merge and
rebase tree-write defects surfaced. And the minimal proof was the cheap part:
adding `"conflicts": []` to each entry by hand, changing nothing else, and
watching the same invocation start working. **A one-field edit to the data is a
stronger diagnosis than any amount of reading the deserializer.**

### Thrown-away work is a data-loss bug waiting for a caller

`merge_trees` computed a complete merged entry set -- non-conflicting paths
merged, additions from both sides included, conflicted paths holding ours as a
placeholder -- and then discarded the tree whenever conflicts remained, on the
reading that an unfinished merge has no tree.

That reading is defensible and the consequence was not: `merge`'s conflict path
had nothing to stage, so the index never learned about the incoming files, and
`resolve --finish` built its commit from that index and dropped every file that
existed only on the merged branch. The tool had enumerated those files in
`conflicts.json` as `added` moments before losing them.

The general shape: **a function that computes the right answer and then
returns `None` is indistinguishable, at the call site, from one that could not
compute it at all.** The caller has no way to tell "there is no tree" from
"there is a tree and I
decided you did not want it", so it writes the code for the first reading. If
the work is already done, hand it over and let a separate flag say what state
it is in -- which is what `has_conflicts` was already doing, and why every
consumer kept working unchanged when the tree became unconditional.

### My own gate was the weak link twice

Two false signals from the gate script in two rounds, both of them the
release's own theme turned back on my tooling.

First, the summary line printed `passed=0` beside `test_rc=0`, because the awk
field index pointed at the word "passed" instead of the number before it. The
suite was green; the count was a fabrication. Second, a `FMT_DIRTY` run
continued into clippy and tests and exited 0, so the overall result read as a
pass unless the first line was read.

Neither corrupted anything, because in both cases I summed the log directly
before believing the summary. That is the only reason to record them: **the
check that guards a commit needs to fail louder than the thing it checks.** A
summary that can disagree with its own log, or a gate stage that can fail
without failing the gate, is a claim about the tree that nobody verified -- the
same defect class this release has spent nine commits removing from the tool.
Subsequent gates exit non-zero on a dirty format.

### A refusal that names a remedy is a claim about that remedy

`tx begin` refused with "Another transaction is in progress. Use `tx rollback`
to abort it." The message was well-phrased, pointed at a real command, and was
wrong: `rollback` read the transaction state with `?` before reaching the code
that clears the lock, so on a missing or corrupt state file it failed exactly
like `commit` did, and nothing could clear the lock at all.

This release has added a great many `suggestions()` arms on the principle that
a refusal should tell a caller what to do next. The defect here is the other
side of that principle and it is easy to miss while adding them: **naming a
remedy asserts that the remedy works from the state the caller is actually
in.** The suggestion was true of a healthy transaction and false of every
transaction that needed it, which is the only time anyone reads it.

So the check that matters is not "does this advice name a real command" but
"does this advice work from *here*". That is a driving question, not a reading
question. Three commands, run in the order a stuck caller would try them,
answered it in under a minute; no amount of reading the message would have.

A related rule the fix follows: **a command whose contract is "abort" must not
fail on the state it is aborting.** Rollback now reads the log best-effort and
clears the lock regardless, and says the log was unknown rather than claiming
it was empty -- an unreadable log is not an absence of one. `commit` still
refuses, because committing asserts the work is accounted for and an unreadable
state is not evidence of that. Refusing is fine when something else can get you
out; the defect was that nothing could.

### A comparison in one direction, and a premise that stopped anyone looking

`status` built its staged list by iterating the index and asking whether HEAD
disagreed. That finds additions and modifications and cannot find a path that
HEAD has and the index does not, because no such path is ever visited.

The omission was documented, with a reason: nothing removes a path from the
index, there is no `rm`, so a staged deletion cannot arise. The reasoning was
sound about `rm` and false in general -- the case arises when something moves
HEAD *forward* and leaves the index behind. Which is what `merge`, `rebase` and
`resolve --finish` all did, and what `reset --hard <old>` followed by
`reset --soft <new>` still does with two ordinary commands.

The comment is the interesting part. An undocumented gap invites someone to
check; **a documented gap with a plausible justification actively discourages
it**, because the reader's question has already been answered. I read that
comment earlier in this release while fixing the staged-versus-tracked defect
two lines above it, accepted the reasoning, and moved on. It took finding three
separate data-loss defects downstream to come back.

What would have caught it: the justification was a claim about *every way the
index can diverge from HEAD*, derived from one way it cannot. A premise that
broad deserves the same scepticism as a count of call sites -- and the same
remedy, which is to state the rule rather than the survey. "Nothing removes a
path from the index" is a survey of today's commands. "The index and HEAD can
disagree in both directions, and both are reportable" is a rule.

### The sweep whose value was a clean negative

The serde round-trip sweep looked for `skip_serializing_if` without `default`
across all of `src/` and found exactly one instance: the one already fixed. No
`serde(skip)`, no `deny_unknown_fields`, no `untagged`. Nothing to do.

Worth recording because the temptation after a cheap, productive sweep is to
read a null result as a wasted one. It is the opposite: the `conflicts.json`
defect was severe enough that "are there others" was the first question worth
asking, and the answer closes the class. **A negative result from a mechanical
sweep is a bound on a risk**, and bounds are what let the next round stop
worrying about something. The ones that are wasted are the sweeps whose
question an opinion could have answered.

### A fix is how a duplicated rule turns into a bug

The `swarm`/`intent` lease divergence is the cleanest example this release has
produced of why duplication matters, because the duplication was harmless
until someone did the right thing.

Two files each had a private `lease_file_name`. Identical, both correct. Then
one was found to be non-injective and was fixed to hash the path. That commit
was good: it closed three wrong answers. It also silently severed the lease
system in half, because the other copy was not in the diff and nothing
connected them. From then on `intent` and `swarm` leased the same path into
different files and each reported success.

So the risk of a duplicated rule is not that both copies are wrong. It is that
**a correct change to one copy is indistinguishable from a bug in the pair**,
and the author of that change has no way to see it: the fix was local, tested,
and complete by every measure available at the call site.

What would have caught it: nothing at the time of either write. The only
remedy is structural, and it is the rule already recorded for the `restore`
helpers -- make a helper shared at its *first* caller, not its second. That
goes double for a rule governing a file on disk: the file is the contract, and
a contract with two authors has no author.

The witness is worth noting separately. `swarm lease-list` printed two
unexpired leases on one path, held by different agents, and called it
`2 lease(s)`. A reporter that can display a state the system is supposed to
make impossible should say so rather than count it -- the same lesson as
`status` answering `clean: true` over a repository whose index had been left
behind. Listed under loose ends.

### A Result is a claim about the body, and the caller cannot check it

The write-ahead log's base64 decoder returned `Result` and had no `Err` in it.
The two call sites that used it had already been written with correct error
arms, reporting "Failed to decode WAL for ..." -- arms that could never
execute. Nobody had been careless: the recovery path was written against the
signature, and the signature was a lie.

That is the general shape and it is worth stating on its own. A type signature
is the one piece of a function a caller is entitled to trust without reading
the body, which is exactly why a signature that overstates is more dangerous
than a missing check. The missing check leaves the caller suspicious. The
overstated signature makes the caller confident and then hands it garbage.

The mechanical sweep that found it asked a question with a yes/no answer --
"which functions return `Result` and contain no `Err`, `?`, or `map_err`?" --
over 606 candidates, of which 40 survived the filter and were read by hand.
That is the kind of question worth delegating: the answer cannot be an
opinion, and the filter does the work that reading 606 bodies would.

### Five copies agreed; the sixth was the one that mattered

The same sweep's context made the severity legible. Five copies of
`base64_encode`, four byte-identical. Five of `base64_decode`, four of which
validated. The divergent copy was the one on the recovery path -- the single
place where accepting bad input destroys data rather than merely producing a
wrong answer.

No mechanism put the bad copy there deliberately. It is simply that
duplication converts one author's single mistake into a lottery, and this
lottery was drawn on the file-restoring path.

Worth recording what the unification nearly got wrong. The four validating
copies skip all ASCII whitespace; the WAL copy skips only CR and LF. Taking
the "stricter" filter would have looked like tightening a decoder and would in
fact have rejected wrapped base64 that the network callers accept today.
**When collapsing N copies into one, the union of accepted inputs is a fact to
establish, not a detail to tidy.** I also nearly wrote into the new module's
documentation that the four good copies rejected their own encoder's padded
output -- they do not. A diff had hidden the `b'='` arm because it was
identical, and I had read the absence of a line from a tool that only prints
differences.

### stderr is not a disclosure channel

Earlier in this release I found several commands that could not do part of
what they were asked and said so only on stderr, and I fixed them by adding
careful, well-worded `eprintln!` warnings. The comments explaining why are in
my own voice.

That was half a fix, and the wrong half. This tool's stated purpose is to be
driven by agents, which read the JSON response and never see stderr. So those
warnings were written, reviewed, and delivered to nobody -- including the one
saying that a commit the user believes is signed carries no signature.

The lesson generalises past this codebase: **a disclosure is only a disclosure
on a channel the recipient reads.** Deciding what to say is the easy half; the
channel is the half that determines whether saying it accomplished anything.
When the audience changed from a human at a terminal to a program parsing a
response, every stderr warning in the codebase silently became a no-op, and
nothing in the type system or the tests noticed.

The remedy was cheaper than the diagnosis: all 59 response types converge on
one envelope and one render function, so the field goes there and every
command gets it at once. Note the symmetric trap, which I nearly walked into
while fixing it -- rendering the warnings into the JSON path only, and leaving
the human path blind.

### The channel is the cheap half; the producers are the audit

Adding `warnings` to the envelope touched two files and gave all 59 response
types the field at once. Connecting the producers touched twenty, and that
asymmetry is the whole lesson. Having the channel tells you nothing about
whether anything uses it. For one commit this crate had a warnings field that
no command could ever populate -- which is indistinguishable, from a caller's
side, from the stderr-only state it replaced.

So the producers are where the work was, and finding them was a sweep for
`eprintln!` in code that returns a response. What the sweep turned up, besides
the twelve sites fixed, is a category worth keeping separate: the long-lived
processes. `serve`, `mcp_serve`, `server` and `watch` print to stderr too, and
for them that is right -- a daemon's stderr *is* its log, and it has no
response to attach anything to. "stderr is not a disclosure channel" is a
claim about request/response commands, and stating it without that boundary
would have sent me rewriting a dozen correct call sites.

### The compiler is a better enumerator than I am

Twelve response types needed the field, and thirty-two literals construct
them. I could have grepped for `Response {` and worked through the hits, and I
would not have known what I had missed.

Instead the field went on the structs first, and `cargo build` printed the
list -- thirty `error[E0063]` for the first eleven types, each with a file and
a line, and two more when `ConvergeResponse` was added later. Every one then
got a decision: the local sink, or `Vec::new()` with a reason (returns before
the sink exists; the function has no producer; a dry run releases nothing).
That distinction is the part a default would have destroyed. `#[derive(Default)]` or a `..Default::default()`
would have compiled all thirty immediately and silently dropped warnings at
the five or six sites that needed the sink, and nothing would ever have
failed. **A field whose wrong value compiles is a field you have to be made to
fill in.**

### A flattened envelope makes every duplicate field a wire defect

`CommandOutput` carries `warnings` and `#[serde(flatten)]`s the response into
the same JSON object. I gave the response structs the same
`skip_serializing_if` attribute the envelope has, which would have emitted
`"warnings"` twice in one object on every command that produced one. Serde
does not complain; `serde_json` does not complain; the output still parses,
and which copy a reader sees depends on its parser.

Worth generalising: with a flattened envelope, the inner and outer types share
one namespace, so every field name on the inner type is a potential collision
with the outer one and the type system will not say a word. The fix is that
the inner field is `#[serde(skip)]` -- it exists to hand the value to the
envelope, not to appear beside it.

### "Wire it up" was the wrong instruction to follow literally

The config module had fifteen documented keys and no reader. The obvious task
was to connect them. Doing that first would have shipped a regression: the
user-facing `security.fips_mode` defaulted to `false` while the two crypto
structs that act on it both default to `true`. Connect them in that order and
every user without a config file silently loses FIPS mode -- a security
control weakened by the change whose purpose was to make it reachable.

The general shape: **an inert setting carries no evidence that its default is
right.** Nothing had ever read it, so nothing had ever disagreed with it, so
the wrong value had never cost anything and had never been noticed. The moment
a reader appears, every one of those defaults becomes live at once. So the
order has to be: audit the defaults against the behaviour the code already
has, then connect.

### Two types, because a file is a set of statements and a value is not

One struct served as both "what a file says" and "what the settings are", and
it failed at both jobs for the same reason. Deserializing required every field,
so a file naming one key did not parse -- and the failure was then dropped by
an `if let Ok(..)`, which is how three of four realistic partial files came to
be silently discarded in their entirety. Merging had to guess which keys the
file had mentioned, and used "differs from the default" as the proxy, which for
a bool can only express the non-default value.

Both of those are the same missing distinction: **`None` and "the default
value" are different facts, and a type that cannot hold the difference will
invent one.** With `PartialConfig` (all `Option`) for files and `LitConfig`
(no options) for the resolved value, partial files parse for free, layering is
"each `Some` wins", and the question "did the file say this?" has an answer
rather than a heuristic.

Worth noting what the heuristic cost beyond bools: the hand-written merge
covered 11 of 15 fields, so four keys could not be overridden at all. A flat
list of `if` statements is exactly the kind of code where an omission is
invisible, because every line present looks correct.

### A permissive parser on a security setting

`config set` parsed every boolean as `value == "true" || value == "1"`. So
`config set security.fips_mode flase` stored `false` and returned `ok`. The
permissiveness was presumably meant as convenience, and on a setting named
`color` it would be. On a setting that selects whether cryptography is
restricted to approved algorithms, "anything I don't recognise means off" is
the one behaviour that must not be the default.

There is no general rule that parsers should be strict. The rule is narrower
and more useful: **a parser whose failure mode is a silent `false` must not be
used where `false` is the unsafe answer.**

### Finding the bug before the feature made it live

Two defects in the configuration write path were found while wiring `config
set`, and neither was reachable before: `save_global` wrote to a filename the
loader does not prefer, and both save functions serialized the whole resolved
config. Both had **zero callers**. They were not bugs yet; they were bugs
waiting for their first caller, which this commit was about to be.

That is the same shape as the `fips_mode` default in the previous commit, and
it is worth stating as a rule. **Code with no callers has never been
contradicted.** Nothing has disagreed with it, so nothing has flagged it, so
its errors are intact and complete. Wiring it up is the moment every one of
them goes live simultaneously. So the order is: read what you are about to
call, fix what it gets wrong, then call it -- and not the reverse, however
much the instruction sounds like "just connect it".

### The error code was the disclosure channel

`config set security.fips_mode flase` was correctly refused and reported as
`{"code":"GENERAL_ERROR","message":"Operation failed"}`. The authored message
named the offending value; `user_message()` is a fixed `&'static str` per
code, so it reached nobody. My first instinct was that this was the bug.

It is not, or not here. That the authored sentence never reaches a caller is
the crate's deliberate disclosure policy, with `IRONVCS_DEBUG=1` routing
internals to a secure log. Changing it is a cross-cutting decision about
information disclosure and does not belong in a commit about reachability.

What *was* wrong was the code. `InvalidInput` already existed for "a value
that is not of the shape the route requires", and its suggestion text already
says `error.details.names` holds the field at fault -- and `details` *is*
surfaced. So the channel for naming the bad key was already built and this
command was not using it. The fix was choosing the right variant, not
loosening the policy. **When the message cannot be sent, check whether the
protocol already has a field for the fact.**

### What the unit tests could not see

Ten command tests passed against a writer that produced this:

```toml
lfs = { enabled = true }
```

Valid TOML, reloads correctly, round-trip test green. It is also a top-level
inline table in a file people edit by hand, and a duplicate-key error waiting
for the first person to add a `[lfs]` header themselves. Indexing a missing
key in `toml_edit` creates an inline table; a real section needs
`entry(..).or_insert_with(toml_edit::table)`.

No assertion I would have thought to write would have caught that, because the
property violated was not correctness -- it was "a human will open this file".
Driving the binary and **looking at the artifact** caught it in one command.
That is the second time this release that running the real thing found what the
suite could not, and both times the giveaway was output I read rather than
output I asserted on.

### The cheapest setting to connect turned out to be unconnectable

`lfs.enabled` looked like the easiest win in the file: a boolean, obviously
meant to gate large-file storage. It is not connectable at all, and the reason
generalises.

There is no automatic large-file path for it to gate. `add`, `commit` and all
of `core` never mention LFS; a file becomes a pointer only when someone runs
`lfs track` or `lfs migrate`. So the only candidates for the gate were those
two explicit commands -- and gating them on it would be backwards. A caller
who types `lfs migrate` has asked for it directly; refusing because a setting
they never wrote defaults to `false` makes an explicit instruction lose to an
implicit one.

**A flag that gates nothing is better than a flag that countermands the
command line.** The same reasoning retired `performance.parallel_io`,
`threads` and `auto_pack_threshold` from this commit: `rayon` is declared in
`Cargo.toml` and used in no source file, and there is no automatic packing
anywhere, so "connecting" them means writing the feature. They are documented
as unread, with the reason, rather than shipped as knobs that appear to work.

### A control that proves nothing

The first drive of `performance.lfs_threshold` produced identical output in
all three cases -- default, configured, and overridden -- which looked like the
setting not being read at all. It was the test that was wrong. `should_migrate`
is `size >= threshold || matches_lfs_pattern(..)`, and the fixture had run
`lfs track '*.bin'`, so the pattern short-circuited the threshold in every
case including the control.

Worth recording because the failure was *indistinguishable* from the bug I was
looking for. The thing that separated them was reading the predicate rather
than re-running the experiment. A control only isolates the variable you think
it isolates, and an experiment where every arm agrees is as likely to mean the
fixture pins the outcome as it is to mean the input is ignored.

### Validating a setting against the code that will act on it

`merge.default_strategy` is a `String`, so `config set merge.default_strategy
octopus` succeeded. Nothing was wrong *yet*: no command read the setting. The
moment this commit connected it, that stored word became a repository where
every merge fails with an error that never mentions the configuration.

So validation had to land in the same commit as the wiring -- connecting a
setting without it would have been shipping a known trap. The implementation
question was where the vocabulary lives. A `const VALID` list of the three
words in `config.rs` would have been the sixth instance of the seam this
release keeps closing, so `validate_value` calls
`MergeStrategy::from_str` instead. Adding a strategy there cannot leave the
check behind, and the load-time warning gets to list the valid strategies
without `config.rs` knowing them.

### A constructor that cannot say "like this one, but changed"

Four commands rewrite a commit, and all four destroyed its metadata. The
tempting reading is four oversights. It is one: `Commit::new` takes tree,
parents, author and message, and a rewrite needs *those four plus whatever
else the source carried*. With no way to say that, each caller enumerated the
fields it remembered -- and they remembered different ones. `amend` kept
message, author and parents; `cherry-pick` kept only the message.

The fields they all forgot were the two added most recently. That is the
shape: **a hand-copied field list is correct only on the day it is written,
and every field added afterwards is silently dropped by all of them.** So the
fix was not to add `metadata` in four places; it was to make preservation the
default and give the next field one place to be added.

Worth noting what `rewriting` refuses to carry, because "preserve everything"
would have been wrong twice. A signature covers contents that just changed, so
copying it manufactures a commit that claims to be signed and cannot verify.
And `timezone` describes an instant; a rewrite stamps a fresh UTC timestamp,
so carrying `-0700` onto it would make `export-git` write an offset that does
not describe the time beside it. Preserving timezone looked like more of the
same fix and would have replaced a silent loss with a false statement.
Timestamp, timezone and `committer` are one decision about Git fidelity on
rewrite, not three fields to patch one at a time.

### My survey was incomplete, and the compiler found the rest

I classified the `Commit::new` call sites by reading them, concluded there
were ten, and listed five as rewrites. Building after the change surfaced
three I had never seen -- `reword`, `squash` and `resolve` -- and `reword` was
a rewrite with exactly the same live data loss as `amend`.

The lesson is not "read harder". It is that a grep for a constructor name
plus a judgement about each hit is a hand-maintained list of the same kind I
had just finished criticising. Enumerating the call sites again *after*
changing the constructor, and justifying each remaining `Commit::new` as a
genuinely new commit, is what closed it: `commit`, `merge`, `resolve`'s
merge-continue, `converge` (three), `revert` and `snapshot` all create a
commit that stands in for nothing.

`squash` is left alone on purpose. It folds N commits into one, so there is no
single source to inherit from, and picking the newest or unioning them are
both defensible and both write provenance nobody asked for. Recorded as a
decision rather than guessed at.

### The setting whose default was the opposite of the only sane behaviour

`merge.auto_resolve` was next on the list to connect, and connecting it would
have been the worst change in this release. Its documented meaning -- "attempt
auto-resolution before reporting conflicts" -- is already what every recursive
merge does unconditionally. So honouring the key means `auto_resolve = false`
switches three-way merging *off*, and the stored default is `false`.

Wiring it as instructed, against its own default, would have turned every
cleanly mergeable file in every repository into a conflict.

This is the third time this release that an inert setting's default turned out
to be wrong -- after `fips_mode` and `save_global`'s filename -- and it is the
sharpest version, because here the default is not merely unverified but
actively contradicts the behaviour the system depends on. **An inert setting
carries no evidence that its default is right**, and the instruction "connect
the configuration" is not authority to make the code obey a value nobody has
ever tested.

The tell was asking what the setting would *select* rather than where to read
it. There were only two candidate meanings and both were already spoken for:
"merge what can be merged" is unconditional, and "pick a side" is
`default_strategy`. A key with no remaining behaviour to choose is not
unfinished plumbing.

### Documentation that cannot be used is worse than none

The config blocks in DESIGN.md and ONTOLOGY.md documented keys that do not
exist -- `core.hash_algorithm`, `agent.batch_mode`, a whole `[server]` section
-- and ONTOLOGY.md presented the airgap, network and encryption files as
sections of `config.toml`. Because the key set is closed, copying either
block refused the user's entire file. Not the invented key: the file.

So the docs were not merely out of date. Following them produced a
configuration where *nothing* applied, silently until this release, since the
warning that reports it is itself two commits old. The fix was to extract the
blocks and run them through the binary -- the same check the README block got,
which is the only reason the README was already correct.

Worth adopting as a habit: **a documented configuration block is executable,
so test it.** Three of three in this repository were wrong, and all three
failures were invisible to every test in the suite.

### Two probes that proved nothing

Twice in this round a check came back clean and meant nothing. A loop over
`$doc.md` had the variable mangled by shell escaping, so the file was never
written and "warnings: 0" described an empty configuration. And a loop
counting struct fields reported `metadata_schema: 102`, a number with no
possible explanation, which meant the probe was broken rather than the finding
interesting.

Both were caught by the result being *implausible* rather than by rechecking
the method. The habit that catches them is cheap: a negative control in the
same harness. Appending one invented key to the rewritten block and watching
the parse error appear is what turned "warnings: 0" from an assumption into
evidence.

### The same defect, documented in one module and silent in its twin

`identity::ucan` opens with thirty lines explaining that its `sign`/`verify`
pair is not a signature scheme, why the obvious fix makes it worse, and that
the defects are latent only because nothing calls them. `identity::did` has
the same scheme, the same three defects, and said nothing at all.

So the drift this release keeps finding between two pieces of code deriving
one contract has a documentation form too: **a warning that applies to two
modules and lives in one is a warning that half the readers will not see.**
A reader who started at `did.rs` -- the module whose name suggests it owns
identity -- would have found a `verify` method, no caveats, and no reason to
look at `ucan.rs` first.

Nothing about the crypto changed here. Writing the disclosure was the work,
and it is worth more than a partial fix would have been: the tempting
one-character change to `verify` turns a function that always fails into a
MAC that anyone holding the public key can forge with. A broken primitive
that refuses everything is strictly safer than a working-looking one with no
asymmetry.

### A test whose name was the only thing asserting the behaviour

`test_sign_verify` signed, checked the signature was non-empty, and carried a
comment admitting verification does not work. It had been green for the
entire life of the defect.

The replacement asserts that `verify` *rejects* a signature the module just
produced, and its failure message tells whoever fixes the scheme to delete it
on purpose. That is the useful shape for a known defect: pin it, name it for
what it does, and make the eventual fix fail loudly rather than quietly
making the test meaningless.

### A stale binary is a control that proves nothing, three times running

Checking the new permissions on `did.json` showed an ACL identical to an
unrestricted control, and `AreAccessRulesProtected = False`. That reads
exactly like `restrict_to_owner` being a no-op on Windows -- a far more
serious finding than the one I was working on.

It was a stale executable. The edit was to `save_identity`, and the last
`cargo build` predated it; `cargo test --lib` rebuilds the lib, not the
binary, so `ironvcs did generate` ran the previous build. Rebuilding showed
`Protected=True` with a non-inherited owner-only ACE, against a control
file in the same repository still showing `Protected=False, inherited=True`.

This is the third check in this session that came back clean and meant
nothing -- after a shell-mangled path that never wrote its file, and a field
count of 102 that no reading of the code could produce. The pattern is worth
naming: **a check is only evidence once something in the same harness has
been made to fail.** Each time, that was the step that separated a broken
probe from the bug it was imitating. It costs one extra command.

Worth adding: before trusting a result from the binary, confirm the binary is
newer than the edit. `cargo test` and `cargo build` do not build the same
artifacts.

### A pass-through cipher is the wrong primitive for a key

`EncryptionManager::encrypt` returns its input unchanged when
`config.enabled` is false. For objects that is exactly right: it is what lets
one code path serve an encrypted and an unencrypted repository, and the
caller does not have to care. For the identity's private key it is the
opposite of right, because the caller does have to care -- the whole question
`did generate` has to answer in its `warnings` is whether the key on disk is
protected, and a function that silently declines to encrypt cannot be asked.

So `encrypt_identity` does not call `encrypt` and hope. It reads
`encryption.enabled` itself, returns an `IdentityStorage` discriminant saying
which of the two things it did, and -- when encryption is on -- checks that
the bytes coming back actually carry the version byte before the rename. That
last check looks redundant next to the `enabled` test two lines above it. It
is not: it is the one assertion that would survive someone later changing how
`enabled` is resolved, and the failure it guards against is a `did.json` in
plaintext with the command reporting it encrypted.

The general shape, since this is the third time this release that a default
has had to be chosen between "convenient" and "honest": **a function that can
decline to do its job must tell the caller it declined.** A `Result<(), _>`
cannot. `Result<IdentityStorage, _>` can.

The control was to replace `encrypt_identity` with the naive version -- call
`encrypt`, return `Encrypted` -- and run the four fast identity tests against
it. Three failed: the plaintext repository reported its key as encrypted, the
locked repository wrote one instead of refusing, and migration claimed to
have encrypted a key it had not touched. The fourth, which refuses an
unparseable `did.json`, passed, correctly: it does not depend on the
encryption decision at all. A control that fails everything is as
uninformative as one that fails nothing.

### Encryption at rest and owner-only permissions are different claims

The ACL work earlier in this release closed finding I-1 for `did.json`, and
the changelog entry said so while recording that encrypting the key was still
outstanding. Those are not two sizes of the same mitigation. A DACL protects
the key from another account on a running machine and protects it from
nothing else: not a stolen disk, not a backup, not a repository copied onto
shared storage. Keeping the two claims separate in the notes is what made it
obvious that the second one was still open after the first had shipped.

`migrate-encryption` is where the gap was visible from the outside. It walked
objects, refs, HEAD, the index and packs, reported the repository as
encrypted, and never looked at `.ironvcs/identity/`. The response now carries
`identity_encrypted` and the message names it, so the command's own output is
the record of what it covers.

### An observation I recorded as driven, and had not driven

The changelog said a passphrase the complexity policy rejects "leaves no
identity directory at all". I believed it because I had watched `did generate`
fail with a rejected passphrase and seen no identity, and I wrote it down as
driven evidence. A read of the code says otherwise: `save_identity` called
`create_dir_all` before `encrypt_identity`, so a refused write left an empty
`identity/` behind. Driving it again confirmed the directory, empty, with the
refusal correctly reporting that nothing had been encrypted or changed.

What I had actually observed was the *absence of a key*, which is what I was
looking for, and I generalized it into a claim about the directory I never
checked. That is a specific and repeatable way to be wrong: **the evidence
answers the question you asked, and the note you write down answers a
broader one.** The fix is mechanical -- when recording driven evidence, state
the predicate that was actually tested, not the one it suggests.

The code moved rather than the claim. An empty `identity/` holds no key, so
it is not a leak; it is a false signal, and this tool is read by agents, for
which the directory existing is the evidence that `did generate` has been run.
Leaving an empty one behind invites the reading that an identity was created
and then lost -- an open-ended investigation in place of "run the command".
`encrypt_identity` now runs before `create_dir_all`, so a refusal leaves the
repository indistinguishable from one where nobody ran the command, and the
test asserts the directory's absence rather than only the file's.

Worth noting how it was caught: a delegated read-only audit of the
documentation diff against the code. Three of the things it flagged were a
contradiction of this kind, a count that was right when written and wrong two
tests later, and one claim about `Display` that was itself mistaken -- the
remap it found is in `error_code`, not `Display`, which really is
unconditional for `General`. A reviewer that gets one of three wrong is still
worth running when the two it gets right are claims the author cannot see
past.

### A refusal nobody can read is not a refusal

Two of the six identity tests written at that point failed, and both failed
the same way:
the assertion looked for the authored refusal text and got `Operation
failed`. `Display` sanitizes every `LitError::General` to a fixed phrase by
design -- the authored message stays in `internal_message()` for the secure
log -- so the careful wording in `encrypt_identity` and
`migrate_identity_encryption` was reaching a log file and nothing else.

This is the same defect this release has already fixed for bisect, remotes,
transactions, rebase conflicts and undo, and I reintroduced it while writing
the code whose whole purpose is to tell the caller what state the key is in.
Writing the message is not the work; routing it to `suggestions()` is. The
arms are in `errors.rs` now, and the tests assert on `err.suggestions()`
rather than on `format!("{}", err)`, which is the only one of the two a
caller ever sees.

Worth stating as a rule, because it is not obvious from reading either file:
**in this codebase an error message is a log entry until it has an arm in
`suggestions()`.** A reviewer cannot tell the difference by looking at the
construction site, and neither could I.

The thing that caught it was asserting on the text at all. An assertion on
`is_err()` would have passed, and the first person to hit a locked encrypted
repository would have got four words.

### Why one test took eight minutes, and what it says about the gate

Running a single pre-existing encryption test directly took 8m22s, which read
like a hang until the control -- a test in the same file that needs no key --
came back in 0.05s. Key derivation is PBKDF2 at 600,000 iterations, and a
debug build pays that in minutes where a release build pays a fraction of a
second. Nothing is wrong; this is most of why `command_tests` takes the best
part of an hour.

It is also a thing a test fixture can be designed around. The derived-key
cache is keyed on the key file and the passphrase, not on the repository, so
the five identity tests that need a key share one key file and pay for one
derivation between them rather than one each -- while still getting a
`TempDir` apiece, so they share no repository state. The other two never
unlock anything: one runs with encryption off, and one refuses before it
reaches the cipher. The pre-existing fixtures deliberately do the
opposite, because what they are testing is that two repositories do *not*
share a key; both choices are right for what they assert.

The transferable part is the first bit: **a test that is slow for a reason
you have not identified is indistinguishable from one that is hung**, and the
cheapest way to tell them apart is to run the fastest test in the same file.

### Loose ends

Found while connecting the configuration and fixing the rewrite paths, none
of them fixed:

- ~~**`reword --target <commit>` is accepted and ignored.**~~ **Resolved (2026-12-17):**
  `reword::execute` now resolves `--target <rev>` via `core::revision::resolve`,
  walks first-parent history from `HEAD` to the target, rewrites the target
  commit with the new message, and replays all descendant commits on top while
  preserving trees, authors, and metadata. Non-ancestors and intervening merge
  commits are refused cleanly with curated `suggestions()` and no ref movement
  (pinned by `tests/commands/reword.rs`).
- ~~**`squash` discards the metadata of every commit it folds in.** Unlike the
  rewrite paths this is not an oversight to patch: there is no single source
  commit, so taking the newest, the oldest or the union are all defensible.
  Needs a decision, not a fix.~~ **Resolved (2026-12-17):**
  `squash::merge_squashed_metadata` now preserves metadata across folded commits
  using chronological (oldest-to-newest) shallow JSON object union where newer
  commits win on key collisions (preserving distinct annotations from every
  folded commit for `search --metadata`, keeping a single value verbatim,
  falling back to newest for non-object JSON, and falling back to
  `agent.default_metadata` only when no folded commit carries metadata). Also
  fixed squashing back to the root commit so `parents` becomes `[]` instead of
  retaining the root commit as its own parent.
- ~~**Timestamp, timezone and `committer` are not preserved across a rewrite.**
  `Commit::new` stamps a fresh UTC time, so an imported Git commit that is
  rebased or amended can no longer re-export to the same Git hash, which is
  the one thing `timezone` exists for. These three are one decision about Git
  fidelity and have to move together; see `Commit::rewriting`.~~ **Resolved
  (2026-12-17):** `Commit::rewriting` now preserves `timestamp`, `timezone`,
  `committer`, and `metadata` together across `amend`, `reword`, `rebase`, and
  `cherry-pick` (while still clearing `pq_signature`), so imported Git commits
  retain their exact date/timezone/committer provenance on re-export. Pinned by
  `tests/commands/metadata_preservation.rs`.
- ~~**The MCP server exposes 31 tools against 55 ontology commands.** `lfs` is
  among the missing, so `ai` describes commands no MCP client can call. The
  exact size of the gap has not been verified -- the two lists need
  reconciling the way the config key spaces now are, with a test.~~ **Resolved
  (2026-12-17):** Added all 14 missing operational MCP tools (`ironvcs_remote`,
  `ironvcs_bisect`, `ironvcs_lfs_track`, `ironvcs_lfs_migrate`,
  `ironvcs_import_git`, `ironvcs_export_git`, `ironvcs_tx_begin`,
  `ironvcs_tx_commit`, `ironvcs_tx_rollback`, `ironvcs_swarm_register`,
  `ironvcs_swarm_list`, `ironvcs_swarm_lease_acquire`,
  `ironvcs_swarm_lease_release`, `ironvcs_swarm_lease_list`; 46 tools total)
  plus `MCP_OMITTED_COMMANDS` for the 11 intentionally CLI/process/operator-only
  or unified-alias ontology entries, pinned by
  `every_ontology_command_is_either_exposed_or_deliberately_omitted` and
  `omitted_commands_exist_and_are_disjoint_from_exposed_tools` in
  `src/commands/mcp_serve.rs`. Also fixed stale ontology capability descriptions
  for WAL-backed `transactions` and `init --encrypt`.
- ~~**`content_type.rs` carries a per-content-type `lfs_threshold`** written in
  dozens of literals (256 KiB to 50 MiB, `None` for many types) and read
  nowhere. Dead data that reads as authoritative.~~ **Resolved (2026-12-17):**
  `lfs::execute_migrate` now consults `effective_lfs_threshold` with clear
  precedence: explicit `--threshold` > detected `ContentType::lfs_threshold`
  (including repository-registered custom types loaded via
  `content_type::load_types_for_repo`) > global `performance.lfs_threshold`
  (default 10 MiB), while also passing real 24-byte header prefixes to
  `is_model` so magic-byte models (e.g. GGUF) remain natively chunked. Pinned by
  `tests/commands/lfs.rs`.

Two things found while closing the `checkout` item, both worth keeping in mind
as patterns rather than as fixed bugs:

- **The eighth instance, and the one that bit me twice.** `LitError`'s `Display`
  sanitizes every `General` to "Operation failed", so a message is invisible
  unless `suggestions()` has an arm matching it. Six states had carefully
  written messages that no caller had ever seen. I then shipped the `checkout`
  refusals with the same defect *in the same session*, caught only because I
  ran the real binary rather than trusting the unit tests -- the tests asserted
  on `internal_message()`, which bypasses the sanitization entirely. **If you
  add an error whose message is meant to be read, add the `suggestions()` arm
  in the same change, and verify it through the binary.** A test that reads
  `internal_message()` proves nothing about what a caller sees.

- **A comment was the authority for a constant, and it was wrong.**
  `ObjectHash`'s doc comment said hashes are 128 hex characters; they are 192.
  I took the number from the comment, and the result rejected every real hash.
  The length is now `ObjectHash::HEX_LEN`, pinned by a test against a hash the
  code produces. Prefer deriving a fact from the code over copying it from
  prose next to the code.

- `ironvcs.nervosys.ai` is published in output as of this release and must
  serve two documents: the ontology namespace (`/ontology/v1#`, `/ontology/vcs#`)
  and the JSON-LD API context (`/api/v1/context.jsonld`). `lit-vcs.dev`, the
  2.x ontology namespace, should keep resolving or redirect for as long as
  2.x-written responses are being read.

  Both are under the company domain deliberately. A namespace under a
  per-product domain has to migrate again at the next rename, and every
  migration leaves a prefix that can never be unpublished — the cost of
  getting this wrong compounds, which is why it was worth changing before the
  release rather than after.

  The JSON-LD context URL has no compatibility path, because the name it is
  replacing never worked: 2.x published `lit.nervosys.com`, and the company
  domain is `nervosys.ai`. That host is not ours to redirect. Worth checking
  whether anything else in this repository inherited the same `.com` typo
  before it reaches output — the ontology and the API context were the two
  places that published a hostname, and both are now correct.
- ~~`checkout <name>` does not fall back to `refs/remotes/<remote>/<name>`~~ --
  **done.** A bare name resolves against the remote-tracking refs; one match
  creates the local branch, `<remote>/<branch>` checks out detached, and a name
  two remotes claim is refused rather than guessed.
- ~~**`rebase` has no conflict resolution, and now refuses instead of guessing.**~~
  **Resolved (2026-12-17):** `rebase` now performs full 3-way file merging
  (shift-safe base-interval text auto-merging for non-overlapping edits plus
  nested mode-preserving trees), pauses cleanly on real conflicts (overlapping
  text edits, binary/model divergence, add/add, modify/delete, and
  delete/modify) by persisting `<metadata_dir>/rebase/state.json`, staging the
  partial merged tree, writing standard conflict markers to UTF-8 text files,
  and returning `RebaseResponse { has_conflicts: true, paused_commit, conflicts }`.
  Conflicts can be settled programmatically via
  `resolve <file>|--all --strategy=ours|theirs` or manually by editing out
  conflict markers and staging with `add <file>`, then resumed across multiple
  commits via `rebase --continue` or `resolve --continue` (or cancelled cleanly
  via `rebase --abort`). Pinned by `src/core/merge.rs` and
  `tests/commands/rebase.rs`.
- ~~`clone` has no `--branch`, `--rev` or `--depth`.~~ **Resolved (2026-12-17):**
  `ironvcs clone` (CLI, `execute_with_options`, ontology, and `ironvcs_clone`
  MCP tool) now supports `--branch` (`-b`), `--rev` (detached HEAD at branch,
  tag, or full commit hash), and `--depth <N>` (shallow clones across local,
  HTTPS, SSH, and `ironvcs://` transports with `<metadata_dir>/shallow`
  boundaries respected by `log` and `verify`). Pinned by `tests/commands/clone.rs`
  and `tests/commands/server.rs`.
- ~~No machine credential: there is no long-lived, revocable, read-scoped token,
  so an automated cloner stores a username and password and logs in per clone.
  Session tokens expire (900 s idle, 8 h lifetime).~~ **Resolved (2026-12-17):**
  `src/server/token.rs` and `ironvcs server token create|list|revoke` (plus
  `/api/v1/admin/tokens` REST routes) provide long-lived, revocable, role-scoped
  machine tokens (`ivcs_tok_...`, 256-bit CSPRNG, SHA-512 hash-only persistence
  in `tokens.json`). Tokens default to `reader`, cannot hold `admin`, are capped
  at `min(token.role, owner_live_role)` on every request, survive interactive
  session timeouts, and honor live CLI/API revocation and owner disable/removal
  on the next request. Pinned by unit tests in `src/server/token.rs` and live
  HTTP tests in `tests/commands/server.rs`.

---


## -1. Cryptography moved to IronCrypto (2026-10-12, 2.0.0)

### PBKDF2 regression resolved (2026-12-16)

IronVCS and the desktop lockfile now use IronCrypto 0.11.0. On the same
Windows machine, a release build of PBKDF2-HMAC-SHA512 took a median of
297 ms with 0.11.0 and 558 ms with 0.2.24. Each measurement used 600,000
iterations, a 16-byte salt and a 32-byte output. We alternated versions,
discarded one warm-up pair and timed five more pairs.

Both versions and .NET Rfc2898DeriveBytes produced identical bytes for
the input in `key_derivation_matches_legacy_ironcrypto`. Keep that test
when changing the KDF so existing key files remain readable.

### What is verified

| | |
| --- | --- |
| `cargo test` (lib + integration) | **548 pass, 0 fail, 1 ignored** |
| `cargo clippy --all-targets -- -D warnings` | **clean** — and it recompiled `litvc 2.0.0`, which is the only way to know a clippy run was not a cached no-op |
| `cargo fmt --check` | clean |
| Primitive-by-primitive cross-check against the crates removed | **byte-identical, both directions** |
| 1.8.0 and 2.0.0 binaries against each other's repositories | **both directions read, and the ML-DSA tag verifies across** |

That last row is the one that matters, and it is worth saying what it means
rather than that it passed. Before removing anything, one binary depended on
both libraries and compared them: PBKDF2-HMAC-SHA512 at 600k, SHA3-512,
SHA3-256, SHA-256, SHA-512, HMAC-SHA256 and HMAC-SHA512 produced identical
bytes; AES-256-GCM produced an identical `ciphertext || tag` and each opened
the other's output; and ML-DSA-87 verified across the boundary three ways
(PQClean signs → IronCrypto verifies; IronCrypto signs over a PQClean secret
key → PQClean verifies; IronCrypto keygen and sign → PQClean verifies).

ML-DSA-87 was the one worth measuring rather than reasoning about. FIPS 204
frames the message as `0x00 || len(ctx) || ctx || M`, and an implementation can
be internally consistent, pass its own round-trip test, and still interoperate
with nothing — "both are FIPS 204" is not the same claim as "the bytes match."
It happens that they do, with an empty context, which is why no stored
signature needed migration. The probe lives in the scratchpad, not the repo;
rebuilding it means a crate depending on both `pqcrypto-mldsa` and `ic-mldsa`,
which is a thing to do once rather than keep.

### What stayed, and why it is not an oversight

- **`blake3`.** Every object ID IronVCS has written is `sha3_512(data) ||
  blake3(data)`. IronCrypto has BLAKE2, not BLAKE3; substituting would rename
  every object in every existing repository. It also brings `cc` and so a C
  build step, which is now the only one in anything IronVCS's own cryptography
  touches.
- **`sha1`.** A Git object ID *is* a SHA-1 digest. `import-git` and
  `export-git` cannot interoperate without computing one, and IronCrypto
  declines to implement SHA-1 at all — the right call for a library, and not
  one IronVCS gets to make for Git's format. Nothing in IronVCS's own formats uses it.
- **`zeroize`.** `ic_core::Zeroizing` covers byte buffers but its `Zeroize` is
  a no_std subset with no derive macro and no `String` impl. IronVCS uses
  `#[derive(Zeroize)]`, `ZeroizeOnDrop` and `Zeroizing<String>`. Swapping the
  derive for hand-written drops would risk behaviour for nothing.

`subtle` is gone — `ic_core::ct::verify` replaced all six call sites, and it
returns `false` on a length mismatch where `subtle` required the caller to
check first. Net dependency change: 26 crates removed, 7 added, 264 → 245.
`pqcrypto-internals`' C build script went with them.

### Two defects this found, neither of which a test would have caught

- **`lit did generate` was seeded from `/dev/urandom` with no error path.** On
  Windows that file does not exist, so it fell through to hashing a timestamp,
  a thread id and a process id — searchable by anyone who knows roughly when
  the identity was made. On Unix a failed read left the seed all zeroes, giving
  every identity on the host the same key. The existing tests assert the DID is
  non-empty and the keypair round-trips, which both paths satisfy. This is the
  fifth instance in this repository's notes of a green signal measuring
  nothing, and the shape is the same every time: the test asserted that
  *something* came back, never that it was unpredictable. The replacement test
  to want here is two generations differing, which is now what
  `two_keypairs_are_distinct` does for ML-DSA and what `crypto::random`'s tests
  do for the DRBG.
- **`crypto::fips` claimed an SP 800-90A DRBG and called the OS CSPRNG.** The
  header had said "DRBG (NIST SP 800-90A Rev. 1)" since 1.0; the code was
  `OsRng.fill_bytes`. An OS CSPRNG is a good entropy source and not an
  SP 800-90A construction, and nothing ran the health tests the specification
  asks for. There is now one HMAC_DRBG per process in `crypto::random`, and it
  refuses a seed whose bytes repeat.

### What `#[non_exhaustive]` cost, in case it is ever reconsidered

1.8.0's changelog promised this for a major and it is done: all 68 structs in
`src/response.rs` plus four in command modules. The thing not obvious in
advance is that **`src/main.rs` is a separate crate from the library**, so the
binary was building ten of those types with struct literals in 36 places and
every one of them broke. The fix was a `new(action, message)` constructor with
`.with_details(..)` and one identifying setter per type — generated by a small
macro in `response.rs` — and the 36 sites read better for it, since `action`
and `message` are always present and the rest was `None` written out. If
another output struct is added, give it a constructor at the same time.

`new` takes `String` rather than `impl Into<String>` deliberately: every call
site already holds an owned string, and the generic form made
`"literal".into()` ambiguous at all 36 for no gain.

### The one piece of cryptography that did not move

TLS. `tiny_http`'s `ssl-rustls` feature pins `rustls` 0.20, which predates the
`CryptoProvider` interface `ic-rustls` plugs into by about four years. So
`ring` 0.16 is still in the tree with its C and assembly, and it is now the
only C left in anything cryptographic IronVCS links. Moving it means replacing the
HTTP server's TLS termination outright or moving to IronSocketLayer — a larger
change than swapping a primitive, and a decision about the server, not about
cryptography. `docs/SELF_HOSTING.md`'s proxy pattern remains the answer for a
deployment that must demonstrate validated cryptography in transit, and
`src/server/tls.rs` says so in the code as well as the docs.

---

## 0. Self-hosting (2026-09-17)

### What has been verified, and what has not

| | |
| --- | --- |
| `cargo test --lib` | **all pass** (181 tests) |
| `cargo test --test command_tests -- server::` | **all pass** (21 tests, real server on a real socket) |
| `cargo clippy --all-targets` | **clean**, no warnings |
| `cargo fmt --check` | clean |
| The manual walkthrough, `docs/SELF_HOSTING.md` §6 | **run by hand 2026-09-22**, every step as documented |

Worth knowing why that last row matters on its own: the integration tests drive
the *library* — `bind` and `run` — so until that walkthrough, the CLI path had
never been executed. Clap parsing, `lit server user add`, and `lit server serve`
with its nine flags would have compiled cleanly with a typo in the dispatch and
failed only in front of whoever tried it first.

The security surface is exercised end to end: the banner before authentication,
forged and expired tokens, role enforcement, routes that fail closed, lockout,
the account lifecycle, revocation by both routes it can travel, and the audit
log's attribution. Those tests are in `tests/commands/server.rs`, and they are
the thing to keep honest — they are the only place a route wired to the wrong
check would be caught.

Repository routes are covered as of the `execute_at` work: the commands now
take an explicit repository root, so the server serves the one it was handed
rather than whichever the process's working directory resolves to. The test
holding that is `a_repository_route_reads_the_repository_it_was_given`, which
writes a marker into the served repository and asserts the response reflects
it — so the old behaviour fails rather than passing quietly.

Two environment traps cost most of a day here and will cost it again:

- **`Access is denied. (os error 5)` across unrelated modules, and `LNK1104:
  cannot open file 'C:\...\Temp\lnk{...}.tmp'` from the linker.** Both are one
  cause: a sandboxed shell that can create directories under `%TEMP%` but not
  files. Point `TMP` and `TEMP` at a writable directory and both go away —
  `cargo test --lib` went from 44 failures to zero on that change alone. Read
  the *full* linker message before concluding anything; `LNK1104` was misread
  here as a held file lock, and build processes were killed for nothing.
- **`Blocking waiting for file lock on build directory`.** rust-analyzer runs
  `cargo check` continuously against the same target directory. Retry, or run in
  the background. Do not kill its processes; a separate `CARGO_TARGET_DIR` does
  not help either, because a cold build needs MSVC `cl.exe` for the C build
  scripts in `ring` and `blake3` (`pqcrypto-internals` was the third until
  2.0.0 removed it; see §-1).

If this suite starts failing in a broad permission-shaped pattern again,
suspect the environment before the code,
and re-run with `--test-threads=1` to tell them apart.

### What was added

`src/server/` (`auth`, `session`, `banner`, `audit`, `tls`) and
`src/commands/server.rs`, behind a new `lit server` CLI. `lit serve` is
untouched and still the loopback development server. The control mapping is
`docs/NIST_800-171.md`; deployment is `docs/SELF_HOSTING.md`.

Six defects were found and fixed along the way, the first three in code that was
harmless while `serve` bound loopback only and stopped being harmless the moment
it could be hosted:

1. The body size cap was bypassable with chunked transfer encoding, before
   authentication.
2. The rate limiter's client table grew without bound.
3. The account store was read once at startup and written back on every login,
   so a CLI `disable` against a running server reported success, did nothing,
   and was then erased.
4. Even once (3) was fixed, a session still carried the role it was minted with
   and was never re-checked, so a revoked account kept its open session for up
   to eight hours. Every request now re-checks the account behind its session.
5. `UserStore::save` used a fixed `users.json.tmp`. Two processes administering
   one store — a case (3) deliberately added support for — would overwrite each
   other's half-written file and race on the rename. The name now carries the pid.
6. `UserStore::save` never called `allow_replacement` before its rename, though
   that helper exists in `crypto::encryption` for exactly this and
   `EncryptionKey::save` calls it: Windows refuses to rename onto a file it
   considers read-only, which is what the previous save's restriction leaves.

**§6's lesson held up four separate times, which is the real finding here.**
That lesson was: when a class of bug is fixed, grep for the pattern rather than
fixing the instance.

- (3): the store had a careful write-temp-restrict-rename `save` and no notion
  that anyone else might write the same file.
- (4): fixing (3) made revocation *recorded*; it took a second look to notice
  that recorded is not *enforced*.
- (5) and (6) are the sharpest, because the pattern was **already written down
  in this repository**. `EncryptionKey::save` does the atomic-replace dance
  correctly and calls `allow_replacement`; `crypto::agent` was fixed in 1.6.0 to
  write-restrict-rename for the same reason. A new `save` was then written from
  scratch, next to both of them, repeating the bug they had each already fixed.

The generalisation for whoever is next: when you write a function whose shape
matches one that already exists here — anything that writes a secret to disk,
restricts it, and renames it into place — go and read the existing one first.
There are at least three now, and they did not converge on their own.

### What is known-open

- **Resolved (2026-12-17):** `disable`, `enable`, `role`, `password`, and
  `unlock` are now exposed over `/api/v1/admin/users/<name>/...` (`POST` for
  `disable`/`enable`/`unlock`, `POST|PUT` for `role`/`password`, plus `GET
  /api/v1/admin/users/<name>`), all Admin-gated with `ACCOUNT_CHANGE` audit
  records (passwords are never logged), live session termination on
  `disable`/`password`, and live session role sync on `role`.
- IronVCS's TLS is `rustls`, **not FIPS-validated**. The at-rest cryptography is.
  Both serve `https://`, so the difference is invisible from outside — which is
  why it is stated in `src/server/tls.rs` as well as in the docs.
- No MFA, no CUI marking. Both are documented as customer responsibility.
- A residual lost-update race between two processes administering one store.

### Decided: the per-request `stat` stays

Re-checking the account store on every request costs one `fs::metadata` call,
and an earlier draft left open whether that wanted a cache under load. It does
not, and the reasoning is worth keeping so it is not reopened by instinct.

Every authorized request already performs a SHA3-512 digest for the session
lookup, JSON parsing, and an audit append — file open, write, HMAC-SHA256,
close. A warm `stat` on NTFS is a single syscall in the low microseconds; the
audit append on that same request costs strictly more. Caching would therefore
trade immediate revocation, which is the entire point of the check, for less
time than it takes to write the log line recording the request.

Revisit only with a profile showing otherwise, and then with an explicit bound
and a stated worst-case revocation delay — not an unbounded cache.

### Resolved: `lit sandbox` now confines (2026-09-22 → 2026-09-26)

**Was:** `execute_run` set a working directory, called `env_clear()`, and made no
confinement syscall. Grepping the crate for namespaces, job objects,
AppContainer, seccomp, Landlock, chroot and rlimits returned nothing. The README
advertised "process isolation with filesystem, environment and network fences"
and told readers to run untrusted code in it — for a project aimed at CUI
environments. The documentation was the dangerous part, not the code: the
feature did what it did, but anyone trusting the description had no protection.

**Now:** runs go through `hv2-sandbox` 1.1.0 (`4762d32`), published from
HyperMachine at Adam's decision once its own blockers cleared. The env scrub and
tree copy remain as the hygiene they always were.

The crate was chosen for one property above the rest: `controls()` is probed per
host rather than assumed, and a request the host cannot meet is an error instead
of a silent downgrade. That is exactly the failure this command had.

Every run fills `controls_enforced` and `controls_unenforced` on the response,
the latter carrying the host's own reason per gap — on Windows, "a job object
does not isolate the network; use the microVM sandbox". `--strict` refuses
rather than under-confining; `--allow-network` opts out of denial deliberately.

**Filesystem isolation is deliberately not requested on any platform.** It needs
a root to `pivot_root` into plus a read-only mount set, and a sandbox directory
is a copy of the working tree, not a root filesystem — a workload pivoted into
it would find none of its own tools. That mount set is a design decision, not a
default to guess at. This is the obvious next increment if anyone wants it.

Two things this cost, both worth remembering:

- **Running it found a defect compiling it could not.** The `--strict` refusal —
  the entire point of the flag — reached the operator as "Operation failed",
  because `LitError`'s rendered message is sanitized. A refusal that explains
  nothing is worse than no refusal. Fixed by routing through the structured
  `suggestions`, following the pattern `errors.rs` already used for the
  encryption cases that hit the same wall.
- **The first version of the tests was itself the same defect.** After
  integrating, no test called the run path, so `hv2-sandbox`'s Linux backend —
  the platform where the real confinement lives — was compiled by CI and
  executed by nothing. Run `4762d32` went green on all five jobs without
  touching it once. A test suite that only compiles a sandbox cannot tell it
  apart from a sandbox that confines nothing. `ba1d130` adds four tests through
  `execute_run_at` / `execute_init_from`, and they are confirmed from the job
  logs to run and pass on ubuntu-latest and macos-latest as well as Windows.

**Which branch Linux CI took: the refusal.** Answered 2026-09-27 by
HyperMachine's own CI, after it added `what_this_host_enforces` to its three-OS
job on this suggestion. GitHub's `ubuntu-latest` enforces **1 of 4** containment
controls for an unprivileged user: AppArmor's
`kernel.apparmor_restrict_unprivileged_userns=1`, the default on recent Ubuntu,
blocks the user-namespace id-map write, and without namespaces there is no
network, process or filesystem isolation. No writable cgroup costs the caps too.

So IronVCS's sandbox on a default modern Ubuntu is weaker than the README implied
before this was known — corrected there. The disjunction in the strict test was
the right call: asserting success would have failed on the very platform
supposedly strongest, and asserting refusal would have encoded one runner's
AppArmor policy as a requirement.

Wanting the success branch on IronVCS's CI is possible —
`sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0` plus a delegated
cgroup, per the Sandbox Containment job in HyperMachine's ci.yml — but it means
weakening a kernel security control on the runner to test a security feature,
which deserves a decision rather than a drive-by commit.

Two upstream bugs surfaced from that same exercise, both found only once a job
refused to let containment tests skip: `ProcessCount` had used `RLIMIT_NPROC`,
which counts every thread the *user* owns host-wide, so a limit of 64 refused
spawns with `EAGAIN` on any busy machine; and `/proc` was mounted after the
`pivot_root`, which Ubuntu's kernel rejects with `EPERM` while WSL allows it.
IronVCS is unaffected by the resulting behaviour change — a strict macOS spec asking
for a process limit now refuses — because IronVCS's spec leaves `memory_bytes` and
`max_processes` as `None` and never asks for `ProcessCount`.

That their containment tests had been "passing by skipping" is the same defect
class as everything else in this section, for the fourth time: a green signal
that measured nothing.

The original limit still stands: the strict test asserts a disjunction, so a
pass does not by itself reveal which branch a host took. That was deliberate, to avoid encoding one
runner's configuration as a requirement. HyperMachine PR #106 puts its
`what_this_host_enforces` example in that repository's three-OS CI as a report,
so the question now lives in the crate that can answer it.

### Resolved: UCAN proof-chain enforcement wired into repository commands (2026-12-17)

`ironvcs ucan` now enforces verified ML-DSA-87 proof chains in command-level
access decisions in addition to fixing all three original crypto/delegation
defects (`src/identity/did.rs`, `src/identity/ucan.rs`,
`tests/commands/identity.rs`):

1. `DidKeyPair` (`DidMethod::MlDsa87`, now the CLI default) and `UcanToken` now
   generate, sign, and verify real FIPS 204 **ML-DSA-87** keys and signatures via
   `crypto::signatures` with distinct FIPS 204 domain-separation contexts
   (`"ironvcs-did-v1"` vs `"ironvcs-ucan-v1"`), plus issuer-DID public-key
   binding. `DidMethod::Ed25519` refuses honestly with `NOT_IMPLEMENTED` while
   remaining deserializable for legacy `did.json` inspection.
2. `resource_matches` / `has_capability` enforce delimited boundaries (`*`,
   exact match, or `:`/`/`-delimited `*` suffix) and reject `..` traversal
   segments; `capability_covers` preserves caveats across delegation.
3. `delegate` enforces `is_valid()`, parent ML-DSA-87 verification, audience
   identity matching, expiration capping (`<= parent.expiration`), and signs the
   child token with the delegator's ML-DSA-87 secret key; `verify_with_proofs`
   verifies full multi-hop proof chains. `revoke_token` validates hex CIDs,
   handles full 64-char CIDs as well as prefixes, and records revoked CIDs in
   `<metadata_dir>/ucan-revoked.json`.
4. **Command-level enforcement (`authorize_action`)**: Guarded write commands
   (`commit`, `snapshot`, `push`, `branch` create/delete, `merge`, `tag`
   create/delete, `reset`) now enforce verified ML-DSA-87 proof chains,
   ancestor-inclusive revocation checks, and `trusted_roots` whenever
   `IRONVCS_UCAN` is presented or `ironvcs ucan policy enable` is active on the
   repository (`<metadata_dir>/ucan-policy.json`). Refusals return
   `ErrorCode::AuthFailed` with curated suggestions; `ironvcs ucan delegate`,
   `ironvcs ucan verify`, and `ironvcs ucan policy show|enable|disable|trust-key`
   manage policies and proof chains end-to-end.

### The next things

Nothing outstanding in this area. What remains is inherently the deploying
organization's: MFA, CUI marking, and FIPS-validated TLS in transit, each
documented in `docs/NIST_800-171.md` §5 with the proxy pattern that addresses
it.

And the standing one, per §6: **look for the next instance of an old pattern**
rather than the next new bug. That has now paid out four times in this section
alone.

---

## 1. CI (resolved 2026-09-21 — this section was stale and misleading)

> **Read this box before the rest of the section.** The outage described below
> ended. As of 2026-09-21 Actions is healthy — the nightly security workflow had
> been passing daily for over a week — and CI runs on every push.
>
> **The full matrix is green** — ubuntu, windows and macos, plus the GUI
> backend and the website. As of `ad5d98d` all five jobs pass together, which
> had never happened before. This section was written when none of it ran.
>
> Getting there took two real fixes, both in code that predates the
> self-hosting work:
>
> - **macOS** failed `crypto::agent::tests::test_use_refreshes_the_timeout`, a
>   wall-clock test probing a 120ms timeout with 50ms sleeps. `thread::sleep`
>   guarantees a lower bound, not an upper one, so the margin was never real.
> - **Windows** failed four `core::refs::tests::test_encrypted_*` tests, and the
>   cause was a genuine bug: `restrict_dir_to_owner` set a PROTECTED DACL at
>   NO_INHERITANCE, so files created in a restricted directory inherited an
>   empty DACL and could not be opened by anyone — including their owner. See
>   §3 of the 1.6.0 notes for why this area was already suspect.
>
> Those Windows failures were twice written off during the self-hosting work as
> parallel contention and then as a sandbox artifact. Both were wrong. They
> reproduced on a clean runner under `--test-threads=1`, where neither
> explanation applies, and the actual cause was in production code.
>
> The lesson worth carrying: **a section saying "CI has never run" ages into a
> lie, and reading it as current cost twelve commits pushed to a red master.**
> Check `gh run list` before trusting any claim about CI, including this one.

### What the outage was (historical, 2026-08-06)

Every claim in §2 onward was verified **locally** at the time. GitHub Actions
was not running then:

- 17 workflow runs are **queued** and never start.
- The ones that started earlier failed on `Failed to resolve action download info: Service Unavailable` — GitHub could not fetch `actions/checkout` and friends.

**This was diagnosed, and it is not ours.** GitHub declared a *major outage* of
Actions beginning 2026-08-06 15:22 UTC — "workflow runs are failing or delayed
in starting, queued jobs may time out, requests to the Actions API are returning
errors" — affecting Actions and Pages. Every run in this repository that stopped
executing stopped after that timestamp; the last run to complete was at 15:42.
Repository Actions permissions are `enabled: true, allowed_actions: all`, so
there is nothing to change here.

What to do: wait for the incident to clear, then re-run the queued workflows
(`gh run rerun <id>`) and read the results. If they are still queued long after
GitHub reports recovery, the next thing to check is the organisation's Actions
policy and spending limit, which needs `admin:org` and was not readable from
this account.

**Do not read a green or red badge as a statement about this code** until runs
actually execute. (Superseded: they execute now. See the box above.)

The local equivalent of the full CI matrix:

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test                      # 440 tests, 1 ignored
cargo test -- --ignored         # the throttle test; costs a 600k-iteration PBKDF2
cargo check --manifest-path gui/src-tauri/Cargo.toml
cd website && npm ci && npm run build
```

All of the above pass on `master` at `v1.6.0`: 445 tests, 1 ignored, plus the
ignored throttle test run separately. Still one person, one platform, Windows.

---

## 2. What shipped, and why

Nine releases, all published to crates.io as `litvc` and each smoke-tested by
installing **from the registry** rather than trusting the local build.

| Version | The problem it fixed |
| --- | --- |
| 1.1.0 | Git import/export: pack delta resolution, dependency ordering, annotated tags |
| 1.2.0 | Pack reader — packed objects were written and then unreadable |
| 1.2.1 | `lit --version` did not exist; clap carried no `version` attribute |
| 1.3.0 | Refs and HEAD stored in clear text; ref *names* leaked as filenames. GUI had not compiled in two months |
| 1.3.1 | Encryption key file was world-readable (0644) |
| 1.3.2 | Windows used the read-only attribute, which blocks writes and not reads. Restriction applied only at creation, so old files stayed permissive forever |
| 1.3.3 / 1.4.0 | FIPS power-on self-tests ran in `main()` only, so the GUI did crypto with no self-test. (1.4.0 renumbers 1.3.3, which was mis-published as a patch) |
| 1.4.1 | The brute-force throttle lived in a process `static`, so it reset on every command |
| 1.5.0 | `lit agent` — passphrase reuse across commands |
| 1.5.1 | The agent client sent the passphrase to whatever answered on the recorded port |
| 1.6.0 | `rotate-key` had never worked. One key file was shared by every repository. The agent's token file was restricted only after being written |

### The root cause behind most of it

`.github/workflows/ci.yml` ran `cargo test -- --test-threads=1 --verbose`.
`--verbose` went to libtest, which does not have that option, so the step exited
`Unrecognized option: 'verbose'` with code 101 **before running a single test**.
That step had failed on every push for as long as it existed. Formatting drift,
three cross-platform clippy errors, disabled tests, and tests writing into
`~/.lit` all accumulated behind it unseen. Fixed in 1.3.1.

If something here looks like it was never checked, that is why.

---

### A crate nothing builds is a crate whose contracts nobody checks

`gui/src-tauri` is not a workspace member. For three rounds that fact was
recorded, in the CHANGELOG and in my own handover notes, as the reason the
GUI's error flattening could not be fixed: the gate cannot verify a change
there. Checking that claim cost one command. `cargo check --all-targets` in
that directory, with its own `CARGO_TARGET_DIR`, finishes in forty-one
seconds and passes.

The claim was never true. It had the form of a verified constraint -- specific,
technical, repeated -- and it was a guess that had been written down once and
then cited. **A reason not to do something is a claim, and it decays like any
other.** Everything else in that entry was correct, which is what made it
convincing.

What the crate's isolation actually caused is worth separating from what it was
blamed for. Two things were true because nothing ever built it:

- `cargo clippy --all-targets -- -D warnings` had never run against it. The
  first run failed, on a redundant import that predates every change I made.
- Its `Cargo.lock` still pinned `pqcrypto-*`, `sha3` and `pbkdf2` -- crates the
  library stopped using when it moved to the `ic-*` stack, two releases back.

Neither is serious on its own. Together they date the last time anyone compiled
it, and that is the real explanation for the flattening surviving a release
spent almost entirely on error contracts: not that the crate was hard to
verify, but that it was never in the set of things being checked.

### A payload change that compiles, passes, and shows the same three words

The GUI fix had two halves and only one of them was in Rust. `errMsg` in
`gui/src/lib/tauri.ts` already had a branch that read `.message` off an object:

```ts
if (e && typeof e === "object" && "message" in e) {
  return String((e as { message: unknown }).message);
}
```

So switching the Rust side from `e.to_string()` to `error_object` compiles,
type-checks, passes every test, rejects with the full payload -- and shows the
user exactly what it showed before, because `message` is the sanitized fixed
phrase and that branch takes it and stops. The structured error would have been
arriving correctly, in full, and being thrown away at the last step.

There was a third place, too. `errMsg` now joins the message, the subjects and
the suggestions with newlines, and the banner was `display: flex` with no
`white-space` set, which collapses them. Without one CSS property the whole
change is invisible.

**Whenever a fix spans a boundary, the half that renders is the half that
decides whether the fix exists.** Both halves looked right in isolation, which
is the same shape as the false suggestion in the previous round: a promise in
`errors.rs` and a sanitizer in another function, each correct, with the defect
living in between. There the check was curling the server; here it was reading
the one function on the other side of the wire before believing the Rust diff
was the job.

### The audit's categories were the auditor's, not the caller's

A subagent audit of the remaining error paths returned one finding: two lines
in `commands/verify.rs` putting `internal_message()` into
`VerifyResult.details`, which `GET /api/v1/verify` and the `ironvcs_verify`
MCP tool return. Confirmed in source, and the audit had been asked to separate
`LitError` flattening from other leaks, so it filed the other two arms of the
same `match` separately as "adjacent, not `LitError`".

They are not adjacent. Four arms of one loop put un-authored text into one
field of one response over the same two transports. Two happen to come from a
`String` and two from a `LitError`, which is an implementation detail on our
side of the wire and nothing the caller can see. **An audit answers the
question it was given; the categories in the brief become the seams in the
report.** Reading the function rather than the finding is what showed it was
one defect of four parts.

It also showed the fix is not the one the report proposed. Every other
`details` in that file is a curated sentence -- "All 1203 objects verified",
"Points to non-commit object" -- so that field is a deliberately authored
channel, and replacing the four error arms with `user_message()` would leave an
integrity checker that reports a corrupt repository without saying what is
corrupt. Fixed instead the way that reasoning asked for: a reviewed sentence
per condition, with the foreign text logged to stderr.

Reading the function also turned up a fifth arm the audit had not reported,
and I got that one wrong twice before the compiler settled it. `format!("Corrupt
object: {}", e)`: I read `e` as a `LitError`, concluded `{}` would render its
`Display`, and wrote it up as the opposite defect -- a safe sentence with no
content. `ObjectStore::read` returns a `String`. It was a fifth leak, carrying
flate2 and crypto text, and the only reason I did not ship that write-up is
that `e.error_code()` does not compile on a `String`.

**Two layers in this codebase return `String` where they look like they return
`LitError`** -- `ObjectStore::read`, `Index::load`, `list_refs`, `delete_ref`,
`verify_signature` -- and the sanitization story is completely different on
each side. The same `format!("{}", e)` is a fixed phrase on one and raw io text
on the other, and nothing at the call site tells you which. Check the signature
before reasoning about what an interpolation renders to; the type is the whole
answer and it is one grep away.

The general lesson survives the correction intact, which is why it is worth
keeping both halves here: **an authored field built by interpolating a value
nobody has rendered and read is where this class hides.** That is true whether
the interpolation leaks or says nothing, and it is why five of them sat in one
function while a search for exposure found two.

### I wrote the lesson and had the defect open in my own code

Earlier in this session I added a section about a guard cloned, documented at
length, and fixed in only one of its two copies: `serve.rs::read_body` carries
five lines of comment about chunked encoding bypassing a declared
Content-Length, and the copy in `mcp_serve.rs` had only the declared-length
check.

Two commits before writing that, I had added
`refuse_if_work_would_be_lost` to `checkout.rs` and wired it into two of the
**four** paths in `execute_at` that rewrite the working tree.
`checkout <hash>` and `checkout origin/main` went on destroying uncommitted
work. The CHANGELOG entry said the policy was "refuse by default, with
`--force` to discard". I also struck the "still outstanding" entry about
checkout as answered, in this session, while it was not.

The uncomfortable part is not that I missed a path. It is that I was looking
directly at this class of defect, in the abstract, in a document, while an
instance of it sat in code I had just written. **Writing the lesson is not the
same as applying it, and the abstraction is the part that feels like work.**

Three concrete habits come out of it, in descending order of how much they
would have helped:

1. **When adding a guard, enumerate the mutation sites first and count them.**
   `grep -c checkout_commit` in that file answers in one call. I added the
   guard where the bug report pointed, which was one caller, and then at one
   more I noticed. Two of four is what "fix where it was reported" produces.
2. **A guard's doc comment should name its callers and say that the list is
   the contract.** `refuse_if_work_would_be_lost` now does, including why
   `create_new` is allowed to skip it (it does not call `checkout_commit`).
   That turns the next omission into a visible contradiction.
3. **One test per guard is not one test per path that needs it.** The test
   added with the guard drove `checkout feature`. A branch name and a hash
   take different routes through `execute_at`, so it could never have caught
   this. Covering a guard means covering each route that reaches it.

And a fourth, about documentation: **do not strike an open item in the same
session you fix it.** Marking it answered converted a true warning into a
false reassurance, and the strike is the thing a reader checking the list
would have trusted. Both entries are corrected in place rather than rewritten,
because a premature strike is worse than an open item.

### A shared helper is the only fix for a guard that exists twice

`execute_undo` refused when the op-log entry's recorded branch differed from
the current branch, and when HEAD had moved since the entry was written. Both
refusals have comments explaining why they are necessary. `execute_redo`
performed the same `write_ref` to a branch head and had neither.

Adding the two checks to `execute_redo` would have fixed the bug and left the
codebase one copy worse. They are now in `branch_for_replay`, called by both.
The difference matters for the next replay path somebody writes: with two
copies they have to notice the guards exist; with one function they get them
by calling it.

The same reasoning applied to `load_stack_meta`, which four call sites use.
Changing its signature to `Result` was slightly more work than guarding the
one caller that writes -- and it means the three that only read also stop
treating an unparseable `stack.json` as an empty one.

### Three sweeps, and the shape each one could not see

Three delegated audits ran this session with deliberately different briefs,
and the overlap is instructive:

- A **leak-shaped** sweep ("where does authored text reach a caller") found
  `tag.rs:211` putting a raw `String` on the wire. It could not see that the
  same line called an unsigned tag a *bad signature* -- a sentence that is
  safe and false.
- A **false-message** sweep found that one, plus `absorb` reporting
  "Absorbed N file(s)" from a function that writes nothing at all.
- A **twin-guard** sweep ("which function has a check its sibling lacks")
  found the `checkout` gap, which neither of the other two was shaped to
  notice: nothing is leaked, nothing is falsely claimed in a message, and the
  response is accurate. The command does exactly what it says. It just also
  destroys data.

**The brief determines the blind spot, and no single brief covers exposure,
truthfulness and safety.** Running three narrow sweeps found strictly more
than one broad one would have, and each one's misses were the others' hits.
Worth repeating with these three shapes on any area that has not had them.

### The guard belongs to the mutation, not to the command named after it

Four commands create a branch: `branch <name>`, `checkout -b`, `stack push`
and `workspace create`. All four finish with a `write_ref` to `heads/<name>`,
which writes unconditionally and will happily move an existing branch's tip to
HEAD. One of them checked first.

Which one is not a coincidence. `branch` is the command whose *name* is the
operation, so it is the one where "what if the branch already exists" occurs to
whoever writes it. The other three create a branch *incidentally*, on the way
to switching, stacking or setting up a workspace -- and in that frame the
branch creation is a detail, not the thing being designed.

**So the predictor of a missing guard is not how destructive the path is; it is
how incidental the mutation looks at that call site.** `checkout -b`,
`stack push` and `workspace create` are all about something else. Searching
for `write_ref` found all four in one call; searching for "the branch command"
would have found one.

The same reasoning applied to `undo`/`redo` and to `checkout`'s four routes
earlier in this release, and in all three cases the fix was a shared function
rather than another copy. Three copies of two lines is what produced this.

### A check that exists is not a check that is correct, and it is worse

`workspace create` did check for a duplicate:

```rust
if meta.branches.iter().any(|b| b.name == name) {
    return Err(... "Virtual branch '{}' already exists" ...);
}
```

It asks whether a *virtual branch* of that name is recorded in
`workspace.json`. It never looks at the ref on disk. A branch made by
`branch`, `checkout -b` or `stack push` is invisible to it, and the `write_ref`
two lines later moves that branch to HEAD.

This is worse than `stack push`, which had no check at all, because the code
reads as though the case is handled. Anyone auditing it sees a duplicate check
and moves on -- and so did I, until the sweep report said precisely *what* the
check examined. **When a guard is present, read what it compares, not that it
is there.** The question a check asks is as load-bearing as its existence, and
the wrong question is camouflage.

`load_workspace`'s own doc comment had noted the `write_ref` half of this since
the metadata half was fixed, which is how long a correct note can sit beside
the code it describes without being acted on.

### A no-op that fills in a response struct is invisible from the call site

`absorb` returned `Ok(AbsorbResponse { absorbed, unmatched, message })` with a
populated `absorbed` vector and the message "Absorbed N file(s)". It wrote
nothing: no tree, no commit, no ref. Its two `if dry_run` arms were
byte-identical, and the dry-run targeting was a guess too -- the tree was bound
to `_tree_hash` and discarded, and the loop broke on its first pass, so every
file was attributed to the newest commit in the walk.

Nothing about the call site gives this away. The signature is right, the
response type is right, the fields are populated, the JSON validates, and the
message is a confident sentence. A caller cannot tell it from an
implementation, and `absorb`'s own doc comment described the implementation it
did not have.

What would have caught it: **the command had no tests at all.** Not a weak
test -- zero. A test asserting that the target commit's tree changes would
have failed on the first run. That is the cheapest available detector for this
whole class, and the class is not rare here: `stack restack` was the same
shape, and the transaction WAL still is.

The fix was deletion, not a guard. Leaving the walk in place to produce "true"
information was my first attempt, and it was wrong twice: two bindings went
unused and failed `-D warnings`, and more importantly a body that computes a
plausible plan preserves the appearance of a feature. `NOT_IMPLEMENTED` is now
a produced code so the refusal is machine-readable, because `GENERAL_ERROR`
for a permanently-unimplemented command tells an agent to retry forever -- the
same argument as the 500-versus-400 fix, and the same remedy.

## 3. Known-open, with honest severity

**Nothing below is a secret defect — each is a documented limit.** They are
listed so nobody has to rediscover them.

### The agent does not defend against processes running as you

`lit agent` keeps out *other users* on the machine: it listens on loopback and
authenticates with a token in an owner-only file. It keeps out nothing running
as you, because such a process can read the token file and ask.

This is **not** fixable by changing transport. A Unix socket or a named pipe
restricted to the owner grants exactly the same set of processes. On an ordinary
operating system, "another program running as me" is inside the trust boundary.
Against that attacker the agent is no stronger than `LIT_PASSPHRASE` — better
only in that the secret is not in an environment block, where it appears in
process listings and is inherited by every child, and in that it expires.

Documented in `docs/ENCRYPTION.md` and the module header of `src/crypto/agent.rs`.

### The throttle state file can be deleted

`<key_file>.throttle` holds the failed-attempt count. An attacker who can delete
it resets the throttle — but they are already in the same directory as the key
file, so they are inside the boundary the throttle assumes. PBKDF2 at 600,000
iterations is the defence that does not depend on that assumption.

Corrupt or unreadable state is deliberately treated as a clean slate: a damaged
file must not become a way of locking the owner out of their own repository.

### The agent serves one connection at a time

`serve()` handles connections in a single loop. Read and write timeouts are 5s
and a connection is capped at two messages, so a stalled client costs at most
five seconds — but a same-user process can still make the agent unresponsive.
Given that a same-user process can simply *ask the agent for the passphrase*,
this is not the weakest link, and threading it was not worth the concurrency
surface. Revisit if the agent ever grows a stronger same-user story.

### ~~One encryption key file is shared across repositories~~ — decided

Resolved. `key_file` left unset now resolves to `~/.lit/keys/<repo>-<digest>.key`
and the chosen path is written back into `.lit/encryption.toml`, so a moved
repository keeps its key. Key files stay outside the working tree: they carry
the salt and verification hash that make offline guessing possible, and those
should not travel with the data they protect. Existing configs name their key
file explicitly and are untouched — including ones pointing at the old shared
path, where the "Invalid passphrase" now explains that the file is shared.

Two things fell out of that decision and are worth knowing:

- A missing key file used to be replaced with a new one, silently. That is right
  the first time and wrong every time after. A repository that already holds
  encrypted content now refuses and says the key file is gone.
- `.lit/HEAD` is written in the clear by `lit init` and stays that way until
  something moves HEAD, so an encrypted repository legitimately contains one
  plaintext file naming the current branch. Rotation now re-writes it encrypted,
  but a repository that has never rotated still has it.

### `rotate-key` cannot change the passphrase without a terminal

Found while smoke-testing 1.6.0 from crates.io. Both prompts — the current
passphrase and the new one — read `LIT_PASSPHRASE` first, and there is only one
such variable, so a non-interactive run rotates to the passphrase it already
had. That is still a real re-key, since the salt changes, but it is not what a
script asking for a rotation means. Changing the passphrase needs a TTY.

Fixing it needs a second source for the new passphrase — `LIT_NEW_PASSPHRASE`,
or flags — which is a small design decision nobody has made. The library call
`rotate_with_passphrases(old, new)` takes both and has no such limit.

### Thin packs with absent bases

A thin pack whose delta bases are not present in the source cannot be resolved.
This is not a bug to fix — the information is not there. Import rejects them
rather than fabricating a base.

---

## 4. Traps that cost real time

**Cargo fingerprint staleness.** Three separate times, `cargo` served a stale
binary against newer sources, making working changes look broken. If behaviour
contradicts the source you are reading, check the binary's mtime before
debugging the code:

```bash
ls -la target/release/lit.exe && ls -la src/crypto/encryption.rs
cargo clean -p litvc   # the fix
```

**A running agent locks `lit.exe` on Windows.** `cargo build --release` fails
with `Access is denied. (os error 5)`. Run `lit agent stop` first.

**Multi-line `perl`/`sed` on CRLF files silently does nothing.** Several edits
appeared to succeed and changed nothing. Use the editor, not stream tools, for
anything spanning lines.

**Verify against the registry, not the local build.** `lit --version` being
entirely absent survived 423 passing tests and a three-platform CI matrix. It
was caught by `cargo install litvc && lit --version`. Do that before calling a
release good.

**Test rigs can be silently invalid.** While demonstrating the throttle bug at
the CLI, the test repository's configured `key_file` did not exist, so
`EncryptionKey::load` was never reached — the run proved nothing, in either
direction, and was briefly reported as proof. Before trusting a negative result,
confirm the code path you think you are exercising actually runs.

**A green test can be a test pointed at the wrong artifact.** A `converge`
regression test asserted a resurrected file was absent from the *working tree*,
copying the shape of `merge`'s test. `converge` never writes the worktree, so
the test passed against the live bug while the file sat in the committed tree.
Both the fixture and the assertion have to be driven against the unfixed code
before either is trusted.

**A BFS can answer before it reads.** `find_merge_base` compares hashes against
the opposite frontier's visited set *before* reading the object, so the obvious
"corrupt the merge base" fixture does not reproduce a merge-base failure at
all. Read the control flow down to the state you are trying to create.

---

## 5. Where the security posture is written down

- `docs/SECURITY_AUDIT.md` — all 14 findings, each with what was actually done. I-1 and I-2 were both marked FIXED while still broken; both now carry the specifics of what changed and why the earlier fix was insufficient.
- `docs/ENCRYPTION.md` — passphrase handling, the agent, and what the cache genuinely does. It previously documented cross-command caching that could not happen.
- `CHANGELOG.md` — every entry states the defect, not just the fix.

**A pattern worth keeping.** Twice, a finding marked FIXED was verified and found
still broken — the fix existed but only covered the CLI, or only covered files
created after it. When an audit says a thing is fixed, check the claim against a
running system rather than against the source that was supposed to implement it.

---

## 6. The three next things, and what came of them

1. **Get CI running** — diagnosed, not ours: a GitHub Actions major outage from 15:22 UTC. See §1 for what to do when it clears. Still true that everything rests on local verification on Windows, and that the Unix branches of `restrict_to_owner` and `restrict_dir_to_owner` have never executed anywhere.
2. **Decide the shared-key-file question** — decided and implemented; see §3.
3. **Attack the agent again** — done. Four findings, in `docs/SECURITY_AUDIT.md` §13. None is a break of the protocol: the handshake added in 1.5.1 holds up. The one worth naming is that `~/.lit/agent.json` was written and *then* restricted, leaving the token briefly readable at a known path — the same defect I-1 and I-3 were about for the key file, in a file written after those were fixed. **The lesson generalises: when a class of bug is fixed, grep for the pattern rather than fixing the instance.**

While reading that code, `lit rotate-key` turned out never to have worked — it
derived the new key by reading the key file that still described the old
passphrase, and stopped at "Invalid passphrase". Its one test covered the
encryption-disabled early return, so the path that does the work had never
executed. It also ignored `.lit/packs` and `refs.enc` entirely, which would have
destroyed every packed object and the whole ref namespace had it got that far.
Fixed, with an end-to-end test.

### What is actually next

1. **Still: get CI running**, then re-run everything and believe nothing until it is green. The Actions outage was still unresolved when 1.6.0 shipped, so 1.6.0 has never been built on Linux or macOS by anything.
2. **`.lit/HEAD` in the clear.** See §3. **Resolved (2026-12-16):** `ironvcs init --encrypt` configures encryption before writing `HEAD` or `index` and encrypts both from creation; unencrypted `init` also routes `HEAD` through `refs::update_head`.
3. **Give `rotate-key` a non-interactive path.** See §3. **Resolved (2026-12-16):** `ironvcs rotate-key` now accepts `--new-passphrase`, `--new-passphrase-file`, `IRONVCS_NEW_PASSPHRASE` (`LIT_NEW_PASSPHRASE`), and `IRONVCS_NEW_PASSPHRASE_FILE` (`LIT_NEW_PASSPHRASE_FILE`), never reusing `IRONVCS_PASSPHRASE` as the replacement passphrase, and refusing cleanly when run non-interactively without a new passphrase source.
4. **Look for the next instance of an old pattern**, rather than the next new bug. Two of the last three findings were repeats of something already fixed elsewhere.

**1.6.0 is published.** ~~Tagged: no — `v1.6.0` does not exist, so the Release
workflow has not built binaries or cut a GitHub release for it. That is the one
piece of the usual release sequence still outstanding.~~

**Corrected 2026-09-22:** it was tagged later the same day. `v1.6.0` is an
annotated tag on `c8ee582`, and its GitHub release went out on 2026-08-07 with
five binaries. Nothing was outstanding; this paragraph was written a few hours
before the tag and never revisited.

Left struck through rather than deleted, because it is the second time this
document has misled a reader with a status note that was true when written —
§1 was the first, and cost twelve commits pushed to a red master. **A sentence
about the state of the world needs a date and a way to re-check it.** The
re-check here was `git tag -l`, one command, and it was not run because the
document sounded certain.

The registry build was smoke-tested per §4: `cargo install litvc` → 1.6.0, an
encrypted repository resolved its own key file under `~/.lit/keys/`, and
`lit rotate-key` completed — 3 objects, 2 refs, both pack files expanded, the
repository readable afterwards and still refusing the wrong passphrase. That is
the first time that command has ever run to completion.
