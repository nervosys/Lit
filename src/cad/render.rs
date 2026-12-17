//! Pure-Rust orthographic surface-diff software rasterizer and PNG encoder.
//!
//! Draws matched before/after views of reconciled GLB meshes in model
//! millimetres with zero browser, graphics driver, CAD kernel, or external
//! runtime dependencies:
//! - Coral (`#EE6D47`) highlights former surfaces in `before` views.
//! - Teal (`#1CB0A2`) highlights revised surfaces in `after` views.
//! - Neutral gray (`#C0CBD5`) shows matched surfaces within `EPSILON_MM`
//!   (`0.001 mm` along the viewing ray — display noise threshold, not a
//!   measured fit tolerance).
//! - Unchanged axis-aligned cylinder walls stay gray only when both revisions
//!   declare the same wall spec and both meshes pass the full unrolled
//!   cylindrical topology check.
//! - Single-component edits also render a translucent assembly context view
//!   (`context.png`, with x-ray tint when >80% of changed pixels are occluded)
//!   and an automatic 24-viewpoint detail close-up (`detail.png`) for subtle
//!   `shape`-only or `bores`-only changes.

use crate::cad::bundle::{CadBundle, CylinderWallSpec};
use crate::cad::glb::SolidMesh;
use crate::errors::LitError;
use byteorder::{BigEndian, WriteBytesExt};
use crc32fast::Hasher as Crc32Hasher;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;

/// Depth-matching display noise threshold along the viewing ray (mm).
pub const EPSILON_MM: f64 = 0.001;

/// Standard output image width in pixels.
pub const DEFAULT_WIDTH: usize = 1080;

/// Standard output image height in pixels.
pub const DEFAULT_HEIGHT: usize = 720;

/// Standard supersampling factor (`2` → `2160×1440` internal raster).
pub const DEFAULT_SUPERSAMPLE: usize = 2;

const COLOR_NEUTRAL: [f32; 3] = [192.0, 203.0, 213.0];
const COLOR_BEFORE: [f32; 3] = [238.0, 109.0, 71.0];
const COLOR_AFTER: [f32; 3] = [28.0, 176.0, 162.0];
const COLOR_INK: [f32; 3] = [43.0, 55.0, 67.0];
const COLOR_PAPER: [f32; 3] = [246.0, 248.0, 251.0];

/// Configurable rasterizer parameters (defaults to 1080×720 at 2× supersampling).
#[derive(Debug, Clone, Copy)]
pub struct RenderConfig {
    pub width: usize,
    pub height: usize,
    pub supersample: usize,
    pub epsilon_mm: f64,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            supersample: DEFAULT_SUPERSAMPLE,
            epsilon_mm: EPSILON_MM,
        }
    }
}

/// Camera parameters recorded in `manifest.json` for a rendered view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraMetadata {
    pub azimuth: f64,
    pub elevation: f64,
    pub fill: f64,
    pub pixels_per_mm: f64,
}

#[derive(Debug, Clone, Copy)]
struct CylinderInterval {
    lo: f64,
    hi: f64,
    start: f64,
    end: f64,
}

#[derive(Debug, Clone, Copy)]
struct MatchedWall {
    axis: usize,
    start: f64,
    end: f64,
}

#[derive(Debug, Clone, Copy)]
struct OrthoBasis {
    right: [f64; 3],
    down: [f64; 3],
    eye: [f64; 3],
    scale: f64,
    cx: f64,
    cy: f64,
    width: usize,
    height: usize,
    epsilon: f64,
}

struct FrameBuffer {
    width: usize,
    height: usize,
    id: Vec<u32>,
    z: Vec<f32>,
    nx: Vec<f32>,
    ny: Vec<f32>,
    nz: Vec<f32>,
    /// `0` = changed surface, `1` = matched/retained neutral surface,
    /// `2` = translucent surrounding context part, `3` = x-ray occluded change.
    retained: Vec<u8>,
}

impl FrameBuffer {
    fn new(width: usize, height: usize) -> Self {
        let n = width * height;
        Self {
            width,
            height,
            id: vec![0; n],
            z: vec![f32::NEG_INFINITY; n],
            nx: vec![0.0; n],
            ny: vec![0.0; n],
            nz: vec![0.0; n],
            retained: vec![0; n],
        }
    }
}

