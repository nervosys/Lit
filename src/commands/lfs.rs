use crate::core::{find_repo_root, ObjectHash};
use crate::response::{LfsMigrateResponse, LfsTrackResponse};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// LFS pointer file content format
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LfsPointer {
    /// LFS spec version
    pub version: String,
    /// Content hash of the original content
    pub oid: String,
    /// Original file size in bytes
    pub size: u64,
}

impl LfsPointer {
    /// Create a new LFS pointer from content
    pub fn from_content(content: &[u8]) -> Self {
        let hash = ObjectHash::from_bytes(content);
        LfsPointer {
            version: "https://lit-lfs.spec/v1".to_string(),
            oid: hash.as_str().to_string(),
            size: content.len() as u64,
        }
    }

    /// Serialize to pointer file text
    pub fn to_pointer_text(&self) -> String {
        format!(
            "version {}\noid {}:{}\nsize {}\n",
            self.version,
            if self.oid.len() == ObjectHash::LEGACY_HEX_LEN {
                "sha3-blake3"
            } else {
                "sha512"
            },
            self.oid,
            self.size
        )
    }

    /// Parse from pointer file text
    pub fn from_pointer_text(text: &str) -> Option<Self> {
        let mut version = None;
        let mut oid = None;
        let mut size = None;

        for line in text.lines() {
            if let Some(v) = line.strip_prefix("version ") {
                version = Some(v.to_string());
            } else if let Some(field) = line.strip_prefix("oid ") {
                let (algorithm, o) = field.split_once(':')?;
                if !ObjectHash::is_valid_hex(o)
                    || !matches!(
                        (algorithm, o.len()),
                        ("sha512", ObjectHash::HEX_LEN)
                            | ("sha3-blake3", ObjectHash::LEGACY_HEX_LEN)
                    )
                {
                    return None;
                }
                oid = Some(o.to_string());
            } else if let Some(s) = line.strip_prefix("size ") {
                size = s.parse::<u64>().ok();
            }
        }

        Some(LfsPointer {
            version: version?,
            oid: oid?,
            size: size?,
        })
    }

    /// Check if a byte slice looks like an LFS pointer
    pub fn is_pointer(data: &[u8]) -> bool {
        if let Ok(text) = std::str::from_utf8(data) {
            text.starts_with("version ") && Self::from_pointer_text(text).is_some()
        } else {
            false
        }
    }
}

/// Get LFS tracking patterns from the attributes file.
///
/// An absent attributes file has no patterns; one that is present and
/// unreadable is an error.
///
/// Both used to yield an empty list, and the caller presents the result as the
/// full tracked set -- so an unreadable file reported "no patterns tracked"
/// about a file full of them.
///
/// Reads `.ironvcsattributes`, falling back to `.litattributes` where that is
/// what the repository already has.
fn load_track_patterns(repo_root: &Path) -> Result<Vec<String>, crate::errors::LitError> {
    let attrs_path =
        match crate::core::layout::first_existing(repo_root, &crate::core::layout::ATTRIBUTE_FILES)
        {
            Some(path) => path,
            None => return Ok(Vec::new()),
        };
    let content = fs::read_to_string(&attrs_path).map_err(|e| {
        crate::errors::LitError::general(format!(
            "{} exists but could not be read ({}), so which patterns are tracked by LFS \
             is unknown. It is not an empty file. A common cause on Windows is UTF-16 \
             content, written by PowerShell redirection; this file must be UTF-8.",
            attrs_path.display(),
            e
        ))
    })?;
    Ok(content
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.contains("filter=lfs") {
                // Format: "pattern filter=lfs diff=lfs merge=lfs -text"
                line.split_whitespace().next().map(|s| s.to_string())
            } else {
                None
            }
        })
        .collect())
}

