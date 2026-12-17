use crate::core::{find_repo_root, list_refs, Object, ObjectHash};
use crate::response::{VerifyResponse, VerifyResult};
use crate::storage::ObjectStore;

pub fn execute() -> Result<VerifyResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
) -> Result<VerifyResponse, crate::errors::LitError> {
    let store = ObjectStore::new(&repo_root);

    let mut checks = Vec::new();
    let mut objects_checked = 0usize;
    let mut refs_checked = 0usize;
    let mut all_valid = true;

    // 1. Verify all objects
    match verify_objects(&repo_root, &store) {
        Ok((count, results)) => {
            objects_checked = count;
            for r in results {
                if r.status != "ok" {
                    all_valid = false;
                }
                checks.push(r);
            }
        }
        Err(e) => {
            all_valid = false;
            checks.push(unreadable("object_store", "the object directory", &e));
        }
    }

    // 2. Verify refs
    match verify_refs(&repo_root, &store) {
        Ok((count, results)) => {
            refs_checked = count;
            for r in results {
                if r.status != "ok" {
                    all_valid = false;
                }
                checks.push(r);
            }
        }
        Err(e) => {
            all_valid = false;
            checks.push(unreadable("refs", "the ref store", &e));
        }
    }

    // 3. Verify DAG connectivity
    match verify_dag(&repo_root, &store) {
        Ok(result) => {
            if result.status != "ok" {
                all_valid = false;
            }
            checks.push(result);
        }
        Err(e) => {
            all_valid = false;
            checks.push(unreadable(
                "dag_connectivity",
                "the ref store the walk starts from",
                e.internal_message(),
            ));
        }
    }

    // 4. Verify index consistency
    match verify_index(&repo_root, &store) {
        Ok(result) => {
            if result.status != "ok" {
                all_valid = false;
            }
            checks.push(result);
        }
        Err(e) => {
            all_valid = false;
            checks.push(unreadable("index", "the index file", e.internal_message()));
        }
    }

    // 5. Verify the checksums recorded for packed objects
    //
    // Without this, a fully packed repository -- every loose object removed by
    // `gc` -- passed verify with nothing examined at all, because the object
    // walk reads `objects/` and packs live in the sibling `packs/`.
    let mut packed_checked = 0usize;
    match verify_packs(&repo_root) {
        Ok((count, results)) => {
            packed_checked = count;
            for r in results {
                if r.status != "ok" {
                    all_valid = false;
                }
                checks.push(r);
            }
        }
        Err(e) => {
            all_valid = false;
            checks.push(unreadable("packs", "the pack directory", &e));
        }
    }
    objects_checked += packed_checked;

    // Say what passed rather than pronouncing on the repository.
    //
    // This used to be an unqualified "Repository is valid", which claimed more
    // than any of the checks above establish: trees and blobs are reached
    // through refs, the DAG and the index, but their content is only re-hashed
    // where it is loose, and a pack is checked against the checksums recorded
    // when it was written -- not against the objects a repository needs. A
    // caller deciding whether to trust a backup needs to know which of those
    // it is getting.
    let message = if all_valid {
        format!(
            "Every check passed: {} object(s) examined ({} loose, {} packed) plus refs, DAG reachability and the index. Packed objects are checked against the checksums recorded with them, which shows the bytes on disk are the bytes that were written, not that the pack holds everything this repository needs",
            objects_checked,
            objects_checked - packed_checked,
            packed_checked
        )
    } else {
        "Repository has errors".to_string()
    };

    Ok(VerifyResponse {
        valid: all_valid,
        checks,
        objects_checked,
        refs_checked,
        message,
    })
}