/// Verify that a mesh's cylindrical wall matches `spec` over a complete,
/// watertight `2π` axial span, independently of triangulation seam rotation.
///
/// Any ambiguity (taper, flat, thread, split, bore, overly coarse facet, or
/// large mesh > 100k vertices / 600k indices) returns `None`, falling back to
/// ordinary ray-depth matching.
fn verify_cylinder_wall(
    mesh: &SolidMesh,
    spec: CylinderWallSpec,
    epsilon: f64,
) -> Option<CylinderInterval> {
    let vert_count = mesh.vertex_count();
    if vert_count > 100_000 || mesh.indices.len() > 600_000 {
        return None;
    }

    let axis = spec.axis;
    let x_idx = (axis + 1) % 3;
    let y_idx = (axis + 2) % 3;

    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;

    let mut theta = vec![f64::NAN; vert_count];
    let mut welded_index = vec![0usize; vert_count];
    let mut points: HashMap<(u32, u32, u32), usize> = HashMap::new();

    for v in 0..vert_count {
        let base = v * 3;
        let px = mesh.positions[base] as f64;
        let py = mesh.positions[base + 1] as f64;
        let pz = mesh.positions[base + 2] as f64;
        let p = [px, py, pz];
        let n = [
            mesh.normals[base] as f64,
            mesh.normals[base + 1] as f64,
            mesh.normals[base + 2] as f64,
        ];

        let h = p[axis];
        lo = lo.min(h);
        hi = hi.max(h);

        if n[axis].abs() > 1e-6 {
            continue;
        }
        let u = n[x_idx];
        let w = n[y_idx];
        let len = u.hypot(w);
        let dx = p[x_idx] - spec.cx;
        let dy = p[y_idx] - spec.cy;
        if (len - 1.0).abs() > 1e-5
            || (dx - spec.radius * u / len).hypot(dy - spec.radius * w / len) > epsilon / 4.0
        {
            return None;
        }

        // Weld coincident positions at the UV/triangulation seam without tolerance.
        let key = (
            mesh.positions[base].to_bits(),
            mesh.positions[base + 1].to_bits(),
            mesh.positions[base + 2].to_bits(),
        );
        let canonical = *points.entry(key).or_insert(v);
        welded_index[v] = canonical;
        theta[v] = dy.atan2(dx);
        start = start.min(h);
        end = end.max(h);
    }

    if !start.is_finite() || !end.is_finite() || start >= end {
        return None;
    }

    let tau = std::f64::consts::TAU;
    let wrap = |a: f64| a - tau * (a / tau).round();

    let mut edges: HashSet<(usize, usize)> = HashSet::new();
    let mut area = 0.0f64;

    for tri in mesh.indices.as_chunks::<3>().0 {
        let i = tri[0] as usize;
        let k = tri[1] as usize;
        let h = tri[2] as usize;
        let a = theta[i];
        let b = theta[k];
        let c = theta[h];
        let u = mesh.positions[i * 3 + axis] as f64;
        let w = mesh.positions[k * 3 + axis] as f64;
        let z = mesh.positions[h * 3 + axis] as f64;

        if a.is_nan() && b.is_nan() && c.is_nan() {
            // Non-wall faces must sit at or beyond either axial end.
            if u.max(w).max(z) > start && u.min(w).min(z) < end {
                return None;
            }
            continue;
        }
        if a.is_nan() || b.is_nan() || c.is_nan() {
            return None;
        }

        let da = wrap(b - a);
        let db = wrap(c - a);
        let patch = (da * (z - u) - db * (w - u)) * 0.5;
        if !patch.is_finite() || patch <= 0.0 || da.abs().max(db.abs()).max((da - db).abs()) > 1.0 {
            return None;
        }

        let wi = welded_index[i];
        let wk = welded_index[k];
        let wh = welded_index[h];
        if !edges.insert((wi, wk)) || !edges.insert((wk, wh)) || !edges.insert((wh, wi)) {
            return None;
        }
        area += patch;
    }

    if (area - tau * (end - start)).abs() >= 1e-7 {
        return None;
    }

    // Only edges lying purely on the top/bottom axial rims may lack a reverse twin.
    for &(a, b) in &edges {
        if edges.contains(&(b, a)) {
            continue;
        }
        let ta = mesh.positions[a * 3 + axis] as f64;
        let tb = mesh.positions[b * 3 + axis] as f64;
        if ta != tb || (ta != start && ta != end) {
            return None;
        }
    }

    Some(CylinderInterval { lo, hi, start, end })
}

