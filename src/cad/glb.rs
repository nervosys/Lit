//! Strict glTF 2.0 binary (`.glb`) parser, reconciliation, and mesh signatures.
//!
//! Validates that a committed `model.glb` contains one named mesh per solid in
//! Z-up millimetres (root scale `0.001`, rotation `[-1/sqrt(2), 0, 0, 1/sqrt(2)]`,
//! one child node per solid with no extra transforms), finite `POSITION` and
//! `NORMAL` arrays, valid `SCALAR` triangle indices, and per-axis bounding boxes
//! reconciled within `0.33 mm` of `review.json`.

use crate::cad::bundle::{parse_strict_json, BoundingBox, SolidReport};
use crate::errors::LitError;
use byteorder::{ByteOrder, LittleEndian, WriteBytesExt};
use ic_core::traits::Digest;
use ic_hash::Sha256;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

/// Export tolerance between `model.glb` mesh bounds and `review.json` bounds.
///
/// This is an export/triangulation reconciliation tolerance, never a physical
/// fit tolerance.
pub const MESH_BBOX_TOLERANCE_MM: f64 = 0.33;

/// Validated triangle mesh for a single named solid in model millimetres.
#[derive(Debug, Clone)]
pub struct SolidMesh {
    /// Solid / mesh name (body identity).
    pub name: String,
    /// Interleaved `[x0, y0, z0, x1, y1, z1, ...]` vertex positions in millimetres.
    pub positions: Vec<f32>,
    /// Interleaved `[nx0, ny0, nz0, ...]` vertex normals.
    pub normals: Vec<f32>,
    /// Triangle vertex indices (`len % 3 == 0`).
    pub indices: Vec<u32>,
}

impl SolidMesh {
    /// Number of vertices in this mesh.
    pub fn vertex_count(&self) -> usize {
        self.positions.len() / 3
    }

    /// Number of triangles in this mesh.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Axis-aligned bounding box computed directly from vertex positions.
    pub fn bounds(&self) -> Option<BoundingBox> {
        if self.positions.is_empty() {
            return None;
        }
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for chunk in self.positions.as_chunks::<3>().0 {
            for axis in 0..3 {
                let v = chunk[axis] as f64;
                if v < min[axis] {
                    min[axis] = v;
                }
                if v > max[axis] {
                    max[axis] = v;
                }
            }
        }
        Some(BoundingBox { min, max })
    }
}

fn require(cond: bool, msg: impl Into<String>) -> Result<(), LitError> {
    if cond {
        Ok(())
    } else {
        Err(LitError::invalid_input(msg))
    }
}

fn require_exact_keys(
    obj: &serde_json::Map<String, Value>,
    required: &[&str],
    optional: &[&str],
    where_label: &str,
) -> Result<(), LitError> {
    let mut missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|k| !obj.contains_key(*k))
        .collect();
    missing.sort_unstable();
    if !missing.is_empty() {
        return Err(LitError::invalid_input(format!(
            "{} is missing {}",
            where_label,
            missing.join(", ")
        )));
    }
    let mut extra: Vec<&str> = obj
        .keys()
        .map(String::as_str)
        .filter(|k| !required.contains(k) && !optional.contains(k))
        .collect();
    extra.sort_unstable();
    if !extra.is_empty() {
        return Err(LitError::invalid_input(format!(
            "{} has unexpected fields {}",
            where_label,
            extra.join(", ")
        )));
    }
    Ok(())
}

fn as_usize(val: &Value, label: &str) -> Result<usize, LitError> {
    val.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| LitError::invalid_input(format!("invalid {}", label)))
}

fn as_f64_array<const N: usize>(val: &Value, label: &str) -> Result<[f64; N], LitError> {
    let arr = val
        .as_array()
        .ok_or_else(|| LitError::invalid_input(format!("{} must be a list", label)))?;
    require(arr.len() == N, format!("{} must have {} entries", label, N))?;
    let mut out = [0.0f64; N];
    for (i, v) in arr.iter().enumerate() {
        let n = v
            .as_f64()
            .ok_or_else(|| LitError::invalid_input(format!("invalid {}", label)))?;
        require(n.is_finite() && n.abs() < 1e9, format!("invalid {}", label))?;
        out[i] = n;
    }
    Ok(out)
}