/// A check that could not run, as distinct from a check that found a problem.
///
/// `VerifyResult.details` is an authored channel. Every other sentence in this
/// file was written here and reviewed -- "All 1203 objects verified", "Points
/// to non-commit object", "4 missing parent commit(s)". Four arms were the
/// exception: they spliced in text from `std::fs` and from the ref and index
/// layers, which nobody wrote for this field and which reaches a caller
/// through `GET /api/v1/verify` and the `ironvcs_verify` MCP tool.
///
/// Reducing them to `user_message()` was the obvious fix and the wrong one. An
/// integrity checker that reports a repository as broken without saying what
/// is broken has failed at its only job, and this is the same trade as the MCP
/// parse error -- a fixed phrase per code is safe and useless. So the reason
/// is authored here, once per condition, and the foreign text goes to stderr:
/// the server log under `serve` and `mcp-serve`, where `commit` and `reset`
/// already send theirs.
///
/// The distinction the sentence has to carry is the one a caller cannot
/// recover on its own. "This check found nothing wrong" and "this check did
/// not run" are both an absence of findings, and only one of them means the
/// repository is sound. `status` is `error` and `valid` is false for exactly
/// that reason -- an earlier round found `unwrap_or_default` here turning an
/// unreadable ref store into "All 0 refs valid".
fn unreadable(check: &str, what: &str, internal: &str) -> VerifyResult {
    eprintln!("verify: the {} check could not run: {}", check, internal);
    VerifyResult {
        check: check.to_string(),
        status: "error".to_string(),
        details: Some(format!(
            "This check could not run: {} could not be read. The repository is \
             not known to be valid and not known to be broken; the reason is in \
             the server log.",
            what
        )),
    }
}

fn verify_objects(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<(usize, Vec<VerifyResult>), String> {
    let objects_dir = crate::core::layout::metadata_dir(repo_root).join("objects");
    let mut results = Vec::new();
    let mut count = 0usize;
    let mut corrupt = 0usize;

    if !objects_dir.exists() {
        return Ok((
            0,
            vec![VerifyResult {
                check: "object_store".to_string(),
                status: "ok".to_string(),
                details: Some("No objects directory (empty repository)".to_string()),
            }],
        ));
    }

    // Walk the objects directory
    for dir_entry in
        std::fs::read_dir(&objects_dir).map_err(|e| format!("Failed to read objects dir: {}", e))?
    {
        let dir_entry = dir_entry.map_err(|e| format!("Dir entry error: {}", e))?;
        if !dir_entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }

        let prefix = dir_entry.file_name().to_string_lossy().to_string();
        let subdir = objects_dir.join(&prefix);

        for file_entry in std::fs::read_dir(&subdir)
            .map_err(|e| format!("Failed to read subdir {}: {}", prefix, e))?
        {
            let file_entry = file_entry.map_err(|e| format!("File entry error: {}", e))?;
            let filename = file_entry.file_name().to_string_lossy().to_string();
            let hash_str = format!("{}{}", prefix, filename);

            let hash = ObjectHash::from_hex(hash_str.clone());
            match store.read(&hash) {
                Ok(object) => {
                    count += 1;
                    if let Object::Model(model) = &object {
                        if model.copy_to(store, std::io::sink()).is_err() {
                            corrupt += 1;
                            results.push(VerifyResult {
                                check: format!("model:{}", hash.short()),
                                status: "error".into(),
                                details: Some("Missing or corrupt model chunks. Restore the original objects from a trusted copy.".into()),
                            });
                        }
                    }
                    // Mixed histories retain the original hash scheme for each object.
                    let recomputed =
                        crate::core::ObjectHash::recompute(&object.to_bytes(), &hash_str);
                    if recomputed.as_str() != hash_str {
                        corrupt += 1;
                        eprintln!(
                            "verify: object {} contains data that hashes to {}",
                            hash_str, recomputed
                        );
                        results.push(VerifyResult {
                            check: format!("object:{}", &hash_str[..16.min(hash_str.len())]),
                            status: "error".to_string(),
                            details: Some(
                                "This object reads back but its content hashes to a different value than the name it is stored under, so it is not the object the repository refers to. Content addressing is what makes a hash a name; restore or refetch it.".to_string(),
                            ),
                        });
                    }
                }
                Err(e) => {
                    corrupt += 1;
                    count += 1;
                    // The fifth arm, and the one that looked least like
                    // the others. `store.read` returns a `String`, not a
                    // `LitError`, and its text is authored at the point of
                    // failure with flate2, crypto and io messages
                    // interpolated into it -- so "Corrupt object: {}" put
                    // all of that on the wire too.
                    //
                    // The distinctions inside it (not found, failed to
                    // decompress, could not take the encryption lock) are
                    // real, but they do not change what a caller does: the
                    // object enumerated from the directory cannot be read
                    // back, so the store is damaged and the object has to be
                    // refetched or restored. That is what the sentence says,
                    // and the reason goes to the log like the rest.
                    eprintln!("verify: object {} could not be read: {}", hash_str, e);
                    results.push(VerifyResult {
                        check: format!("object:{}", &hash_str[..16.min(hash_str.len())]),
                        status: "error".to_string(),
                        details: Some(
                            "This object is present in the store but could not \
                             be read back, so the store is damaged here. Refetch \
                             or restore it; the reason is in the server log."
                                .to_string(),
                        ),
                    });
                }
            }
        }
    }

    if corrupt == 0 {
        results.push(VerifyResult {
            check: "object_hashes".to_string(),
            status: "ok".to_string(),
            // "objects" meant loose objects all along: the walk above reads
            // `objects/` and nothing else, so a packed object is neither
            // checked nor counted. Saying so costs one clause and stops a
            // caller reading this as a whole-repository guarantee.
            //
            // The count can legitimately be 0 -- `gc` removes every loose
            // object and the empty shard directories but leaves `objects/`
            // behind, so a fully packed repository reaches here with nothing
            // to walk. "All 0 loose objects verified" was then the only thing
            // verify said about a repository whose entire contents it had not
            // looked at. Packs are checked separately now, but this string
            // still has to not sound like a whole-repository result.
            details: Some(if count == 0 {
                "No loose objects to check; every object in this repository is packed, and the pack checksums are reported separately".to_string()
            } else {
                format!("All {} loose object(s) read back and hashed to the name they are stored under", count)
            }),
        });
    }

    Ok((count, results))
}

