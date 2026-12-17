//! Trust-boundary Markdown comment builder for CAD assembly reviews.
//!
//! Reconstructs review Markdown strictly from a validated [`ReviewManifest`]
//! rather than trusting arbitrary Markdown, relative paths, or URLs produced
//! inside an untrusted pull-request job.

use crate::cad::bundle::{validate_code, validate_expression, validate_id, validate_title};
use crate::cad::review::ReviewManifest;
use crate::errors::LitError;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// HTML comment marker identifying an IronVCS / `cad-ci` review comment.
pub const COMMENT_MARKER: &str = "<!-- cad-ci -->";

/// Legacy HTML comment marker still recognized when updating existing comments.
pub const LEGACY_COMMENT_MARKER: &str = "<!-- cad-diff -->";

/// Maximum number of per-component before/after image pairs shown in one comment.
pub const MAX_PAIRS: usize = 3;

/// Maximum rendered Markdown comment length in bytes.
pub const MAX_COMMENT_BYTES: usize = 60_000;

/// Canonical feature input fields shown in the `Model inputs · mm` table, in
/// display order.
pub const INPUT_FIELDS: &[(&str, &str)] = &[
    ("cut-diameter", "Cut diameter"),
    ("cut-radius", "Cut radius"),
    ("box-length", "Box length"),
    ("box-width", "Box width"),
    ("box-height", "Box height"),
    ("cylinder-diameter", "Cylinder diameter"),
    ("cylinder-radius", "Cylinder radius"),
    ("cylinder-height", "Cylinder height"),
    ("extrusion", "Extrusion distance"),
    ("fillet", "Fillet radius"),
    ("chamfer", "Chamfer distance"),
];

/// Map a canonical feature input field key to its display label.
pub fn input_field_label(key: &str) -> Option<&'static str> {
    INPUT_FIELDS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
}

/// Canonical display order index for a feature input field key.
pub fn input_field_order(key: &str) -> Option<usize> {
    INPUT_FIELDS.iter().position(|(k, _)| *k == key)
}

fn reason_label(reason: &str) -> Result<&'static str, LitError> {
    match reason {
        "added" => Ok("added"),
        "removed" => Ok("removed"),
        "bores" => Ok("bores"),
        "bounds" => Ok("bounds"),
        "shape" => Ok("mesh only"),
        other => Err(LitError::invalid_input(format!(
            "unknown change reason {:?}",
            other
        ))),
    }
}

/// Validate a commit revision hash (40-char Git SHA-1, 128-char IronVCS SHA-512,
/// or 192-char legacy composite hash — lowercase hexadecimal).
pub fn validate_revision(value: &str) -> Result<&str, LitError> {
    let valid_len = matches!(value.len(), 40 | 128 | 192);
    let valid_hex = value
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if valid_len && valid_hex {
        Ok(value)
    } else {
        Err(LitError::invalid_input(format!(
            "invalid commit revision {:?}",
            value
        )))
    }
}

/// Validate an uploaded GitHub user-attachment URL.
pub fn validate_attachment_url(url: &str) -> Result<&str, LitError> {
    let prefix = "https://github.com/user-attachments/assets/";
    let Some(uuid) = url.strip_prefix(prefix) else {
        return Err(LitError::invalid_input(format!(
            "invalid attachment URL {:?}",
            url
        )));
    };
    let parts: Vec<&str> = uuid.split('-').collect();
    let expected = [8usize, 4, 4, 4, 12];
    let ok = parts.len() == 5
        && parts
            .iter()
            .zip(expected.iter())
            .all(|(p, &len)| p.len() == len && p.bytes().all(|b| b.is_ascii_hexdigit()));
    if ok {
        Ok(url)
    } else {
        Err(LitError::invalid_input(format!(
            "invalid attachment URL {:?}",
            url
        )))
    }
}