/// Parse and strictly reconcile a glTF 2.0 binary (`.glb`) against `solids`.
///
/// Enforces:
/// - GLB v2 header, exact file size, `JSON` chunk, embedded `BIN\0` buffer
/// - Single scene with root node scaled by `0.001` and rotated Z-up into glTF
/// - One child node per solid with no extra transforms and one primitive per mesh
/// - Finite `VEC3` f32 `POSITION` & `NORMAL` arrays and valid `SCALAR` u32 `indices`
/// - Exact 1:1 mesh-name parity with `solids`
/// - Accessor `min`/`max` match actual vertices, and lie within `0.33 mm` of
///   the corresponding `review.json` solid bounds
pub fn parse_and_reconcile_glb(
    raw: &[u8],
    solids: &BTreeMap<String, SolidReport>,
) -> Result<BTreeMap<String, SolidMesh>, LitError> {
    require(raw.len() >= 28, "short GLB")?;
    let magic = &raw[0..4];
    let version = LittleEndian::read_u32(&raw[4..8]);
    let total_size = LittleEndian::read_u32(&raw[8..12]) as usize;
    let json_len = LittleEndian::read_u32(&raw[12..16]) as usize;
    let json_tag = &raw[16..20];

    require(
        magic == b"glTF"
            && version == 2
            && total_size == raw.len()
            && json_tag == b"JSON"
            && json_len <= total_size.saturating_sub(28),
        "invalid GLB",
    )?;

    let json_str = std::str::from_utf8(&raw[20..20 + json_len])
        .map_err(|_| LitError::invalid_input("GLB JSON chunk is not valid UTF-8"))?;
    let doc_val = parse_strict_json(json_str)?;
    let doc = doc_val
        .as_object()
        .ok_or_else(|| LitError::invalid_input("GLB JSON root must be an object"))?;

    let bin_header = 20 + json_len;
    let bin_len = LittleEndian::read_u32(&raw[bin_header..bin_header + 4]) as usize;
    let bin_tag = &raw[bin_header + 4..bin_header + 8];
    let bin = &raw[bin_header + 8..];

    require(
        bin_tag == b"BIN\0" && bin_len == bin.len(),
        "invalid embedded GLB buffer",
    )?;
    let buffers = doc
        .get("buffers")
        .and_then(Value::as_array)
        .ok_or_else(|| LitError::invalid_input("invalid embedded GLB buffer"))?;
    require(
        buffers.len() == 1
            && buffers[0].as_object().is_some_and(|b| {
                b.len() == 1 && b.get("byteLength").and_then(Value::as_u64) == Some(bin_len as u64)
            }),
        "invalid embedded GLB buffer",
    )?;

    let nodes = doc
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| LitError::invalid_input("unexpected GLB scene"))?;
    let meshes = doc
        .get("meshes")
        .and_then(Value::as_array)
        .ok_or_else(|| LitError::invalid_input("unexpected GLB scene"))?;
    let accessors = doc
        .get("accessors")
        .and_then(Value::as_array)
        .ok_or_else(|| LitError::invalid_input("GLB missing accessors"))?;
    let buffer_views = doc
        .get("bufferViews")
        .and_then(Value::as_array)
        .ok_or_else(|| LitError::invalid_input("GLB missing bufferViews"))?;

    let count = solids.len();
    let scene_ok = doc.get("scene").and_then(Value::as_u64) == Some(0)
        && doc
            .get("scenes")
            .and_then(Value::as_array)
            .is_some_and(|s| {
                s.len() == 1
                    && s[0].as_object().is_some_and(|m| {
                        m.len() == 1
                            && m.get("nodes")
                                .and_then(Value::as_array)
                                .is_some_and(|arr| arr.len() == 1 && arr[0].as_u64() == Some(0))
                    })
            });
    require(
        nodes.len() == count + 1 && meshes.len() == count && scene_ok,
        "unexpected GLB scene",
    )?;

    // Validate root node: Z-up millimetres in model space
    let root = nodes[0]
        .as_object()
        .ok_or_else(|| LitError::invalid_input("GLB root must be an object"))?;
    require_exact_keys(
        root,
        &["name", "children", "rotation", "scale"],
        &[],
        "GLB root",
    )?;
    let children = root["children"]
        .as_array()
        .ok_or_else(|| LitError::invalid_input("GLB root children must be a list"))?;
    let expected_children: Vec<u64> = (1..=(count as u64)).collect();
    let actual_children: Option<Vec<u64>> = children.iter().map(Value::as_u64).collect();
    require(
        actual_children.as_deref() == Some(expected_children.as_slice()),
        "expected Z-up millimetres in model space",
    )?;

    let scale = as_f64_array::<3>(&root["scale"], "GLB root scale")?;
    let rot = as_f64_array::<4>(&root["rotation"], "GLB root rotation")?;
    let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    let scale_ok = scale.iter().all(|&s| (s - 0.001).abs() <= 1e-12);
    let rot_ok = (rot[0] + inv_sqrt2).abs() <= 1e-9
        && rot[1].abs() <= 1e-12
        && rot[2].abs() <= 1e-12
        && (rot[3] - inv_sqrt2).abs() <= 1e-9;
    require(
        scale_ok && rot_ok,
        "expected Z-up millimetres in model space",
    )?;

    let read_vec3 = |idx: usize| -> Result<(&serde_json::Map<String, Value>, Vec<f32>), LitError> {
        let accessor = accessors
            .get(idx)
            .and_then(Value::as_object)
            .ok_or_else(|| LitError::invalid_input("bad GLB array"))?;
        require_exact_keys(
            accessor,
            &["bufferView", "componentType", "count", "type"],
            &["min", "max"],
            "GLB accessor",
        )?;
        let bv_idx = as_usize(&accessor["bufferView"], "bufferView")?;
        let view = buffer_views
            .get(bv_idx)
            .and_then(Value::as_object)
            .ok_or_else(|| LitError::invalid_input("bad GLB array"))?;
        require_exact_keys(
            view,
            &["buffer", "byteLength", "byteOffset", "target"],
            &[],
            "GLB view",
        )?;
        let buf_idx = as_usize(&view["buffer"], "buffer")?;
        let start = as_usize(&view["byteOffset"], "byteOffset")?;
        let byte_len = as_usize(&view["byteLength"], "byteLength")?;
        let end = start
            .checked_add(byte_len)
            .ok_or_else(|| LitError::invalid_input("bad GLB array"))?;
        let elem_count = as_usize(&accessor["count"], "count")?;
        require(
            buf_idx == 0
                && end <= bin.len()
                && byte_len > 0
                && start.is_multiple_of(4)
                && accessor["componentType"].as_u64() == Some(5126)
                && accessor["type"].as_str() == Some("VEC3")
                && byte_len == elem_count.saturating_mul(12),
            "bad GLB array",
        )?;
        let mut out = Vec::with_capacity(elem_count * 3);
        for chunk in bin[start..end].as_chunks::<4>().0 {
            out.push(LittleEndian::read_f32(chunk));
        }
        Ok((accessor, out))
    };

    let read_indices = |idx: usize| -> Result<Vec<u32>, LitError> {
        let accessor = accessors
            .get(idx)
            .and_then(Value::as_object)
            .ok_or_else(|| LitError::invalid_input("bad GLB array"))?;
        require_exact_keys(
            accessor,
            &["bufferView", "componentType", "count", "type"],
            &["min", "max"],
            "GLB accessor",
        )?;
        let bv_idx = as_usize(&accessor["bufferView"], "bufferView")?;
        let view = buffer_views
            .get(bv_idx)
            .and_then(Value::as_object)
            .ok_or_else(|| LitError::invalid_input("bad GLB array"))?;
        require_exact_keys(
            view,
            &["buffer", "byteLength", "byteOffset", "target"],
            &[],
            "GLB view",
        )?;
        let buf_idx = as_usize(&view["buffer"], "buffer")?;
        let start = as_usize(&view["byteOffset"], "byteOffset")?;
        let byte_len = as_usize(&view["byteLength"], "byteLength")?;
        let end = start
            .checked_add(byte_len)
            .ok_or_else(|| LitError::invalid_input("bad GLB array"))?;
        let elem_count = as_usize(&accessor["count"], "count")?;
        require(
            buf_idx == 0
                && end <= bin.len()
                && byte_len > 0
                && start.is_multiple_of(4)
                && accessor["componentType"].as_u64() == Some(5125)
                && accessor["type"].as_str() == Some("SCALAR")
                && byte_len == elem_count.saturating_mul(4),
            "bad GLB array",
        )?;
        let mut out = Vec::with_capacity(elem_count);
        for chunk in bin[start..end].as_chunks::<4>().0 {
            out.push(LittleEndian::read_u32(chunk));
        }
        Ok(out)
    };

    let mut seen = HashSet::with_capacity(count);
    let mut out = BTreeMap::new();

    for (index, mesh_val) in meshes.iter().enumerate() {
        let mesh = mesh_val
            .as_object()
            .ok_or_else(|| LitError::invalid_input("GLB mesh must be an object"))?;
        let name = mesh
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| LitError::invalid_input("GLB mesh missing name"))?;
        let Some(solid) = solids.get(name) else {
            return Err(LitError::invalid_input("mesh differs from solid list"));
        };
        require(
            seen.insert(name.to_string()),
            "mesh differs from solid list",
        )?;

        // Child node must match exact `{"name": name, "mesh": index}` with no transforms
        let child = nodes[index + 1].as_object().ok_or_else(|| {
            LitError::invalid_input(format!("unexpected body transform · {}", name))
        })?;
        require(
            child.len() == 2
                && child.get("name").and_then(Value::as_str) == Some(name)
                && child.get("mesh").and_then(Value::as_u64) == Some(index as u64),
            format!("unexpected body transform or instance · {}", name),
        )?;

        let primitives = mesh
            .get("primitives")
            .and_then(Value::as_array)
            .ok_or_else(|| LitError::invalid_input(format!("missing primitives · {}", name)))?;
        require(
            primitives.len() == 1,
            format!("unexpected body transform or instance · {}", name),
        )?;
        let prim = primitives[0]
            .as_object()
            .ok_or_else(|| LitError::invalid_input("GLB primitive must be an object"))?;
        require_exact_keys(
            prim,
            &["attributes", "indices", "material"],
            &[],
            "GLB primitive",
        )?;

        let attrs = prim["attributes"]
            .as_object()
            .ok_or_else(|| LitError::invalid_input("GLB primitive attributes must be an object"))?;
        let pos_idx = as_usize(
            attrs
                .get("POSITION")
                .ok_or_else(|| LitError::invalid_input("GLB missing POSITION"))?,
            "POSITION",
        )?;
        let norm_idx = as_usize(
            attrs
                .get("NORMAL")
                .ok_or_else(|| LitError::invalid_input("GLB missing NORMAL"))?,
            "NORMAL",
        )?;
        let idx_idx = as_usize(&prim["indices"], "indices")?;

        let (pos_acc, positions) = read_vec3(pos_idx)?;
        let (_norm_acc, normals) = read_vec3(norm_idx)?;
        let indices = read_indices(idx_idx)?;

        require(
            positions.iter().all(|v| v.is_finite()),
            format!("nonfinite mesh · {}", name),
        )?;
        require(
            normals.iter().all(|v| v.is_finite()),
            format!("nonfinite normals · {}", name),
        )?;
        let vert_count = positions.len() / 3;
        require(
            normals.len() == positions.len()
                && indices.len().is_multiple_of(3)
                && !indices.is_empty()
                && indices.iter().all(|&i| (i as usize) < vert_count),
            format!("invalid triangles · {}", name),
        )?;

        let solid_mesh = SolidMesh {
            name: name.to_string(),
            positions,
            normals,
            indices,
        };
        let actual_bounds = solid_mesh
            .bounds()
            .ok_or_else(|| LitError::invalid_input(format!("empty mesh · {}", name)))?;

        // Accessor min/max must match actual vertex extrema (to f32 precision) and
        // lie within MESH_BBOX_TOLERANCE_MM (0.33 mm) of review.json solid bounds.
        let acc_min = as_f64_array::<3>(
            pos_acc.get("min").ok_or_else(|| {
                LitError::invalid_input(format!("mesh bounds missing min · {}", name))
            })?,
            "accessor min",
        )?;
        let acc_max = as_f64_array::<3>(
            pos_acc.get("max").ok_or_else(|| {
                LitError::invalid_input(format!("mesh bounds missing max · {}", name))
            })?,
            "accessor max",
        )?;

        for axis in 0..3 {
            require(
                (actual_bounds.min[axis] - acc_min[axis]).abs() <= 1e-5
                    && (actual_bounds.max[axis] - acc_max[axis]).abs() <= 1e-5
                    && (actual_bounds.min[axis] - solid.bounds.min[axis]).abs()
                        <= MESH_BBOX_TOLERANCE_MM
                    && (actual_bounds.max[axis] - solid.bounds.max[axis]).abs()
                        <= MESH_BBOX_TOLERANCE_MM,
                format!("mesh bounds differ from the report · {}", name),
            )?;
        }

        out.insert(name.to_string(), solid_mesh);
    }

    require(seen.len() == solids.len(), "GLB is missing a named solid")?;
    Ok(out)
}