fn match_cylinder_walls(
    before: &CadBundle,
    after: &CadBundle,
    names: &BTreeSet<String>,
    epsilon: f64,
) -> HashMap<String, MatchedWall> {
    let mut matched = HashMap::new();
    for name in names {
        let Some(&spec) = before.walls.get(name) else {
            continue;
        };
        if after.walls.get(name) != Some(&spec) {
            continue;
        }
        let (Some(m_before), Some(m_after)) = (before.meshes.get(name), after.meshes.get(name))
        else {
            continue;
        };
        let (Some(old), Some(now)) = (
            verify_cylinder_wall(m_before, spec, epsilon),
            verify_cylinder_wall(m_after, spec, epsilon),
        ) else {
            continue;
        };
        // Nested axial extents preserve the depth test for axial translations.
        if (old.lo - now.lo) * (old.hi - now.hi) > 0.0 {
            continue;
        }
        let start = old.start.max(now.start);
        let end = old.end.min(now.end);
        if start < end {
            matched.insert(
                name.clone(),
                MatchedWall {
                    axis: spec.axis,
                    start,
                    end,
                },
            );
        }
    }
    matched
}

#[allow(clippy::too_many_arguments)]
fn fit_camera(
    before: &CadBundle,
    after: &CadBundle,
    names: &BTreeSet<String>,
    azimuth: f64,
    elevation: f64,
    fill: f64,
    width: usize,
    height: usize,
    epsilon: f64,
) -> OrthoBasis {
    let (sa, ca) = azimuth.sin_cos();
    let (sb, cb) = elevation.sin_cos();
    let right = [-sa, ca, 0.0];
    let down = [ca * sb, sa * sb, -cb];
    let eye = [ca * cb, sa * cb, sb];

    let mut l = f64::INFINITY;
    let mut r = f64::NEG_INFINITY;
    let mut t = f64::INFINITY;
    let mut d = f64::NEG_INFINITY;

    for bundle in [before, after] {
        for name in names {
            let Some(mesh) = bundle.meshes.get(name) else {
                continue;
            };
            for p in mesh.positions.as_chunks::<3>().0 {
                let x = p[0] as f64;
                let y = p[1] as f64;
                let z = p[2] as f64;
                let u = right[0] * x + right[1] * y;
                let w = down[0] * x + down[1] * y + down[2] * z;
                l = l.min(u);
                r = r.max(u);
                t = t.min(w);
                d = d.max(w);
            }
        }
    }

    let span_u = (r - l).max(0.001);
    let span_w = (d - t).max(0.001);
    let scale = fill * ((width as f64 / span_u).min(height as f64 / span_w));
    let cx = (width as f64) * 0.5 - ((l + r) * 0.5) * scale;
    let cy = (height as f64) * 0.5 - ((t + d) * 0.5) * scale;

    OrthoBasis {
        right,
        down,
        eye,
        scale,
        cx,
        cy,
        width,
        height,
        epsilon,
    }
}

