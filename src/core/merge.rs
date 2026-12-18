/// 3-Way Merge Engine
///
/// Implements recursive 3-way merge with structured conflict output.
/// Supports strategies: recursive (default), ours, theirs.
use crate::core::diff::{myers_diff, DiffOp};
use crate::core::{Commit, Object, ObjectHash, Tree, TreeEntry};
use crate::storage::ObjectStore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Merge strategy
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeStrategy {
    Recursive,
    Ours,
    Theirs,
}

impl std::str::FromStr for MergeStrategy {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "recursive" => Ok(MergeStrategy::Recursive),
            "ours" => Ok(MergeStrategy::Ours),
            "theirs" => Ok(MergeStrategy::Theirs),
            _ => Err(format!(
                "Unknown merge strategy: '{}'. Valid: recursive, ours, theirs",
                s
            )),
        }
    }
}

/// Result of a merge operation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeResult {
    /// The merged tree (if merge succeeded or has conflicts with partial results)
    pub tree: Option<ObjectHash>,
    /// Whether the merge was a fast-forward
    pub fast_forward: bool,
    /// Whether conflicts were detected
    pub has_conflicts: bool,
    /// Per-file merge results
    pub file_results: Vec<FileMergeResult>,
    /// Strategy used
    pub strategy: String,
}

/// Per-file merge result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMergeResult {
    pub path: String,
    pub status: FileMergeStatus,
    /// Conflict regions, empty unless `status` is `Conflict`.
    ///
    /// `skip_serializing_if` without `default` makes a type that can be
    /// written and not read. `merge` serializes this list into
    /// `<metadata>/merge/conflicts.json`, where every clean, added or deleted
    /// entry omits the field; `resolve` deserializes the same file at the top
    /// of `execute`, before dispatching any subcommand, and serde requires a
    /// field with no default. So any merge with at least one non-conflicting
    /// file produced a conflict state that no `resolve` subcommand could open,
    /// and the repository was stuck: a second `merge` is refused while that
    /// file exists.
    ///
    /// **A `skip_serializing_if` is half of a round trip.** The other half is
    /// this `default`, and the pair has to be added together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<ConflictRegion>,
}

/// File-level merge status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileMergeStatus {
    Clean,
    Conflict,
    Added,
    Deleted,
    /// Both sides modified but auto-resolved
    AutoResolved,
}

/// A single conflict region in a file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictRegion {
    pub start_line: usize,
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
    pub base: Vec<String>,
}

/// Find the common ancestor (merge base) between two commits
/// Read a commit that an ancestry walk has reached, or say why it could not.
///
/// Both walks below used `if let Ok(Object::Commit(commit)) = store.read(hash)`
/// with no `else`, which turns every unreadable or wrong-typed object into
/// "this commit has no parents". A walk that cannot report an unreadable node
/// cannot distinguish "I finished" from "I stopped", and both of these walks
/// answer questions where the difference decides whether a merge happens:
/// `find_merge_base` reports no common ancestor, and `is_ancestor` reports not
/// an ancestor. Three lines from the swallow, the same function already fails
/// loudly on a depth limit -- a condition strictly less serious than a damaged
/// object graph.
///
/// There is no shallow clone or graft in this tool, so every parent named by a
/// reachable commit is supposed to be present. An absent or unreadable one is
/// damage, not a boundary, and is reported as such.
fn read_commit_in_walk(store: &ObjectStore, hash: &ObjectHash) -> Result<Commit, String> {
    match store.read(hash) {
        Ok(Object::Commit(commit)) => Ok(commit),
        Ok(other) => Err(format!(
            "Walking the history reached {}, which is a {} and not a commit, so the ancestry of these branches cannot be compared. The object graph is damaged; `verify` reports what is reachable.",
            hash.short(),
            other.type_name()
        )),
        Err(e) => Err(format!(
            "Commit {} is part of this history and could not be read ({}), so the ancestry of these branches cannot be compared. The object graph is damaged; `verify` reports what is reachable.",
            hash.short(),
            e
        )),
    }
}