/// Validate an optional review run link URL (`https://...`).
fn validate_run_link(url: &str) -> Result<&str, LitError> {
    if url.starts_with("https://")
        && !url.contains(char::is_whitespace)
        && !url.contains(')')
        && url.len() <= 512
    {
        Ok(url)
    } else {
        Err(LitError::invalid_input(format!(
            "invalid run link {:?}",
            url
        )))
    }
}

/// Ordered list of comparison frames: `None` means the assembly overview frame
/// (prepended when more than `MAX_PAIRS` components changed), and `Some(comp)`
/// means a per-component frame, prioritizing unexpected components first.
pub fn ordered_frames(manifest: &ReviewManifest) -> Vec<Option<String>> {
    let unexpected: HashSet<&str> = manifest.unexpected.iter().map(String::as_str).collect();
    let mut groups: Vec<String> = manifest.groups.keys().cloned().collect();
    groups.sort_by(|a, b| {
        let au = !unexpected.contains(a.as_str());
        let bu = !unexpected.contains(b.as_str());
        (au, a).cmp(&(bu, b))
    });

    if groups.len() <= MAX_PAIRS {
        groups.into_iter().map(Some).collect()
    } else {
        let mut out = Vec::with_capacity(MAX_PAIRS + 1);
        out.push(None);
        out.extend(groups.into_iter().take(MAX_PAIRS).map(Some));
        out
    }
}

/// Derive the exact expected PNG filenames strictly from validated manifest
/// fields — never reading filenames or paths from untrusted input.
pub fn expected_image_names(manifest: &ReviewManifest) -> Result<Vec<String>, LitError> {
    if manifest.status != "complete" {
        return Ok(Vec::new());
    }
    // Text-only (`--no-render`) complete review carries no rendered views or images.
    if manifest.views.is_empty()
        && manifest.surface_mm.is_none()
        && manifest.context.is_none()
        && manifest.detail.is_none()
    {
        return Ok(Vec::new());
    }
    let components = ordered_frames(manifest);
    if manifest.views.len() != components.len() {
        return Err(LitError::invalid_input("incomplete view list"));
    }

    let mut names = Vec::new();
    for (i, (view, comp)) in manifest.views.iter().zip(components.iter()).enumerate() {
        if &view.component != comp || (!view.sides[0] && !view.sides[1]) {
            return Err(LitError::invalid_input("bad comparison pair"));
        }
        if view.sides[0] {
            names.push(format!("{}-0.png", i));
        }
        if view.sides[1] {
            names.push(format!("{}-1.png", i));
        }
    }

    if manifest.context == Some(true) {
        if manifest.views.len() != 1 || !manifest.views[0].sides[1] {
            return Err(LitError::invalid_input("unexpected context"));
        }
        names.push("context.png".to_string());
    }

    if let Some(ref detail_solid) = manifest.detail {
        validate_code(detail_solid, "detail solid")?;
        let first_comp = components
            .first()
            .and_then(|c| c.as_deref())
            .ok_or_else(|| LitError::invalid_input("invalid close-up"))?;
        let reasons = manifest
            .groups
            .get(first_comp)
            .and_then(|g| g.get(detail_solid));
        let valid_reason = matches!(
            reasons.map(|v| v.as_slice()),
            Some([r]) if r == "shape" || r == "bores"
        );
        if manifest.views.len() != 1
            || manifest.context != Some(true)
            || manifest.surface_mm.is_none()
            || !valid_reason
        {
            return Err(LitError::invalid_input("invalid close-up"));
        }
        names.push("detail.png".to_string());
    }

    Ok(names)
}

fn tag_code(value: &str, label: &str) -> Result<String, LitError> {
    validate_code(value, label)?;
    Ok(format!("`{}`", value))
}

fn tag_id(value: &str, label: &str) -> Result<String, LitError> {
    validate_id(value, label)?;
    Ok(format!("`{}`", value))
}

fn tag_expr(value: &str) -> Result<String, LitError> {
    validate_expression(value, "value")?;
    Ok(format!("`{}`", value))
}