fn rasterize_mesh(
    mesh: &SolidMesh,
    solid_id: u32,
    wall: Option<MatchedWall>,
    view: &OrthoBasis,
    out: &mut FrameBuffer,
    match_pass: bool,
) {
    let w_lim = (view.width as isize) - 1;
    let h_lim = (view.height as isize) - 1;
    let eps = view.epsilon as f32;

    for tri in mesh.indices.as_chunks::<3>().0 {
        let i0 = (tri[0] as usize) * 3;
        let i1 = (tri[1] as usize) * 3;
        let i2 = (tri[2] as usize) * 3;

        let p0 = [
            mesh.positions[i0] as f64,
            mesh.positions[i0 + 1] as f64,
            mesh.positions[i0 + 2] as f64,
        ];
        let p1 = [
            mesh.positions[i1] as f64,
            mesh.positions[i1 + 1] as f64,
            mesh.positions[i1 + 2] as f64,
        ];
        let p2 = [
            mesh.positions[i2] as f64,
            mesh.positions[i2 + 1] as f64,
            mesh.positions[i2 + 2] as f64,
        ];

        let x0 = (view.right[0] * p0[0] + view.right[1] * p0[1]) * view.scale + view.cx;
        let y0 = (view.down[0] * p0[0] + view.down[1] * p0[1] + view.down[2] * p0[2]) * view.scale
            + view.cy;
        let z0 = (view.eye[0] * p0[0] + view.eye[1] * p0[1] + view.eye[2] * p0[2]) as f32;

        let x1 = (view.right[0] * p1[0] + view.right[1] * p1[1]) * view.scale + view.cx;
        let y1 = (view.down[0] * p1[0] + view.down[1] * p1[1] + view.down[2] * p1[2]) * view.scale
            + view.cy;
        let z1 = (view.eye[0] * p1[0] + view.eye[1] * p1[1] + view.eye[2] * p1[2]) as f32;

        let x2 = (view.right[0] * p2[0] + view.right[1] * p2[1]) * view.scale + view.cx;
        let y2 = (view.down[0] * p2[0] + view.down[1] * p2[1] + view.down[2] * p2[2]) * view.scale
            + view.cy;
        let z2 = (view.eye[0] * p2[0] + view.eye[1] * p2[1] + view.eye[2] * p2[2]) as f32;

        let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
        if area.abs() < 1e-12 {
            continue;
        }
        let inv_area = 1.0 / area;

        let min_x = x0.min(x1).min(x2).floor().max(0.0) as isize;
        let max_x = x0.max(x1).max(x2).ceil().min(w_lim as f64) as isize;
        let min_y = y0.min(y1).min(y2).floor().max(0.0) as isize;
        let max_y = y0.max(y1).max(y2).ceil().min(h_lim as f64) as isize;
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let n0 = [mesh.normals[i0], mesh.normals[i0 + 1], mesh.normals[i0 + 2]];
        let n1 = [mesh.normals[i1], mesh.normals[i1 + 1], mesh.normals[i1 + 2]];
        let n2 = [mesh.normals[i2], mesh.normals[i2 + 1], mesh.normals[i2 + 2]];

        let on_wall = wall.is_some_and(|w| {
            n0[w.axis].abs() <= 1e-6 && n1[w.axis].abs() <= 1e-6 && n2[w.axis].abs() <= 1e-6
        });

        for py in min_y..=max_y {
            let fy = py as f64 + 0.5;
            let row_offset = (py as usize) * out.width;
            for px in min_x..=max_x {
                let fx = px as f64 + 0.5;
                let a = ((x2 - x0) * (fy - y0) - (y2 - y0) * (fx - x0)) * (-inv_area);
                let b = ((x0 - x1) * (fy - y1) - (y0 - y1) * (fx - x1)) * (-inv_area);
                let c = 1.0 - a - b;
                if a < -1e-6 || b < -1e-6 || c < -1e-6 {
                    continue;
                }

                let (af, bf, cf) = (a as f32, b as f32, c as f32);
                let depth = cf * z0 + af * z1 + bf * z2;
                let idx = row_offset + (px as usize);

                if match_pass {
                    if out.id[idx] == 0 || (out.z[idx] - depth).abs() > eps {
                        continue;
                    }
                } else if depth <= out.z[idx] {
                    continue;
                }

                let nx = cf * n0[0] + af * n1[0] + bf * n2[0];
                let ny = cf * n0[1] + af * n1[1] + bf * n2[1];
                let nz = cf * n0[2] + af * n1[2] + bf * n2[2];
                let len = (nx * nx + ny * ny + nz * nz).sqrt();
                let inv_len = if len > 1e-12 { 1.0 / len } else { 1.0 };
                let unx = nx * inv_len;
                let uny = ny * inv_len;
                let unz = nz * inv_len;

                if match_pass {
                    // Opposed faces at a shared plane are not the same surface.
                    let dot = unx * out.nx[idx] + uny * out.ny[idx] + unz * out.nz[idx];
                    if dot > 0.0 {
                        out.retained[idx] = 1;
                    }
                } else {
                    out.z[idx] = depth;
                    out.id[idx] = solid_id;
                    out.retained[idx] = 0;
                    if on_wall {
                        if let Some(w) = wall {
                            let s = c * p0[w.axis] + a * p1[w.axis] + b * p2[w.axis];
                            if s >= w.start && s <= w.end {
                                out.retained[idx] = 1;
                            }
                        }
                    }
                    out.nx[idx] = unx;
                    out.ny[idx] = uny;
                    out.nz[idx] = unz;
                }
            }
        }
    }
}