pub fn find_merge_base(
    store: &ObjectStore,
    commit_a: &ObjectHash,
    commit_b: &ObjectHash,
) -> Result<Option<ObjectHash>, String> {
    // BFS from both commits, first intersection is the merge base
    let mut visited_a: HashMap<String, usize> = HashMap::new();
    let mut visited_b: HashMap<String, usize> = HashMap::new();
    let mut queue_a = vec![commit_a.clone()];
    let mut queue_b = vec![commit_b.clone()];
    let mut depth = 0usize;

    // Alternating BFS from both sides
    while !queue_a.is_empty() || !queue_b.is_empty() {
        // Process queue A
        let mut next_a = Vec::new();
        for hash in &queue_a {
            let key = hash.to_string();
            if visited_b.contains_key(&key) {
                return Ok(Some(hash.clone()));
            }
            if visited_a.contains_key(&key) {
                continue;
            }
            visited_a.insert(key, depth);

            let commit = read_commit_in_walk(store, hash)?;
            for parent in &commit.parents {
                if !visited_a.contains_key(&parent.to_string()) {
                    next_a.push(parent.clone());
                }
            }
        }
        queue_a = next_a;

        // Process queue B
        let mut next_b = Vec::new();
        for hash in &queue_b {
            let key = hash.to_string();
            if visited_a.contains_key(&key) {
                return Ok(Some(hash.clone()));
            }
            if visited_b.contains_key(&key) {
                continue;
            }
            visited_b.insert(key, depth);

            let commit = read_commit_in_walk(store, hash)?;
            for parent in &commit.parents {
                if !visited_b.contains_key(&parent.to_string()) {
                    next_b.push(parent.clone());
                }
            }
        }
        queue_b = next_b;
        depth += 1;

        // Safety limit
        if depth > 10000 {
            return Err("Merge base search exceeded depth limit".to_string());
        }
    }

    Ok(None) // No common ancestor
}

/// The merge base, or a refusal naming the two commits.
///
/// `find_merge_base` answering `None` means the two commits have no ancestor
/// in common, and the only honest thing a merge can do with that is decline.
/// Every caller instead wrote `None => None` and merged with no base at all,
/// which is not a degraded merge -- it is a different operation. With no base,
/// `merge_trees` sees a file one side deleted as a file the other side added
/// (`merge_file_entry`'s `(None, None, Some(_))` arm), marks it `Added`, puts
/// it in the merged tree, and reports `merged: true, has_conflicts: false`.
/// Every deletion on either side is reverted, cleanly and silently, and
/// `converge` does it with no human in the loop.
///
/// `rebase`'s `fork_point` was the one caller that already refused, and
/// `LitError::suggestions` has carried an arm for its wording since before
/// this commit -- an arm whose last line told the reader that `merge` is
/// refused between unrelated histories too. It was not. The guard phrase is
/// shared deliberately so that one arm covers all of them.
pub fn require_merge_base(
    store: &ObjectStore,
    ours: &ObjectHash,
    theirs: &ObjectHash,
) -> Result<ObjectHash, String> {
    match find_merge_base(store, ours, theirs)? {
        Some(base) => Ok(base),
        None => Err(format!(
            "{} and {} share no common commit, so there is no base to merge them against",
            ours.short(),
            theirs.short()
        )),
    }
}

/// Check if commit_a is an ancestor of commit_b (for fast-forward detection)
pub fn is_ancestor(
    store: &ObjectStore,
    ancestor: &ObjectHash,
    descendant: &ObjectHash,
) -> Result<bool, String> {
    if ancestor.to_string() == descendant.to_string() {
        return Ok(true);
    }

    let mut queue = vec![descendant.clone()];
    let mut visited = std::collections::HashSet::new();

    while let Some(hash) = queue.pop() {
        let key = hash.to_string();
        if key == ancestor.to_string() {
            return Ok(true);
        }
        if !visited.insert(key) {
            continue;
        }
        let commit = read_commit_in_walk(store, &hash)?;
        for parent in &commit.parents {
            queue.push(parent.clone());
        }
    }

    Ok(false)
}

