//! Structured header inspection for AI model formats (GGUF v2/v3 and SafeTensors).
//!
//! All reads are strictly bounded so untrusted or malformed files cannot trigger
//! unbounded allocations. Parsing failures fall back gracefully to chunk-only
//! storage and diffing.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

/// Hard upper bound on bytes read while inspecting a model header (16 MiB).
const MAX_HEADER_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of metadata KV entries stored in the manifest.
const MAX_KV_ENTRIES: usize = 4_096;
/// Maximum number of tensor directory entries stored in the manifest.
const MAX_TENSORS: usize = 16_384;
/// Maximum byte length of a single string stored verbatim in `ModelMetadata.kv`.
const MAX_STORED_STRING_BYTES: usize = 256;
/// Maximum array elements rendered inline before summarizing by length & type.
const MAX_INLINE_ARRAY_ITEMS: usize = 8;
/// Maximum supported tensor rank in GGUF headers.
const MAX_TENSOR_DIMS: usize = 16;
/// Maximum nesting depth for GGUF array values.
const MAX_ARRAY_DEPTH: usize = 4;

/// A single tensor entry extracted from a GGUF or SafeTensors header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TensorInfo {
    pub name: String,
    pub dtype: String,
    pub shape: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
}

/// Format-specific header metadata extracted from an AI model file.
///
/// Uses `BTreeMap` and sorted `tensors` so JSON serialization (and therefore
/// `Object::Model` content hashing) is completely deterministic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelMetadata {
    /// Format identifier (`"gguf"` or `"safetensors"`).
    pub format: String,
    /// Format version when applicable (e.g., GGUF v2 or v3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_version: Option<u32>,
    /// Model architecture (e.g., `general.architecture` in GGUF).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    /// Quantization or dominant tensor dtype (e.g., `Q4_K_M`, `F16`, `BF16`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
    /// Total parameter count across parsed tensors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_count: Option<u64>,
    /// Total number of tensors reported by the header.
    pub tensor_count: u64,
    /// Total number of metadata key-value entries reported by the header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_kv_count: Option<u64>,
    /// Key-value metadata pairs (sorted by key).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kv: BTreeMap<String, String>,
    /// Parsed tensor directory (sorted by tensor name).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tensors: Vec<TensorInfo>,
    /// True if parsing stopped early due to safety limits or header truncation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Inspect a model file on disk and extract structured metadata when supported.
pub fn inspect_model_file(path: &Path) -> Option<ModelMetadata> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut magic = [0u8; 4];
    let n = file.read(&mut magic).ok()?;
    if n == 4 && &magic == b"GGUF" {
        let mut reader = std::io::Read::chain(std::io::Cursor::new(magic), file);
        return parse_gguf(&mut reader);
    }

    let is_safetensors = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"));
    if is_safetensors {
        let mut reader = std::io::Read::chain(std::io::Cursor::new(&magic[..n]), file);
        return parse_safetensors(&mut reader);
    }

    None
}

// ── Bounded binary reader helpers ────────────────────────────────────────────

struct BoundedReader<R> {
    inner: R,
    remaining: usize,
}