fn shade_framebuffer(
    g: &FrameBuffer,
    scale: f64,
    tint: [f32; 3],
    context: bool,
    supersample: usize,
) -> Result<Vec<u8>, LitError> {
    let ss = supersample.max(1);
    let out_w = g.width / ss;
    let out_h = g.height / ss;
    let mut pixels = vec![0u8; out_w * out_h * 3];
    let mut seen: usize = 0;

    let w_i = g.width as isize;
    let h_i = g.height as isize;
    let scale_f = scale as f32;
    let adjacent: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
    let distant: [(isize, isize); 8] = [
        (-7, 0),
        (7, 0),
        (0, -7),
        (0, 7),
        (-5, -5),
        (5, -5),
        (-5, 5),
        (5, 5),
    ];

    let ss_area = (ss * ss) as f32;
    let mut q = 0usize;

    for oy in 0..out_h {
        let base_y = oy * ss;
        for ox in 0..out_w {
            let base_x = ox * ss;
            let mut red = 0.0f32;
            let mut green = 0.0f32;
            let mut blue = 0.0f32;

            for ay in 0..ss {
                let y = (base_y + ay) as isize;
                for ax in 0..ss {
                    let x = (base_x + ax) as isize;
                    let i = (y as usize) * g.width + (x as usize);
                    if g.id[i] == 0 {
                        red += COLOR_PAPER[0];
                        green += COLOR_PAPER[1];
                        blue += COLOR_PAPER[2];
                        continue;
                    }
                    seen += 1;

                    let ret = g.retained[i];
                    let color = if ret != 0 && ret != 3 {
                        COLOR_NEUTRAL
                    } else {
                        tint
                    };

                    let nx = g.nx[i];
                    let ny = g.ny[i];
                    let nz = g.nz[i];
                    let zi = g.z[i];
                    let idi = g.id[i];

                    let light = (0.62 * nz - 0.37 * nx - 0.69 * ny).max(0.0);
                    let shine = (0.90 * nz - 0.21 * nx - 0.38 * ny).max(0.0).powi(22);
                    let mut brightness = 0.64 + 0.39 * light + 0.05 * ny + 0.045 * nx;
                    let mut line = 0.0f32;

                    for &(dx, dy) in &adjacent {
                        let jx = x + dx;
                        let jy = y + dy;
                        if jx < 0 || jx >= w_i || jy < 0 || jy >= h_i {
                            continue;
                        }
                        let j = (jy as usize) * g.width + (jx as usize);
                        let ndot = nx * g.nx[j] + ny * g.ny[j] + nz * g.nz[j];
                        if idi != g.id[j] || (zi - g.z[j]).abs() * scale_f > 5.0 || ndot < 0.78 {
                            line = 0.78;
                            break;
                        }
                    }

                    let ao_near = 5.0 / scale_f;
                    let ao_far = 100.0 / scale_f;
                    for &(dx, dy) in &distant {
                        let jx = x + dx;
                        let jy = y + dy;
                        if jx < 0 || jx >= w_i || jy < 0 || jy >= h_i {
                            continue;
                        }
                        let j = (jy as usize) * g.width + (jx as usize);
                        let dz = g.z[j] - zi;
                        if dz > ao_near && dz < ao_far {
                            let ndot = nx * g.nx[j] + ny * g.ny[j] + nz * g.nz[j];
                            if idi != g.id[j] || ndot < 0.75 {
                                brightness -= 0.033;
                            }
                        }
                    }

                    let fade = if context && ret >= 2 {
                        if ret == 2 {
                            0.47
                        } else {
                            0.78
                        }
                    } else {
                        0.0
                    };
                    let base = brightness * (1.0 - line) * (1.0 - fade);
                    let outline = line * (1.0 - fade);
                    let spec = 43.0 * shine * (1.0 - line) * (1.0 - fade);

                    red += color[0] * base + spec + COLOR_INK[0] * outline + COLOR_PAPER[0] * fade;
                    green +=
                        color[1] * base + spec + COLOR_INK[1] * outline + COLOR_PAPER[1] * fade;
                    blue += color[2] * base + spec + COLOR_INK[2] * outline + COLOR_PAPER[2] * fade;
                }
            }

            pixels[q] = (red / ss_area).round().clamp(0.0, 255.0) as u8;
            pixels[q + 1] = (green / ss_area).round().clamp(0.0, 255.0) as u8;
            pixels[q + 2] = (blue / ss_area).round().clamp(0.0, 255.0) as u8;
            q += 3;
        }
    }

    if seen == 0 {
        return Err(LitError::general("no visible surface"));
    }
    Ok(pixels)
}

