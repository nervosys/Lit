//! Strict CAD bundle reader (`review.json` v1 + `model.glb`).
//!
//! Validates every field, identifier, numeric bound, duplicate JSON key,
//! non-symlink regular file requirement, exact STEP/native `exchanges`
//! reconciliation gate (`reconciled == true && 0 <= worst_bbox_mm <= 0.05`),
//! and GLB mesh reconciliation (`<= 0.33 mm`).

use crate::cad::glb::{parse_and_reconcile_glb, SolidMesh};
use crate::core::diff::collect_tree_files;
use crate::core::{Object, Tree};
use crate::errors::LitError;
use crate::storage::ObjectStore;
use serde::de::{Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::path::Path;

/// Supported `review.json` schema version.
pub const BUNDLE_VERSION: u64 = 1;

/// Maximum allowable STEP/native kernel exchange bounding-box discrepancy (mm).
pub const MAX_EXCHANGE_BBOX_ERROR_MM: f64 = 0.05;

/// Validate a component / parameter identifier (`[a-z0-9][a-z0-9-]{0,63}`).
pub fn validate_id(value: &str, label: &str) -> Result<String, LitError> {
    let bytes = value.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(value.to_string())
    } else {
        Err(LitError::invalid_input(format!(
            "invalid {} {:?}",
            label, value
        )))
    }
}

/// Validate a solid/feature/fingerprint identifier (`[A-Za-z0-9][A-Za-z0-9._-]{0,79}`).
pub fn validate_code(value: &str, label: &str) -> Result<String, LitError> {
    let bytes = value.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 80
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
    if ok {
        Ok(value.to_string())
    } else {
        Err(LitError::invalid_input(format!(
            "invalid {} {:?}",
            label, value
        )))
    }
}

/// Validate a comment title (`[A-Za-z0-9][A-Za-z0-9 ._-]{0,48}`).
pub fn validate_title(value: &str) -> Result<String, LitError> {
    let bytes = value.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 49
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|&b| {
            b.is_ascii_alphanumeric() || b == b' ' || b == b'.' || b == b'_' || b == b'-'
        });
    if ok {
        Ok(value.to_string())
    } else {
        Err(LitError::invalid_input(format!(
            "invalid title {:?}",
            value
        )))
    }
}

/// Validate a shared parameter expression (`[-a-zA-Z0-9 .*/+()^_]{1,80}`).
pub fn validate_expression(value: &str, label: &str) -> Result<String, LitError> {
    let bytes = value.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 80
        && bytes.iter().all(|&b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'-' | b' ' | b'.' | b'*' | b'/' | b'+' | b'(' | b')' | b'^' | b'_'
                )
        });
    if ok {
        Ok(value.to_string())
    } else {
        Err(LitError::invalid_input(format!(
            "invalid {} {:?}",
            label, value
        )))
    }
}

/// Validate a finite scalar within `(-1e9, 1e9)`.
pub fn validate_scalar(val: &Value, label: &str) -> Result<f64, LitError> {
    // Reject booleans explicitly; serde_json already distinguishes bool from number.
    let n = val
        .as_f64()
        .ok_or_else(|| LitError::invalid_input(format!("invalid {}", label)))?;
    if n.is_finite() && n.abs() < 1e9 {
        Ok(n)
    } else {
        Err(LitError::invalid_input(format!("invalid {}", label)))
    }
}