/// Perform a 3-way merge between two trees with a common base
pub fn merge_trees(
    store: &ObjectStore,
    base_tree: Option<&Tree>,
    ours_tree: &Tree,
    theirs_tree: &Tree,
    strategy: MergeStrategy,
) -> Result<MergeResult, String> {
    // Collect files from all three trees
    let base_files = match base_tree {
        Some(t) => crate::core::diff::collect_tree_files(t, store, "")?,
        None => vec![],
    };
    let ours_files = crate::core::diff::collect_tree_files(ours_tree, store, "")?;
    let theirs_files = crate::core::diff::collect_tree_files(theirs_tree, store, "")?;

    let base_map: HashMap<String, ObjectHash> = base_files.into_iter().collect();
    let ours_map: HashMap<String, ObjectHash> = ours_files.into_iter().collect();
    let theirs_map: HashMap<String, ObjectHash> = theirs_files.into_iter().collect();

    // Collect all file paths
    let mut all_paths: Vec<String> = ours_map
        .keys()
        .chain(theirs_map.keys())
        .chain(base_map.keys())
        .cloned()
        .collect();
    all_paths.sort();
    all_paths.dedup();

    let mut file_results = Vec::new();
    let mut merged_entries: Vec<(String, ObjectHash)> = Vec::new();
    let mut has_conflicts = false;

    for path in &all_paths {
        let base_hash = base_map.get(path);
        let ours_hash = ours_map.get(path);
        let theirs_hash = theirs_map.get(path);

        let (result, merged_blob) =
            merge_file_entry(store, path, base_hash, ours_hash, theirs_hash, strategy)?;

        if result.status == FileMergeStatus::Conflict {
            has_conflicts = true;
        }

        // Determine which hash to use in the merged tree
        match result.status {
            FileMergeStatus::AutoResolved if strategy == MergeStrategy::Theirs => {
                if let Some(h) = theirs_hash {
                    merged_entries.push((path.clone(), h.clone()));
                }
            }
            FileMergeStatus::Clean | FileMergeStatus::AutoResolved => {
                if let Some(h) = merged_blob {
                    merged_entries.push((path.clone(), h));
                } else if let Some(h) = ours_hash {
                    if base_hash.map(|b| b == h).unwrap_or(false) {
                        // Ours unchanged from base, use theirs
                        if let Some(th) = theirs_hash {
                            merged_entries.push((path.clone(), th.clone()));
                        }
                    } else {
                        merged_entries.push((path.clone(), h.clone()));
                    }
                } else if let Some(th) = theirs_hash {
                    merged_entries.push((path.clone(), th.clone()));
                }
            }
            FileMergeStatus::Added => {
                if let Some(h) = ours_hash.or(theirs_hash) {
                    merged_entries.push((path.clone(), h.clone()));
                }
            }
            FileMergeStatus::Deleted => {
                // Don't include in merged tree
            }
            FileMergeStatus::Conflict => {
                // For conflicts with strategy override, pick accordingly
                match strategy {
                    MergeStrategy::Ours => {
                        if let Some(h) = ours_hash {
                            merged_entries.push((path.clone(), h.clone()));
                        }
                    }
                    MergeStrategy::Theirs => {
                        if let Some(h) = theirs_hash {
                            merged_entries.push((path.clone(), h.clone()));
                        }
                    }
                    MergeStrategy::Recursive => {
                        // Keep ours version in tree, conflicts recorded separately
                        if let Some(h) = ours_hash {
                            merged_entries.push((path.clone(), h.clone()));
                        }
                    }
                }
            }
        }

        file_results.push(result);
    }

    // Build the merged tree in every case, including an unresolved conflict.
    //
    // This used to answer `None` for a conflicted recursive merge, on the
    // reading that an unfinished merge has no tree. But `merged_entries` above
    // is already complete: non-conflicting paths hold their merged hash, files
    // added by either side are included, and a conflicted path holds *ours* as
    // a placeholder. That is precisely the set a caller needs to stage while
    // the conflicts are settled, and throwing it away is why finishing a
    // conflicted merge lost every file that existed only on the merged branch
    // -- nothing had ever put them in the index, so the tree built from the
    // index at `resolve --finish` did not contain them.
    //
    // `has_conflicts` remains the signal for "this merge is not finished", and
    // every caller already branches on it before reading `tree`.
    let tree_hash = Some(build_flat_tree(store, &merged_entries)?);

    Ok(MergeResult {
        tree: tree_hash,
        fast_forward: false,
        has_conflicts,
        file_results,
        strategy: format!("{:?}", strategy).to_lowercase(),
    })
}