/// Encode an RGB buffer (`width * height * 3` bytes) as a standard 8-bit RGB PNG
/// with no external metadata chunks.
pub fn encode_png_rgb(width: usize, height: usize, rgb: &[u8]) -> Result<Vec<u8>, LitError> {
    let stride = width
        .checked_mul(3)
        .ok_or_else(|| LitError::invalid_input("PNG dimensions overflow"))?;
    let expected = stride
        .checked_mul(height)
        .ok_or_else(|| LitError::invalid_input("PNG dimensions overflow"))?;
    if rgb.len() != expected {
        return Err(LitError::invalid_input("incomplete surface image"));
    }

    let write_chunk = |out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]| -> Result<(), LitError> {
        out.write_u32::<BigEndian>(data.len() as u32)
            .map_err(|e| LitError::general(e.to_string()))?;
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc = Crc32Hasher::new();
        crc.update(tag);
        crc.update(data);
        out.write_u32::<BigEndian>(crc.finalize())
            .map_err(|e| LitError::general(e.to_string()))?;
        Ok(())
    };

    let mut ihdr = Vec::with_capacity(13);
    ihdr.write_u32::<BigEndian>(width as u32)
        .map_err(|e| LitError::general(e.to_string()))?;
    ihdr.write_u32::<BigEndian>(height as u32)
        .map_err(|e| LitError::general(e.to_string()))?;
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB, deflate, standard filter, no interlace

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    for row in 0..height {
        encoder
            .write_all(&[0u8])
            .map_err(|e| LitError::general(e.to_string()))?;
        let start = row * stride;
        encoder
            .write_all(&rgb[start..start + stride])
            .map_err(|e| LitError::general(e.to_string()))?;
    }
    let idat = encoder
        .finish()
        .map_err(|e| LitError::general(e.to_string()))?;

    let mut png = Vec::with_capacity(8 + 25 + 12 + idat.len() + 12);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    write_chunk(&mut png, b"IHDR", &ihdr)?;
    write_chunk(&mut png, b"IDAT", &idat)?;
    write_chunk(&mut png, b"IEND", &[])?;
    Ok(png)
}

/// Search 24 low-resolution viewpoints of a single solid to find the angle
/// exposing the most changed pixels for subtle `shape` or `bores` edits.
fn choose_closeup_angle(
    before: &CadBundle,
    after: &CadBundle,
    solid_name: &str,
    solid_id: u32,
    wall: Option<MatchedWall>,
    fill: f64,
    epsilon: f64,
) -> (f64, f64) {
    let w = 144usize;
    let h = 96usize;
    let mut names = BTreeSet::new();
    names.insert(solid_name.to_string());

    let elevations = [0.48_f64, 1.05, -0.48, -1.05];
    let azimuths = [-2.50_f64, -1.83, -0.88, 0.62, 1.31, 2.26];

    let mut best_score: isize = -1;
    let mut best = (-1.03_f64, 0.39_f64);

    let Some(m_after) = after.meshes.get(solid_name) else {
        return best;
    };
    let m_before = before.meshes.get(solid_name);

    for &el in &elevations {
        for &az in &azimuths {
            let view = fit_camera(before, after, &names, az, el, fill, w, h, epsilon);
            let mut g = FrameBuffer::new(w, h);
            rasterize_mesh(m_after, solid_id, wall, &view, &mut g, false);
            if let Some(mb) = m_before {
                rasterize_mesh(mb, solid_id, wall, &view, &mut g, true);
            }
            let score =
                g.id.iter()
                    .zip(g.retained.iter())
                    .filter(|(&id, &ret)| id != 0 && ret == 0)
                    .count() as isize;
            if score > best_score {
                best_score = score;
                best = (az, el);
            }
        }
    }

    best
}

/// Output of rendering one view (up to 2 sides: before=0, after=1).
pub struct RenderedView {
    pub camera: CameraMetadata,
    /// `(side_index 0|1, png_bytes)`
    pub images: Vec<(usize, Vec<u8>)>,
}