/// Strict JSON parser that rejects duplicate object keys at every nesting level
/// (matching `cad-ci`'s `object_pairs_hook` check) as well as non-finite numbers.
pub fn parse_strict_json(text: &str) -> Result<Value, LitError> {
    struct StrictValue(Value);

    impl<'de> Deserialize<'de> for StrictValue {
        fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
        where
            D: Deserializer<'de>,
        {
            struct StrictVisitor;

            impl<'de> Visitor<'de> for StrictVisitor {
                type Value = StrictValue;

                fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                    f.write_str("any valid JSON value without duplicate object keys")
                }

                fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                    Ok(StrictValue(Value::Bool(v)))
                }

                fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                    Ok(StrictValue(Value::from(v)))
                }

                fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                    Ok(StrictValue(Value::from(v)))
                }

                fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
                where
                    E: serde::de::Error,
                {
                    serde_json::Number::from_f64(v)
                        .map(|n| StrictValue(Value::Number(n)))
                        .ok_or_else(|| E::custom("nonfinite number"))
                }

                fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                    Ok(StrictValue(Value::String(v.to_string())))
                }

                fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                    Ok(StrictValue(Value::String(v)))
                }

                fn visit_none<E>(self) -> Result<Self::Value, E> {
                    Ok(StrictValue(Value::Null))
                }

                fn visit_unit<E>(self) -> Result<Self::Value, E> {
                    Ok(StrictValue(Value::Null))
                }

                fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
                where
                    A: SeqAccess<'de>,
                {
                    let mut out = Vec::new();
                    while let Some(elem) = seq.next_element::<StrictValue>()? {
                        out.push(elem.0);
                    }
                    Ok(StrictValue(Value::Array(out)))
                }

                fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
                where
                    A: MapAccess<'de>,
                {
                    let mut out = Map::new();
                    while let Some((k, v)) = map.next_entry::<String, StrictValue>()? {
                        if out.contains_key(&k) {
                            return Err(serde::de::Error::custom(format!(
                                "duplicate JSON field {:?}",
                                k
                            )));
                        }
                        out.insert(k, v.0);
                    }
                    Ok(StrictValue(Value::Object(out)))
                }
            }

            deserializer.deserialize_any(StrictVisitor)
        }
    }

    let mut de = serde_json::Deserializer::from_str(text);
    let parsed = StrictValue::deserialize(&mut de)
        .map_err(|e| LitError::invalid_input(format!("Invalid JSON: {}", e)))?;
    de.end()
        .map_err(|e| LitError::invalid_input(format!("Trailing JSON data: {}", e)))?;
    Ok(parsed.0)
}

/// Axis-aligned bounding box in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// Reported solid geometry summary in `review.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SolidReport {
    pub bounds: BoundingBox,
    pub holes: Vec<Value>,
}

/// Kernel reopen exchange agreement record (`exchanges` in `review.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExchangeAgreement {
    pub reconciled: bool,
    pub worst_bbox_mm: f64,
}

/// Axis-aligned cylinder wall spec `[axis (0=X,1=Y,2=Z), cx, cy, radius]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CylinderWallSpec {
    pub axis: usize,
    pub cx: f64,
    pub cy: f64,
    pub radius: f64,
}

/// A validated CAD assembly bundle (`review.json` v1 + reconciled `model.glb`).
#[derive(Debug, Clone)]
pub struct CadBundle {
    pub version: u64,
    pub solids: BTreeMap<String, SolidReport>,
    pub owners: BTreeMap<String, String>,
    pub overlaps: BTreeMap<(String, String), f64>,
    pub gaps: BTreeMap<(String, String), f64>,
    pub components: BTreeMap<String, String>,
    pub parameters: BTreeMap<String, String>,
    pub fingerprints: BTreeMap<String, String>,
    /// `(feature_name, solid_name, field_key) -> literal mm value`
    pub inputs: BTreeMap<(String, String, String), f64>,
    pub walls: BTreeMap<String, CylinderWallSpec>,
    pub exchanges: Option<ExchangeAgreement>,
    /// Reconciled triangle meshes keyed by solid name.
    pub meshes: BTreeMap<String, SolidMesh>,
}