/// Merge a single file entry using 3-way merge.
///
/// Returns `(FileMergeResult, Option<ObjectHash>)` where the second element is
/// set when a recursive 3-way line merge produced a brand-new merged blob in
/// `store`.
fn merge_file_entry(
    store: &ObjectStore,
    path: &str,
    base_hash: Option<&ObjectHash>,
    ours_hash: Option<&ObjectHash>,
    theirs_hash: Option<&ObjectHash>,
    strategy: MergeStrategy,
) -> Result<(FileMergeResult, Option<ObjectHash>), String> {
    match (base_hash, ours_hash, theirs_hash) {
        // File exists in base but not in both branches — both deleted
        (Some(_), None, None) => Ok((
            FileMergeResult {
                path: path.to_string(),
                status: FileMergeStatus::Deleted,
                conflicts: vec![],
            },
            None,
        )),

        // File only in ours (added by us, not in base or theirs)
        (None, Some(_), None) => Ok((
            FileMergeResult {
                path: path.to_string(),
                status: FileMergeStatus::Added,
                conflicts: vec![],
            },
            None,
        )),

        // File only in theirs (added by them)
        (None, None, Some(_)) => Ok((
            FileMergeResult {
                path: path.to_string(),
                status: FileMergeStatus::Added,
                conflicts: vec![],
            },
            None,
        )),

        // File added by both — check if same content
        (None, Some(o), Some(t)) => {
            if o == t {
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Clean,
                        conflicts: vec![],
                    },
                    None,
                ))
            } else {
                handle_content_conflict(store, path, None, Some(o), Some(t), strategy)
            }
        }

        // File in base and ours, deleted by theirs
        (Some(b), Some(o), None) => {
            if o == b {
                // We didn't change it, they deleted it — accept deletion
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Deleted,
                        conflicts: vec![],
                    },
                    None,
                ))
            } else {
                // We modified, they deleted — conflict
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Conflict,
                        conflicts: vec![ConflictRegion {
                            start_line: 1,
                            ours: vec!["(file modified)".to_string()],
                            theirs: vec!["(file deleted)".to_string()],
                            base: vec!["(file existed)".to_string()],
                        }],
                    },
                    None,
                ))
            }
        }

        // File in base and theirs, deleted by ours
        (Some(b), None, Some(t)) => {
            if t == b {
                // They didn't change it, we deleted it — accept deletion
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Deleted,
                        conflicts: vec![],
                    },
                    None,
                ))
            } else {
                // They modified, we deleted — conflict
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Conflict,
                        conflicts: vec![ConflictRegion {
                            start_line: 1,
                            ours: vec!["(file deleted)".to_string()],
                            theirs: vec!["(file modified)".to_string()],
                            base: vec!["(file existed)".to_string()],
                        }],
                    },
                    None,
                ))
            }
        }

        // File in all three — standard 3-way merge
        (Some(b), Some(o), Some(t)) => {
            if o == t {
                // Both made same change (or neither changed)
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Clean,
                        conflicts: vec![],
                    },
                    None,
                ))
            } else if o == b {
                // Only theirs changed — take theirs
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Clean,
                        conflicts: vec![],
                    },
                    None,
                ))
            } else if t == b {
                // Only ours changed — take ours
                Ok((
                    FileMergeResult {
                        path: path.to_string(),
                        status: FileMergeStatus::Clean,
                        conflicts: vec![],
                    },
                    None,
                ))
            } else {
                // Both changed differently — need content-level merge
                handle_content_conflict(store, path, Some(b), Some(o), Some(t), strategy)
            }
        }

        // No file anywhere (shouldn't happen)
        (None, None, None) => Ok((
            FileMergeResult {
                path: path.to_string(),
                status: FileMergeStatus::Clean,
                conflicts: vec![],
            },
            None,
        )),
    }
}

/// Outcome of a 3-way blob content merge.
pub enum BlobMergeOutcome {
    /// Non-overlapping text edits merged cleanly into a newly written blob.
    Merged(ObjectHash),
    /// Conflicting content; `marked_text` is `Some` for UTF-8 text blobs so the
    /// caller can write standard conflict markers to the working tree, and
    /// `None` for binary or ML model objects (which must never be corrupted
    /// with text markers).
    Conflict {
        conflicts: Vec<ConflictRegion>,
        marked_text: Option<String>,
    },
}

