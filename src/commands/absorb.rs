use crate::core::diff::{myers_diff, tree_files_by_path, DiffOp};
use crate::core::merge::{
    build_tree_from_file_entries, find_merge_base, is_ancestor, three_way_merge_line_slices,
};
use crate::core::{find_repo_root, read_head, Blob, Commit, Object, ObjectHash};
use crate::errors::LitError;
use crate::response::CommandResponse;
use crate::storage::{Index, ObjectStore};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;

/// Default maximum number of first-parent commits considered when `--base` is
/// omitted.
const DEFAULT_MAX_COMMITS: usize = 50;

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AbsorbResponse {
    pub absorbed: Vec<AbsorbEntry>,
    pub unmatched: Vec<String>,
    pub message: String,
    #[serde(skip)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AbsorbEntry {
    pub file: String,
    pub target_commit: String,
    pub target_message: String,
    pub hunks: usize,
}

impl CommandResponse for AbsorbResponse {
    fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    fn command_name(&self) -> &'static str {
        "absorb"
    }
    fn human_readable(&self) -> String {
        let mut out = format!("{}\n", self.message);
        for entry in &self.absorbed {
            out.push_str(&format!(
                "  {} ({} hunk{}) -> {} ({})\n",
                entry.file,
                entry.hunks,
                if entry.hunks == 1 { "" } else { "s" },
                &entry.target_commit[..8.min(entry.target_commit.len())],
                entry.target_message,
            ));
        }
        if !self.unmatched.is_empty() {
            out.push_str("\n  Unmatched files (kept in working tree):\n");
            for f in &self.unmatched {
                out.push_str(&format!("    {}\n", f));
            }
        }
        out
    }
}

/// A contiguous line change between `HEAD` and the working tree.
#[derive(Debug, Clone)]
struct RawHunk {
    old_start: usize,
    old_len: usize,
    new_lines: Vec<String>,
}

/// A hunk attributed to a specific ancestor commit in the absorbable chain,
/// mapped back into that commit's exact 0-based line coordinates.
#[derive(Debug, Clone)]
struct TargetHunk {
    target_ci: usize,
    orig_start: usize,
    orig_len: usize,
    new_lines: Vec<String>,
}

/// Split UTF-8 text into line slices while preserving exact line endings
/// (LF/CRLF and presence or absence of a trailing newline).
fn split_lines_preserving_endings(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(|s| s.to_string()).collect()
}

/// Compute contiguous change hunks transforming `old` into `new`.
fn diff_to_raw_hunks(old: &[String], new: &[String]) -> Vec<RawHunk> {
    let old_refs: Vec<&str> = old.iter().map(String::as_str).collect();
    let new_refs: Vec<&str> = new.iter().map(String::as_str).collect();
    let ops = myers_diff(&old_refs, &new_refs);

    let mut hunks = Vec::new();
    let mut current: Option<RawHunk> = None;
    let mut old_idx = 0usize;

    for op in ops {
        match op {
            DiffOp::Equal(_) => {
                if let Some(h) = current.take() {
                    hunks.push(h);
                }
                old_idx += 1;
            }
            DiffOp::Delete(_) => {
                let h = current.get_or_insert(RawHunk {
                    old_start: old_idx,
                    old_len: 0,
                    new_lines: Vec::new(),
                });
                h.old_len += 1;
                old_idx += 1;
            }
            DiffOp::Insert(line) => {
                let h = current.get_or_insert(RawHunk {
                    old_start: old_idx,
                    old_len: 0,
                    new_lines: Vec::new(),
                });
                h.new_lines.push(line.to_string());
            }
        }
    }
    if let Some(h) = current {
        hunks.push(h);
    }
    hunks
}

