//! CLI command handlers for `ironvcs cad` (validate, compare, review, comment).

use crate::cad::bundle::{parse_strict_json, CadBundle};
use crate::cad::comment::build_comment;
use crate::cad::render::RenderConfig;
use crate::cad::review::{run_review, upsert_pr_cad_comment, ReviewManifest, ReviewOptions};
use crate::commands::pr::get_pr;
use crate::core::{find_repo_root, read_head, read_ref, Object, ObjectHash, Tree};
use crate::errors::LitError;
use crate::response::CadResponse;
use crate::storage::ObjectStore;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Validate a single committed CAD bundle directory (`review.json` v1 + `model.glb`).
pub fn execute_validate(bundle_dir: &str) -> Result<CadResponse, LitError> {
    let path = Path::new(bundle_dir);
    let bundle = CadBundle::load_dir(path)?;

    let solid_count = bundle.solids.len();
    let total_triangles: usize = bundle.meshes.values().map(|m| m.triangle_count()).sum();
    let component_count: std::collections::BTreeSet<&str> =
        bundle.owners.values().map(String::as_str).collect();

    let details = serde_json::json!({
        "version": bundle.version,
        "solids": solid_count,
        "components": component_count.len(),
        "triangles": total_triangles,
        "overlaps": bundle.overlaps.len(),
        "gaps": bundle.gaps.len(),
        "inputs": bundle.inputs.len(),
        "walls": bundle.walls.len(),
        "exchanges": bundle.exchanges,
    });

    Ok(CadResponse {
        action: "validate".to_string(),
        status: "valid".to_string(),
        message: format!(
            "Valid CAD bundle: {} solid(s) across {} component(s), {} triangle(s){}",
            solid_count,
            component_count.len(),
            total_triangles,
            match &bundle.exchanges {
                Some(ex) => format!(
                    " (STEP/native exchanges reconciled, worst_bbox_mm={:.4})",
                    ex.worst_bbox_mm
                ),
                None => " (mesh-only bundle; no exchanges record)".to_string(),
            }
        ),
        changed_solids: 0,
        changed_components: 0,
        unexpected_components: Vec::new(),
        images: Vec::new(),
        comment_markdown: None,
        pr_id: None,
        details: Some(details),
    })
}