/// Check every pack against the checksums its index recorded.
///
/// Returns the number of packed objects whose stored bytes matched, so the
/// caller can report a count that includes them. A missing `packs/` directory
/// is not an error: a repository that has never run `gc` has no packs, which is
/// not the same as having damaged ones.
///
/// This deliberately does not decrypt or decompress. The checksum covers the
/// bytes on disk, so the check works for a caller who does not hold the
/// repository's passphrase -- and a `verify` that demanded the key would be a
/// gate rather than a diagnostic, failing for a reason that has nothing to do
/// with whether the repository is intact.
fn verify_packs(repo_root: &std::path::Path) -> Result<(usize, Vec<VerifyResult>), String> {
    let packs_dir = crate::storage::pack::packs_dir(repo_root);
    let mut results = Vec::new();

    let entries = match std::fs::read_dir(&packs_dir) {
        Ok(entries) => entries,
        Err(_) => {
            results.push(VerifyResult {
                check: "pack_checksums".to_string(),
                status: "ok".to_string(),
                details: Some(
                    "No packs in this repository, so there are no pack checksums to check"
                        .to_string(),
                ),
            });
            return Ok((0, results));
        }
    };

    let mut index_paths: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("idx"))
        .collect();
    index_paths.sort();

    if index_paths.is_empty() {
        results.push(VerifyResult {
            check: "pack_checksums".to_string(),
            status: "ok".to_string(),
            details: Some(
                "No packs in this repository, so there are no pack checksums to check".to_string(),
            ),
        });
        return Ok((0, results));
    }

    let mut total_verified = 0usize;
    let mut total_mismatched = 0usize;

    for index_path in &index_paths {
        let name = index_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| index_path.display().to_string());

        match crate::storage::pack::verify_pack_crcs(index_path) {
            Ok(report) => {
                total_verified += report.verified;
                if !report.is_intact() {
                    total_mismatched += report.mismatched.len();
                    // One result per damaged pack, naming it. A caller whose
                    // repository has several packs needs to know which file to
                    // replace, and the first mismatched object gives them
                    // something to look up.
                    results.push(VerifyResult {
                        check: format!("pack:{}", name),
                        status: "error".to_string(),
                        details: Some(format!(
                            "{} of {} object(s) in this pack do not match the checksums recorded with them, so the pack is not the file that was written. The objects are listed in the server log; the first is {}.",
                            report.mismatched.len(),
                            report.mismatched.len() + report.verified,
                            report
                                .mismatched
                                .first()
                                .map(|h| h[..16.min(h.len())].to_string())
                                .unwrap_or_else(|| "none".to_string())
                        )),
                    });
                    for hash in &report.mismatched {
                        eprintln!(
                            "verify: object {} in pack {} does not match its recorded checksum",
                            hash, name
                        );
                    }
                }
            }
            Err(e) => {
                // An index that will not parse is a damaged pack, not a
                // missing one. `load_all` deliberately skips such a pack so
                // that one bad file does not make the others unreachable --
                // which means a lookup stays quietly incomplete, and verify is
                // the place that has to say so out loud.
                eprintln!("verify: pack index {} could not be read: {}", name, e);
                results.push(VerifyResult {
                    check: format!("pack:{}", name),
                    status: "error".to_string(),
                    details: Some(
                        "This pack's index could not be read, so the objects it holds cannot be located or checked. Object lookups skip an unreadable index rather than failing, so they will report these objects as absent; the reason is in the server log.".to_string(),
                    ),
                });
            }
        }
    }

    if total_mismatched == 0 {
        results.push(VerifyResult {
            check: "pack_checksums".to_string(),
            status: "ok".to_string(),
            details: Some(format!(
                "All {} packed object(s) across {} pack(s) match the checksums recorded with them",
                total_verified,
                index_paths.len()
            )),
        });
    }

    Ok((total_verified, results))
}