/// Order-independent SHA-256 signature of a solid's triangle set.
///
/// Independent of material, vertex indices, and triangle winding/facet order:
/// each triangle's 3 vertex coordinate byte-triples (12 bytes each, IEEE-754
/// f32 little-endian) are sorted, then all triangles are sorted and hashed.
pub fn mesh_signature(mesh: &SolidMesh) -> Result<[u8; 32], LitError> {
    let vert_bytes = |idx: usize| -> [u8; 12] {
        let base = idx * 3;
        let mut b = [0u8; 12];
        // Normalize -0.0 to +0.0 so signed zero does not cause false shape diffs.
        let x = if mesh.positions[base] == 0.0 {
            0.0f32
        } else {
            mesh.positions[base]
        };
        let y = if mesh.positions[base + 1] == 0.0 {
            0.0f32
        } else {
            mesh.positions[base + 1]
        };
        let z = if mesh.positions[base + 2] == 0.0 {
            0.0f32
        } else {
            mesh.positions[base + 2]
        };
        b[0..4].copy_from_slice(&x.to_le_bytes());
        b[4..8].copy_from_slice(&y.to_le_bytes());
        b[8..12].copy_from_slice(&z.to_le_bytes());
        b
    };

    let mut tris: Vec<[u8; 36]> = Vec::with_capacity(mesh.indices.len() / 3);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let mut pts = [
            vert_bytes(tri[0] as usize),
            vert_bytes(tri[1] as usize),
            vert_bytes(tri[2] as usize),
        ];
        pts.sort_unstable();
        let mut flat = [0u8; 36];
        flat[0..12].copy_from_slice(&pts[0]);
        flat[12..24].copy_from_slice(&pts[1]);
        flat[24..36].copy_from_slice(&pts[2]);
        tris.push(flat);
    }
    tris.sort_unstable();

    let mut hasher = Sha256::new();
    for tri in &tris {
        hasher.update(tri);
    }
    let digest = hasher
        .finalize()
        .map_err(|e| LitError::Encryption(e.to_string()))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    Ok(out)
}