impl<R: Read> BoundedReader<R> {
    fn new(inner: R, limit: usize) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }

    fn read_exact_bytes(&mut self, buf: &mut [u8]) -> Result<(), ()> {
        if buf.len() > self.remaining {
            return Err(());
        }
        self.inner.read_exact(buf).map_err(|_| ())?;
        self.remaining -= buf.len();
        Ok(())
    }

    fn skip_exact(&mut self, mut count: u64) -> Result<(), ()> {
        if count > self.remaining as u64 {
            return Err(());
        }
        let mut scratch = [0u8; 4096];
        while count > 0 {
            let take = (count as usize).min(scratch.len());
            self.read_exact_bytes(&mut scratch[..take])?;
            count -= take as u64;
        }
        Ok(())
    }

    fn read_u8(&mut self) -> Result<u8, ()> {
        let mut b = [0u8; 1];
        self.read_exact_bytes(&mut b)?;
        Ok(b[0])
    }

    fn read_i8(&mut self) -> Result<i8, ()> {
        Ok(self.read_u8()? as i8)
    }

    fn read_u16(&mut self) -> Result<u16, ()> {
        let mut b = [0u8; 2];
        self.read_exact_bytes(&mut b)?;
        Ok(u16::from_le_bytes(b))
    }

    fn read_i16(&mut self) -> Result<i16, ()> {
        let mut b = [0u8; 2];
        self.read_exact_bytes(&mut b)?;
        Ok(i16::from_le_bytes(b))
    }

    fn read_u32(&mut self) -> Result<u32, ()> {
        let mut b = [0u8; 4];
        self.read_exact_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    fn read_i32(&mut self) -> Result<i32, ()> {
        let mut b = [0u8; 4];
        self.read_exact_bytes(&mut b)?;
        Ok(i32::from_le_bytes(b))
    }

    fn read_u64(&mut self) -> Result<u64, ()> {
        let mut b = [0u8; 8];
        self.read_exact_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    fn read_i64(&mut self) -> Result<i64, ()> {
        let mut b = [0u8; 8];
        self.read_exact_bytes(&mut b)?;
        Ok(i64::from_le_bytes(b))
    }

    fn read_f32(&mut self) -> Result<f32, ()> {
        let mut b = [0u8; 4];
        self.read_exact_bytes(&mut b)?;
        Ok(f32::from_le_bytes(b))
    }

    fn read_f64(&mut self) -> Result<f64, ()> {
        let mut b = [0u8; 8];
        self.read_exact_bytes(&mut b)?;
        Ok(f64::from_le_bytes(b))
    }
}

// ── GGUF v2/v3 parser ────────────────────────────────────────────────────────

fn read_gguf_string<R: Read>(r: &mut BoundedReader<R>, max_keep: usize) -> Result<String, ()> {
    let len = r.read_u64()?;
    if len > r.remaining as u64 {
        return Err(());
    }
    if len as usize <= max_keep {
        let mut buf = vec![0u8; len as usize];
        r.read_exact_bytes(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    } else {
        let mut prefix = vec![0u8; max_keep.min(64)];
        r.read_exact_bytes(&mut prefix)?;
        r.skip_exact(len - prefix.len() as u64)?;
        Ok(format!(
            "{}... ({} bytes)",
            String::from_utf8_lossy(&prefix),
            len
        ))
    }
}

fn gguf_type_name(ty: u32) -> &'static str {
    match ty {
        0 => "uint8",
        1 => "int8",
        2 => "uint16",
        3 => "int16",
        4 => "uint32",
        5 => "int32",
        6 => "float32",
        7 => "bool",
        8 => "string",
        9 => "array",
        10 => "uint64",
        11 => "int64",
        12 => "float64",
        _ => "unknown",
    }
}

fn gguf_fixed_type_size(ty: u32) -> Option<u64> {
    match ty {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

fn read_gguf_value<R: Read>(
    r: &mut BoundedReader<R>,
    val_type: u32,
    depth: usize,
) -> Result<String, ()> {
    if depth > MAX_ARRAY_DEPTH {
        return Err(());
    }
    match val_type {
        0 => Ok(r.read_u8()?.to_string()),
        1 => Ok(r.read_i8()?.to_string()),
        2 => Ok(r.read_u16()?.to_string()),
        3 => Ok(r.read_i16()?.to_string()),
        4 => Ok(r.read_u32()?.to_string()),
        5 => Ok(r.read_i32()?.to_string()),
        6 => Ok(format!("{}", r.read_f32()?)),
        7 => Ok((r.read_u8()? != 0).to_string()),
        8 => read_gguf_string(r, MAX_STORED_STRING_BYTES),
        9 => {
            let elem_type = r.read_u32()?;
            let len = r.read_u64()?;
            if len <= MAX_INLINE_ARRAY_ITEMS as u64 {
                let mut items = Vec::with_capacity(len as usize);
                for _ in 0..len {
                    items.push(read_gguf_value(r, elem_type, depth + 1)?);
                }
                Ok(format!("[{}]", items.join(", ")))
            } else {
                // Skip large arrays (such as tokenizer vocabularies) without allocating.
                if let Some(elem_size) = gguf_fixed_type_size(elem_type) {
                    let total = len.checked_mul(elem_size).ok_or(())?;
                    r.skip_exact(total)?;
                } else {
                    for _ in 0..len {
                        skip_gguf_value(r, elem_type, depth + 1)?;
                    }
                }
                Ok(format!(
                    "[array len={}, type={}]",
                    len,
                    gguf_type_name(elem_type)
                ))
            }
        }
        10 => Ok(r.read_u64()?.to_string()),
        11 => Ok(r.read_i64()?.to_string()),
        12 => Ok(format!("{}", r.read_f64()?)),
        _ => Err(()),
    }
}

fn skip_gguf_value<R: Read>(
    r: &mut BoundedReader<R>,
    val_type: u32,
    depth: usize,
) -> Result<(), ()> {
    if depth > MAX_ARRAY_DEPTH {
        return Err(());
    }
    if let Some(sz) = gguf_fixed_type_size(val_type) {
        return r.skip_exact(sz);
    }
    match val_type {
        8 => {
            let len = r.read_u64()?;
            r.skip_exact(len)
        }
        9 => {
            let elem_type = r.read_u32()?;
            let len = r.read_u64()?;
            if let Some(elem_size) = gguf_fixed_type_size(elem_type) {
                let total = len.checked_mul(elem_size).ok_or(())?;
                r.skip_exact(total)
            } else {
                for _ in 0..len {
                    skip_gguf_value(r, elem_type, depth + 1)?;
                }
                Ok(())
            }
        }
        _ => Err(()),
    }
}

/// Canonical GGML tensor type info: `(name, block_elements, block_bytes)`.
fn ggml_type_spec(ty: u32) -> (String, Option<(u64, u64)>) {
    let known = match ty {
        0 => Some(("F32", Some((1, 4)))),
        1 => Some(("F16", Some((1, 2)))),
        2 => Some(("Q4_0", Some((32, 18)))),
        3 => Some(("Q4_1", Some((32, 20)))),
        6 => Some(("Q5_0", Some((32, 22)))),
        7 => Some(("Q5_1", Some((32, 24)))),
        8 => Some(("Q8_0", Some((32, 34)))),
        9 => Some(("Q8_1", Some((32, 36)))),
        10 => Some(("Q2_K", Some((256, 84)))),
        11 => Some(("Q3_K", Some((256, 110)))),
        12 => Some(("Q4_K", Some((256, 144)))),
        13 => Some(("Q5_K", Some((256, 176)))),
        14 => Some(("Q6_K", Some((256, 210)))),
        15 => Some(("Q8_K", Some((256, 292)))),
        16 => Some(("IQ2_XXS", Some((256, 66)))),
        17 => Some(("IQ2_XS", Some((256, 74)))),
        18 => Some(("IQ3_XXS", Some((256, 98)))),
        19 => Some(("IQ1_S", Some((256, 50)))),
        20 => Some(("IQ4_NL", Some((32, 18)))),
        21 => Some(("IQ3_S", Some((256, 110)))),
        22 => Some(("IQ2_S", Some((256, 82)))),
        23 => Some(("IQ4_XS", Some((256, 136)))),
        24 => Some(("I8", Some((1, 1)))),
        25 => Some(("I16", Some((1, 2)))),
        26 => Some(("I32", Some((1, 4)))),
        27 => Some(("I64", Some((1, 8)))),
        28 => Some(("F64", Some((1, 8)))),
        29 => Some(("IQ1_M", Some((256, 56)))),
        30 => Some(("BF16", Some((1, 2)))),
        _ => None,
    };
    match known {
        Some((name, spec)) => (name.to_string(), spec),
        None => (format!("GGML_TYPE_{}", ty), None),
    }
}

fn gguf_file_type_name(ft: &str) -> Option<String> {
    let code: u32 = ft.parse().ok()?;
    let label = match code {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        _ => return Some(format!("FILE_TYPE_{}", code)),
    };
    Some(label.to_string())
}

fn shape_elements(shape: &[u64]) -> Option<u64> {
    if shape.is_empty() {
        return Some(0);
    }
    shape.iter().try_fold(1u64, |acc, &d| acc.checked_mul(d))
}

fn dominant_dtype(tensors: &[TensorInfo]) -> Option<String> {
    if tensors.is_empty() {
        return None;
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for t in tensors {
        *counts.entry(t.dtype.as_str()).or_insert(0) += 1;
    }
    if counts.len() == 1 {
        return counts.keys().next().map(|s| (*s).to_string());
    }
    counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(dtype, _)| dtype.to_string())
}

/// Parse a GGUF v2 or v3 header and tensor directory from `source`.
pub fn parse_gguf<R: Read>(source: R) -> Option<ModelMetadata> {
    let mut r = BoundedReader::new(source, MAX_HEADER_BYTES);
    let mut magic = [0u8; 4];
    r.read_exact_bytes(&mut magic).ok()?;
    if &magic != b"GGUF" {
        return None;
    }
    let version = r.read_u32().ok()?;
    if !matches!(version, 2 | 3) {
        return None;
    }
    let tensor_count = r.read_u64().ok()?;
    let metadata_kv_count = r.read_u64().ok()?;

    let mut kv = BTreeMap::new();
    let mut truncated = false;

    let mut parsed_all_kv = true;
    for i in 0..metadata_kv_count {
        if i as usize >= MAX_KV_ENTRIES {
            truncated = true;
            parsed_all_kv = false;
            break;
        }
        let Ok(key) = read_gguf_string(&mut r, MAX_STORED_STRING_BYTES) else {
            truncated = true;
            parsed_all_kv = false;
            break;
        };
        let Ok(val_type) = r.read_u32() else {
            truncated = true;
            parsed_all_kv = false;
            break;
        };
        let Ok(val) = read_gguf_value(&mut r, val_type, 0) else {
            truncated = true;
            parsed_all_kv = false;
            break;
        };
        if !key.is_empty() {
            kv.insert(key, val);
        }
    }

    let mut tensors = Vec::new();
    let mut total_params: u64 = 0;
    let mut params_overflow = false;

    if parsed_all_kv {
        for i in 0..tensor_count {
            if i as usize >= MAX_TENSORS {
                truncated = true;
                break;
            }
            let Ok(name) = read_gguf_string(&mut r, MAX_STORED_STRING_BYTES) else {
                truncated = true;
                break;
            };
            // Synthetic/zero-padded headers have empty names after the 24-byte header.
            if name.is_empty() {
                truncated = true;
                break;
            }
            let Ok(n_dims) = r.read_u32() else {
                truncated = true;
                break;
            };
            if n_dims == 0 || n_dims as usize > MAX_TENSOR_DIMS {
                truncated = true;
                break;
            }
            let mut shape = Vec::with_capacity(n_dims as usize);
            let mut dim_ok = true;
            for _ in 0..n_dims {
                match r.read_u64() {
                    Ok(d) => shape.push(d),
                    Err(()) => {
                        dim_ok = false;
                        break;
                    }
                }
            }
            if !dim_ok {
                truncated = true;
                break;
            }
            let Ok(ggml_type) = r.read_u32() else {
                truncated = true;
                break;
            };
            let Ok(offset) = r.read_u64() else {
                truncated = true;
                break;
            };

            let (dtype, spec) = ggml_type_spec(ggml_type);
            let elems = shape_elements(&shape);
            if let Some(e) = elems {
                match total_params.checked_add(e) {
                    Some(sum) => total_params = sum,
                    None => params_overflow = true,
                }
            } else {
                params_overflow = true;
            }
            let byte_size = elems.and_then(|e| {
                spec.and_then(|(blk_elems, blk_bytes)| e.div_ceil(blk_elems).checked_mul(blk_bytes))
            });

            tensors.push(TensorInfo {
                name,
                dtype,
                shape,
                byte_size,
                offset: Some(offset),
            });
        }
    }

    tensors.sort_by(|a, b| a.name.cmp(&b.name));

    let architecture = kv.get("general.architecture").cloned();
    let quantization = kv
        .get("general.file_type")
        .and_then(|v| gguf_file_type_name(v))
        .or_else(|| dominant_dtype(&tensors));
    let parameter_count = if !tensors.is_empty() && !params_overflow {
        Some(total_params)
    } else {
        None
    };

    Some(ModelMetadata {
        format: "gguf".to_string(),
        format_version: Some(version),
        architecture,
        quantization,
        parameter_count,
        tensor_count,
        metadata_kv_count: Some(metadata_kv_count),
        kv,
        tensors,
        truncated,
    })
}

// ── SafeTensors parser ───────────────────────────────────────────────────────

/// Parse a SafeTensors header (8-byte little-endian length + JSON metadata & tensor table).
pub fn parse_safetensors<R: Read>(source: R) -> Option<ModelMetadata> {
    let mut r = BoundedReader::new(source, MAX_HEADER_BYTES + 8);
    let header_len = r.read_u64().ok()?;
    if !(2..=MAX_HEADER_BYTES as u64).contains(&header_len) {
        return None;
    }

    let mut header_bytes = vec![0u8; header_len as usize];
    r.read_exact_bytes(&mut header_bytes).ok()?;
    let root: serde_json::Value = serde_json::from_slice(&header_bytes).ok()?;
    let map = root.as_object()?;

    let mut kv = BTreeMap::new();
    let mut tensors = Vec::new();
    let mut tensor_count = 0u64;
    let mut total_params = 0u64;
    let mut params_overflow = false;
    let mut truncated = false;

    for (key, value) in map {
        if key == "__metadata__" {
            if let Some(meta_obj) = value.as_object() {
                for (mk, mv) in meta_obj {
                    if kv.len() >= MAX_KV_ENTRIES {
                        truncated = true;
                        break;
                    }
                    let rendered = match mv {
                        serde_json::Value::String(s) => {
                            if s.len() <= MAX_STORED_STRING_BYTES {
                                s.clone()
                            } else {
                                format!("{}... ({} bytes)", &s[..64], s.len())
                            }
                        }
                        other => other.to_string(),
                    };
                    kv.insert(mk.clone(), rendered);
                }
            }
            continue;
        }

        let Some(entry) = value.as_object() else {
            continue;
        };
        let Some(dtype) = entry.get("dtype").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(shape_vals) = entry.get("shape").and_then(|v| v.as_array()) else {
            continue;
        };
        let Some(offsets) = entry.get("data_offsets").and_then(|v| v.as_array()) else {
            continue;
        };
        if offsets.len() != 2 {
            continue;
        }
        let (Some(start), Some(end)) = (offsets[0].as_u64(), offsets[1].as_u64()) else {
            continue;
        };
        if end < start {
            return None;
        }
        let mut shape = Vec::with_capacity(shape_vals.len());
        for d in shape_vals {
            shape.push(d.as_u64()?);
        }

        tensor_count += 1;
        if let Some(elems) = shape_elements(&shape) {
            match total_params.checked_add(elems) {
                Some(sum) => total_params = sum,
                None => params_overflow = true,
            }
        } else {
            params_overflow = true;
        }

        if tensors.len() < MAX_TENSORS {
            tensors.push(TensorInfo {
                name: key.clone(),
                dtype: dtype.to_string(),
                shape,
                byte_size: Some(end - start),
                offset: Some(start),
            });
        } else {
            truncated = true;
        }
    }

    if tensor_count == 0 && kv.is_empty() {
        return None;
    }

    tensors.sort_by(|a, b| a.name.cmp(&b.name));

    let architecture = kv
        .get("architecture")
        .or_else(|| kv.get("model_type"))
        .cloned();
    let quantization = dominant_dtype(&tensors);
    let parameter_count = if tensor_count > 0 && !params_overflow {
        Some(total_params)
    } else {
        None
    };

    Some(ModelMetadata {
        format: "safetensors".to_string(),
        format_version: None,
        architecture,
        quantization,
        parameter_count,
        tensor_count,
        metadata_kv_count: Some(kv.len() as u64),
        kv,
        tensors,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_gguf_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    fn build_sample_gguf() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes()); // version 3
        out.extend_from_slice(&2u64.to_le_bytes()); // 2 tensors
        out.extend_from_slice(&4u64.to_le_bytes()); // 4 kv entries

        // KV 1: general.architecture = "llama" (string = 8)
        push_gguf_str(&mut out, "general.architecture");
        out.extend_from_slice(&8u32.to_le_bytes());
        push_gguf_str(&mut out, "llama");

        // KV 2: general.file_type = 15 (Q4_K_M, uint32 = 4)
        push_gguf_str(&mut out, "general.file_type");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&15u32.to_le_bytes());

        // KV 3: llama.context_length = 8192 (uint32 = 4)
        push_gguf_str(&mut out, "llama.context_length");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&8192u32.to_le_bytes());

        // KV 4: tokenizer.ggml.tokens = array of 12 strings (summarized)
        push_gguf_str(&mut out, "tokenizer.ggml.tokens");
        out.extend_from_slice(&9u32.to_le_bytes()); // array
        out.extend_from_slice(&8u32.to_le_bytes()); // string elems
        out.extend_from_slice(&12u64.to_le_bytes());
        for i in 0..12 {
            push_gguf_str(&mut out, &format!("tok_{i}"));
        }

        // Tensor 1: token_embd.weight [512, 128] F16 (type 1), offset 0
        push_gguf_str(&mut out, "token_embd.weight");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&512u64.to_le_bytes());
        out.extend_from_slice(&128u64.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());

        // Tensor 2: blk.0.attn_q.weight [256, 256] Q4_K (type 12), offset 131072
        push_gguf_str(&mut out, "blk.0.attn_q.weight");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&256u64.to_le_bytes());
        out.extend_from_slice(&256u64.to_le_bytes());
        out.extend_from_slice(&12u32.to_le_bytes());
        out.extend_from_slice(&131072u64.to_le_bytes());

        out
    }

    #[test]
    fn parses_gguf_v3_kv_and_tensors() {
        let bytes = build_sample_gguf();
        let meta = parse_gguf(bytes.as_slice()).expect("valid GGUF header should parse");
        assert_eq!(meta.format, "gguf");
        assert_eq!(meta.format_version, Some(3));
        assert_eq!(meta.architecture.as_deref(), Some("llama"));
        assert_eq!(meta.quantization.as_deref(), Some("Q4_K_M"));
        assert_eq!(meta.tensor_count, 2);
        assert_eq!(meta.metadata_kv_count, Some(4));
        assert_eq!(
            meta.kv.get("llama.context_length").map(String::as_str),
            Some("8192")
        );
        assert_eq!(
            meta.kv.get("tokenizer.ggml.tokens").map(String::as_str),
            Some("[array len=12, type=string]")
        );
        assert_eq!(meta.tensors.len(), 2);
        // Sorted by name: blk.0.attn_q.weight comes before token_embd.weight
        assert_eq!(meta.tensors[0].name, "blk.0.attn_q.weight");
        assert_eq!(meta.tensors[0].dtype, "Q4_K");
        assert_eq!(meta.tensors[0].shape, vec![256, 256]);
        assert_eq!(meta.tensors[0].byte_size, Some(256 * 144));
        assert_eq!(meta.tensors[1].name, "token_embd.weight");
        assert_eq!(meta.tensors[1].dtype, "F16");
        assert_eq!(meta.tensors[1].byte_size, Some(512 * 128 * 2));
        assert_eq!(meta.parameter_count, Some(512 * 128 + 256 * 256));
        assert!(!meta.truncated);
    }

    #[test]
    fn gguf_huge_counts_and_truncation_never_panic_or_oom() {
        let mut crafted = Vec::new();
        crafted.extend_from_slice(b"GGUF");
        crafted.extend_from_slice(&3u32.to_le_bytes());
        crafted.extend_from_slice(&u64::MAX.to_le_bytes());
        crafted.extend_from_slice(&u64::MAX.to_le_bytes());
        let meta = parse_gguf(crafted.as_slice()).expect("24-byte header still yields summary");
        assert_eq!(meta.tensor_count, u64::MAX);
        assert!(meta.truncated);
        assert!(meta.tensors.is_empty());
    }

    #[test]
    fn parses_safetensors_metadata_and_tensors() {
        let header = serde_json::json!({
            "__metadata__": {
                "format": "pt",
                "architecture": "mistral"
            },
            "embed.weight": {
                "dtype": "BF16",
                "shape": [1024, 64],
                "data_offsets": [0, 131072]
            },
            "lm_head.weight": {
                "dtype": "BF16",
                "shape": [64, 1024],
                "data_offsets": [131072, 262144]
            }
        });
        let header_bytes = serde_json::to_vec(&header).unwrap();
        let mut file = Vec::new();
        file.extend_from_slice(&(header_bytes.len() as u64).to_le_bytes());
        file.extend_from_slice(&header_bytes);
        file.extend_from_slice(&[0u8; 64]);

        let meta = parse_safetensors(file.as_slice()).expect("valid SafeTensors should parse");
        assert_eq!(meta.format, "safetensors");
        assert_eq!(meta.architecture.as_deref(), Some("mistral"));
        assert_eq!(meta.quantization.as_deref(), Some("BF16"));
        assert_eq!(meta.tensor_count, 2);
        assert_eq!(meta.parameter_count, Some(2 * 1024 * 64));
        assert_eq!(meta.kv.get("format").map(String::as_str), Some("pt"));
        assert_eq!(meta.tensors[0].name, "embed.weight");
        assert_eq!(meta.tensors[0].byte_size, Some(131072));
        assert_eq!(meta.tensors[1].name, "lm_head.weight");
        assert_eq!(meta.tensors[1].offset, Some(131072));
    }

    #[test]
    fn safetensors_rejects_oversized_or_malformed_header() {
        // Claims a 10 GiB header
        let huge = (10u64 * 1024 * 1024 * 1024).to_le_bytes();
        assert!(parse_safetensors(huge.as_slice()).is_none());

        // Bad JSON
        let bad = [8u64.to_le_bytes().as_slice(), b"not-json"].concat();
        assert!(parse_safetensors(bad.as_slice()).is_none());
    }
}
