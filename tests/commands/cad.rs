//! End-to-end and unit tests for IronVCS native CAD assembly review (`ironvcs cad`).

use ironvcs::cad::bundle::CadBundle;
use ironvcs::cad::comment::{build_comment, COMMENT_MARKER, LEGACY_COMMENT_MARKER};
use ironvcs::cad::glb::{encode_glb, mesh_signature, SolidMesh};
use ironvcs::cad::render::RenderConfig;
use ironvcs::cad::review::{compare_bundles, run_review, upsert_pr_cad_comment, ReviewOptions};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

/// Build a closed, outward-normal axis-aligned box mesh in millimetres.
fn make_box_mesh(name: &str, min: [f32; 3], max: [f32; 3]) -> SolidMesh {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;

    let faces: [([[f32; 3]; 4], [f32; 3]); 6] = [
        // +Z top
        (
            [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
            [0.0, 0.0, 1.0],
        ),
        // -Z bottom
        (
            [[x0, y1, z0], [x1, y1, z0], [x1, y0, z0], [x0, y0, z0]],
            [0.0, 0.0, -1.0],
        ),
        // +X right
        (
            [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]],
            [1.0, 0.0, 0.0],
        ),
        // -X left
        (
            [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
            [-1.0, 0.0, 0.0],
        ),
        // +Y back
        (
            [[x1, y1, z0], [x0, y1, z0], [x0, y1, z1], [x1, y1, z1]],
            [0.0, 1.0, 0.0],
        ),
        // -Y front
        (
            [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
            [0.0, -1.0, 0.0],
        ),
    ];

    let mut positions = Vec::with_capacity(24 * 3);
    let mut normals = Vec::with_capacity(24 * 3);
    let mut indices = Vec::with_capacity(12 * 3);

    for (quad, n) in faces {
        let base = (positions.len() / 3) as u32;
        for v in quad {
            positions.extend_from_slice(&v);
            normals.extend_from_slice(&n);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    SolidMesh {
        name: name.to_string(),
        positions,
        normals,
        indices,
    }
}

/// Build a box mesh with an extra subdivided diagonal/indented facet on the +Z face
/// that leaves the outer bounding box unchanged (producing a `shape` / mesh-only diff).
fn make_indented_top_box_mesh(
    name: &str,
    min: [f32; 3],
    max: [f32; 3],
    indent_mm: f32,
) -> SolidMesh {
    let mut mesh = make_box_mesh(name, min, max);
    // Replace the first 2 triangles (+Z face, indices 0..6, vertices 0..4) with a 4-tri pyramid dip
    let cx = (min[0] + max[0]) * 0.5;
    let cy = (min[1] + max[1]) * 0.5;
    let cz = max[2] - indent_mm;
    let center_idx = (mesh.positions.len() / 3) as u32;
    mesh.positions.extend_from_slice(&[cx, cy, cz]);
    mesh.normals.extend_from_slice(&[0.0, 0.0, 1.0]);

    let mut new_indices = vec![
        0, 1, center_idx, 1, 2, center_idx, 2, 3, center_idx, 3, 0, center_idx,
    ];
    new_indices.extend_from_slice(&mesh.indices[6..]);
    mesh.indices = new_indices;
    mesh
}

/// Build a closed Z-aligned cylinder mesh centered at `(cx, cy)` spanning `[z0, z1]`,
/// with split seam rotated by `angle_offset` radians.
#[allow(clippy::too_many_arguments)]
fn make_z_cylinder_mesh(
    name: &str,
    cx: f32,
    cy: f32,
    r: f32,
    z0: f32,
    z1: f32,
    segments: usize,
    angle_offset: f32,
) -> SolidMesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();

    // Wall vertices: two rings (bottom & top), duplicated at the seam (segments + 1)
    let wall_base = 0u32;
    for k in 0..=segments {
        let frac = if k == segments {
            0.0
        } else {
            k as f32 / segments as f32
        };
        let theta = angle_offset + frac * std::f32::consts::TAU;
        let (st, ct) = theta.sin_cos();
        let x = cx + r * ct;
        let y = cy + r * st;
        // bottom ring vertex (2*k)
        positions.extend_from_slice(&[x, y, z0]);
        normals.extend_from_slice(&[ct, st, 0.0]);
        // top ring vertex (2*k + 1)
        positions.extend_from_slice(&[x, y, z1]);
        normals.extend_from_slice(&[ct, st, 0.0]);
    }
    for k in 0..segments {
        let b0 = wall_base + (2 * k) as u32;
        let t0 = b0 + 1;
        let b1 = b0 + 2;
        let t1 = b0 + 3;
        indices.extend_from_slice(&[b0, b1, t1, b0, t1, t0]);
    }

    // Top cap (+Z)
    let top_center = (positions.len() / 3) as u32;
    positions.extend_from_slice(&[cx, cy, z1]);
    normals.extend_from_slice(&[0.0, 0.0, 1.0]);
    let top_ring = (positions.len() / 3) as u32;
    for k in 0..segments {
        let theta = angle_offset + (k as f32 / segments as f32) * std::f32::consts::TAU;
        let (st, ct) = theta.sin_cos();
        positions.extend_from_slice(&[cx + r * ct, cy + r * st, z1]);
        normals.extend_from_slice(&[0.0, 0.0, 1.0]);
    }
    for k in 0..segments {
        let a = top_ring + k as u32;
        let b = top_ring + ((k + 1) % segments) as u32;
        indices.extend_from_slice(&[top_center, a, b]);
    }

    // Bottom cap (-Z)
    let bot_center = (positions.len() / 3) as u32;
    positions.extend_from_slice(&[cx, cy, z0]);
    normals.extend_from_slice(&[0.0, 0.0, -1.0]);
    let bot_ring = (positions.len() / 3) as u32;
    for k in 0..segments {
        let theta = angle_offset + (k as f32 / segments as f32) * std::f32::consts::TAU;
        let (st, ct) = theta.sin_cos();
        positions.extend_from_slice(&[cx + r * ct, cy + r * st, z0]);
        normals.extend_from_slice(&[0.0, 0.0, -1.0]);
    }
    for k in 0..segments {
        let a = bot_ring + k as u32;
        let b = bot_ring + ((k + 1) % segments) as u32;
        indices.extend_from_slice(&[bot_center, b, a]);
    }

    SolidMesh {
        name: name.to_string(),
        positions,
        normals,
        indices,
    }
}

fn write_bundle_dir(dir: &Path, review_json: &Value, meshes: &[SolidMesh]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("review.json"),
        serde_json::to_string_pretty(review_json).unwrap(),
    )
    .unwrap();
    let glb = encode_glb(meshes).unwrap();
    fs::write(dir.join("model.glb"), glb).unwrap();
}

fn fast_render_config() -> RenderConfig {
    RenderConfig {
        width: 240,
        height: 160,
        supersample: 2,
        epsilon_mm: 0.001,
    }
}

#[test]
fn validate_accepts_reconciled_bundle_and_refuses_bad_exchanges_bounds_and_json() {
    let temp = TempDir::new().unwrap();
    let bracket = make_box_mesh("bracket", [0.0, 0.0, 0.0], [10.0, 4.0, 2.0]);
    let good_review = json!({
        "version": 1,
        "solids": {
            "bracket": {
                "bounds": { "min": [0, 0, 0], "max": [10, 4, 2] },
                "holes": [{ "diameter": 6.5 }]
            }
        },
        "owners": { "bracket": "frame" },
        "exchanges": { "reconciled": true, "worst_bbox_mm": 0.02 }
    });
    let good_dir = temp.path().join("good");
    write_bundle_dir(&good_dir, &good_review, std::slice::from_ref(&bracket));

    let resp = ironvcs::commands::cad::execute_validate(good_dir.to_str().unwrap()).unwrap();
    assert_eq!(resp.status, "valid");
    assert!(resp.message.contains("reconciled"));

    // 1. Refuse `exchanges.reconciled == false`
    let mut bad_ex = good_review.clone();
    bad_ex["exchanges"]["reconciled"] = json!(false);
    let d1 = temp.path().join("bad-ex-false");
    write_bundle_dir(&d1, &bad_ex, std::slice::from_ref(&bracket));
    assert_eq!(
        CadBundle::load_dir(&d1).unwrap_err().error_code(),
        "INVALID_INPUT"
    );

    // 2. Refuse `exchanges.worst_bbox_mm > 0.05`
    let mut bad_err = good_review.clone();
    bad_err["exchanges"]["worst_bbox_mm"] = json!(0.06);
    let d2 = temp.path().join("bad-ex-err");
    write_bundle_dir(&d2, &bad_err, std::slice::from_ref(&bracket));
    assert_eq!(
        CadBundle::load_dir(&d2).unwrap_err().error_code(),
        "INVALID_INPUT"
    );

    // 3. Refuse GLB vs review.json bbox mismatch > 0.33 mm
    let shifted = make_box_mesh("bracket", [0.0, 0.0, 0.0], [10.5, 4.0, 2.0]);
    let d3 = temp.path().join("bad-bbox");
    write_bundle_dir(&d3, &good_review, &[shifted]);
    assert_eq!(
        CadBundle::load_dir(&d3).unwrap_err().error_code(),
        "INVALID_INPUT"
    );

    // 4. Refuse duplicate JSON keys
    let dup_json = r#"{"version":1,"version":1,"solids":{},"owners":{}}"#;
    let glb = encode_glb(std::slice::from_ref(&bracket)).unwrap();
    assert_eq!(
        CadBundle::from_bytes(dup_json, &glb)
            .unwrap_err()
            .error_code(),
        "INVALID_INPUT"
    );

    // 5. Refuse unknown fields in review.json
    let mut extra_field = good_review.clone();
    extra_field["rogue"] = json!(true);
    let d5 = temp.path().join("extra-field");
    write_bundle_dir(&d5, &extra_field, &[bracket]);
    assert_eq!(
        CadBundle::load_dir(&d5).unwrap_err().error_code(),
        "INVALID_INPUT"
    );
}

#[test]
fn mesh_signature_is_independent_of_triangle_and_vertex_order() {
    let m1 = make_box_mesh("part", [0.0, 0.0, 0.0], [10.0, 5.0, 3.0]);
    let mut m2 = m1.clone();
    // Reverse triangle order and rotate vertex indices within each triangle
    let mut reordered = Vec::with_capacity(m2.indices.len());
    for tri in m2.indices.as_chunks::<3>().0.iter().rev() {
        reordered.extend_from_slice(&[tri[2], tri[0], tri[1]]);
    }
    m2.indices = reordered;

    assert_eq!(mesh_signature(&m1).unwrap(), mesh_signature(&m2).unwrap());

    let m3 = make_indented_top_box_mesh("part", [0.0, 0.0, 0.0], [10.0, 5.0, 3.0], 0.25);
    assert_ne!(mesh_signature(&m1).unwrap(), mesh_signature(&m3).unwrap());
}

#[test]
fn compare_detects_bounds_bores_shape_interfaces_unexpected_and_renders_pngs() {
    let temp = TempDir::new().unwrap();

    let b_frame_before = make_box_mesh("bracket", [0.0, 0.0, 0.0], [20.0, 10.0, 4.0]);
    let b_cover_before = make_box_mesh("cover", [22.0, 0.0, 0.0], [32.0, 10.0, 4.0]);
    let b_bolt_before = make_box_mesh("bolt", [5.0, 5.0, 4.0], [7.0, 7.0, 12.0]);

    let review_before = json!({
        "version": 1,
        "solids": {
            "bracket": { "bounds": { "min": [0, 0, 0], "max": [20, 10, 4] }, "holes": [{ "diameter": 6.0 }] },
            "cover":   { "bounds": { "min": [22, 0, 0], "max": [32, 10, 4] }, "holes": [] },
            "bolt":    { "bounds": { "min": [5, 5, 4], "max": [7, 7, 12] }, "holes": [] }
        },
        "owners": { "bracket": "frame", "cover": "housing", "bolt": "fasteners" },
        "overlaps": [["bracket", "bolt", 0.5]],
        "gaps": [["bracket", "cover", 2.0]],
        "components": { "frame": "fp-frame-1", "housing": "fp-housing-1", "fasteners": "fp-fast-1" },
        "inputs": [["bore_cut", "bracket", "cut-diameter", 6.0]],
        "exchanges": { "reconciled": true, "worst_bbox_mm": 0.0 }
    });

    // After:
    // - `bracket` (edited component `frame`): bore diameter changes 6.0 -> 8.0 + input changes
    // - `cover` (UNEDITED component `housing`!): indented mesh-only (`shape`) change -> flagged unexpected!
    // - `bolt` removed, `pin` added in `fasteners`
    // - gap bracket/cover moves 2.0 -> 1.5; old overlap resolved
    let b_frame_after = b_frame_before.clone();
    let b_cover_after =
        make_indented_top_box_mesh("cover", [22.0, 0.0, 0.0], [32.0, 10.0, 4.0], 0.5);
    let b_pin_after = make_box_mesh("pin", [5.0, 5.0, 4.0], [7.0, 7.0, 10.0]);

    let review_after = json!({
        "version": 1,
        "solids": {
            "bracket": { "bounds": { "min": [0, 0, 0], "max": [20, 10, 4] }, "holes": [{ "diameter": 8.0 }] },
            "cover":   { "bounds": { "min": [22, 0, 0], "max": [32, 10, 4] }, "holes": [] },
            "pin":     { "bounds": { "min": [5, 5, 4], "max": [7, 7, 10] }, "holes": [] }
        },
        "owners": { "bracket": "frame", "cover": "housing", "pin": "fasteners" },
        "overlaps": [],
        "gaps": [["bracket", "cover", 1.5]],
        "components": { "frame": "fp-frame-2", "housing": "fp-housing-1", "fasteners": "fp-fast-2" },
        "inputs": [["bore_cut", "bracket", "cut-diameter", 8.0]],
        "exchanges": { "reconciled": true, "worst_bbox_mm": 0.01 }
    });

    let before_dir = temp.path().join("before");
    let after_dir = temp.path().join("after");
    let out_dir = temp.path().join("out");
    write_bundle_dir(
        &before_dir,
        &review_before,
        &[b_frame_before, b_cover_before, b_bolt_before],
    );
    write_bundle_dir(
        &after_dir,
        &review_after,
        &[b_frame_after, b_cover_after, b_pin_after],
    );

    let before = CadBundle::load_dir(&before_dir).unwrap();
    let after = CadBundle::load_dir(&after_dir).unwrap();

    let options = ReviewOptions {
        base_commit: "a".repeat(40),
        head_commit: "b".repeat(40),
        title: "Wheel Assembly".to_string(),
        out_dir: Some(out_dir.clone()),
        no_render: false,
        render_config: fast_render_config(),
    };
    let result = run_review(&before, &after, &options).unwrap();
    let m = &result.manifest;

    assert_eq!(m.status, "complete");
    assert_eq!(m.diff.added, vec!["pin"]);
    assert_eq!(m.diff.removed, vec!["bolt"]);
    assert_eq!(m.diff.bores, vec!["bracket"]);
    assert_eq!(m.diff.shape, vec!["cover"]);
    assert_eq!(
        m.diff.resolved_intersections,
        vec![("bolt".to_string(), "bracket".to_string())]
    );
    assert_eq!(m.diff.distances.len(), 1);
    assert_eq!(m.unexpected, vec!["housing"]);
    assert_eq!(m.dimensions.len(), 1);
    assert_eq!(m.dimensions[0].field, "cut-diameter");

    // Check rendered PNGs, manifest.json, and comment.md on disk
    assert!(out_dir.join("manifest.json").exists());
    assert!(out_dir.join("comment.md").exists());
    assert!(!result.images_written.is_empty());
    for img in &result.images_written {
        let bytes = fs::read(out_dir.join(img)).unwrap();
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "{} is not a valid PNG",
            img
        );
    }

    let md = &result.comment_markdown;
    assert!(md.starts_with(COMMENT_MARKER));
    assert!(md.contains("## Wheel Assembly review"));
    assert!(md.contains("**Unexpected changes** `housing`"));
    assert!(md.contains("**Model inputs · mm**"));
    assert!(md.contains("Cut diameter | 6 | 8 | +2 | `bore_cut`"));
    assert!(
        md.contains("Coral shows former surfaces. Teal shows revised surfaces. Gray areas match.")
    );
    assert!(md.contains(
        "Reference CAD only. This comparison cannot verify physical fit or authorize fabrication."
    ));
}

#[test]
fn single_component_shape_edit_renders_context_and_detail_closeup_and_cylinder_walls() {
    let temp = TempDir::new().unwrap();

    // Two solids: `pin` (axis-aligned cylinder with rotated seam triangulation + axial growth)
    // and `plate` (stationary neighbor for context view), plus subtle `shape` change on `housing_body`.
    let pin_before = make_z_cylinder_mesh("pin", 0.0, 0.0, 3.0, 0.0, 10.0, 32, 0.0);
    let pin_after = make_z_cylinder_mesh("pin", 0.0, 0.0, 3.0, 0.0, 10.0, 32, 0.15);
    let body_before = make_box_mesh("body", [6.0, -3.0, 0.0], [16.0, 3.0, 6.0]);
    let body_after = make_indented_top_box_mesh("body", [6.0, -3.0, 0.0], [16.0, 3.0, 6.0], 0.8);

    let review = json!({
        "version": 1,
        "solids": {
            "pin":  { "bounds": { "min": [-3, -3, 0], "max": [3, 3, 10] }, "holes": [] },
            "body": { "bounds": { "min": [6, -3, 0], "max": [16, 3, 6] }, "holes": [] }
        },
        "owners": { "pin": "caliper", "body": "caliper" },
        "components": { "caliper": "fp-1" },
        "walls": { "pin": [2, 0, 0, 3] }
    });
    let mut review_after = review.clone();
    review_after["components"]["caliper"] = json!("fp-2");

    let before_dir = temp.path().join("before");
    let after_dir = temp.path().join("after");
    let out_dir = temp.path().join("out");
    write_bundle_dir(&before_dir, &review, &[pin_before, body_before]);
    write_bundle_dir(&after_dir, &review_after, &[pin_after, body_after]);

    let before = CadBundle::load_dir(&before_dir).unwrap();
    let after = CadBundle::load_dir(&after_dir).unwrap();

    let res = run_review(
        &before,
        &after,
        &ReviewOptions {
            base_commit: "0".repeat(40),
            head_commit: "1".repeat(40),
            title: "Caliper".to_string(),
            out_dir: Some(out_dir.clone()),
            no_render: false,
            render_config: fast_render_config(),
        },
    )
    .unwrap();

    assert_eq!(res.manifest.context, Some(true));
    assert_eq!(res.manifest.detail.as_deref(), Some("body"));
    assert!(out_dir.join("0-0.png").exists());
    assert!(out_dir.join("0-1.png").exists());
    assert!(out_dir.join("context.png").exists());
    assert!(out_dir.join("detail.png").exists());
    assert!(res
        .comment_markdown
        .contains("Detail · `body` | In the assembly · after"));
}

#[test]
fn comment_rebuilder_enforces_attachment_url_policy_and_missing_secret_fallback() {
    let temp = TempDir::new().unwrap();
    let m1 = make_box_mesh("part", [0.0, 0.0, 0.0], [10.0, 4.0, 2.0]);
    let m2 = make_box_mesh("part", [0.0, 0.0, 0.0], [12.0, 4.0, 2.0]);
    let r1 = json!({
        "version": 1,
        "solids": { "part": { "bounds": { "min": [0, 0, 0], "max": [10, 4, 2] }, "holes": [] } },
        "owners": { "part": "frame" }
    });
    let r2 = json!({
        "version": 1,
        "solids": { "part": { "bounds": { "min": [0, 0, 0], "max": [12, 4, 2] }, "holes": [] } },
        "owners": { "part": "frame" }
    });

    let b1 = CadBundle::from_bytes(&r1.to_string(), &encode_glb(&[m1]).unwrap()).unwrap();
    let b2 = CadBundle::from_bytes(&r2.to_string(), &encode_glb(&[m2]).unwrap()).unwrap();
    let out_dir = temp.path().join("out");
    let res = run_review(
        &b1,
        &b2,
        &ReviewOptions {
            base_commit: "0".repeat(40),
            head_commit: "1".repeat(40),
            title: "Frame".to_string(),
            out_dir: Some(out_dir.clone()),
            no_render: false,
            render_config: fast_render_config(),
        },
    )
    .unwrap();

    // Reject untrusted URL outside GitHub asset prefix
    let mut evil_urls = BTreeMap::new();
    evil_urls.insert(
        "0-0.png".to_string(),
        "https://evil.example/0-0.png".to_string(),
    );
    evil_urls.insert(
        "0-1.png".to_string(),
        "https://evil.example/0-1.png".to_string(),
    );
    evil_urls.insert(
        "context.png".to_string(),
        "https://evil.example/context.png".to_string(),
    );
    assert_eq!(
        build_comment(&res.manifest, "Frame", Some(&evil_urls), None, None)
            .unwrap_err()
            .error_code(),
        "INVALID_INPUT"
    );

    // Accept valid GitHub attachment URLs
    let mut good_urls = BTreeMap::new();
    good_urls.insert(
        "0-0.png".to_string(),
        "https://github.com/user-attachments/assets/11111111-2222-3333-4444-555555555555"
            .to_string(),
    );
    good_urls.insert(
        "0-1.png".to_string(),
        "https://github.com/user-attachments/assets/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
            .to_string(),
    );
    good_urls.insert(
        "context.png".to_string(),
        "https://github.com/user-attachments/assets/99999999-8888-7777-6666-555555555555"
            .to_string(),
    );
    let md = build_comment(
        &res.manifest,
        "Frame",
        Some(&good_urls),
        Some("https://github.com/nervosys/IronVCS/actions/runs/123"),
        None,
    )
    .unwrap();
    assert!(md.contains(
        "https://github.com/user-attachments/assets/11111111-2222-3333-4444-555555555555"
    ));
    assert!(md.contains(
        "[Review files and run log](https://github.com/nervosys/IronVCS/actions/runs/123)"
    ));

    // Empty attachment map + missing secret note works for text-only fallback
    let empty = BTreeMap::new();
    let fallback = build_comment(
        &res.manifest,
        "Frame",
        Some(&empty),
        None,
        Some("CAD_CI_ATTACHMENT_TOKEN"),
    )
    .unwrap();
    assert!(fallback.contains("`CAD_CI_ATTACHMENT_TOKEN`"));
    assert!(!fallback.contains("!["));
}

#[test]
fn cad_review_compares_committed_ironvcs_revisions_and_upserts_pr_comment() {
    let temp = TempDir::new().unwrap();
    ironvcs::commands::init::execute(false, Some(temp.path().to_str().unwrap().to_string()))
        .unwrap();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    // Commit v1 bundle on main
    let bundle_dir = temp.path().join("cad").join("wheel");
    let m1 = make_box_mesh("hub", [0.0, 0.0, 0.0], [10.0, 10.0, 5.0]);
    let r1 = json!({
        "version": 1,
        "solids": { "hub": { "bounds": { "min": [0, 0, 0], "max": [10, 10, 5] }, "holes": [] } },
        "owners": { "hub": "wheel" },
        "components": { "wheel": "rev1" }
    });
    write_bundle_dir(&bundle_dir, &r1, &[m1]);
    ironvcs::commands::add::execute(vec![
        "cad/wheel/review.json".to_string(),
        "cad/wheel/model.glb".to_string(),
    ])
    .unwrap();
    ironvcs::commands::commit::execute("initial wheel bundle".to_string(), None).unwrap();

    // Create feature branch and commit v2 bundle
    ironvcs::commands::branch::execute(Some("feature/hub".to_string()), false, false).unwrap();
    ironvcs::commands::checkout::execute("feature/hub".to_string(), false, false).unwrap();

    let m2 = make_box_mesh("hub", [0.0, 0.0, 0.0], [14.0, 10.0, 5.0]);
    let r2 = json!({
        "version": 1,
        "solids": { "hub": { "bounds": { "min": [0, 0, 0], "max": [14, 10, 5] }, "holes": [] } },
        "owners": { "hub": "wheel" },
        "components": { "wheel": "rev2" }
    });
    write_bundle_dir(&bundle_dir, &r2, &[m2]);
    ironvcs::commands::add::execute(vec![
        "cad/wheel/review.json".to_string(),
        "cad/wheel/model.glb".to_string(),
    ])
    .unwrap();
    ironvcs::commands::commit::execute("widen hub".to_string(), None).unwrap();

    // Create local IronVCS PR #1 and pre-seed a legacy `<!-- cad-diff -->` comment
    let pr = ironvcs::commands::pr::create_pr(
        temp.path(),
        "Widen wheel hub",
        "Expands hub width to 14mm",
        "cad-agent",
        "feature/hub",
        "main",
        vec!["cad".to_string()],
    )
    .unwrap();
    ironvcs::commands::pr::comment_pr(
        temp.path(),
        pr.id,
        "old-bot",
        &format!("{}\nold review", LEGACY_COMMENT_MARKER),
    )
    .unwrap();

    // Run native IronVCS CAD review against PR #1 (fast render config)
    let out_dir = temp.path().join("review-out");
    let resp = ironvcs::commands::cad::execute_review_with_config(
        "cad/wheel",
        None,
        None,
        Some(out_dir.clone()),
        "Wheel".to_string(),
        false,
        Some(pr.id),
        fast_render_config(),
    )
    .unwrap();
    assert_eq!(resp.changed_solids, 1);
    assert_eq!(resp.changed_components, 1);
    assert_eq!(resp.pr_id, Some(pr.id));
    assert!(out_dir.join("0-0.png").exists());
    assert!(out_dir.join("0-1.png").exists());

    // Legacy `<!-- cad-diff -->` comment was replaced in place with `<!-- cad-ci -->`
    let updated_pr = ironvcs::commands::pr::get_pr(temp.path(), pr.id).unwrap();
    assert_eq!(
        updated_pr.comments.len(),
        1,
        "CAD review must update existing marker comment in place rather than duplicating"
    );
    assert!(updated_pr.comments[0].body.starts_with(COMMENT_MARKER));
    assert!(updated_pr.comments[0].body.contains("## Wheel review"));

    // Calling upsert again still keeps exactly 1 comment
    let replaced = upsert_pr_cad_comment(
        temp.path(),
        pr.id,
        "cad-bot",
        resp.comment_markdown.as_deref().unwrap(),
    )
    .unwrap();
    assert!(replaced);
    assert_eq!(
        ironvcs::commands::pr::get_pr(temp.path(), pr.id)
            .unwrap()
            .comments
            .len(),
        1
    );

    // Also test direct CLI invocation (`ironvcs cad validate` and `ironvcs cad comment`)
    let output = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(temp.path())
        .args(["cad", "validate", "cad/wheel"])
        .output()
        .expect("failed to run ironvcs cad validate");
    assert!(
        output.status.success(),
        "ironvcs cad validate failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["command"], "cad");
    assert_eq!(parsed["status"], "valid");

    // Test `ironvcs cad comment` CLI on manifest.json
    let out_comment = temp.path().join("rebuilt.md");
    let output2 = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(temp.path())
        .args([
            "cad",
            "comment",
            out_dir.join("manifest.json").to_str().unwrap(),
            "--title",
            "Wheel",
            "--out",
            out_comment.to_str().unwrap(),
        ])
        .output()
        .expect("failed to run ironvcs cad comment");
    assert!(
        output2.status.success(),
        "ironvcs cad comment failed: {}",
        String::from_utf8_lossy(&output2.stderr)
    );
    let rebuilt_md = fs::read_to_string(&out_comment).unwrap();
    assert!(rebuilt_md.starts_with(COMMENT_MARKER));
    assert!(rebuilt_md.contains("Reference CAD only."));

    // Verify compare_bundles directly on unchanged bundles reports 0 changes
    let b2 = CadBundle::load_dir(&bundle_dir).unwrap();
    let noop = compare_bundles(&b2, &b2, &"0".repeat(40), &"1".repeat(40)).unwrap();
    assert!(noop.groups.is_empty());
    let noop_md = build_comment(&noop, "Wheel", None, None, None).unwrap();
    assert!(noop_md.contains("No changes detected in named solid bounds, bores or mesh triangles."));
}

#[test]
fn cad_cli_refusals_surface_actionable_suggestions_through_binary() {
    let temp = TempDir::new().unwrap();
    let bracket = make_box_mesh("bracket", [0.0, 0.0, 0.0], [10.0, 4.0, 2.0]);

    // 1. Exchanges reconciliation refusal reaches the caller with curated suggestions
    let bad_ex_dir = temp.path().join("bad-ex");
    write_bundle_dir(
        &bad_ex_dir,
        &json!({
            "version": 1,
            "solids": { "bracket": { "bounds": { "min": [0, 0, 0], "max": [10, 4, 2] }, "holes": [] } },
            "owners": { "bracket": "frame" },
            "exchanges": { "reconciled": false, "worst_bbox_mm": 0.0 }
        }),
        std::slice::from_ref(&bracket),
    );
    let out_ex = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .args(["cad", "validate", bad_ex_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out_ex.status.success());
    let err_ex: Value = serde_json::from_slice(&out_ex.stderr).unwrap();
    assert_eq!(err_ex["error"]["code"], "INVALID_INPUT");
    let sugg_ex = err_ex["error"]["suggestions"].to_string();
    assert!(
        sugg_ex.contains("0..=0.05"),
        "expected exchanges suggestion, got: {sugg_ex}"
    );

    // 2. GLB 0.33 mm bbox mismatch refusal reaches the caller with curated suggestions
    let bad_glb_dir = temp.path().join("bad-glb");
    let shifted = make_box_mesh("bracket", [0.0, 0.0, 0.0], [10.8, 4.0, 2.0]);
    write_bundle_dir(
        &bad_glb_dir,
        &json!({
            "version": 1,
            "solids": { "bracket": { "bounds": { "min": [0, 0, 0], "max": [10, 4, 2] }, "holes": [] } },
            "owners": { "bracket": "frame" }
        }),
        &[shifted],
    );
    let out_glb = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .args(["cad", "validate", bad_glb_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out_glb.status.success());
    let err_glb: Value = serde_json::from_slice(&out_glb.stderr).unwrap();
    assert_eq!(err_glb["error"]["code"], "INVALID_INPUT");
    let sugg_glb = err_glb["error"]["suggestions"].to_string();
    assert!(
        sugg_glb.contains("0.33 mm"),
        "expected GLB reconciliation suggestion, got: {sugg_glb}"
    );

    // 3. Untrusted attachment URL in `cad comment` reaches caller with curated suggestions
    let good_dir = temp.path().join("good");
    let after_dir = temp.path().join("after");
    let rev_out = temp.path().join("rev-out");
    write_bundle_dir(
        &good_dir,
        &json!({
            "version": 1,
            "solids": { "bracket": { "bounds": { "min": [0, 0, 0], "max": [10, 4, 2] }, "holes": [] } },
            "owners": { "bracket": "frame" }
        }),
        std::slice::from_ref(&bracket),
    );
    let wider = make_box_mesh("bracket", [0.0, 0.0, 0.0], [12.0, 4.0, 2.0]);
    write_bundle_dir(
        &after_dir,
        &json!({
            "version": 1,
            "solids": { "bracket": { "bounds": { "min": [0, 0, 0], "max": [12, 4, 2] }, "holes": [] } },
            "owners": { "bracket": "frame" }
        }),
        &[wider],
    );
    ironvcs::commands::cad::execute_compare_with_config(
        &good_dir,
        &after_dir,
        Some(rev_out.clone()),
        Some("0".repeat(40)),
        Some("1".repeat(40)),
        "Frame".to_string(),
        false,
        fast_render_config(),
    )
    .unwrap();
    let bad_att = temp.path().join("bad-att.json");
    fs::write(
        &bad_att,
        json!({
            "0-0.png": "https://evil.example/0-0.png",
            "0-1.png": "https://evil.example/0-1.png",
            "context.png": "https://evil.example/context.png"
        })
        .to_string(),
    )
    .unwrap();
    let out_att = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .args([
            "cad",
            "comment",
            rev_out.join("manifest.json").to_str().unwrap(),
            "--attachments",
            bad_att.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out_att.status.success());
    let err_att: Value = serde_json::from_slice(&out_att.stderr).unwrap();
    assert_eq!(err_att["error"]["code"], "INVALID_INPUT");
    let sugg_att = err_att["error"]["suggestions"].to_string();
    assert!(
        sugg_att.contains("https://github.com/user-attachments/assets/"),
        "expected attachment URL policy suggestion, got: {sugg_att}"
    );
}

#[test]
fn cad_mcp_tool_lists_validates_and_compares_bundles_over_stdio() {
    let temp = TempDir::new().unwrap();
    let before_dir = temp.path().join("before");
    let after_dir = temp.path().join("after");

    let m1 = make_box_mesh("plate", [0.0, 0.0, 0.0], [10.0, 10.0, 2.0]);
    let m2 = make_box_mesh("plate", [0.0, 0.0, 0.0], [12.0, 10.0, 2.0]);
    write_bundle_dir(
        &before_dir,
        &json!({
            "version": 1,
            "solids": { "plate": { "bounds": { "min": [0, 0, 0], "max": [10, 10, 2] }, "holes": [] } },
            "owners": { "plate": "chassis" }
        }),
        &[m1],
    );
    write_bundle_dir(
        &after_dir,
        &json!({
            "version": 1,
            "solids": { "plate": { "bounds": { "min": [0, 0, 0], "max": [12, 10, 2] }, "holes": [] } },
            "owners": { "plate": "chassis" }
        }),
        &[m2],
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .args(["mcp-serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn ironvcs mcp-serve --stdio");

    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "ironvcs_cad",
                "arguments": {
                    "command": "validate",
                    "bundle": before_dir.to_str().unwrap()
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "lit_cad",
                "arguments": {
                    "command": "compare",
                    "before": before_dir.to_str().unwrap(),
                    "after": after_dir.to_str().unwrap(),
                    "title": "Chassis",
                    "no_render": true
                }
            }
        }),
    ];

    {
        let stdin = child.stdin.as_mut().unwrap();
        for req in &requests {
            writeln!(stdin, "{}", req).unwrap();
        }
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "mcp-serve exited non-zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v.get("jsonrpc").is_some())
        .collect();
    assert_eq!(lines.len(), 3, "expected 3 JSON-RPC responses: {stdout}");

    // 1. tools/list advertises ironvcs_cad with required `command`
    let tools = lines[0]["result"]["tools"].as_array().unwrap();
    let cad_tool = tools
        .iter()
        .find(|t| t["name"] == "ironvcs_cad")
        .expect("ironvcs_cad missing from tools/list");
    let req_fields = cad_tool["inputSchema"]["required"].as_array().unwrap();
    assert!(req_fields.iter().any(|v| v == "command"));

    // 2. ironvcs_cad validate succeeds
    let val_text = lines[1]["result"]["content"][0]["text"].as_str().unwrap();
    let val_payload: Value = serde_json::from_str(val_text).unwrap();
    assert_eq!(val_payload["status"], "valid");

    // 3. lit_cad (legacy prefix alias) compare with no_render=true reports 1 changed solid
    let cmp_text = lines[2]["result"]["content"][0]["text"].as_str().unwrap();
    let cmp_payload: Value = serde_json::from_str(cmp_text).unwrap();
    assert_eq!(cmp_payload["changed_solids"], 1);
    assert_eq!(cmp_payload["changed_components"], 1);
    assert!(cmp_payload["comment_markdown"]
        .as_str()
        .unwrap()
        .contains("## Chassis review"));
}