/// Apply a set of target hunks directly to their owning commit's original
/// line array. Rejects overlapping or out-of-bounds hunks cleanly.
fn apply_target_hunks(lines: &[String], hunks: &[&TargetHunk]) -> Option<Vec<String>> {
    let mut sorted: Vec<&TargetHunk> = hunks.to_vec();
    sorted.sort_by_key(|h| (h.orig_start, h.orig_len));

    for (idx, h) in sorted.iter().enumerate() {
        if h.orig_start.checked_add(h.orig_len)? > lines.len() {
            return None;
        }
        if idx > 0 {
            let prev = sorted[idx - 1];
            let prev_end = prev.orig_start + prev.orig_len;
            if prev.orig_len == 0 && h.orig_len == 0 {
                if prev.orig_start >= h.orig_start {
                    return None;
                }
            } else if h.orig_len == 0 {
                if prev_end >= h.orig_start {
                    return None;
                }
            } else if prev_end > h.orig_start {
                return None;
            }
        }
    }

    let mut out = Vec::with_capacity(lines.len());
    let mut cursor = 0usize;
    for h in &sorted {
        out.extend(lines[cursor..h.orig_start].iter().cloned());
        out.extend(h.new_lines.iter().cloned());
        cursor = h.orig_start + h.orig_len;
    }
    out.extend(lines[cursor..].iter().cloned());
    Some(out)
}

/// Simulate applying `hunks` into their respective commits and propagating the
/// resulting edits forward through every descendant commit via shift-safe
/// 3-way line merge.
///
/// Returns `Some(new_versions)` (indexed parallel to `commit_lines`) if and
/// only if every hunk commutes cleanly to `HEAD` with zero merge conflicts.
fn simulate_file_hunks(
    commit_lines: &[Option<Vec<String>>],
    hunks: &[TargetHunk],
) -> Option<Vec<Option<Vec<String>>>> {
    if hunks.is_empty() {
        return None;
    }

    let mut by_commit: HashMap<usize, Vec<&TargetHunk>> = HashMap::new();
    let mut min_ci = usize::MAX;
    for h in hunks {
        by_commit.entry(h.target_ci).or_default().push(h);
        if h.target_ci < min_ci {
            min_ci = h.target_ci;
        }
    }

    let mut new_versions: Vec<Option<Vec<String>>> = commit_lines.to_vec();
    for ci in min_ci..commit_lines.len() {
        let orig_cur = commit_lines[ci].as_ref()?;
        let patched_cur = match by_commit.get(&ci) {
            Some(hs) => apply_target_hunks(orig_cur, hs)?,
            None => orig_cur.clone(),
        };

        if ci == min_ci {
            new_versions[ci] = Some(patched_cur);
        } else {
            let base = commit_lines[ci - 1].as_ref()?;
            let ours = new_versions[ci - 1].as_ref()?;
            let theirs = &patched_cur;
            if ours == base {
                new_versions[ci] = Some(patched_cur);
            } else if theirs == base {
                new_versions[ci] = Some(ours.clone());
            } else {
                let base_refs: Vec<&str> = base.iter().map(String::as_str).collect();
                let ours_refs: Vec<&str> = ours.iter().map(String::as_str).collect();
                let theirs_refs: Vec<&str> = theirs.iter().map(String::as_str).collect();
                let merged = three_way_merge_line_slices(&base_refs, &ours_refs, &theirs_refs)?;
                new_versions[ci] = Some(merged);
            }
        }
    }

    Some(new_versions)
}

/// Read a blob from `store` as UTF-8 text, returning `Ok(None)` for binary or
/// non-UTF-8 content.
fn read_text_blob(store: &ObjectStore, hash_hex: &str) -> Result<Option<String>, LitError> {
    let hash = ObjectHash::from_hex(hash_hex.to_string());
    match store.read(&hash)? {
        Object::Blob(blob) => {
            if blob.content.contains(&0) {
                return Ok(None);
            }
            match std::str::from_utf8(&blob.content) {
                Ok(s) => Ok(Some(s.to_string())),
                Err(_) => Ok(None),
            }
        }
        other => Err(LitError::Repository(format!(
            "Expected blob at {}, found {}",
            hash.short(),
            other.type_name()
        ))),
    }
}

