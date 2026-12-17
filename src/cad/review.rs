//! CAD assembly comparison, progressive manifest persistence, and PR review
//! orchestration.

use crate::cad::bundle::{validate_title, CadBundle, BUNDLE_VERSION};
use crate::cad::comment::{
    build_comment, input_field_label, input_field_order, ordered_frames, validate_revision,
    COMMENT_MARKER, LEGACY_COMMENT_MARKER,
};
use crate::cad::glb::mesh_signature;
use crate::cad::render::{render_view, CameraMetadata, RenderConfig, EPSILON_MM};
use crate::commands::pr::{get_pr, PrComment};
use crate::errors::LitError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// One changed gap/distance pair between two named solids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistanceChange {
    pub a: String,
    pub b: String,
    pub before: Option<f64>,
    pub after: Option<f64>,
}

/// Structured solid & interface delta between two CAD revisions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CadDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub bounds: Vec<String>,
    pub bores: Vec<String>,
    pub shape: Vec<String>,
    pub new_intersections: Vec<(String, String)>,
    pub resolved_intersections: Vec<(String, String)>,
    pub changed_intersections: Vec<(String, String)>,
    pub distances: Vec<DistanceChange>,
}

/// Changed shared parameter entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParameterChange {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Changed literal feature input dimension entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureDimensionChange {
    pub component: String,
    pub field: String,
    pub before: f64,
    pub after: f64,
    /// `(solid_name, feature_name)` pairs that moved from `before` to `after`.
    pub features: Vec<(String, String)>,
}

/// Rendered view metadata entry recorded in `manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewManifest {
    pub component: Option<String>,
    pub camera: CameraMetadata,
    pub sides: [bool; 2],
}

/// Complete machine-readable CAD review manifest (`manifest.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewManifest {
    pub version: u64,
    pub base: String,
    pub head: String,
    pub status: String,
    pub diff: CadDiff,
    /// `component_id -> { solid_name -> [reasons...] }`
    pub groups: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    pub edited: Vec<String>,
    pub unexpected: Vec<String>,
    pub parameters: Vec<ParameterChange>,
    pub fingerprints: Vec<String>,
    pub dimensions: Vec<FeatureDimensionChange>,
    pub mesh_compared: usize,
    pub views: Vec<ViewManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_view: Option<CameraMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_view: Option<CameraMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_mm: Option<f64>,
}

/// Options controlling [`run_review`].
#[derive(Debug, Clone)]
pub struct ReviewOptions {
    pub base_commit: String,
    pub head_commit: String,
    pub title: String,
    pub out_dir: Option<PathBuf>,
    pub no_render: bool,
    pub render_config: RenderConfig,
}

/// Output of [`run_review`].
#[derive(Debug, Clone)]
pub struct ReviewResult {
    pub manifest: ReviewManifest,
    pub comment_markdown: String,
    pub images_written: Vec<String>,
}

fn edited_map_keys<V: PartialEq>(
    before: &BTreeMap<String, V>,
    after: &BTreeMap<String, V>,
) -> Vec<String> {
    let mut keys: BTreeSet<&String> = BTreeSet::new();
    keys.extend(before.keys());
    keys.extend(after.keys());
    keys.into_iter()
        .filter(|k| before.get(*k) != after.get(*k))
        .cloned()
        .collect()
}