/// Attempt a 3-way content merge between `base_hash`, `ours_hash`, and
/// `theirs_hash` (used by both `merge` and `rebase`).
pub fn three_way_merge_blobs(
    store: &ObjectStore,
    base_hash: Option<&ObjectHash>,
    ours_hash: Option<&ObjectHash>,
    theirs_hash: Option<&ObjectHash>,
    ours_label: &str,
    theirs_label: &str,
) -> Result<BlobMergeOutcome, String> {
    // A model or binary file is a single merge unit; never inject text markers.
    let read = |hash: Option<&ObjectHash>| match hash {
        Some(h) => read_blob_text_lossless(store, h),
        None => Ok(Some(String::new())),
    };
    let (Some(base_content), Some(ours_content), Some(theirs_content)) =
        (read(base_hash)?, read(ours_hash)?, read(theirs_hash)?)
    else {
        return Ok(BlobMergeOutcome::Conflict {
            conflicts: vec![ConflictRegion {
                start_line: 1,
                ours: vec!["(binary or model: ours)".into()],
                theirs: vec!["(binary or model: theirs)".into()],
                base: vec![],
            }],
            marked_text: None,
        });
    };

    let trailing_newline = ours_content.ends_with('\n') || theirs_content.ends_with('\n');
    let base_lines: Vec<&str> = base_content.lines().collect();
    let ours_lines: Vec<&str> = ours_content.lines().collect();
    let theirs_lines: Vec<&str> = theirs_content.lines().collect();

    let merged = three_way_merge_labeled(
        &base_lines,
        &ours_lines,
        &theirs_lines,
        ours_label,
        theirs_label,
    );

    if merged.conflicts.is_empty() {
        let mut text = merged.merged_lines.join("\n");
        if trailing_newline && !text.is_empty() {
            text.push('\n');
        }
        let blob = Object::Blob(crate::core::Blob::new(text.into_bytes()));
        let hash = store.write(&blob)?;
        Ok(BlobMergeOutcome::Merged(hash))
    } else {
        let mut marked = merged.marked_lines.join("\n");
        if (trailing_newline || !marked.is_empty()) && !marked.ends_with('\n') {
            marked.push('\n');
        }
        Ok(BlobMergeOutcome::Conflict {
            conflicts: merged.conflicts,
            marked_text: Some(marked),
        })
    }
}

/// Whether raw file bytes still contain standard conflict marker lines
/// (`<<<<<<< `, `=======`, and `>>>>>>> `).
pub fn has_conflict_markers(content: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(content) else {
        return false;
    };
    let mut saw_start = false;
    let mut saw_mid = false;
    for line in text.lines() {
        if line.starts_with("<<<<<<<") {
            saw_start = true;
        } else if saw_start && line == "=======" {
            saw_mid = true;
        } else if saw_mid && line.starts_with(">>>>>>>") {
            return true;
        }
    }
    false
}

/// Handle content-level conflict between two versions
fn handle_content_conflict(
    store: &ObjectStore,
    path: &str,
    base_hash: Option<&ObjectHash>,
    ours_hash: Option<&ObjectHash>,
    theirs_hash: Option<&ObjectHash>,
    strategy: MergeStrategy,
) -> Result<(FileMergeResult, Option<ObjectHash>), String> {
    // For ours/theirs strategies, no conflict
    match strategy {
        MergeStrategy::Ours => {
            return Ok((
                FileMergeResult {
                    path: path.to_string(),
                    status: FileMergeStatus::AutoResolved,
                    conflicts: vec![],
                },
                None,
            ));
        }
        MergeStrategy::Theirs => {
            return Ok((
                FileMergeResult {
                    path: path.to_string(),
                    status: FileMergeStatus::AutoResolved,
                    conflicts: vec![],
                },
                None,
            ));
        }
        MergeStrategy::Recursive => {}
    }

    match three_way_merge_blobs(store, base_hash, ours_hash, theirs_hash, "ours", "theirs")? {
        BlobMergeOutcome::Merged(hash) => Ok((
            FileMergeResult {
                path: path.to_string(),
                status: FileMergeStatus::AutoResolved,
                conflicts: vec![],
            },
            Some(hash),
        )),
        BlobMergeOutcome::Conflict { conflicts, .. } => Ok((
            FileMergeResult {
                path: path.to_string(),
                status: FileMergeStatus::Conflict,
                conflicts,
            },
            None,
        )),
    }
}

/// An atomic edit replacing `base[base_start..base_end]` with `replacement`.
#[derive(Debug, Clone)]
struct EditHunk {
    base_start: usize,
    base_end: usize,
    replacement: Vec<String>,
}