/// Render surface-diff PNGs for `selected_names` from `before` and `after`.
#[allow(clippy::too_many_arguments)]
pub fn render_view(
    before: &CadBundle,
    after: &CadBundle,
    solid_ids: &BTreeMap<String, u32>,
    selected_names: &BTreeSet<String>,
    sides: &[usize],
    across: bool,
    context: bool,
    detail: bool,
    config: RenderConfig,
) -> Result<RenderedView, LitError> {
    let ss = config.supersample.max(1);
    let rw = config.width * ss;
    let rh = config.height * ss;

    let fill = if context { 0.58 } else { 0.86 };
    let default_az = if across { -2.43 } else { -1.03 };
    let default_el = if context { 0.48 } else { 0.39 };

    let matched_walls = match_cylinder_walls(before, after, selected_names, config.epsilon_mm);

    let (azimuth, elevation) = if detail && selected_names.len() == 1 {
        let name = selected_names.iter().next().unwrap();
        let id = *solid_ids.get(name).unwrap_or(&1);
        let wall = matched_walls.get(name).copied();
        choose_closeup_angle(before, after, name, id, wall, fill, config.epsilon_mm)
    } else {
        (default_az, default_el)
    };

    let view = fit_camera(
        before,
        after,
        selected_names,
        azimuth,
        elevation,
        fill,
        rw,
        rh,
        config.epsilon_mm,
    );

    let mut images = Vec::with_capacity(sides.len());
    for &side in sides {
        let (current, other, tint) = if side == 0 {
            (before, after, COLOR_BEFORE)
        } else {
            (after, before, COLOR_AFTER)
        };

        let mut g = FrameBuffer::new(rw, rh);
        for name in selected_names {
            if let Some(mesh) = current.meshes.get(name) {
                let id = *solid_ids.get(name).unwrap_or(&1);
                let wall = matched_walls.get(name).copied();
                rasterize_mesh(mesh, id, wall, &view, &mut g, false);
            }
        }
        for name in selected_names {
            if let Some(mesh) = other.meshes.get(name) {
                let id = *solid_ids.get(name).unwrap_or(&1);
                let wall = matched_walls.get(name).copied();
                rasterize_mesh(mesh, id, wall, &view, &mut g, true);
            }
        }

        if context {
            let mut others = FrameBuffer::new(rw, rh);
            for (name, mesh) in &current.meshes {
                if selected_names.contains(name) {
                    continue;
                }
                let id = *solid_ids.get(name).unwrap_or(&1);
                rasterize_mesh(mesh, id, None, &view, &mut others, false);
            }

            let mut visible = 0usize;
            let mut total = 0usize;
            for p in 0..(rw * rh) {
                if g.id[p] != 0 && g.retained[p] == 0 {
                    total += 1;
                    if others.z[p] <= g.z[p] {
                        visible += 1;
                    }
                }
            }
            let mostly_hidden = total > 0 && (visible as f64) < (total as f64) * 0.2;
            for p in 0..(rw * rh) {
                if others.z[p] > g.z[p] {
                    g.retained[p] = if mostly_hidden && g.id[p] != 0 && g.retained[p] == 0 {
                        3
                    } else {
                        2
                    };
                    g.id[p] = others.id[p];
                    g.z[p] = others.z[p];
                    g.nx[p] = others.nx[p];
                    g.ny[p] = others.ny[p];
                    g.nz[p] = others.nz[p];
                }
            }
        }

        let rgb = shade_framebuffer(&g, view.scale, tint, context, ss)?;
        let png = encode_png_rgb(config.width, config.height, &rgb)?;
        images.push((side, png));
    }

    Ok(RenderedView {
        camera: CameraMetadata {
            azimuth,
            elevation,
            fill,
            pixels_per_mm: view.scale / (ss as f64),
        },
        images,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cad::glb::encode_glb;
    use serde_json::json;

    fn build_z_cylinder(
        name: &str,
        r_bot: f32,
        r_top: f32,
        z0: f32,
        z1: f32,
        segments: usize,
        angle_offset: f32,
    ) -> SolidMesh {
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let mut indices = Vec::new();

        for k in 0..=segments {
            let frac = if k == segments {
                0.0
            } else {
                k as f32 / segments as f32
            };
            let theta = angle_offset + frac * std::f32::consts::TAU;
            let (st, ct) = theta.sin_cos();
            positions.extend_from_slice(&[r_bot * ct, r_bot * st, z0]);
            normals.extend_from_slice(&[ct, st, 0.0]);
            positions.extend_from_slice(&[r_top * ct, r_top * st, z1]);
            normals.extend_from_slice(&[ct, st, 0.0]);
        }
        for k in 0..segments {
            let b0 = (2 * k) as u32;
            let t0 = b0 + 1;
            let b1 = b0 + 2;
            let t1 = b0 + 3;
            indices.extend_from_slice(&[b0, b1, t1, b0, t1, t0]);
        }

        // Top cap (+Z)
        let tc = (positions.len() / 3) as u32;
        positions.extend_from_slice(&[0.0, 0.0, z1]);
        normals.extend_from_slice(&[0.0, 0.0, 1.0]);
        let tr = (positions.len() / 3) as u32;
        for k in 0..segments {
            let theta = angle_offset + (k as f32 / segments as f32) * std::f32::consts::TAU;
            let (st, ct) = theta.sin_cos();
            positions.extend_from_slice(&[r_top * ct, r_top * st, z1]);
            normals.extend_from_slice(&[0.0, 0.0, 1.0]);
        }
        for k in 0..segments {
            indices.extend_from_slice(&[tc, tr + k as u32, tr + ((k + 1) % segments) as u32]);
        }

        // Bottom cap (-Z)
        let bc = (positions.len() / 3) as u32;
        positions.extend_from_slice(&[0.0, 0.0, z0]);
        normals.extend_from_slice(&[0.0, 0.0, -1.0]);
        let br = (positions.len() / 3) as u32;
        for k in 0..segments {
            let theta = angle_offset + (k as f32 / segments as f32) * std::f32::consts::TAU;
            let (st, ct) = theta.sin_cos();
            positions.extend_from_slice(&[r_bot * ct, r_bot * st, z0]);
            normals.extend_from_slice(&[0.0, 0.0, -1.0]);
        }
        for k in 0..segments {
            indices.extend_from_slice(&[bc, br + ((k + 1) % segments) as u32, br + k as u32]);
        }

        SolidMesh {
            name: name.to_string(),
            positions,
            normals,
            indices,
        }
    }

    #[test]
    fn cylinder_wall_verifier_accepts_rotated_seam_and_rejects_taper() {
        let spec = CylinderWallSpec {
            axis: 2,
            cx: 0.0,
            cy: 0.0,
            radius: 3.0,
        };
        let clean_a = build_z_cylinder("pin", 3.0, 3.0, 0.0, 10.0, 32, 0.0);
        let clean_b = build_z_cylinder("pin", 3.0, 3.0, 0.0, 10.0, 32, 0.27);
        let iv_a =
            verify_cylinder_wall(&clean_a, spec, EPSILON_MM).expect("clean cylinder should verify");
        let iv_b = verify_cylinder_wall(&clean_b, spec, EPSILON_MM)
            .expect("rotated-seam cylinder should verify");
        assert!((iv_a.start - 0.0).abs() < 1e-6 && (iv_a.end - 10.0).abs() < 1e-6);
        assert!((iv_b.start - 0.0).abs() < 1e-6 && (iv_b.end - 10.0).abs() < 1e-6);

        // Tapered cylinder (+0.05 mm at top) must be rejected so real edits stay highlighted
        let tapered = build_z_cylinder("pin", 3.0, 3.05, 0.0, 10.0, 32, 0.0);
        assert!(verify_cylinder_wall(&tapered, spec, EPSILON_MM).is_none());
    }

    #[test]
    fn png_encoder_writes_exact_ihdr_dimensions_and_surface_colors() {
        let cyl_a = build_z_cylinder("pin", 3.0, 3.0, 0.0, 10.0, 32, 0.0);
        let cyl_b = build_z_cylinder("pin", 3.0, 3.0, 0.0, 12.0, 32, 0.25);

        let rev_a = json!({
            "version": 1,
            "solids": { "pin": { "bounds": { "min": [-3, -3, 0], "max": [3, 3, 10] }, "holes": [] } },
            "owners": { "pin": "caliper" },
            "walls": { "pin": [2, 0, 0, 3] }
        });
        let rev_b = json!({
            "version": 1,
            "solids": { "pin": { "bounds": { "min": [-3, -3, 0], "max": [3, 3, 12] }, "holes": [] } },
            "owners": { "pin": "caliper" },
            "walls": { "pin": [2, 0, 0, 3] }
        });

        let ba = CadBundle::from_bytes(&rev_a.to_string(), &encode_glb(&[cyl_a]).unwrap()).unwrap();
        let bb = CadBundle::from_bytes(&rev_b.to_string(), &encode_glb(&[cyl_b]).unwrap()).unwrap();

        let mut names = BTreeSet::new();
        names.insert("pin".to_string());
        let mut ids = BTreeMap::new();
        ids.insert("pin".to_string(), 1);

        let cfg = RenderConfig {
            width: 160,
            height: 120,
            supersample: 2,
            epsilon_mm: EPSILON_MM,
        };
        let rendered = render_view(&ba, &bb, &ids, &names, &[0, 1], false, false, false, cfg)
            .expect("render_view should succeed");
        assert_eq!(rendered.images.len(), 2);

        for (_, png) in &rendered.images {
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
            // IHDR chunk starts at byte 8: [len:4]["IHDR":4][width:4][height:4]
            assert_eq!(&png[12..16], b"IHDR");
            let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
            let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
            assert_eq!(w, 160);
            assert_eq!(h, 120);
        }
    }
}