/// Compare two validated CAD bundles and compute the structured assembly diff.
pub fn compare_bundles(
    before: &CadBundle,
    after: &CadBundle,
    base_commit: &str,
    head_commit: &str,
) -> Result<ReviewManifest, LitError> {
    validate_revision(base_commit)?;
    validate_revision(head_commit)?;

    let before_solids: BTreeSet<&String> = before.solids.keys().collect();
    let after_solids: BTreeSet<&String> = after.solids.keys().collect();

    let added: Vec<String> = after_solids
        .difference(&before_solids)
        .map(|s| (*s).clone())
        .collect();
    let removed: Vec<String> = before_solids
        .difference(&after_solids)
        .map(|s| (*s).clone())
        .collect();
    let common: Vec<String> = before_solids
        .intersection(&after_solids)
        .map(|s| (*s).clone())
        .collect();

    let bounds: Vec<String> = common
        .iter()
        .filter(|k| before.solids[*k].bounds != after.solids[*k].bounds)
        .cloned()
        .collect();
    let bores: Vec<String> = common
        .iter()
        .filter(|k| before.solids[*k].holes != after.solids[*k].holes)
        .cloned()
        .collect();

    let bounds_set: BTreeSet<&str> = bounds.iter().map(String::as_str).collect();
    let bores_set: BTreeSet<&str> = bores.iter().map(String::as_str).collect();

    // Order-independent triangle-set mesh signatures on common solids whose
    // outer bounds and bore lists did not change.
    let candidates: Vec<&String> = common
        .iter()
        .filter(|k| !bounds_set.contains(k.as_str()) && !bores_set.contains(k.as_str()))
        .collect();

    let mut shape = Vec::new();
    for name in &candidates {
        let sig_before = mesh_signature(&before.meshes[*name])?;
        let sig_after = mesh_signature(&after.meshes[*name])?;
        if sig_before != sig_after {
            shape.push((*name).clone());
        }
    }

    // Intersections / overlaps
    let before_overlaps: BTreeSet<&(String, String)> = before.overlaps.keys().collect();
    let after_overlaps: BTreeSet<&(String, String)> = after.overlaps.keys().collect();
    let new_intersections: Vec<(String, String)> = after_overlaps
        .difference(&before_overlaps)
        .map(|p| (*p).clone())
        .collect();
    let resolved_intersections: Vec<(String, String)> = before_overlaps
        .difference(&after_overlaps)
        .map(|p| (*p).clone())
        .collect();
    let changed_intersections: Vec<(String, String)> = after_overlaps
        .intersection(&before_overlaps)
        .filter(|p| before.overlaps[*p] != after.overlaps[*p])
        .map(|p| (*p).clone())
        .collect();

    // Gaps / distances
    let mut all_gap_keys: BTreeSet<&(String, String)> = BTreeSet::new();
    all_gap_keys.extend(before.gaps.keys());
    all_gap_keys.extend(after.gaps.keys());
    let distances: Vec<DistanceChange> = all_gap_keys
        .into_iter()
        .filter_map(|pair| {
            let b_val = before.gaps.get(pair).copied();
            let a_val = after.gaps.get(pair).copied();
            if b_val != a_val {
                Some(DistanceChange {
                    a: pair.0.clone(),
                    b: pair.1.clone(),
                    before: b_val,
                    after: a_val,
                })
            } else {
                None
            }
        })
        .collect();

    let diff = CadDiff {
        added,
        removed,
        bounds,
        bores,
        shape,
        new_intersections,
        resolved_intersections,
        changed_intersections,
        distances,
    };

    // Group changed solids by owning component
    let mut changed_reasons: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (reason, names) in [
        ("added", &diff.added),
        ("removed", &diff.removed),
        ("bounds", &diff.bounds),
        ("bores", &diff.bores),
        ("shape", &diff.shape),
    ] {
        for name in names {
            changed_reasons
                .entry(name.clone())
                .or_default()
                .push(reason.to_string());
        }
    }

    let mut groups: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for (solid_name, reasons) in changed_reasons {
        let component = after
            .owners
            .get(&solid_name)
            .or_else(|| before.owners.get(&solid_name))
            .ok_or_else(|| LitError::invalid_input(format!("missing owner for {}", solid_name)))?
            .clone();
        groups
            .entry(component)
            .or_default()
            .insert(solid_name, reasons);
    }

    let edited = edited_map_keys(&before.components, &after.components);
    let edited_set: BTreeSet<&str> = edited.iter().map(String::as_str).collect();

    let param_keys = edited_map_keys(&before.parameters, &after.parameters);
    let parameters: Vec<ParameterChange> = param_keys
        .into_iter()
        .map(|k| ParameterChange {
            before: before.parameters.get(&k).cloned(),
            after: after.parameters.get(&k).cloned(),
            name: k,
        })
        .collect();

    let unexpected: Vec<String> = if parameters.is_empty() {
        groups
            .keys()
            .filter(|c| !edited_set.contains(c.as_str()))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    let fingerprints = edited_map_keys(&before.fingerprints, &after.fingerprints);
    let dimensions = compute_dimension_changes(before, after, &groups);

    Ok(ReviewManifest {
        version: BUNDLE_VERSION,
        base: base_commit.to_string(),
        head: head_commit.to_string(),
        status: "complete".to_string(),
        diff,
        groups,
        edited,
        unexpected,
        parameters,
        fingerprints,
        dimensions,
        mesh_compared: candidates.len(),
        views: Vec::new(),
        context: None,
        context_view: None,
        detail: None,
        detail_view: None,
        surface_mm: None,
    })
}

fn compute_dimension_changes(
    before: &CadBundle,
    after: &CadBundle,
    groups: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
) -> Vec<FeatureDimensionChange> {
    let mut solid_to_comp: BTreeMap<&str, &str> = BTreeMap::new();
    for (comp, solids) in groups {
        for solid in solids.keys() {
            solid_to_comp.insert(solid.as_str(), comp.as_str());
        }
    }

    // Group identical (component, field, before_bits, after_bits) edits cleanly
    type InputGroupKey = (String, usize, String, u64, u64);
    type InputGroupVal = (f64, f64, Vec<(String, String)>);
    let mut grouped: BTreeMap<InputGroupKey, InputGroupVal> = BTreeMap::new();

    for (key, &old_val) in &before.inputs {
        let Some(&new_val) = after.inputs.get(key) else {
            continue;
        };
        let (feat_name, solid_name, field) = key;
        if input_field_label(field).is_none() {
            continue;
        }
        let Some(&comp) = solid_to_comp.get(solid_name.as_str()) else {
            continue;
        };
        if (old_val - new_val).abs() < 1e-6 {
            continue;
        }
        let order = input_field_order(field).unwrap_or(usize::MAX);
        let group_key = (
            comp.to_string(),
            order,
            field.clone(),
            old_val.to_bits(),
            new_val.to_bits(),
        );
        grouped
            .entry(group_key)
            .or_insert_with(|| (old_val, new_val, Vec::new()))
            .2
            .push((solid_name.clone(), feat_name.clone()));
    }

    grouped
        .into_iter()
        .map(
            |((component, _, field, _, _), (before_val, after_val, features))| {
                FeatureDimensionChange {
                    component,
                    field,
                    before: before_val,
                    after: after_val,
                    features,
                }
            },
        )
        .collect()
}

fn persist_review(dir: &Path, manifest: &ReviewManifest, title: &str) -> Result<String, LitError> {
    let manifest_json = serde_json::to_string_pretty(manifest)
        .map_err(|e| LitError::general(format!("Failed to serialize manifest: {}", e)))?;
    fs::write(dir.join("manifest.json"), format!("{}\n", manifest_json))
        .map_err(|e| LitError::io(format!("Failed to write manifest.json: {}", e)))?;

    let md = build_comment(manifest, title, None, None, None)?;
    fs::write(dir.join("comment.md"), format!("{}\n", md))
        .map_err(|e| LitError::io(format!("Failed to write comment.md: {}", e)))?;
    Ok(md)
}

/// Run a complete CAD assembly review between `before` and `after`.
///
/// When `options.out_dir` is set, writes `manifest.json`, `comment.md`, and
/// rendered surface-diff PNGs (`{i}-0.png`, `{i}-1.png`, optional `context.png`
/// and `detail.png`) with progressive status persistence (`comparison-failed` →
/// `render-failed` → `complete`).
pub fn run_review(
    before: &CadBundle,
    after: &CadBundle,
    options: &ReviewOptions,
) -> Result<ReviewResult, LitError> {
    validate_title(&options.title)?;
    validate_revision(&options.base_commit)?;
    validate_revision(&options.head_commit)?;

    if let Some(ref dir) = options.out_dir {
        fs::create_dir_all(dir)
            .map_err(|e| LitError::io(format!("Failed to create output dir: {}", e)))?;
        let initial = ReviewManifest {
            version: BUNDLE_VERSION,
            base: options.base_commit.clone(),
            head: options.head_commit.clone(),
            status: "comparison-failed".to_string(),
            diff: CadDiff::default(),
            groups: BTreeMap::new(),
            edited: Vec::new(),
            unexpected: Vec::new(),
            parameters: Vec::new(),
            fingerprints: Vec::new(),
            dimensions: Vec::new(),
            mesh_compared: 0,
            views: Vec::new(),
            context: None,
            context_view: None,
            detail: None,
            detail_view: None,
            surface_mm: None,
        };
        persist_review(dir, &initial, &options.title)?;
    }

    let mut manifest = compare_bundles(before, after, &options.base_commit, &options.head_commit)?;
    let mut images_written = Vec::new();

    if !options.no_render && !manifest.groups.is_empty() {
        manifest.status = "render-failed".to_string();
        if let Some(ref dir) = options.out_dir {
            persist_review(dir, &manifest, &options.title)?;
        }

        // Assign deterministic numeric solid IDs across the union of solid names
        let mut all_names: BTreeSet<String> = BTreeSet::new();
        all_names.extend(before.solids.keys().cloned());
        all_names.extend(after.solids.keys().cloned());
        let solid_ids: BTreeMap<String, u32> = all_names
            .into_iter()
            .enumerate()
            .map(|(idx, name)| (name, (idx as u32) + 1))
            .collect();

        let frames = ordered_frames(&manifest);
        manifest.surface_mm = Some(options.render_config.epsilon_mm.max(EPSILON_MM / 10.0));

        for (i, frame) in frames.iter().enumerate() {
            let selected: BTreeSet<String> = match frame {
                Some(comp) => manifest.groups[comp].keys().cloned().collect(),
                None => manifest
                    .groups
                    .values()
                    .flat_map(|g| g.keys().cloned())
                    .collect(),
            };

            let (dx, dy) = union_xy_spans(before, after, &selected);
            let across = dy >= dx;

            let present_before = selected.iter().any(|n| before.solids.contains_key(n));
            let present_after = selected.iter().any(|n| after.solids.contains_key(n));
            let mut sides = Vec::new();
            if present_before {
                sides.push(0usize);
            }
            if present_after {
                sides.push(1usize);
            }

            let rendered = render_view(
                before,
                after,
                &solid_ids,
                &selected,
                &sides,
                across,
                false,
                false,
                options.render_config,
            )?;

            if let Some(ref dir) = options.out_dir {
                for (side, png_bytes) in &rendered.images {
                    let filename = format!("{}-{}.png", i, side);
                    fs::write(dir.join(&filename), png_bytes).map_err(|e| {
                        LitError::io(format!("Failed to write {}: {}", filename, e))
                    })?;
                    images_written.push(filename);
                }
            }

            manifest.views.push(ViewManifest {
                component: frame.clone(),
                camera: rendered.camera,
                sides: [present_before, present_after],
            });

            // Single-component edits with revised solids get context + optional detail close-up
            if manifest.groups.len() == 1 && present_after {
                let ctx = render_view(
                    before,
                    after,
                    &solid_ids,
                    &selected,
                    &[1],
                    across,
                    true,
                    false,
                    options.render_config,
                )?;
                if let Some(ref dir) = options.out_dir {
                    if let Some((_, png_bytes)) = ctx.images.first() {
                        fs::write(dir.join("context.png"), png_bytes).map_err(|e| {
                            LitError::io(format!("Failed to write context.png: {}", e))
                        })?;
                        images_written.push("context.png".to_string());
                    }
                }
                manifest.context = Some(true);
                manifest.context_view = Some(ctx.camera);

                if let Some(comp) = frame {
                    let group = &manifest.groups[comp];
                    let mut detail_candidates: Vec<&String> = group
                        .iter()
                        .filter(|(_, reasons)| {
                            matches!(
                                reasons.as_slice(),
                                [r] if r == "shape" || r == "bores"
                            )
                        })
                        .map(|(name, _)| name)
                        .collect();
                    // Prefer mesh-only ("shape") changes over "bores" for close-up
                    detail_candidates.sort_by_key(|n| {
                        let is_shape = group[*n].first().map(String::as_str) == Some("shape");
                        (!is_shape, (*n).as_str())
                    });
                    if let Some(detail_name) = detail_candidates.first() {
                        let mut detail_set = BTreeSet::new();
                        detail_set.insert((*detail_name).clone());
                        let detail_render = render_view(
                            before,
                            after,
                            &solid_ids,
                            &detail_set,
                            &[1],
                            false,
                            false,
                            true,
                            options.render_config,
                        )?;
                        if let Some(ref dir) = options.out_dir {
                            if let Some((_, png_bytes)) = detail_render.images.first() {
                                fs::write(dir.join("detail.png"), png_bytes).map_err(|e| {
                                    LitError::io(format!("Failed to write detail.png: {}", e))
                                })?;
                                images_written.push("detail.png".to_string());
                            }
                        }
                        manifest.detail = Some((*detail_name).clone());
                        manifest.detail_view = Some(detail_render.camera);
                    }
                }
            }
        }
    }

    manifest.status = "complete".to_string();
    let comment_markdown = if let Some(ref dir) = options.out_dir {
        persist_review(dir, &manifest, &options.title)?
    } else {
        build_comment(&manifest, &options.title, None, None, None)?
    };

    Ok(ReviewResult {
        manifest,
        comment_markdown,
        images_written,
    })
}

fn union_xy_spans(
    before: &CadBundle,
    after: &CadBundle,
    selected: &BTreeSet<String>,
) -> (f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for bundle in [before, after] {
        for name in selected {
            if let Some(solid) = bundle.solids.get(name) {
                min_x = min_x.min(solid.bounds.min[0]);
                max_x = max_x.max(solid.bounds.max[0]);
                min_y = min_y.min(solid.bounds.min[1]);
                max_y = max_y.max(solid.bounds.max[1]);
            }
        }
    }

    if min_x.is_finite() {
        (max_x - min_x, max_y - min_y)
    } else {
        (0.0, 0.0)
    }
}

/// Post or update a CAD review comment on a local IronVCS Pull Request.
///
/// Updates an existing comment starting with `<!-- cad-ci -->` or legacy
/// `<!-- cad-diff -->` in place (replacing the marker with `<!-- cad-ci -->`),
/// or appends a new comment when none exists.
pub fn upsert_pr_cad_comment(
    repo_root: &Path,
    pr_id: u64,
    author: &str,
    body: &str,
) -> Result<bool, LitError> {
    let mut pr = get_pr(repo_root, pr_id)?;
    let now = chrono::Utc::now().to_rfc3339();

    let updated_existing = if let Some(existing) = pr.comments.iter_mut().find(|c| {
        let trimmed = c.body.trim_start();
        trimmed.starts_with(COMMENT_MARKER) || trimmed.starts_with(LEGACY_COMMENT_MARKER)
    }) {
        existing.author = author.to_string();
        existing.body = body.to_string();
        existing.created = now.clone();
        true
    } else {
        pr.comments.push(PrComment {
            author: author.to_string(),
            body: body.to_string(),
            created: now.clone(),
        });
        false
    };

    pr.updated = now;
    let path = crate::core::layout::metadata_dir(repo_root)
        .join("refs")
        .join("prs")
        .join(format!("{}.json", pr.id));
    let json = serde_json::to_string_pretty(&pr)
        .map_err(|e| LitError::general(format!("Failed to serialize PR: {}", e)))?;
    fs::write(&path, json).map_err(|e| LitError::io(format!("Failed to save PR: {}", e)))?;
    Ok(updated_existing)
}