fn require_exact_keys(
    obj: &Map<String, Value>,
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

fn parse_vec3(val: &Value, label: &str) -> Result<[f64; 3], LitError> {
    let arr = val
        .as_array()
        .ok_or_else(|| LitError::invalid_input(format!("{} must be a list", label)))?;
    if arr.len() != 3 {
        return Err(LitError::invalid_input("three coordinates required"));
    }
    Ok([
        validate_scalar(&arr[0], "coordinate")?,
        validate_scalar(&arr[1], "coordinate")?,
        validate_scalar(&arr[2], "coordinate")?,
    ])
}

fn read_regular_file(path: &Path) -> Result<Vec<u8>, LitError> {
    let meta = fs::symlink_metadata(path).map_err(|e| {
        LitError::invalid_input(format!("expected a regular file {}: {}", path.display(), e))
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(LitError::invalid_input(format!(
            "expected a regular file {}",
            path.display()
        )));
    }
    fs::read(path).map_err(|e| LitError::io(format!("Failed to read {}: {}", path.display(), e)))
}

impl CadBundle {
    /// Load and strictly validate a CAD bundle directory containing `review.json`
    /// and `model.glb`.
    pub fn load_dir(dir: &Path) -> Result<Self, LitError> {
        let review_bytes = read_regular_file(&dir.join("review.json"))?;
        let review_text = String::from_utf8(review_bytes).map_err(|e| {
            LitError::invalid_input(format!("review.json is not valid UTF-8: {}", e))
        })?;
        let glb_bytes = read_regular_file(&dir.join("model.glb"))?;
        Self::from_bytes(&review_text, &glb_bytes)
    }

    /// Load and strictly validate a CAD bundle directly from a committed IronVCS
    /// tree object at `bundle_rel_path` (e.g., `"cad/wheel"` or `""` for root).
    pub fn load_from_tree(
        store: &ObjectStore,
        tree: &Tree,
        bundle_rel_path: &str,
    ) -> Result<Self, LitError> {
        let files: BTreeMap<String, _> = collect_tree_files(tree, store, "")
            .map_err(LitError::Repository)?
            .into_iter()
            .collect();

        let prefix = bundle_rel_path.trim().trim_matches('/').replace('\\', "/");
        let review_key = if prefix.is_empty() {
            "review.json".to_string()
        } else {
            format!("{}/review.json", prefix)
        };
        let glb_key = if prefix.is_empty() {
            "model.glb".to_string()
        } else {
            format!("{}/model.glb", prefix)
        };

        let review_hash = files.get(&review_key).ok_or_else(|| {
            LitError::invalid_input(format!("Bundle missing '{}' in commit tree", review_key))
        })?;
        let glb_hash = files.get(&glb_key).ok_or_else(|| {
            LitError::invalid_input(format!("Bundle missing '{}' in commit tree", glb_key))
        })?;

        let review_bytes = match store.read(review_hash)? {
            Object::Blob(b) => b.content,
            _ => {
                return Err(LitError::Repository(format!(
                    "Expected blob object for '{}'",
                    review_key
                )))
            }
        };
        let glb_bytes = match store.read(glb_hash)? {
            Object::Blob(b) => b.content,
            _ => {
                return Err(LitError::Repository(format!(
                    "Expected blob object for '{}'",
                    glb_key
                )))
            }
        };

        let review_text = String::from_utf8(review_bytes).map_err(|e| {
            LitError::invalid_input(format!("{} is not valid UTF-8: {}", review_key, e))
        })?;
        Self::from_bytes(&review_text, &glb_bytes)
    }

    /// Parse and strictly validate `review.json` text and `model.glb` bytes.
    pub fn from_bytes(review_json: &str, glb_bytes: &[u8]) -> Result<Self, LitError> {
        let root_val = parse_strict_json(review_json)?;
        let report = root_val
            .as_object()
            .ok_or_else(|| LitError::invalid_input("review must be an object"))?;

        require_exact_keys(
            report,
            &["version", "solids", "owners"],
            &[
                "overlaps",
                "gaps",
                "components",
                "parameters",
                "fingerprints",
                "inputs",
                "walls",
                "exchanges",
            ],
            "review",
        )?;

        let version = report["version"]
            .as_u64()
            .ok_or_else(|| LitError::invalid_input("unsupported bundle"))?;
        if version != BUNDLE_VERSION {
            return Err(LitError::invalid_input("unsupported bundle"));
        }

        // Solids
        let solids_obj = report["solids"]
            .as_object()
            .ok_or_else(|| LitError::invalid_input("solids must be an object"))?;
        let mut solids = BTreeMap::new();
        for (name, body_val) in solids_obj {
            validate_code(name, "solid")?;
            let body = body_val
                .as_object()
                .ok_or_else(|| LitError::invalid_input(format!("{} must be an object", name)))?;
            require_exact_keys(body, &["bounds", "holes"], &[], name)?;
            let bounds_obj = body["bounds"].as_object().ok_or_else(|| {
                LitError::invalid_input(format!("{} bounds must be an object", name))
            })?;
            require_exact_keys(bounds_obj, &["min", "max"], &[], name)?;
            let min = parse_vec3(&bounds_obj["min"], "min")?;
            let max = parse_vec3(&bounds_obj["max"], "max")?;
            let holes = body["holes"]
                .as_array()
                .ok_or_else(|| LitError::invalid_input("holes must be a list"))?
                .clone();
            solids.insert(
                name.clone(),
                SolidReport {
                    bounds: BoundingBox { min, max },
                    holes,
                },
            );
        }

        // Owners
        let owners_obj = report["owners"]
            .as_object()
            .ok_or_else(|| LitError::invalid_input("owners must be an object"))?;
        let mut owners = BTreeMap::new();
        for (solid_name, owner_val) in owners_obj {
            validate_code(solid_name, "solid")?;
            let owner_str = owner_val
                .as_str()
                .ok_or_else(|| LitError::invalid_input("owner must be a string"))?;
            validate_id(owner_str, "component")?;
            owners.insert(solid_name.clone(), owner_str.to_string());
        }
        let owner_keys: HashSet<&String> = owners.keys().collect();
        let solid_keys: HashSet<&String> = solids.keys().collect();
        if owner_keys != solid_keys {
            return Err(LitError::invalid_input("owners do not match solids"));
        }

        // Pair helper for overlaps / gaps
        let parse_pairs =
            |field: &str, label: &str| -> Result<BTreeMap<(String, String), f64>, LitError> {
                let mut out = BTreeMap::new();
                let Some(val) = report.get(field) else {
                    return Ok(out);
                };
                let rows = val
                    .as_array()
                    .ok_or_else(|| LitError::invalid_input(format!("{} must be a list", label)))?;
                for row_val in rows {
                    let row = row_val.as_array().ok_or_else(|| {
                        LitError::invalid_input(format!("{} entry must be a list", label))
                    })?;
                    if row.len() < 3 {
                        return Err(LitError::invalid_input(format!("short {}", label)));
                    }
                    let a = validate_code(
                        row[0]
                            .as_str()
                            .ok_or_else(|| LitError::invalid_input(format!("bad {}", label)))?,
                        "solid",
                    )?;
                    let b = validate_code(
                        row[1]
                            .as_str()
                            .ok_or_else(|| LitError::invalid_input(format!("bad {}", label)))?,
                        "solid",
                    )?;
                    if a == b || !solids.contains_key(&a) || !solids.contains_key(&b) {
                        return Err(LitError::invalid_input(format!("bad {}", label)));
                    }
                    let key = if a <= b { (a, b) } else { (b, a) };
                    if out.contains_key(&key) {
                        return Err(LitError::invalid_input(format!("bad {}", label)));
                    }
                    let amount = validate_scalar(&row[2], label)?;
                    out.insert(key, amount);
                }
                Ok(out)
            };

        let overlaps = parse_pairs("overlaps", "overlap")?;
        let gaps = parse_pairs("gaps", "gap")?;

        // Optional components
        let mut components = BTreeMap::new();
        if let Some(val) = report.get("components") {
            let map = val
                .as_object()
                .ok_or_else(|| LitError::invalid_input("components must be an object"))?;
            for (k, v) in map {
                validate_id(k, "component")?;
                let fp = v.as_str().ok_or_else(|| {
                    LitError::invalid_input("component fingerprint must be a string")
                })?;
                validate_code(fp, "fingerprint")?;
                components.insert(k.clone(), fp.to_string());
            }
        }

        // Optional parameters
        let mut parameters = BTreeMap::new();
        if let Some(val) = report.get("parameters") {
            let map = val
                .as_object()
                .ok_or_else(|| LitError::invalid_input("parameters must be an object"))?;
            for (k, v) in map {
                validate_id(k, "parameter")?;
                let expr = v
                    .as_str()
                    .ok_or_else(|| LitError::invalid_input("parameter value must be a string"))?;
                validate_expression(expr, "expression")?;
                parameters.insert(k.clone(), expr.to_string());
            }
        }

        // Optional fingerprints
        let mut fingerprints = BTreeMap::new();
        if let Some(val) = report.get("fingerprints") {
            let map = val
                .as_object()
                .ok_or_else(|| LitError::invalid_input("fingerprints must be an object"))?;
            for (k, v) in map {
                validate_code(k, "fingerprint")?;
                let d = v.as_str().ok_or_else(|| {
                    LitError::invalid_input("fingerprint digest must be a string")
                })?;
                validate_code(d, "digest")?;
                fingerprints.insert(k.clone(), d.to_string());
            }
        }

        // Optional literal feature inputs: [feature, solid, field, value]
        let mut inputs = BTreeMap::new();
        if let Some(val) = report.get("inputs") {
            let rows = val
                .as_array()
                .ok_or_else(|| LitError::invalid_input("inputs must be a list"))?;
            for row_val in rows {
                let row = row_val
                    .as_array()
                    .ok_or_else(|| LitError::invalid_input("input entry must be a list"))?;
                if row.len() != 4 {
                    return Err(LitError::invalid_input("short input"));
                }
                let feature = validate_code(
                    row[0]
                        .as_str()
                        .ok_or_else(|| LitError::invalid_input("invalid feature"))?,
                    "feature",
                )?;
                let owner = validate_code(
                    row[1]
                        .as_str()
                        .ok_or_else(|| LitError::invalid_input("invalid solid"))?,
                    "solid",
                )?;
                let field = validate_code(
                    row[2]
                        .as_str()
                        .ok_or_else(|| LitError::invalid_input("invalid field"))?,
                    "field",
                )?;
                let amount = validate_scalar(&row[3], "input")?;
                inputs.insert((feature, owner, field), amount);
            }
        }

        // Optional cylinder walls: solid -> [axis, cx, cy, radius]
        let mut walls = BTreeMap::new();
        if let Some(val) = report.get("walls") {
            let map = val
                .as_object()
                .ok_or_else(|| LitError::invalid_input("walls must be an object"))?;
            for (name, spec_val) in map {
                validate_code(name, "solid")?;
                if !solids.contains_key(name) {
                    return Err(LitError::invalid_input("bad wall"));
                }
                let arr = spec_val
                    .as_array()
                    .ok_or_else(|| LitError::invalid_input("bad wall"))?;
                if arr.len() != 4 {
                    return Err(LitError::invalid_input("bad wall"));
                }
                let axis_f = validate_scalar(&arr[0], "wall")?;
                let axis = match axis_f as i64 {
                    0 if axis_f == 0.0 => 0usize,
                    1 if axis_f == 1.0 => 1usize,
                    2 if axis_f == 2.0 => 2usize,
                    _ => return Err(LitError::invalid_input("bad wall")),
                };
                let cx = validate_scalar(&arr[1], "wall")?;
                let cy = validate_scalar(&arr[2], "wall")?;
                let radius = validate_scalar(&arr[3], "wall")?;
                if radius <= 0.0 {
                    return Err(LitError::invalid_input("bad wall"));
                }
                walls.insert(
                    name.clone(),
                    CylinderWallSpec {
                        axis,
                        cx,
                        cy,
                        radius,
                    },
                );
            }
        }

        // Optional exact exchange agreement gate (STEP / native kernel reopen)
        let exchanges = if let Some(val) = report.get("exchanges") {
            let obj = val
                .as_object()
                .ok_or_else(|| LitError::invalid_input("exchanges must be an object"))?;
            require_exact_keys(obj, &["reconciled", "worst_bbox_mm"], &[], "exchanges")?;
            let reconciled = obj["reconciled"].as_bool().unwrap_or(false);
            if !reconciled {
                return Err(LitError::invalid_input(
                    "native and STEP exchange were not reconciled",
                ));
            }
            let worst_bbox_mm = validate_scalar(&obj["worst_bbox_mm"], "bounds error")?;
            if !(0.0..=MAX_EXCHANGE_BBOX_ERROR_MM).contains(&worst_bbox_mm) {
                return Err(LitError::invalid_input("exchange bounds disagree"));
            }
            Some(ExchangeAgreement {
                reconciled,
                worst_bbox_mm,
            })
        } else {
            None
        };

        // Reconcile GLB with review.json on every load
        let meshes = parse_and_reconcile_glb(glb_bytes, &solids)?;

        Ok(CadBundle {
            version,
            solids,
            owners,
            overlaps,
            gaps,
            components,
            parameters,
            fingerprints,
            inputs,
            walls,
            exchanges,
            meshes,
        })
    }
}