/// Convert `myers_diff(base, side)` into sorted, disjoint base-indexed edit hunks.
fn diff_to_hunks(base: &[&str], side: &[&str]) -> Vec<EditHunk> {
    let ops = myers_diff(base, side);
    let mut hunks = Vec::new();
    let mut base_idx = 0usize;
    let mut current: Option<EditHunk> = None;

    for op in ops {
        match op {
            DiffOp::Equal(_) => {
                if let Some(h) = current.take() {
                    hunks.push(h);
                }
                base_idx += 1;
            }
            DiffOp::Delete(_) => {
                let h = current.get_or_insert(EditHunk {
                    base_start: base_idx,
                    base_end: base_idx,
                    replacement: Vec::new(),
                });
                base_idx += 1;
                h.base_end = base_idx;
            }
            DiffOp::Insert(line) => {
                let h = current.get_or_insert(EditHunk {
                    base_start: base_idx,
                    base_end: base_idx,
                    replacement: Vec::new(),
                });
                h.replacement.push(line.to_string());
            }
        }
    }
    if let Some(h) = current {
        hunks.push(h);
    }
    hunks
}

/// Whether two base-indexed edit hunks overlap or insert at the same boundary.
fn hunks_overlap(a: &EditHunk, b: &EditHunk) -> bool {
    let a_ins = a.base_start == a.base_end;
    let b_ins = b.base_start == b.base_end;
    if a_ins && b_ins {
        a.base_start == b.base_start
    } else if a_ins {
        b.base_start <= a.base_start && a.base_start <= b.base_end
    } else if b_ins {
        a.base_start <= b.base_start && b.base_start <= a.base_end
    } else {
        a.base_start < b.base_end && b.base_start < a.base_end
    }
}

/// Apply a slice of non-overlapping hunks within `base[range_start..range_end]`.
fn apply_hunks_in_range(
    base: &[&str],
    range_start: usize,
    range_end: usize,
    hunks: &[EditHunk],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = range_start;
    for h in hunks {
        for line in &base[cursor..h.base_start] {
            out.push((*line).to_string());
        }
        out.extend(h.replacement.iter().cloned());
        cursor = h.base_end;
    }
    for line in &base[cursor..range_end] {
        out.push((*line).to_string());
    }
    out
}

/// Result of a 3-way line merge
struct ThreeWayResult {
    merged_lines: Vec<String>,
    marked_lines: Vec<String>,
    conflicts: Vec<ConflictRegion>,
}

/// Perform a shift-safe 3-way merge of arbitrary line slices (for example,
/// lines produced by `str::split_inclusive('\n')` that preserve exact line
/// endings).
///
/// Returns `Some(merged_lines)` when every edit merges cleanly without
/// conflicts, or `None` if any region conflicts.
pub fn three_way_merge_line_slices(
    base: &[&str],
    ours: &[&str],
    theirs: &[&str],
) -> Option<Vec<String>> {
    let result = three_way_merge_labeled(base, ours, theirs, "ours", "theirs");
    if result.conflicts.is_empty() {
        Some(result.merged_lines)
    } else {
        None
    }
}

/// Perform shift-safe base-interval 3-way line merge.
#[cfg(test)]
fn three_way_merge(base: &[&str], ours: &[&str], theirs: &[&str]) -> ThreeWayResult {
    three_way_merge_labeled(base, ours, theirs, "ours", "theirs")
}