/// Build a schema-compliant Z-up millimetre glTF 2.0 binary (`.glb`) from named
/// solid meshes. Useful for test fixtures and producer tooling.
pub fn encode_glb(meshes: &[SolidMesh]) -> Result<Vec<u8>, LitError> {
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();
    let mut gltf_meshes = Vec::new();
    let mut nodes = Vec::new();

    let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    let children: Vec<usize> = (1..=meshes.len()).collect();
    nodes.push(json!({
        "name": "root",
        "children": children,
        "rotation": [-inv_sqrt2, 0.0, 0.0, inv_sqrt2],
        "scale": [0.001, 0.001, 0.001],
    }));

    for (mesh_idx, mesh) in meshes.iter().enumerate() {
        require(
            !mesh.positions.is_empty()
                && mesh.positions.len() == mesh.normals.len()
                && mesh.positions.len().is_multiple_of(3)
                && !mesh.indices.is_empty()
                && mesh.indices.len().is_multiple_of(3),
            format!("invalid mesh for GLB encoding: {}", mesh.name),
        )?;

        let bounds = mesh.bounds().unwrap();
        let vert_count = mesh.vertex_count();

        // POSITION bufferView + accessor
        let pos_offset = bin.len();
        for &f in &mesh.positions {
            bin.write_f32::<LittleEndian>(f)
                .map_err(|e| LitError::general(e.to_string()))?;
        }
        let pos_len = bin.len() - pos_offset;
        let pos_bv = buffer_views.len();
        buffer_views.push(json!({
            "buffer": 0,
            "byteOffset": pos_offset,
            "byteLength": pos_len,
            "target": 34962,
        }));
        let pos_acc = accessors.len();
        accessors.push(json!({
            "bufferView": pos_bv,
            "componentType": 5126,
            "count": vert_count,
            "type": "VEC3",
            "min": [bounds.min[0] as f32, bounds.min[1] as f32, bounds.min[2] as f32],
            "max": [bounds.max[0] as f32, bounds.max[1] as f32, bounds.max[2] as f32],
        }));

        // NORMAL bufferView + accessor
        let norm_offset = bin.len();
        for &f in &mesh.normals {
            bin.write_f32::<LittleEndian>(f)
                .map_err(|e| LitError::general(e.to_string()))?;
        }
        let norm_len = bin.len() - norm_offset;
        let norm_bv = buffer_views.len();
        buffer_views.push(json!({
            "buffer": 0,
            "byteOffset": norm_offset,
            "byteLength": norm_len,
            "target": 34962,
        }));
        let norm_acc = accessors.len();
        accessors.push(json!({
            "bufferView": norm_bv,
            "componentType": 5126,
            "count": vert_count,
            "type": "VEC3",
        }));

        // INDICES bufferView + accessor
        let idx_offset = bin.len();
        for &i in &mesh.indices {
            bin.write_u32::<LittleEndian>(i)
                .map_err(|e| LitError::general(e.to_string()))?;
        }
        let idx_len = bin.len() - idx_offset;
        let idx_bv = buffer_views.len();
        buffer_views.push(json!({
            "buffer": 0,
            "byteOffset": idx_offset,
            "byteLength": idx_len,
            "target": 34963,
        }));
        let idx_acc = accessors.len();
        accessors.push(json!({
            "bufferView": idx_bv,
            "componentType": 5125,
            "count": mesh.indices.len(),
            "type": "SCALAR",
        }));

        gltf_meshes.push(json!({
            "name": mesh.name,
            "primitives": [{
                "attributes": {
                    "POSITION": pos_acc,
                    "NORMAL": norm_acc,
                },
                "indices": idx_acc,
                "material": 0,
            }],
        }));
        nodes.push(json!({
            "name": mesh.name,
            "mesh": mesh_idx,
        }));
    }

    // Pad binary chunk to 4-byte alignment
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }

    let gltf = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": nodes,
        "meshes": gltf_meshes,
        "materials": [{ "name": "default" }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": buffer_views,
        "accessors": accessors,
    });

    let mut json_bytes = serde_json::to_vec(&gltf)
        .map_err(|e| LitError::general(format!("Failed to serialize GLB JSON: {}", e)))?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"glTF");
    out.write_u32::<LittleEndian>(2)
        .map_err(|e| LitError::general(e.to_string()))?;
    out.write_u32::<LittleEndian>(total_len as u32)
        .map_err(|e| LitError::general(e.to_string()))?;
    out.write_u32::<LittleEndian>(json_bytes.len() as u32)
        .map_err(|e| LitError::general(e.to_string()))?;
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.write_u32::<LittleEndian>(bin.len() as u32)
        .map_err(|e| LitError::general(e.to_string()))?;
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    Ok(out)
}