/// Auto-assign working-tree diff hunks into the ancestor commits that last
/// modified those lines, rewriting the linear first-parent history cleanly.
///
/// - Each changed text file is diffed against `HEAD` into contiguous hunks.
/// - Forward Myers-diff line provenance across the absorbable commit chain maps
///   every line in `HEAD` back to `(owner_commit, exact_line_in_owner_commit)`.
/// - A hunk is only matched when every touched line (or both surrounding lines
///   for an interior pure insertion) belongs unambiguously to one commit in
///   range and commutes cleanly through all descendant commits via 3-way merge.
/// - Ambiguous, out-of-range, binary, or non-commuting hunks are left untouched
///   in the working tree and reported in `unmatched`.
/// - `--dry-run` performs the exact same provenance and commutation simulation
///   without writing any object, ref, or index entry.
pub fn execute(base: Option<String>, dry_run: bool) -> Result<AbsorbResponse, LitError> {
    let repo_root = find_repo_root()?;

    // Refuse while a rebase or merge conflict session is active.
    let meta_dir = crate::core::layout::metadata_dir(&repo_root);
    if meta_dir.join("rebase").exists() {
        return Err(LitError::general("A rebase is already in progress"));
    }
    let merge_dir = meta_dir.join("merge");
    if merge_dir.join("conflicts.json").exists() || merge_dir.join("MERGE_HEAD").exists() {
        return Err(LitError::general(
            "a merge is already in progress and is waiting on conflicts",
        ));
    }

    let store = ObjectStore::new(&repo_root);
    let head_hash = read_head(&repo_root)?;
    let head_obj = ObjectHash::from_hex(head_hash.clone());

    // Resolve optional `--base` stop commit (the base itself is never rewritten).
    let stop_hash: Option<String> = match base.as_deref() {
        Some(spec) => {
            let resolved = crate::core::revision::resolve(&repo_root, spec)?;
            let base_obj = ObjectHash::from_hex(resolved.clone());
            match store.read(&base_obj)? {
                Object::Commit(_) => {}
                _ => return Err(LitError::invalid_input("Base revision is not a commit")),
            }
            if is_ancestor(&store, &base_obj, &head_obj)? {
                Some(resolved)
            } else {
                match find_merge_base(&store, &head_obj, &base_obj)? {
                    Some(mb) => Some(mb.to_string()),
                    None => {
                        return Err(LitError::general(format!(
                            "{} and {} share no common commit, so absorb cannot determine a \
                             commit range",
                            head_obj.short(),
                            base_obj.short()
                        )));
                    }
                }
            }
        }
        None => None,
    };

    // Walk first-parent history from HEAD back to `stop_hash` (exclusive),
    // stopping before any merge commit.
    let mut warnings: Vec<String> = Vec::new();
    let mut chain_rev: Vec<(String, Commit)> = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut current = head_hash.clone();

    loop {
        if stop_hash.as_deref() == Some(current.as_str()) {
            break;
        }
        if !visited.insert(current.clone()) {
            return Err(LitError::Repository(
                "Commit graph contains a cycle".to_string(),
            ));
        }

        let commit = match store.read(&ObjectHash::from_hex(current.clone()))? {
            Object::Commit(c) => c,
            _ => {
                return Err(LitError::Repository(
                    "Expected commit object while walking history for absorb".to_string(),
                ));
            }
        };

        if commit.parents.len() > 1 {
            if stop_hash.is_some() {
                warnings.push(format!(
                    "Stopped absorb range before merge commit {}; earlier commits were not \
                     considered",
                    &current[..16.min(current.len())]
                ));
            }
            break;
        }

        let next = commit.parents.first().map(|p| p.to_string());
        chain_rev.push((current, commit));

        if stop_hash.is_none() && chain_rev.len() >= DEFAULT_MAX_COMMITS {
            break;
        }
        match next {
            Some(p) => current = p,
            None => break,
        }
    }

    // Order oldest -> newest (`chain.last()` is `HEAD` when non-empty).
    let chain: Vec<(String, Commit)> = chain_rev.into_iter().rev().collect();

    // Load `HEAD` commit tree and index to find all tracked files with
    // uncommitted changes relative to `HEAD`.
    let head_commit = match store.read(&head_obj)? {
        Object::Commit(c) => c,
        _ => return Err(LitError::Repository("HEAD is not a commit".to_string())),
    };
    let head_files = tree_files_by_path(&store, &head_commit.tree)?;
    let index = Index::load(&repo_root)?;

    let mut candidate_paths: BTreeSet<String> = BTreeSet::new();
    candidate_paths.extend(head_files.keys().cloned());
    candidate_paths.extend(index.entries.keys().cloned());

    let mut changed_text_files: Vec<(String, String, String)> = Vec::new();
    let mut unmatched: BTreeSet<String> = BTreeSet::new();

    for path in candidate_paths {
        let disk_path = repo_root.join(&path);
        match head_files.get(&path) {
            None => {
                // Staged brand-new file not in HEAD: cannot be absorbed into an
                // ancestor commit.
                unmatched.insert(path);
            }
            Some((head_blob_hash, _mode)) => {
                if !disk_path.exists() {
                    // Whole-file deletion is left unmatched rather than
                    // silently vanishing a file from an older commit.
                    unmatched.insert(path);
                    continue;
                }
                let disk_bytes = fs::read(&disk_path)
                    .map_err(|e| LitError::io(format!("Failed to read '{}': {}", path, e)))?;
                let head_blob = match store.read(&ObjectHash::from_hex(head_blob_hash.clone()))? {
                    Object::Blob(b) => b.content,
                    other => {
                        return Err(LitError::Repository(format!(
                            "Expected blob for '{}', found {}",
                            path,
                            other.type_name()
                        )));
                    }
                };
                if disk_bytes == head_blob {
                    continue;
                }
                if disk_bytes.contains(&0) || head_blob.contains(&0) {
                    unmatched.insert(path);
                    continue;
                }
                match (
                    std::str::from_utf8(&head_blob),
                    std::str::from_utf8(&disk_bytes),
                ) {
                    (Ok(head_str), Ok(work_str)) => {
                        changed_text_files.push((path, head_str.to_string(), work_str.to_string()));
                    }
                    _ => {
                        unmatched.insert(path);
                    }
                }
            }
        }
    }

    if changed_text_files.is_empty() && unmatched.is_empty() {
        return Ok(AbsorbResponse {
            absorbed: Vec::new(),
            unmatched: Vec::new(),
            message: "No uncommitted changes to absorb".to_string(),
            warnings,
        });
    }

    if chain.is_empty() {
        for (path, _, _) in changed_text_files {
            unmatched.insert(path);
        }
        return Ok(AbsorbResponse {
            absorbed: Vec::new(),
            unmatched: unmatched.into_iter().collect(),
            message: "No absorbable commits in range".to_string(),
            warnings,
        });
    }

    // Load file maps for the immutable floor commit (parent of `chain[0]`, if
    // any) and every commit in `chain`.
    let floor_files: HashMap<String, (String, String)> = match chain[0].1.parents.first() {
        Some(floor_hash) => match store.read(floor_hash)? {
            Object::Commit(c) => tree_files_by_path(&store, &c.tree)?,
            _ => HashMap::new(),
        },
        None => HashMap::new(),
    };

    let mut chain_trees: Vec<HashMap<String, (String, String)>> = Vec::with_capacity(chain.len());
    for (_, commit) in &chain {
        chain_trees.push(tree_files_by_path(&store, &commit.tree)?);
    }

    // Plan per-file hunk absorptions and verify commutation in memory.
    let mut planned_versions: BTreeMap<String, Vec<Option<Vec<String>>>> = BTreeMap::new();
    let mut planned_counts: Vec<(String, usize, usize)> = Vec::new(); // (file, target_ci, hunks)
    let mut oldest_target_ci: Option<usize> = None;

    for (path, head_str, work_str) in changed_text_files {
        let floor_lines: Option<Vec<String>> = match floor_files.get(&path) {
            Some((h, _)) => match read_text_blob(&store, h)? {
                Some(txt) => Some(split_lines_preserving_endings(&txt)),
                None => {
                    unmatched.insert(path);
                    continue;
                }
            },
            None => None,
        };

        let mut commit_lines: Vec<Option<Vec<String>>> = Vec::with_capacity(chain.len());
        let mut saw_binary = false;
        for tree_map in &chain_trees {
            match tree_map.get(&path) {
                Some((h, _)) => match read_text_blob(&store, h)? {
                    Some(txt) => commit_lines.push(Some(split_lines_preserving_endings(&txt))),
                    None => {
                        saw_binary = true;
                        break;
                    }
                },
                None => commit_lines.push(None),
            }
        }
        if saw_binary {
            unmatched.insert(path);
            continue;
        }

        // Forward Myers-diff line provenance across `chain`:
        // `prov[l] = Some((owner_ci, orig_line_idx_in_owner_ci))` or `None` if
        // the line existed unchanged before `chain[0]`.
        let mut prev_existed = floor_lines.is_some();
        let mut prev_lines: Vec<String> = floor_lines.unwrap_or_default();
        let mut prev_prov: Vec<Option<(usize, usize)>> = vec![None; prev_lines.len()];
        let mut empty_file_creator: Option<usize> = None;

        for (ci, opt_lines) in commit_lines.iter().enumerate() {
            match opt_lines {
                None => {
                    prev_existed = false;
                    prev_lines.clear();
                    prev_prov.clear();
                    empty_file_creator = None;
                }
                Some(cur_lines) => {
                    if cur_lines.is_empty() {
                        if !prev_existed {
                            empty_file_creator = Some(ci);
                        } else if !prev_lines.is_empty() {
                            empty_file_creator = None;
                        }
                        prev_existed = true;
                        prev_lines.clear();
                        prev_prov.clear();
                        continue;
                    }
                    empty_file_creator = None;
                    let prev_refs: Vec<&str> = prev_lines.iter().map(String::as_str).collect();
                    let cur_refs: Vec<&str> = cur_lines.iter().map(String::as_str).collect();
                    let ops = myers_diff(&prev_refs, &cur_refs);

                    let mut cur_prov = Vec::with_capacity(cur_lines.len());
                    let mut old_i = 0usize;
                    let mut new_i = 0usize;
                    for op in ops {
                        match op {
                            DiffOp::Equal(_) => {
                                cur_prov.push(prev_prov[old_i]);
                                old_i += 1;
                                new_i += 1;
                            }
                            DiffOp::Delete(_) => {
                                old_i += 1;
                            }
                            DiffOp::Insert(_) => {
                                cur_prov.push(Some((ci, new_i)));
                                new_i += 1;
                            }
                        }
                    }
                    prev_existed = true;
                    prev_lines = cur_lines.clone();
                    prev_prov = cur_prov;
                }
            }
        }

        let head_lines = split_lines_preserving_endings(&head_str);
        let work_lines = split_lines_preserving_endings(&work_str);
        debug_assert_eq!(head_lines.len(), prev_prov.len());

        let raw_hunks = diff_to_raw_hunks(&head_lines, &work_lines);
        let mut candidates: Vec<TargetHunk> = Vec::new();
        let mut had_unmatched_hunk = false;

        for hunk in raw_hunks {
            let mapped = if hunk.old_len > 0 {
                let slice = &prev_prov[hunk.old_start..hunk.old_start + hunk.old_len];
                match slice.first().copied().flatten() {
                    Some((owner_ci, first_orig)) => {
                        let contiguous = slice
                            .iter()
                            .enumerate()
                            .all(|(offset, entry)| *entry == Some((owner_ci, first_orig + offset)));
                        if contiguous {
                            Some(TargetHunk {
                                target_ci: owner_ci,
                                orig_start: first_orig,
                                orig_len: hunk.old_len,
                                new_lines: hunk.new_lines,
                            })
                        } else {
                            None
                        }
                    }
                    None => None,
                }
            } else if head_lines.is_empty() {
                empty_file_creator.map(|owner_ci| TargetHunk {
                    target_ci: owner_ci,
                    orig_start: 0,
                    orig_len: 0,
                    new_lines: hunk.new_lines,
                })
            } else if hunk.old_start == 0 {
                match prev_prov[0] {
                    Some((owner_ci, 0)) => Some(TargetHunk {
                        target_ci: owner_ci,
                        orig_start: 0,
                        orig_len: 0,
                        new_lines: hunk.new_lines,
                    }),
                    _ => None,
                }
            } else if hunk.old_start == head_lines.len() {
                match prev_prov[head_lines.len() - 1] {
                    Some((owner_ci, orig_above)) => {
                        let owner_len = commit_lines[owner_ci]
                            .as_ref()
                            .map(|v| v.len())
                            .unwrap_or(0);
                        if orig_above + 1 == owner_len {
                            Some(TargetHunk {
                                target_ci: owner_ci,
                                orig_start: orig_above + 1,
                                orig_len: 0,
                                new_lines: hunk.new_lines,
                            })
                        } else {
                            None
                        }
                    }
                    None => None,
                }
            } else {
                match (prev_prov[hunk.old_start - 1], prev_prov[hunk.old_start]) {
                    (Some((ci_a, orig_a)), Some((ci_b, orig_b)))
                        if ci_a == ci_b && orig_b == orig_a + 1 =>
                    {
                        Some(TargetHunk {
                            target_ci: ci_a,
                            orig_start: orig_b,
                            orig_len: 0,
                            new_lines: hunk.new_lines,
                        })
                    }
                    _ => None,
                }
            };

            match mapped {
                Some(th) => candidates.push(th),
                None => had_unmatched_hunk = true,
            }
        }

        if candidates.is_empty() {
            unmatched.insert(path);
            continue;
        }

        // Verify commutation through all descendant commits via 3-way merge.
        let full_ok = simulate_file_hunks(&commit_lines, &candidates).filter(|versions| {
            had_unmatched_hunk || versions.last() == Some(&Some(work_lines.clone()))
        });

        let (accepted, final_versions) = match full_ok {
            Some(versions) => (candidates, versions),
            None => {
                // Fall back to greedy per-hunk commutation so non-conflicting
                // hunks still absorb cleanly while conflicting ones stay
                // unmatched in the working tree.
                let mut kept: Vec<TargetHunk> = Vec::new();
                let mut best_versions: Option<Vec<Option<Vec<String>>>> = None;
                for cand in candidates {
                    let mut trial = kept.clone();
                    trial.push(cand.clone());
                    if let Some(versions) = simulate_file_hunks(&commit_lines, &trial) {
                        kept = trial;
                        best_versions = Some(versions);
                    } else {
                        had_unmatched_hunk = true;
                    }
                }
                match best_versions {
                    Some(versions)
                        if had_unmatched_hunk
                            || versions.last() == Some(&Some(work_lines.clone())) =>
                    {
                        (kept, versions)
                    }
                    _ => {
                        unmatched.insert(path);
                        continue;
                    }
                }
            }
        };

        let mut per_commit_counts: BTreeMap<usize, usize> = BTreeMap::new();
        for h in &accepted {
            *per_commit_counts.entry(h.target_ci).or_insert(0) += 1;
            oldest_target_ci = Some(match oldest_target_ci {
                Some(prev) => prev.min(h.target_ci),
                None => h.target_ci,
            });
        }
        for (target_ci, count) in per_commit_counts {
            planned_counts.push((path.clone(), target_ci, count));
        }
        planned_versions.insert(path.clone(), final_versions);

        if had_unmatched_hunk {
            unmatched.insert(path);
        }
    }

    let unmatched_list: Vec<String> = unmatched.into_iter().collect();

    let Some(oldest_ci) = oldest_target_ci else {
        return Ok(AbsorbResponse {
            absorbed: Vec::new(),
            unmatched: unmatched_list,
            message: "No hunks could be unambiguously absorbed".to_string(),
            warnings,
        });
    };

    if dry_run {
        let absorbed: Vec<AbsorbEntry> = planned_counts
            .into_iter()
            .map(|(file, target_ci, hunks)| {
                let (ref hash, ref commit) = chain[target_ci];
                AbsorbEntry {
                    file,
                    target_commit: hash.clone(),
                    target_message: commit.message.lines().next().unwrap_or("").to_string(),
                    hunks,
                }
            })
            .collect();
        let total_hunks: usize = absorbed.iter().map(|e| e.hunks).sum();
        let unique_commits: HashSet<&str> =
            absorbed.iter().map(|e| e.target_commit.as_str()).collect();
        return Ok(AbsorbResponse {
            message: format!(
                "Dry run: would absorb {} hunk(s) into {} commit(s)",
                total_hunks,
                unique_commits.len()
            ),
            absorbed,
            unmatched: unmatched_list,
            warnings,
        });
    }

    // Rewrite the linear commit chain from `oldest_ci` up to `HEAD`.
    let mut prev_new_hash: Option<ObjectHash> = chain[oldest_ci].1.parents.first().cloned();
    let mut rewritten_hashes: Vec<String> = chain.iter().map(|(h, _)| h.clone()).collect();
    let mut new_head_blobs: HashMap<String, (String, String)> = HashMap::new();

    for ci in oldest_ci..chain.len() {
        let orig_commit = &chain[ci].1;
        let mut tree_map = chain_trees[ci].clone();

        for (path, versions) in &planned_versions {
            if let Some(Some(lines)) = versions.get(ci) {
                let mode = tree_map
                    .get(path)
                    .map(|(_, m)| m.clone())
                    .unwrap_or_else(|| "100644".to_string());
                let new_bytes = lines.concat().into_bytes();
                let blob_hash = store.write(&Object::Blob(Blob::new(new_bytes)))?;
                let blob_hex = blob_hash.to_string();
                tree_map.insert(path.clone(), (blob_hex.clone(), mode.clone()));
                if ci == chain.len() - 1 {
                    new_head_blobs.insert(path.clone(), (blob_hex, mode));
                }
            }
        }

        let entries: Vec<(String, ObjectHash, String)> = tree_map
            .into_iter()
            .map(|(p, (h, m))| (p, ObjectHash::from_hex(h), m))
            .collect();
        let new_tree = build_tree_from_file_entries(&store, &entries)?;
        let parents: Vec<ObjectHash> = prev_new_hash.into_iter().collect();

        let rewritten = Commit::rewriting(
            orig_commit,
            new_tree,
            parents,
            orig_commit.author.clone(),
            orig_commit.message.clone(),
        );
        let new_hash = store.write(&Object::Commit(rewritten))?;
        rewritten_hashes[ci] = new_hash.to_string();
        prev_new_hash = Some(new_hash);
    }

    let new_head_hash = rewritten_hashes
        .last()
        .ok_or_else(|| LitError::general("Absorb rewrite chain unexpectedly empty"))?;
    crate::core::refs::advance_current_ref(&repo_root, new_head_hash)?;

    // Sync the index for absorbed files to the new `HEAD` blobs while leaving
    // completely unmatched files untouched in the index and working tree.
    let mut updated_index = Index::load(&repo_root)?;
    for (path, (blob_hash, mode)) in &new_head_blobs {
        updated_index.add(path.clone(), blob_hash.clone(), mode.clone());
    }
    updated_index.save(&repo_root)?;

    let absorbed: Vec<AbsorbEntry> = planned_counts
        .into_iter()
        .map(|(file, target_ci, hunks)| AbsorbEntry {
            file,
            target_commit: rewritten_hashes[target_ci].clone(),
            target_message: chain[target_ci]
                .1
                .message
                .lines()
                .next()
                .unwrap_or("")
                .to_string(),
            hunks,
        })
        .collect();

    let total_hunks: usize = absorbed.iter().map(|e| e.hunks).sum();
    let unique_commits: HashSet<&str> = absorbed.iter().map(|e| e.target_commit.as_str()).collect();
    let message = if unmatched_list.is_empty() {
        format!(
            "Absorbed {} hunk(s) into {} commit(s)",
            total_hunks,
            unique_commits.len()
        )
    } else {
        format!(
            "Absorbed {} hunk(s) into {} commit(s); {} unmatched file(s) kept in working tree",
            total_hunks,
            unique_commits.len(),
            unmatched_list.len()
        )
    };

    Ok(AbsorbResponse {
        absorbed,
        unmatched: unmatched_list,
        message,
        warnings,
    })
}