fn three_way_merge_labeled(
    base: &[&str],
    ours: &[&str],
    theirs: &[&str],
    ours_label: &str,
    theirs_label: &str,
) -> ThreeWayResult {
    let ours_hunks = diff_to_hunks(base, ours);
    let theirs_hunks = diff_to_hunks(base, theirs);

    let mut merged_lines = Vec::new();
    let mut marked_lines = Vec::new();
    let mut conflicts = Vec::new();

    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut j = 0usize;

    while i < ours_hunks.len() || j < theirs_hunks.len() {
        match (ours_hunks.get(i), theirs_hunks.get(j)) {
            (Some(oh), Some(th)) if hunks_overlap(oh, th) => {
                // Expand cluster to include every transitively overlapping hunk.
                let cluster_start = oh.base_start.min(th.base_start);
                let mut cluster_end = oh.base_end.max(th.base_end);
                let i_start = i;
                let j_start = j;
                i += 1;
                j += 1;
                loop {
                    let mut grew = false;
                    while let Some(next_o) = ours_hunks.get(i) {
                        if next_o.base_start < cluster_end
                            || (next_o.base_start == next_o.base_end
                                && next_o.base_start <= cluster_end)
                        {
                            cluster_end = cluster_end.max(next_o.base_end);
                            i += 1;
                            grew = true;
                        } else {
                            break;
                        }
                    }
                    while let Some(next_t) = theirs_hunks.get(j) {
                        if next_t.base_start < cluster_end
                            || (next_t.base_start == next_t.base_end
                                && next_t.base_start <= cluster_end)
                        {
                            cluster_end = cluster_end.max(next_t.base_end);
                            j += 1;
                            grew = true;
                        } else {
                            break;
                        }
                    }
                    if !grew {
                        break;
                    }
                }

                // Emit unchanged base prefix before cluster.
                for line in &base[cursor..cluster_start] {
                    merged_lines.push((*line).to_string());
                    marked_lines.push((*line).to_string());
                }

                let ours_region =
                    apply_hunks_in_range(base, cluster_start, cluster_end, &ours_hunks[i_start..i]);
                let theirs_region = apply_hunks_in_range(
                    base,
                    cluster_start,
                    cluster_end,
                    &theirs_hunks[j_start..j],
                );

                if ours_region == theirs_region {
                    // Both sides made the exact same change.
                    merged_lines.extend(ours_region.iter().cloned());
                    marked_lines.extend(ours_region);
                } else {
                    let base_region: Vec<String> = base[cluster_start..cluster_end]
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect();
                    conflicts.push(ConflictRegion {
                        start_line: cluster_start + 1,
                        ours: ours_region.clone(),
                        theirs: theirs_region.clone(),
                        base: base_region,
                    });
                    // Placeholder in `merged_lines` keeps ours; `marked_lines` gets markers.
                    merged_lines.extend(ours_region.iter().cloned());
                    marked_lines.push(format!("<<<<<<< {}", ours_label));
                    marked_lines.extend(ours_region);
                    marked_lines.push("=======".to_string());
                    marked_lines.extend(theirs_region);
                    marked_lines.push(format!(">>>>>>> {}", theirs_label));
                }

                cursor = cluster_end;
            }
            (Some(oh), Some(th)) if oh.base_start <= th.base_start => {
                for line in &base[cursor..oh.base_start] {
                    merged_lines.push((*line).to_string());
                    marked_lines.push((*line).to_string());
                }
                merged_lines.extend(oh.replacement.iter().cloned());
                marked_lines.extend(oh.replacement.iter().cloned());
                cursor = oh.base_end;
                i += 1;
            }
            (Some(oh), None) => {
                for line in &base[cursor..oh.base_start] {
                    merged_lines.push((*line).to_string());
                    marked_lines.push((*line).to_string());
                }
                merged_lines.extend(oh.replacement.iter().cloned());
                marked_lines.extend(oh.replacement.iter().cloned());
                cursor = oh.base_end;
                i += 1;
            }
            (_, Some(th)) => {
                for line in &base[cursor..th.base_start] {
                    merged_lines.push((*line).to_string());
                    marked_lines.push((*line).to_string());
                }
                merged_lines.extend(th.replacement.iter().cloned());
                marked_lines.extend(th.replacement.iter().cloned());
                cursor = th.base_end;
                j += 1;
            }
            (None, None) => break,
        }
    }

    for line in &base[cursor..] {
        merged_lines.push((*line).to_string());
        marked_lines.push((*line).to_string());
    }

    ThreeWayResult {
        merged_lines,
        marked_lines,
        conflicts,
    }
}

/// Read a blob as UTF-8 text; returns `Ok(None)` for binary blobs and ML models
/// so callers treat them as atomic conflict units rather than failing or
/// injecting text markers.
fn read_blob_text_lossless(
    store: &ObjectStore,
    hash: &ObjectHash,
) -> Result<Option<String>, String> {
    match store.read(hash)? {
        Object::Model(_) => Ok(None),
        Object::Blob(b) => match String::from_utf8(b.content) {
            Ok(s) => Ok(Some(s)),
            Err(_) => Ok(None),
        },
        _ => Err(format!("Expected blob object for hash {}", hash)),
    }
}