fn format_labels(items: &[String]) -> Result<String, LitError> {
    let mut parts = Vec::new();
    for item in items.iter().take(20) {
        parts.push(tag_id(item, "component")?);
    }
    let mut out = parts.join(", ");
    if items.len() > 20 {
        out.push_str(" and more");
    }
    Ok(out)
}

fn format_amount(x: Option<f64>) -> Result<String, LitError> {
    match x {
        None => Ok("—".to_string()),
        Some(v) if v.is_finite() && v.abs() < 1e9 => Ok(format_compact(v, 4)),
        Some(_) => Err(LitError::invalid_input("invalid distance")),
    }
}

fn format_compact(v: f64, decimals: usize) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    let s = format!("{:.*}", decimals, v);
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn format_signed_delta(v: f64) -> String {
    if v == 0.0 {
        return "+0".to_string();
    }
    let sign = if v > 0.0 { "+" } else { "-" };
    format!("{}{}", sign, format_compact(v.abs(), 4))
}

fn render_dimensions(manifest: &ReviewManifest) -> Result<Vec<String>, LitError> {
    let mut rows = Vec::new();
    for row in &manifest.dimensions {
        validate_id(&row.component, "component")?;
        let Some(group) = manifest.groups.get(&row.component) else {
            return Err(LitError::invalid_input("unknown feature or component"));
        };
        let Some(label) = input_field_label(&row.field) else {
            return Err(LitError::invalid_input("unknown feature or component"));
        };
        if !row.before.is_finite()
            || !row.after.is_finite()
            || row.before.abs() >= 1e9
            || row.after.abs() >= 1e9
        {
            return Err(LitError::invalid_input("invalid feature input"));
        }
        if row.features.is_empty() {
            return Err(LitError::invalid_input("features must have entries"));
        }
        for (body, feat_name) in &row.features {
            validate_code(body, "solid")?;
            validate_code(feat_name, "feature")?;
            if !group.contains_key(body) {
                return Err(LitError::invalid_input("unrelated feature"));
            }
        }
        let mut detail = tag_code(&row.features[0].1, "feature")?;
        if row.features.len() > 1 {
            detail.push_str(&format!(" + {}", row.features.len() - 1));
        }
        if rows.len() < 8 {
            rows.push(format!(
                "{} | {} | {} | {} | {}",
                label,
                format_compact(row.before, 6),
                format_compact(row.after, 6),
                format_signed_delta(row.after - row.before),
                detail
            ));
        }
    }

    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = vec![
        String::new(),
        "**Model inputs · mm**".to_string(),
        String::new(),
        "Feature | Before | After | Δ | First matching operation".to_string(),
        "--- | ---: | ---: | ---: | ---".to_string(),
    ];
    out.extend(rows.iter().cloned());
    let extra = manifest.dimensions.len().saturating_sub(rows.len());
    if extra > 0 {
        out.push(String::new());
        out.push(format!("{} more input changes in the manifest.", extra));
    }
    Ok(out)
}

fn render_interfaces(manifest: &ReviewManifest) -> Result<Vec<String>, LitError> {
    let delta = &manifest.diff;
    let new_n = delta.new_intersections.len();
    let res_n = delta.resolved_intersections.len();
    let chg_n = delta.changed_intersections.len();
    let total_intersections = new_n + res_n + chg_n;
    let gap_n = delta.distances.len();

    let mut out = vec![format!(
        "Recorded gaps changed **{}** · Intersections **{}** new / **{}** resolved / **{}** volume changed",
        gap_n, new_n, res_n, chg_n
    )];

    if total_intersections == 0 && gap_n == 0 {
        return Ok(out);
    }

    let mut pairs = Vec::new();
    for (label, list) in [
        ("New overlap", &delta.new_intersections),
        ("Resolved overlap", &delta.resolved_intersections),
        ("Volume changed", &delta.changed_intersections),
    ] {
        for (a, b) in list.iter().take(10) {
            pairs.push(format!(
                "- {} · {} / {}",
                label,
                tag_code(a, "solid")?,
                tag_code(b, "solid")?
            ));
        }
    }
    for d in delta.distances.iter().take(10) {
        pairs.push(format!(
            "- {} / {} · {} → {} mm",
            tag_code(&d.a, "solid")?,
            tag_code(&d.b, "solid")?,
            format_amount(d.before)?,
            format_amount(d.after)?
        ));
    }

    out.push(String::new());
    out.push("<details><summary>Interface changes</summary>".to_string());
    out.push(String::new());
    out.extend(pairs.iter().cloned());
    if pairs.len() < total_intersections + gap_n {
        out.push(String::new());
        out.push(format!(
            "{} additional interface changes in the manifest.",
            (total_intersections + gap_n) - pairs.len()
        ));
    }
    out.push(String::new());
    out.push("</details>".to_string());
    Ok(out)
}