/// Save LFS tracking patterns to the attributes file.
///
/// Writes back to whichever name the repository already has, and creates
/// `.ironvcsattributes` only when neither is present. Preferring the new name
/// unconditionally would be wrong: this function rewrites the file whole, so
/// writing `.ironvcsattributes` next to an existing `.litattributes` would
/// leave the repository with two attributes files, the new one holding the
/// patterns and the old one still listing the patterns it used to have --
/// and `load_track_patterns` reads only the first of the two. The user's
/// original file would stop taking effect without being changed or removed.
fn save_track_patterns(
    repo_root: &Path,
    patterns: &[String],
) -> Result<(), crate::errors::LitError> {
    let attrs_path =
        crate::core::layout::first_existing(repo_root, &crate::core::layout::ATTRIBUTE_FILES)
            .unwrap_or_else(|| repo_root.join(crate::core::layout::ATTRIBUTE_FILES[0]));

    // Read existing non-LFS lines.
    //
    // This file is user-authored and this function rewrites it whole, so
    // `unwrap_or_default()` here did not merely lose the LFS patterns: every
    // non-LFS line the user had written was replaced by nothing, and `lfs track`
    // reported success.
    let existing = if attrs_path.exists() {
        fs::read_to_string(&attrs_path).map_err(|e| {
            crate::errors::LitError::general(format!(
                "{} exists but could not be read ({}), and this command rewrites that \
                 file in place -- continuing would discard every line already in it. \
                 Nothing has been written. A common cause on Windows is UTF-16 \
                 content, written by PowerShell redirection; this file must be UTF-8.",
                attrs_path.display(),
                e
            ))
        })?
    } else {
        String::new()
    };

    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| !l.contains("filter=lfs"))
        .map(|s| s.to_string())
        .collect();

    // Add LFS patterns
    for pat in patterns {
        lines.push(format!("{} filter=lfs diff=lfs merge=lfs -text", pat));
    }

    fs::write(&attrs_path, lines.join("\n") + "\n")
        .map_err(|e| format!("Failed to write {}: {}", attrs_path.display(), e).into())
}

/// Check if a file matches any LFS pattern
fn matches_lfs_pattern(file_path: &str, patterns: &[String]) -> bool {
    for pattern in patterns {
        if pattern.starts_with("*.") {
            let ext = &pattern[1..]; // ".ext"
            if file_path.ends_with(ext) {
                return true;
            }
        } else if file_path == pattern {
            return true;
        }
    }
    false
}

/// Store a large file in LFS storage
fn store_lfs_object(
    repo_root: &Path,
    content: &[u8],
) -> Result<LfsPointer, crate::errors::LitError> {
    let pointer = LfsPointer::from_content(content);

    // Store in <metadata dir>/lfs/objects/{oid[..4]}/{oid[4..]}
    let lfs_dir = crate::core::layout::metadata_dir(repo_root)
        .join("lfs")
        .join("objects")
        .join(&pointer.oid[..4.min(pointer.oid.len())]);
    fs::create_dir_all(&lfs_dir).map_err(|e| format!("Failed to create LFS dir: {}", e))?;

    let oid_rest = if pointer.oid.len() > 4 {
        &pointer.oid[4..]
    } else {
        "data"
    };
    let obj_path = lfs_dir.join(oid_rest);

    // Write raw (uncompressed) for direct streaming access
    fs::write(&obj_path, content).map_err(|e| format!("Failed to write LFS object: {}", e))?;

    Ok(pointer)
}

/// Retrieve a large file from LFS storage
pub fn read_lfs_object(
    repo_root: &Path,
    pointer: &LfsPointer,
) -> Result<Vec<u8>, crate::errors::LitError> {
    let oid_prefix = &pointer.oid[..4.min(pointer.oid.len())];
    let oid_rest = if pointer.oid.len() > 4 {
        &pointer.oid[4..]
    } else {
        "data"
    };
    let obj_path = crate::core::layout::metadata_dir(repo_root)
        .join("lfs")
        .join("objects")
        .join(oid_prefix)
        .join(oid_rest);

    fs::read(&obj_path).map_err(|e| format!("Failed to read LFS object: {}", e).into())
}

/// Execute `lfs track` — add tracking patterns for large files
pub fn execute_track(patterns: Vec<String>) -> Result<LfsTrackResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;

    let mut current = load_track_patterns(&repo_root)?;
    let mut added = Vec::new();

    for pat in &patterns {
        if !current.contains(pat) {
            current.push(pat.clone());
            added.push(pat.clone());
        }
    }

    save_track_patterns(&repo_root, &current)?;

    Ok(LfsTrackResponse {
        patterns: current,
        message: if added.is_empty() {
            "No new patterns added".to_string()
        } else {
            format!("Tracking {} new pattern(s)", added.len())
        },
    })
}

