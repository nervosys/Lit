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

    let message = if all_valid {
        "Repository is valid".to_string()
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
                Ok(_) => count += 1,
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
            details: Some(format!("All {} objects verified", count)),
        });
    }

    Ok((count, results))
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

    let mut visited = std::collections::HashSet::new();
    let mut missing_parents = Vec::new();

    for r in &heads {
        let hash = &r.hash;
        walk_commit_dag(store, hash, &mut visited, &mut missing_parents);
    }

    if missing_parents.is_empty() {
        Ok(VerifyResult {
            check: "dag_connectivity".to_string(),
            status: "ok".to_string(),
            details: Some(format!(
                "DAG is connected ({} commits reachable)",
                visited.len()
            )),
        })
    } else {
        Ok(VerifyResult {
            check: "dag_connectivity".to_string(),
            status: "error".to_string(),
            details: Some(format!(
                "{} missing parent commit(s)",
                missing_parents.len()
            )),
        })
    }
}

fn walk_commit_dag(
    store: &ObjectStore,
    hash: &str,
    visited: &mut std::collections::HashSet<String>,
    missing: &mut Vec<String>,
) {
    if visited.contains(hash) {
        return;
    }
    visited.insert(hash.to_string());

    let hash_obj = ObjectHash::from_hex(hash.to_string());
    if let Ok(Object::Commit(commit)) = store.read(&hash_obj) {
        for parent in &commit.parents {
            let parent_str = parent.to_string();
            if store.exists(parent) {
                walk_commit_dag(store, &parent_str, visited, missing);
            } else {
                missing.push(parent_str);
            }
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