/// Render a safe, deterministic Markdown PR comment strictly from `manifest`.
///
/// - `urls`: `None` uses relative filenames (`0-0.png`, etc., for local
///   `comment.md`); `Some(map)` requires either an empty map (text-only mode)
///   or an exact key match against [`expected_image_names`] with every value
///   validated as a GitHub attachment asset URL.
/// - `link`: optional HTTPS link to the CI run or review archive.
/// - `missing_secret`: optional name of missing attachment secret (e.g.
///   `"CAD_CI_ATTACHMENT_TOKEN"`) to mention in text-only fallback mode.
pub fn build_comment(
    manifest: &ReviewManifest,
    title: &str,
    urls: Option<&BTreeMap<String, String>>,
    link: Option<&str>,
    missing_secret: Option<&str>,
) -> Result<String, LitError> {
    if manifest.version != 1 {
        return Err(LitError::invalid_input("unsupported manifest version"));
    }
    let clean_title = validate_title(title)?;
    let base = validate_revision(&manifest.base)?;
    let head = validate_revision(&manifest.head)?;
    if let Some(l) = link {
        validate_run_link(l)?;
    }

    let mut lines = vec![
        COMMENT_MARKER.to_string(),
        format!("## {} review", clean_title),
        String::new(),
        format!("`{}..{}`", &base[..7], &head[..7]),
        String::new(),
    ];

    match manifest.status.as_str() {
        "comparison-failed" => {
            lines.push(
                "**Comparison failed.** Check bundle validation (`review.json`, `model.glb`, and `exchanges`)."
                    .to_string(),
            );
        }
        "render-failed" | "complete" => {
            let group_keys: BTreeSet<&str> = manifest.groups.keys().map(String::as_str).collect();
            for u in &manifest.unexpected {
                validate_id(u, "component")?;
                if !group_keys.contains(u.as_str()) {
                    return Err(LitError::invalid_input("unknown flagged component"));
                }
            }
            let mut seen_edited = HashSet::new();
            for e in &manifest.edited {
                validate_id(e, "component")?;
                if !seen_edited.insert(e.as_str()) {
                    return Err(LitError::invalid_input("duplicate edited component"));
                }
            }

            if manifest.status == "render-failed" {
                lines.push(
                    "**Rendering failed.** The comparison below is available without pictures."
                        .to_string(),
                );
                lines.push(String::new());
            }

            let solid_count: usize = manifest.groups.values().map(BTreeMap::len).sum();
            if solid_count > 0 {
                lines.push(format!(
                    "**{} changed solid{}** · {} component{}",
                    solid_count,
                    if solid_count == 1 { "" } else { "s" },
                    manifest.groups.len(),
                    if manifest.groups.len() == 1 { "" } else { "s" }
                ));
            } else {
                lines.push(
                    "No changes detected in named solid bounds, bores or mesh triangles."
                        .to_string(),
                );
            }

            if !manifest.edited.is_empty() {
                lines.push(String::new());
                lines.push(format!(
                    "**Edited components** {}",
                    format_labels(&manifest.edited)?
                ));
            }

            if !manifest.parameters.is_empty() {
                lines.push(String::new());
                lines.push("**Shared dimensions**".to_string());
                lines.push(String::new());
                for p in manifest.parameters.iter().take(25) {
                    let before = match &p.before {
                        None => "—".to_string(),
                        Some(v) => tag_expr(v)?,
                    };
                    let after = match &p.after {
                        None => "—".to_string(),
                        Some(v) => tag_expr(v)?,
                    };
                    lines.push(format!(
                        "- {} · {} → {}",
                        tag_id(&p.name, "parameter")?,
                        before,
                        after
                    ));
                }
            }

            if !manifest.unexpected.is_empty() {
                lines.push(String::new());
                lines.push(format!(
                    "**Unexpected changes** {} · No corresponding component or shared dimension edit.",
                    format_labels(&manifest.unexpected)?
                ));
            }

            if let Some(secret_name) = missing_secret {
                lines.push(String::new());
                lines.push(format!(
                    "Pictures were kept in the review archive because `{}` is not configured.",
                    secret_name
                ));
            }

            let expected_names = expected_image_names(manifest)?;
            let resolved_urls: BTreeMap<String, String> = match urls {
                None => expected_names
                    .iter()
                    .map(|n| (n.clone(), n.clone()))
                    .collect(),
                Some(provided) if provided.is_empty() => BTreeMap::new(),
                Some(provided) => {
                    let exp_set: BTreeSet<&str> =
                        expected_names.iter().map(String::as_str).collect();
                    let got_set: BTreeSet<&str> = provided.keys().map(String::as_str).collect();
                    if exp_set != got_set {
                        return Err(LitError::invalid_input("incomplete attachments"));
                    }
                    for url in provided.values() {
                        validate_attachment_url(url)?;
                    }
                    provided.clone()
                }
            };

            let views = ordered_frames(manifest);
            let surface = manifest.surface_mm.is_some();
            if let Some(eps) = manifest.surface_mm {
                if !(eps.is_finite() && eps > 0.0 && eps <= 0.1) {
                    return Err(LitError::invalid_input("bad display threshold"));
                }
            }

            if !resolved_urls.is_empty() && views.iter().any(Option::is_none) {
                let omitted = manifest.groups.len().saturating_sub(MAX_PAIRS);
                lines.push(String::new());
                lines.push(format!(
                    "Overview includes all changed solids. {} component pairs omitted.",
                    omitted
                ));
            }

            let view_comps: HashSet<&str> = views.iter().filter_map(|v| v.as_deref()).collect();
            let mut render_order: Vec<Option<String>> = views.clone();
            for comp in manifest.groups.keys() {
                if !view_comps.contains(comp.as_str()) {
                    render_order.push(Some(comp.clone()));
                }
            }

            let mut rows = 0usize;
            for key in &render_order {
                let heading = match key {
                    None => "Overview".to_string(),
                    Some(comp) => {
                        validate_id(comp, "component")?;
                        let mut h = comp.clone();
                        if manifest.unexpected.contains(comp) {
                            h.push_str(" · Unexpected");
                        } else if !manifest.edited.contains(comp) && !manifest.parameters.is_empty()
                        {
                            h.push_str(" · Unedited component, shared dimensions changed");
                        }
                        h
                    }
                };

                let in_views = views.iter().position(|v| v == key);
                if rows < 90 || in_views.is_some() {
                    lines.push(String::new());
                    lines.push(format!("#### {}", heading));
                    lines.push(String::new());
                }

                if !resolved_urls.is_empty() {
                    if let Some(view_idx) = in_views {
                        let label_name = key.as_deref().unwrap_or("Overview");
                        let before_fn = format!("{}-0.png", view_idx);
                        let after_fn = format!("{}-1.png", view_idx);
                        let before_cell = resolved_urls
                            .get(&before_fn)
                            .map(|u| format!("![{} before]({})", label_name, u))
                            .unwrap_or_else(|| "Absent".to_string());
                        let after_cell = resolved_urls
                            .get(&after_fn)
                            .map(|u| format!("![{} after]({})", label_name, u))
                            .unwrap_or_else(|| "Absent".to_string());
                        lines.push("Before | After".to_string());
                        lines.push(":---:|:---:".to_string());
                        lines.push(format!("{} | {}", before_cell, after_cell));
                        lines.push(String::new());

                        if let (Some(detail_url), Some(ctx_url), Some(detail_solid)) = (
                            resolved_urls.get("detail.png"),
                            resolved_urls.get("context.png"),
                            manifest.detail.as_deref(),
                        ) {
                            lines.push(format!(
                                "Detail · {} | In the assembly · after",
                                tag_code(detail_solid, "detail solid")?
                            ));
                            lines.push(":---:|:---:".to_string());
                            lines.push(format!(
                                "![Changed surface]({}) | ![Assembly]({})",
                                detail_url, ctx_url
                            ));
                            lines.push(String::new());
                        }

                        if surface && manifest.groups.len() == 1 {
                            let dim_lines = render_dimensions(manifest)?;
                            if !dim_lines.is_empty() {
                                lines.extend(dim_lines);
                                lines.push(String::new());
                            }
                        }
                    }
                }

                if let Some(comp) = key {
                    let group = manifest
                        .groups
                        .get(comp)
                        .ok_or_else(|| LitError::invalid_input("empty change"))?;
                    if group.is_empty() {
                        return Err(LitError::invalid_input("empty change"));
                    }
                    let fold = surface && rows < 90;
                    if fold {
                        lines.push(format!(
                            "<details><summary>Named solids · {}</summary>",
                            group.len()
                        ));
                        lines.push(String::new());
                    }
                    for (solid_name, reasons) in group {
                        if reasons.is_empty() {
                            return Err(LitError::invalid_input("empty reason list"));
                        }
                        let mut seen_reasons = HashSet::new();
                        let mut labels = Vec::with_capacity(reasons.len());
                        for r in reasons {
                            if !seen_reasons.insert(r.as_str()) {
                                return Err(LitError::invalid_input("duplicate change reason"));
                            }
                            labels.push(reason_label(r)?);
                        }
                        if rows < 90 {
                            lines.push(format!(
                                "- {} · {}",
                                tag_code(solid_name, "solid")?,
                                labels.join(", ")
                            ));
                        }
                        rows += 1;
                    }
                    if fold {
                        lines.push(String::new());
                        lines.push("</details>".to_string());
                    }
                }
            }

            if !(!resolved_urls.is_empty() && surface && manifest.groups.len() == 1) {
                lines.extend(render_dimensions(manifest)?);
            }

            if rows > 90 {
                lines.push(String::new());
                lines.push(format!("{} additional solids in the manifest.", rows - 90));
            }

            if let Some(ctx_url) = resolved_urls.get("context.png") {
                if !resolved_urls.contains_key("detail.png") {
                    lines.push(String::new());
                    lines.push("<details><summary>In the assembly · after</summary>".to_string());
                    lines.push(String::new());
                    lines.push(format!("![Assembly context]({})", ctx_url));
                    lines.push(String::new());
                    lines.push("</details>".to_string());
                }
            }

            lines.push(String::new());
            lines.extend(render_interfaces(manifest)?);

            if let Some(eps) = manifest.surface_mm {
                if !resolved_urls.is_empty() {
                    lines.push(String::new());
                    lines.push(
                        "Coral shows former surfaces. Teal shows revised surfaces. Gray areas match."
                            .to_string(),
                    );
                    lines.push(format!(
                        "Mesh depth matching threshold · {} mm. Faceting can affect small changes.",
                        format_compact(eps, 6)
                    ));
                }
            }
        }
        other => {
            return Err(LitError::invalid_input(format!(
                "unknown review status {:?}",
                other
            )));
        }
    }

    if let Some(l) = link {
        lines.push(String::new());
        lines.push(format!("[Review files and run log]({})", l));
    }

    lines.push(String::new());
    lines.push(
        "Reference CAD only. This comparison cannot verify physical fit or authorize fabrication."
            .to_string(),
    );

    let result = lines.join("\n");
    if result.len() > MAX_COMMENT_BYTES {
        return Err(LitError::invalid_input("oversize review"));
    }
    Ok(result)
}