fn verify_refs(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<(usize, Vec<VerifyResult>), String> {
    let mut results = Vec::new();
    let mut count = 0usize;
    let mut dangling = 0usize;

    // Check heads.
    //
    // This was `.unwrap_or_default()`, which turned an unreadable ref store
    // into zero refs -- and zero refs verify clean, so `verify` reported
    // "All 0 refs valid" and "Repository is valid" for a repository whose
    // refs it had not managed to read. For a verification command that is the
    // worst available failure mode. The `Err` arm at the call site was always
    // correct; the `unwrap_or_default` is what made it unreachable.
    let heads = list_refs(repo_root, "heads")?;
    for r in &heads {
        let (name, hash) = (&r.name, &r.hash);
        count += 1;
        let hash_obj = ObjectHash::from_hex(hash.clone());
        match store.read(&hash_obj) {
            Ok(Object::Commit(_)) => {}
            Ok(_) => {
                dangling += 1;
                results.push(VerifyResult {
                    check: format!("ref:heads/{}", name),
                    status: "error".to_string(),
                    details: Some("Points to non-commit object".to_string()),
                });
            }
            Err(_) => {
                dangling += 1;
                results.push(VerifyResult {
                    check: format!("ref:heads/{}", name),
                    status: "error".to_string(),
                    details: Some(format!(
                        "Dangling reference: {}",
                        &hash[..16.min(hash.len())]
                    )),
                });
            }
        }
    }

    // Check tags. See the note on heads above.
    let tags = list_refs(repo_root, "tags")?;
    for r in &tags {
        let (name, hash) = (&r.name, &r.hash);
        count += 1;
        let hash_obj = ObjectHash::from_hex(hash.clone());
        if store.read(&hash_obj).is_err() {
            dangling += 1;
            results.push(VerifyResult {
                check: format!("ref:tags/{}", name),
                status: "error".to_string(),
                details: Some(format!(
                    "Dangling reference: {}",
                    &hash[..16.min(hash.len())]
                )),
            });
        }
    }

    if dangling == 0 {
        results.push(VerifyResult {
            check: "refs".to_string(),
            status: "ok".to_string(),
            details: Some(format!("All {} refs valid", count)),
        });
    }

    Ok((count, results))
}

fn verify_dag(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<VerifyResult, crate::errors::LitError> {
    // See the note in `verify_refs`: an unreadable ref store reported a
    // connected DAG of zero commits.
    let heads = list_refs(repo_root, "heads")?;
    let shallow = crate::network::transport::read_shallow_commits(repo_root);

    let mut visited = std::collections::HashSet::new();
    let mut missing_parents = Vec::new();
    let mut unreadable_commits = Vec::new();

    for r in &heads {
        let hash = &r.hash;
        walk_commit_dag(
            store,
            hash,
            &shallow,
            &mut visited,
            &mut missing_parents,
            &mut unreadable_commits,
        );
    }

    // Detached HEAD repositories (e.g. `clone --rev <commit>`) may have no local branch refs.
    if heads.is_empty() {
        if let Ok(head_hash) = crate::core::refs::read_head(repo_root) {
            walk_commit_dag(
                store,
                &head_hash,
                &shallow,
                &mut visited,
                &mut missing_parents,
                &mut unreadable_commits,
            );
        }
    }

    if missing_parents.is_empty() && unreadable_commits.is_empty() {
        let shallow_note = if shallow.is_empty() {
            String::new()
        } else {
            format!("; shallow boundary at {} commit(s)", shallow.len())
        };
        return Ok(VerifyResult {
            check: "dag_connectivity".to_string(),
            status: "ok".to_string(),
            details: Some(format!(
                "DAG is connected ({} commits reachable from {} head(s){})",
                visited.len(),
                heads.len(),
                shallow_note
            )),
        });
    }

    // Both conditions get said, and the count is reported as a floor rather
    // than a total when the walk stopped early, because a caller comparing it
    // against `objects_checked` would otherwise read the shortfall as a second
    // finding.
    let mut details = String::new();
    if !missing_parents.is_empty() {
        details.push_str(&format!(
            "{} parent commit(s) are named by a commit here but are not in this repository, so part of the history is unreachable. ",
            missing_parents.len()
        ));
    }
    if !unreadable_commits.is_empty() {
        details.push_str(&format!(
            "{} reachable commit(s) are present but could not be read back, so the walk stopped at each of them: {} commit(s) reached is a lower bound, not a total, and anything only behind them has not been checked. The reason for each is in the server log. ",
            unreadable_commits.len(),
            visited.len()
        ));
    }
    details.push_str("Damaged or absent objects have to be restored or refetched.");

    Ok(VerifyResult {
        check: "dag_connectivity".to_string(),
        status: "error".to_string(),
        details: Some(details),
    })
}

/// Walk the commit DAG from one head, recording what it could not read.
///
/// The read used to be `if let Ok(Object::Commit(commit)) = store.read(...)`
/// with no `else`, which gave an unreadable commit exactly the same effect as
/// a root commit: no parents, walk over. The whole purpose of this function is
/// to find damage, and it was structurally unable to report the one kind of
/// damage it was most likely to hit first.
///
/// What that produced was not a missed finding but a false one. `verify_dag`
/// has only ever concluded from `missing_parents`, and a parent is "missing"
/// only when its *child* was read well enough to name it. An unreadable commit
/// names nothing, so the walk stopped there with `missing_parents` empty and
/// the check reported "DAG is connected (N commits reachable)" -- a positive
/// statement about connectivity, derived from a walk that had stopped, with N
/// counting only the part it got through.
///
/// `unreadable` is kept separate from `missing` because the two call for
/// different work: a missing object has to be refetched from somewhere that
/// still has it, while an object that is present and will not read back is a
/// damaged local file, which is also the case where `objects_checked` and the
/// reachable count disagree.
///
/// `visited` is still marked before the read, so a cycle cannot recurse
/// forever. That means an unreadable commit is counted as reached, which is
/// why `verify_dag` reports the count as a floor rather than a total whenever
/// this list is non-empty.
fn walk_commit_dag(
    store: &ObjectStore,
    hash: &str,
    shallow: &std::collections::HashSet<String>,
    visited: &mut std::collections::HashSet<String>,
    missing: &mut Vec<String>,
    unreadable: &mut Vec<String>,
) {
    if !visited.insert(hash.to_string()) {
        return;
    }

    let hash_obj = ObjectHash::from_hex(hash.to_string());
    match store.read(&hash_obj) {
        Ok(Object::Commit(commit)) => {
            for parent in &commit.parents {
                let parent_str = parent.to_string();
                if store.exists(parent) {
                    walk_commit_dag(store, &parent_str, shallow, visited, missing, unreadable);
                } else if !shallow.contains(hash) {
                    missing.push(parent_str);
                }
            }
        }
        Ok(other) => {
            eprintln!(
                "verify: {} is reachable as a commit but is a {}",
                hash,
                other.type_name()
            );
            unreadable.push(hash.to_string());
        }
        Err(e) => {
            // Authored sentence to the caller, foreign text to the log, as
            // `unreadable()` above explains for the other checks.
            eprintln!("verify: commit {} could not be read: {}", hash, e);
            unreadable.push(hash.to_string());
        }
    }
}

fn verify_index(
    repo_root: &std::path::Path,
    store: &ObjectStore,
) -> Result<VerifyResult, crate::errors::LitError> {
    let index = crate::storage::Index::load(repo_root)?;
    let mut missing = 0usize;

    for entry in index.sorted_entries() {
        let hash = ObjectHash::from_hex(entry.hash.clone());
        if !store.exists(&hash) {
            missing += 1;
        }
    }

    if missing == 0 {
        Ok(VerifyResult {
            check: "index".to_string(),
            status: "ok".to_string(),
            details: Some(format!(
                "All {} index entries reference valid objects",
                index.entries.len()
            )),
        })
    } else {
        Ok(VerifyResult {
            check: "index".to_string(),
            status: "error".to_string(),
            details: Some(format!(
                "{} index entries reference missing objects",
                missing
            )),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A check that could not run does not quote the reason it could not.
    ///
    /// The four arms this guards used to pass `std::fs` and index-layer text
    /// straight into `details`, which `GET /api/v1/verify` and the
    /// `ironvcs_verify` MCP tool return to a caller.
    #[test]
    fn a_check_that_could_not_run_does_not_quote_the_reason() {
        let r = unreadable(
            "index",
            "the index file",
            "Failed to read index: Access is denied. (os error 5)",
        );

        let details = r.details.unwrap();
        assert!(
            !details.contains("os error"),
            "io text reached a caller: {}",
            details
        );
        assert!(
            !details.contains("Access is denied"),
            "io text reached a caller: {}",
            details
        );
        assert!(
            details.contains("the index file"),
            "nothing authored to say: {}",
            details
        );
    }

    /// A check that could not run is not reported as a check that passed.
    ///
    /// The distinction a caller cannot recover for itself: "found nothing
    /// wrong" and "did not run" are both an absence of findings, and only one
    /// means the repository is sound. An earlier round found an
    /// `unwrap_or_default` here reporting "All 0 refs valid" for a ref store
    /// it had failed to read, so this is a guard against the shape as much as
    /// against the line.
    #[test]
    fn a_check_that_could_not_run_is_not_a_check_that_passed() {
        let r = unreadable("refs", "the ref store", "whatever went wrong");

        assert_eq!(r.status, "error");
        let details = r.details.unwrap();
        assert!(
            details.contains("not known to be valid"),
            "a caller cannot tell this from a pass: {}",
            details
        );
    }
}