/// Compare two CAD bundle directories (`before` and `after`), rendering
/// before/after surface-diff PNGs, `manifest.json`, and `comment.md`.
pub fn execute_compare(
    before_dir: &str,
    after_dir: &str,
    out_dir: Option<String>,
    base_commit: Option<String>,
    head_commit: Option<String>,
    title: String,
    no_render: bool,
) -> Result<CadResponse, LitError> {
    execute_compare_with_config(
        Path::new(before_dir),
        Path::new(after_dir),
        out_dir.map(PathBuf::from),
        base_commit,
        head_commit,
        title,
        no_render,
        RenderConfig::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_compare_with_config(
    before_dir: &Path,
    after_dir: &Path,
    out_dir: Option<PathBuf>,
    base_commit: Option<String>,
    head_commit: Option<String>,
    title: String,
    no_render: bool,
    render_config: RenderConfig,
) -> Result<CadResponse, LitError> {
    let before = CadBundle::load_dir(before_dir)?;
    let after = CadBundle::load_dir(after_dir)?;

    let options = ReviewOptions {
        base_commit: base_commit.unwrap_or_else(|| "0".repeat(40)),
        head_commit: head_commit.unwrap_or_else(|| "1".repeat(40)),
        title,
        out_dir,
        no_render,
        render_config,
    };

    let result = run_review(&before, &after, &options)?;
    let changed_solids: usize = result.manifest.groups.values().map(BTreeMap::len).sum();
    let changed_components = result.manifest.groups.len();

    Ok(CadResponse {
        action: "compare".to_string(),
        status: result.manifest.status.clone(),
        message: format!(
            "Compared CAD bundles: {} changed solid(s) across {} component(s), {} image(s) rendered",
            changed_solids,
            changed_components,
            result.images_written.len()
        ),
        changed_solids,
        changed_components,
        unexpected_components: result.manifest.unexpected.clone(),
        images: result.images_written,
        comment_markdown: Some(result.comment_markdown),
        pr_id: None,
        details: Some(serde_json::to_value(&result.manifest).unwrap_or_default()),
    })
}

/// Compare two committed revisions of a CAD bundle directly inside an IronVCS
/// repository, optionally posting or updating the review comment on a local PR.
#[allow(clippy::too_many_arguments)]
pub fn execute_review(
    bundle_path: &str,
    base_ref: Option<String>,
    head_ref: Option<String>,
    out_dir: Option<String>,
    title: String,
    no_render: bool,
    pr_id: Option<u64>,
) -> Result<CadResponse, LitError> {
    execute_review_with_config(
        bundle_path,
        base_ref,
        head_ref,
        out_dir.map(PathBuf::from),
        title,
        no_render,
        pr_id,
        RenderConfig::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_review_with_config(
    bundle_path: &str,
    base_ref: Option<String>,
    head_ref: Option<String>,
    out_dir: Option<PathBuf>,
    title: String,
    no_render: bool,
    pr_id: Option<u64>,
    render_config: RenderConfig,
) -> Result<CadResponse, LitError> {
    let repo_root = find_repo_root()?;
    let store = ObjectStore::new(&repo_root);

    let pr_info = match pr_id {
        Some(id) => Some(get_pr(&repo_root, id)?),
        None => None,
    };

    let resolved_head_ref = head_ref
        .or_else(|| pr_info.as_ref().map(|p| p.head.clone()))
        .unwrap_or_else(|| "HEAD".to_string());
    let head_hash = resolve_ref_hash(&repo_root, &resolved_head_ref)?;
    let (head_commit_obj, head_tree) = read_commit_and_tree(&store, &head_hash)?;

    let base_hash = match base_ref.or_else(|| pr_info.as_ref().map(|p| p.base.clone())) {
        Some(r) => resolve_ref_hash(&repo_root, &r)?,
        None => head_commit_obj.parents.first().cloned().ok_or_else(|| {
            LitError::invalid_input(
                "Head commit has no parent; specify `--base <ref>` to compare against",
            )
        })?,
    };
    let (_base_commit_obj, base_tree) = read_commit_and_tree(&store, &base_hash)?;

    let before = CadBundle::load_from_tree(&store, &base_tree, bundle_path)?;
    let after = CadBundle::load_from_tree(&store, &head_tree, bundle_path)?;

    let options = ReviewOptions {
        base_commit: base_hash.as_str().to_string(),
        head_commit: head_hash.as_str().to_string(),
        title,
        out_dir,
        no_render,
        render_config,
    };

    let result = run_review(&before, &after, &options)?;
    let changed_solids: usize = result.manifest.groups.values().map(BTreeMap::len).sum();
    let changed_components = result.manifest.groups.len();

    let mut pr_note = String::new();
    if let Some(id) = pr_id {
        let author = crate::identity::did::load_identity(&repo_root)
            .map(|kp| kp.did)
            .unwrap_or_else(|_| "ironvcs-cad-ci".to_string());
        let updated = upsert_pr_cad_comment(&repo_root, id, &author, &result.comment_markdown)?;
        pr_note = if updated {
            format!("; updated existing CAD review comment on PR #{}", id)
        } else {
            format!("; posted CAD review comment on PR #{}", id)
        };
    }

    Ok(CadResponse {
        action: "review".to_string(),
        status: result.manifest.status.clone(),
        message: format!(
            "Reviewed CAD bundle '{}' ({}..{}): {} changed solid(s) across {} component(s), {} image(s){}",
            bundle_path,
            base_hash.short(),
            head_hash.short(),
            changed_solids,
            changed_components,
            result.images_written.len(),
            pr_note
        ),
        changed_solids,
        changed_components,
        unexpected_components: result.manifest.unexpected.clone(),
        images: result.images_written,
        comment_markdown: Some(result.comment_markdown),
        pr_id,
        details: Some(serde_json::to_value(&result.manifest).unwrap_or_default()),
    })
}

/// Rebuild a safe PR review Markdown comment strictly from a `manifest.json`
/// across trust boundaries (never trusting raw Markdown from untrusted runs).
pub fn execute_comment(
    manifest_path: &str,
    title: String,
    link: Option<String>,
    attachments_path: Option<String>,
    missing_secret: Option<String>,
    out_path: Option<String>,
) -> Result<CadResponse, LitError> {
    let path = Path::new(manifest_path);
    let meta = fs::symlink_metadata(path).map_err(|e| {
        LitError::invalid_input(format!("expected a regular file {}: {}", path.display(), e))
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(LitError::invalid_input(format!(
            "expected a regular file {}",
            path.display()
        )));
    }
    let text = fs::read_to_string(path)
        .map_err(|e| LitError::io(format!("Failed to read {}: {}", path.display(), e)))?;
    let strict_val = parse_strict_json(&text)?;
    let manifest: ReviewManifest = serde_json::from_value(strict_val)
        .map_err(|e| LitError::invalid_input(format!("Invalid review manifest: {}", e)))?;

    let attachments: Option<BTreeMap<String, String>> = match attachments_path {
        Some(att_path) => {
            let p = Path::new(&att_path);
            let att_text = fs::read_to_string(p).map_err(|e| {
                LitError::io(format!("Failed to read attachments {}: {}", p.display(), e))
            })?;
            let att_val = parse_strict_json(&att_text)?;
            let map: BTreeMap<String, String> = serde_json::from_value(att_val)
                .map_err(|e| LitError::invalid_input(format!("Invalid attachments JSON: {}", e)))?;
            Some(map)
        }
        None => None,
    };

    let markdown = build_comment(
        &manifest,
        &title,
        attachments.as_ref(),
        link.as_deref(),
        missing_secret.as_deref(),
    )?;

    if let Some(out) = out_path {
        fs::write(&out, format!("{}\n", markdown))
            .map_err(|e| LitError::io(format!("Failed to write {}: {}", out, e)))?;
    }

    let changed_solids: usize = manifest.groups.values().map(BTreeMap::len).sum();
    let changed_components = manifest.groups.len();
    let expected_imgs = crate::cad::comment::expected_image_names(&manifest)?;

    Ok(CadResponse {
        action: "comment".to_string(),
        status: manifest.status.clone(),
        message: format!(
            "Rebuilt safe CAD review comment ({} bytes) for {}..{}",
            markdown.len(),
            &manifest.base[..7],
            &manifest.head[..7]
        ),
        changed_solids,
        changed_components,
        unexpected_components: manifest.unexpected.clone(),
        images: expected_imgs,
        comment_markdown: Some(markdown),
        pr_id: None,
        details: Some(serde_json::to_value(&manifest).unwrap_or_default()),
    })
}

fn resolve_ref_hash(repo_root: &Path, reference: &str) -> Result<ObjectHash, LitError> {
    if reference == "HEAD" {
        let head = read_head(repo_root)?;
        return Ok(ObjectHash::from_hex(head));
    }
    if let Ok(hash) = read_ref(repo_root, &format!("heads/{}", reference)) {
        return Ok(ObjectHash::from_hex(hash));
    }
    if let Ok(hash) = read_ref(repo_root, &format!("tags/{}", reference)) {
        return Ok(ObjectHash::from_hex(hash));
    }
    Ok(ObjectHash::from_hex(reference.to_string()))
}

fn read_commit_and_tree(
    store: &ObjectStore,
    commit_hash: &ObjectHash,
) -> Result<(crate::core::Commit, Tree), LitError> {
    let commit = match store.read(commit_hash)? {
        Object::Commit(c) => c,
        _ => {
            return Err(LitError::Repository(format!(
                "Expected commit object for {}",
                commit_hash
            )))
        }
    };
    let tree = match store.read(&commit.tree)? {
        Object::Tree(t) => t,
        _ => {
            return Err(LitError::Repository(format!(
                "Expected tree object for {}",
                commit.tree
            )))
        }
    };
    Ok((commit, tree))
}