/// Resolve the effective LFS migration byte threshold for a single file.
///
/// Precedence:
/// 1. Explicit `--threshold` passed by the caller overrides every default.
/// 2. The detected `ContentType::lfs_threshold` (builtin or repo-registered).
/// 3. Repository/global `performance.lfs_threshold` (default 10 MiB).
pub fn effective_lfs_threshold(
    types: &[crate::commands::content_type::ContentType],
    path: &Path,
    prefix: &[u8],
    explicit: Option<u64>,
    global_default: u64,
) -> u64 {
    if let Some(t) = explicit {
        return t;
    }
    let path_str = path.to_string_lossy();
    crate::commands::content_type::detect_with_types(types, &path_str, Some(prefix))
        .and_then(|ct| ct.lfs_threshold)
        .unwrap_or(global_default)
}

fn read_header_prefix(path: &Path, limit: u64) -> Vec<u8> {
    use std::io::Read;
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    let _ = file.take(limit).read_to_end(&mut buf);
    buf
}

/// Execute `lfs migrate` — convert existing large files to LFS pointers
pub fn execute_migrate(
    threshold: Option<u64>,
) -> Result<LfsMigrateResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    // Precedence: explicit `--threshold` > detected content type's
    // `lfs_threshold` > `performance.lfs_threshold` (default 10 MiB).
    let global_threshold = crate::config::active().performance.lfs_threshold;
    let content_types = crate::commands::content_type::load_types_for_repo(&repo_root)?;

    let patterns = load_track_patterns(&repo_root)?;
    let mut files_migrated = 0u64;
    let mut bytes_saved = 0u64;

    // Walk the working tree
    for entry in walkdir::WalkDir::new(&repo_root)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !crate::core::layout::is_metadata_dir_name(&name) && name != ".git" && name != "target"
        })
    {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };

        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();
        let rel_path = path
            .strip_prefix(&repo_root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");

        // Check size threshold or pattern match
        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(_) => continue,
        };

        let prefix = read_header_prefix(path, 24);
        let file_threshold =
            effective_lfs_threshold(&content_types, path, &prefix, threshold, global_threshold);

        let should_migrate =
            meta.len() >= file_threshold || matches_lfs_pattern(&rel_path, &patterns);

        if !should_migrate {
            continue;
        }

        // Model files already have native chunking. A pointer would hide
        // their contents from the normal object graph and transport.
        if crate::commands::content_type::is_model(path, &prefix) {
            continue;
        }
        // Read file content
        let content = match fs::read(path) {
            Ok(c) => c,
            Err(_) => continue,
        };

        // Skip if already an LFS pointer
        if LfsPointer::is_pointer(&content) {
            continue;
        }

        let original_size = content.len() as u64;

        // Store in LFS
        let pointer = store_lfs_object(&repo_root, &content)?;

        // Replace file with pointer
        let pointer_text = pointer.to_pointer_text();
        fs::write(path, &pointer_text)
            .map_err(|e| format!("Failed to write pointer for {}: {}", rel_path, e))?;

        bytes_saved += original_size.saturating_sub(pointer_text.len() as u64);
        files_migrated += 1;
    }

    Ok(LfsMigrateResponse {
        files_migrated,
        bytes_saved,
        message: format!(
            "Migrated {} file(s) to LFS, saved {} bytes",
            files_migrated, bytes_saved
        ),
    })
}

#[cfg(test)]
mod pointer_tests {
    use super::*;

    #[test]
    fn pointer_algorithm_must_match_the_full_digest() {
        let mut pointer = LfsPointer::from_content(b"example");
        let new = pointer.to_pointer_text();
        assert!(new.contains("oid sha512:"));
        assert!(LfsPointer::is_pointer(new.as_bytes()));
        assert!(!LfsPointer::is_pointer(
            new.replace("sha512:", "sha3-blake3:").as_bytes()
        ));
        pointer.oid = "a".repeat(192);
        let old = pointer.to_pointer_text();
        assert!(old.contains("oid sha3-blake3:"));
        assert_eq!(
            LfsPointer::from_pointer_text(&old).unwrap().oid,
            pointer.oid
        );
    }
}