/// Build a nested tree hierarchy from `(relative_path, hash, mode)` entries,
/// supporting arbitrary subdirectory depth and preserving file modes.
pub fn build_tree_from_file_entries(
    store: &ObjectStore,
    entries: &[(String, ObjectHash, String)],
) -> Result<ObjectHash, String> {
    let mut root_entries: Vec<TreeEntry> = Vec::new();
    let mut subdirs: HashMap<String, Vec<(String, ObjectHash, String)>> = HashMap::new();

    for (path, hash, mode) in entries {
        if let Some(sep) = path.find('/') {
            let dir = &path[..sep];
            let rest = &path[sep + 1..];
            subdirs.entry(dir.to_string()).or_default().push((
                rest.to_string(),
                hash.clone(),
                mode.clone(),
            ));
        } else {
            root_entries.push(TreeEntry {
                mode: mode.clone(),
                name: path.clone(),
                hash: hash.clone(),
                object_type: "blob".to_string(),
            });
        }
    }

    for (dir, sub_entries) in &subdirs {
        let subtree_hash = build_tree_from_file_entries(store, sub_entries)?;
        root_entries.push(TreeEntry {
            mode: "040000".to_string(),
            name: dir.clone(),
            hash: subtree_hash,
            object_type: "tree".to_string(),
        });
    }

    root_entries.sort_by(|a, b| a.name.cmp(&b.name));

    let tree = Tree {
        entries: root_entries,
    };
    let tree_obj = Object::Tree(tree);
    store.write(&tree_obj)
}

/// Build a flat tree from (path, hash) pairs
fn build_flat_tree(
    store: &ObjectStore,
    entries: &[(String, ObjectHash)],
) -> Result<ObjectHash, String> {
    let with_modes: Vec<(String, ObjectHash, String)> = entries
        .iter()
        .map(|(p, h)| (p.clone(), h.clone(), "100644".to_string()))
        .collect();
    build_tree_from_file_entries(store, &with_modes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn test_merge_strategy_from_str() {
        assert_eq!(
            MergeStrategy::from_str("recursive").unwrap(),
            MergeStrategy::Recursive
        );
        assert_eq!(
            MergeStrategy::from_str("ours").unwrap(),
            MergeStrategy::Ours
        );
        assert_eq!(
            MergeStrategy::from_str("theirs").unwrap(),
            MergeStrategy::Theirs
        );
        assert!(MergeStrategy::from_str("invalid").is_err());
    }

    #[test]
    fn test_three_way_merge_no_conflict() {
        let base = vec!["line1", "line2", "line3"];
        let ours = vec!["line1", "MODIFIED", "line3"];
        let theirs = vec!["line1", "line2", "line3"];
        let result = three_way_merge(&base, &ours, &theirs);
        assert!(result.conflicts.is_empty());
    }

    #[test]
    fn test_three_way_merge_both_sides_different_regions() {
        let base = vec!["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let ours = vec!["A", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let theirs = vec!["a", "b", "c", "d", "e", "f", "g", "h", "i", "J"];
        let result = three_way_merge(&base, &ours, &theirs);
        assert!(result.conflicts.is_empty());
        assert_eq!(
            result.merged_lines,
            vec!["A", "b", "c", "d", "e", "f", "g", "h", "i", "J"]
        );
    }

    #[test]
    fn test_three_way_merge_handles_shifted_insertions_without_conflict() {
        let base = vec!["a", "b", "c", "d"];
        let ours = vec!["header1", "header2", "a", "b", "c", "d"];
        let theirs = vec!["a", "b", "c", "D-updated"];
        let result = three_way_merge(&base, &ours, &theirs);
        assert!(result.conflicts.is_empty());
        assert_eq!(
            result.merged_lines,
            vec!["header1", "header2", "a", "b", "c", "D-updated"]
        );
    }

    #[test]
    fn test_three_way_merge_identical_changes_do_not_conflict() {
        let base = vec!["a", "b", "c"];
        let ours = vec!["a", "SAME", "c"];
        let theirs = vec!["a", "SAME", "c"];
        let result = three_way_merge(&base, &ours, &theirs);
        assert!(result.conflicts.is_empty());
        assert_eq!(result.merged_lines, vec!["a", "SAME", "c"]);
    }

    #[test]
    fn test_three_way_merge_conflict() {
        let base = vec!["line1", "line2", "line3"];
        let ours = vec!["line1", "OURS", "line3"];
        let theirs = vec!["line1", "THEIRS", "line3"];
        let result = three_way_merge(&base, &ours, &theirs);
        assert!(!result.conflicts.is_empty());
        let marked = result.marked_lines.join("\n");
        assert!(marked.contains("<<<<<<< ours"));
        assert!(marked.contains("OURS"));
        assert!(marked.contains("======="));
        assert!(marked.contains("THEIRS"));
        assert!(marked.contains(">>>>>>> theirs"));
        assert!(has_conflict_markers(marked.as_bytes()));
        assert!(!has_conflict_markers(b"line1\nRESOLVED\nline3\n"));
    }
}
