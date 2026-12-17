//! Model weights are stored as content-defined chunks (FastCDC) plus optional
//! structured header metadata (GGUF / SafeTensors). Only the ordered manifest
//! and a single chunk window (<= 512 KiB) need to fit in memory. Chunks follow
//! the repository's normal encryption policy.
//!
//! Legacy v4.1.x manifests without a `chunking` field remain fully readable and
//! verifiable with their original fixed 512 KiB chunk validation rules.

use crate::core::{Blob, Object, ObjectHash};
use crate::storage::model_meta::{inspect_model_file, ModelMetadata};
use crate::storage::ObjectStore;
use ic_core::traits::Digest;
use ic_hash::Sha512;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use tempfile::NamedTempFile;

/// Maximum chunk size (512 KiB). Fits the 1 MiB HTTP request limit after
/// compression and base64.
pub const CHUNK_SIZE: usize = 512 * 1024;
/// Minimum FastCDC chunk size (64 KiB).
pub const MIN_CHUNK_SIZE: usize = 64 * 1024;
/// Target average FastCDC chunk size (256 KiB).
pub const AVG_CHUNK_SIZE: usize = 256 * 1024;
/// Alias for `CHUNK_SIZE` when referring to FastCDC bounds.
pub const MAX_CHUNK_SIZE: usize = CHUNK_SIZE;

// Normalized FastCDC masks for AVG_CHUNK_SIZE = 256 KiB (2^18):
// - MASK_S (19 set bits -> 1 in 512 KiB) suppresses small chunks below 256 KiB.
// - MASK_L (17 set bits -> 1 in 128 KiB) concentrates cuts between 256..512 KiB.
const MASK_S: u64 = 0x007D_9030_3530_7000;
const MASK_L: u64 = 0x001D_9030_3530_7000;
const _: () = assert!(MASK_S.count_ones() == 19);
const _: () = assert!(MASK_L.count_ones() == 17);

/// Chunking strategy recorded in a model manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChunkingMode {
    Fixed,
    FastCdc,
}

fn gear_table() -> &'static [u64; 256] {
    static TABLE: OnceLock<[u64; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u64; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let mut hasher = Sha512::new();
            hasher.update(b"ironvcs-fastcdc-gear-v1");
            hasher.update(&[i as u8]);
            let digest = hasher
                .finalize()
                .expect("cannot compute FastCDC gear table");
            let mut val = u64::from_le_bytes(digest[..8].try_into().unwrap());
            if val == 0 {
                val = 0x9E37_79B9_7F4A_7C15;
            }
            *slot = val;
        }
        table
    })
}

/// Find the next normalized FastCDC chunk boundary inside `data` (`1..=data.len()`).
fn find_cdc_boundary(data: &[u8]) -> usize {
    let n = data.len();
    if n <= MIN_CHUNK_SIZE {
        return n;
    }

    let table = gear_table();
    let mut fp: u64 = 0;

    // Warm the 64-byte Gear rolling window immediately preceding MIN_CHUNK_SIZE
    // so cut decisions depend solely on local content.
    let warmup_start = MIN_CHUNK_SIZE.saturating_sub(64);
    for &b in &data[warmup_start..MIN_CHUNK_SIZE] {
        fp = (fp << 1).wrapping_add(table[b as usize]);
    }

    let normal = AVG_CHUNK_SIZE.min(n);
    for (i, &b) in data.iter().enumerate().take(normal).skip(MIN_CHUNK_SIZE) {
        fp = (fp << 1).wrapping_add(table[b as usize]);
        if (fp & MASK_S) == 0 {
            return i + 1;
        }
    }

    for (i, &b) in data.iter().enumerate().take(n).skip(normal) {
        fp = (fp << 1).wrapping_add(table[b as usize]);
        if (fp & MASK_L) == 0 {
            return i + 1;
        }
    }

    n
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Model {
    pub size: u64,
    pub sha512: String,
    pub chunks: Vec<ObjectHash>,
    /// Chunking strategy. Absent (`None`) in legacy v4.1.x manifests that used
    /// fixed 512 KiB chunks; omitted on serialization when `None` to preserve
    /// exact object hashes for legacy manifests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunking: Option<ChunkingMode>,
    /// Optional structured format metadata (GGUF / SafeTensors header and
    /// tensor directory) for semantic diffs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<ModelMetadata>,
}

impl Model {
    /// Effective chunking mode (`Fixed` for legacy manifests with `chunking: None`).
    pub fn effective_chunking(&self) -> ChunkingMode {
        self.chunking.unwrap_or(ChunkingMode::Fixed)
    }

    pub fn validate(&self) -> Result<(), String> {
        let valid_sha512 = |s: &str| s.len() == 128 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let valid_chunk_id = |s: &str| ObjectHash::is_valid_hex(s);
        if !valid_sha512(&self.sha512) || self.chunks.iter().any(|h| !valid_chunk_id(h.as_str())) {
            return Err("Invalid model manifest".into());
        }

        match self.effective_chunking() {
            ChunkingMode::Fixed => {
                if self.size.div_ceil(CHUNK_SIZE as u64) != self.chunks.len() as u64 {
                    return Err("Invalid model manifest".into());
                }
            }
            ChunkingMode::FastCdc => {
                if self.size == 0 {
                    if !self.chunks.is_empty() {
                        return Err("Invalid model manifest".into());
                    }
                } else {
                    let min_chunks = self.size.div_ceil(MAX_CHUNK_SIZE as u64);
                    let count = self.chunks.len() as u64;
                    if count < min_chunks || count > self.size {
                        return Err("Invalid model manifest".into());
                    }
                }
            }
        }
        Ok(())
    }

    fn scan(mut source: impl Read, store: Option<&ObjectStore>) -> Result<Self, String> {
        let mut chunks = Vec::new();
        let mut size = 0u64;
        let mut digest = Sha512::new();
        let mut buf = Vec::with_capacity(MAX_CHUNK_SIZE);
        let mut eof = false;

        loop {
            while !eof && buf.len() < MAX_CHUNK_SIZE {
                let start = buf.len();
                buf.resize(MAX_CHUNK_SIZE, 0);
                let n = source.read(&mut buf[start..]).map_err(|e| e.to_string())?;
                buf.truncate(start + n);
                if n == 0 {
                    eof = true;
                }
            }
            if buf.is_empty() {
                break;
            }

            let cut = find_cdc_boundary(&buf);
            let piece = buf[..cut].to_vec();
            let remaining = buf.len() - cut;
            buf.copy_within(cut.., 0);
            buf.truncate(remaining);

            size += piece.len() as u64;
            digest.update(&piece);
            let chunk = Object::Chunk(piece);
            let hash = chunk.hash();
            if let Some(store) = store {
                if !store.exists(&hash) {
                    store.write(&chunk)?;
                } else if store.read(&hash)?.hash() != hash {
                    return Err(format!("Corrupt model chunk {}", hash.short()));
                }
            }
            chunks.push(hash);
        }

        Ok(Self {
            size,
            chunks,
            sha512: hex::encode(digest.finalize().map_err(|e| e.to_string())?),
            chunking: Some(ChunkingMode::FastCdc),
            metadata: None,
        })
    }

    fn scan_file(path: &Path, store: Option<&ObjectStore>) -> Result<Self, String> {
        let mut model = Self::scan(File::open(path).map_err(|e| e.to_string())?, store)?;
        model.metadata = inspect_model_file(path);
        Ok(model)
    }

    pub fn inspect(path: &Path) -> Result<Self, String> {
        Self::scan_file(path, None)
    }

    pub fn copy_to(&self, store: &ObjectStore, mut dest: impl Write) -> Result<(), String> {
        self.validate()?;
        let mode = self.effective_chunking();
        let mut digest = Sha512::new();
        let mut remaining = self.size;
        for id in &self.chunks {
            let obj = store.read(id)?;
            if obj.hash() != *id {
                return Err(format!("Model chunk {} failed integrity check", id.short()));
            }
            let Object::Chunk(bytes) = obj else {
                return Err("Expected a model chunk".into());
            };
            let len = bytes.len() as u64;
            match mode {
                ChunkingMode::Fixed => {
                    if len != remaining.min(CHUNK_SIZE as u64) {
                        return Err("Wrong model chunk length".into());
                    }
                }
                ChunkingMode::FastCdc => {
                    if bytes.is_empty() || bytes.len() > MAX_CHUNK_SIZE || len > remaining {
                        return Err("Wrong model chunk length".into());
                    }
                }
            }
            digest.update(&bytes);
            dest.write_all(&bytes).map_err(|e| e.to_string())?;
            remaining -= len;
        }
        if remaining != 0 {
            return Err("Reassembled model size mismatch".into());
        }
        if hex::encode(digest.finalize().map_err(|e| e.to_string())?) != self.sha512 {
            return Err("Reassembled model failed SHA-512 verification".into());
        }
        Ok(())
    }
}

fn sha512_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut digest = Sha512::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(hex::encode(digest.finalize().map_err(|e| e.to_string())?))
}

/// Keep existing ordinary files readable, including pre-chunking repositories.
pub enum PreparedFile {
    Plain(Vec<u8>),
    Model(NamedTempFile),
}

impl PreparedFile {
    pub fn persist(self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory: {e}"))?;
        }
        match self {
            Self::Plain(data) => fs::write(path, data).map_err(|e| e.to_string()),
            Self::Model(temp) => temp.persist(path).map(|_| ()).map_err(|e| e.to_string()),
        }
    }
}

impl ObjectStore {
    pub fn stage_file(&self, path: &Path) -> Result<ObjectHash, String> {
        let mut file = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
        let prefix = file.fill_buf().map_err(|e| e.to_string())?;
        if crate::commands::content_type::is_model(path, prefix) {
            drop(file);
            return self.write(&Object::Model(Model::scan_file(path, Some(self))?));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        self.write(&Object::Blob(Blob::new(bytes)))
    }

    pub fn file_matches(&self, path: &Path, hash: &ObjectHash) -> Result<bool, String> {
        match self.read(hash)? {
            Object::Model(model) => Ok(fs::metadata(path).map_err(|e| e.to_string())?.len()
                == model.size
                && sha512_file(path)? == model.sha512),
            Object::Blob(blob) => Ok(fs::read(path).map_err(|e| e.to_string())? == blob.content),
            _ => Err("Expected file object".into()),
        }
    }

    pub fn prepare_file(&self, hash: &ObjectHash, path: &Path) -> Result<PreparedFile, String> {
        match self.read(hash)? {
            Object::Blob(blob) => Ok(PreparedFile::Plain(blob.content)),
            Object::Model(model) => {
                if Object::Model(model.clone()).hash() != *hash {
                    return Err("Corrupt model manifest".into());
                }
                let parent = path.parent().ok_or("Missing file parent")?;
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                let mut temp = NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
                model.copy_to(self, &mut temp)?;
                Ok(PreparedFile::Model(temp))
            }
            _ => Err("Expected file object".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn pseudo_random_bytes(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            out.push((state >> 56) as u8);
        }
        out
    }

    #[test]
    fn fastcdc_is_shift_resilient_on_front_insertion() {
        let base = pseudo_random_bytes(3 * 1024 * 1024, 0xA11CE5EED);
        let mut shifted = Vec::with_capacity(base.len() + 137);
        shifted.extend_from_slice(&base[..64]);
        shifted.extend_from_slice(&[0x5Au8; 137]);
        shifted.extend_from_slice(&base[64..]);

        let m1 = Model::scan(base.as_slice(), None).unwrap();
        let m2 = Model::scan(shifted.as_slice(), None).unwrap();

        assert_eq!(m1.chunking, Some(ChunkingMode::FastCdc));
        assert!(
            m1.chunks.len() >= 6,
            "3 MiB model should split into multiple chunks"
        );

        let s1: HashSet<&ObjectHash> = m1.chunks.iter().collect();
        let reused = m2.chunks.iter().filter(|h| s1.contains(h)).count();
        assert!(
            reused * 10 >= m1.chunks.len() * 7,
            "expected >=70% chunk reuse after front insertion, got {}/{} reused",
            reused,
            m1.chunks.len()
        );
    }

    #[test]
    fn legacy_fixed_chunk_manifest_roundtrips_with_identical_hash() {
        let dir = tempfile::tempdir().unwrap();
        let store = ObjectStore::new(dir.path());
        let data = pseudo_random_bytes(CHUNK_SIZE + 42, 0x123456);
        let c1 = Object::Chunk(data[..CHUNK_SIZE].to_vec());
        let c2 = Object::Chunk(data[CHUNK_SIZE..].to_vec());
        let h1 = store.write(&c1).unwrap();
        let h2 = store.write(&c2).unwrap();
        let sha512 = hex::encode(Sha512::digest(&data).unwrap());

        // Exact v4.1.x JSON wire format (struct field order, no `chunking` or `metadata` keys)
        let raw = format!(
            r#"{{"Model":{{"size":{},"sha512":"{}","chunks":["{}","{}"]}}}}"#,
            data.len(),
            sha512,
            h1.as_str(),
            h2.as_str()
        )
        .into_bytes();
        let expected_hash = ObjectHash::from_bytes(&raw);

        let obj = Object::from_bytes(&raw).expect("legacy v4.1.x manifest must deserialize");
        assert_eq!(
            obj.to_bytes(),
            raw,
            "re-serializing legacy manifest must produce byte-identical JSON"
        );
        assert_eq!(
            obj.hash(),
            expected_hash,
            "re-serializing legacy manifest must preserve its exact content hash"
        );
        let Object::Model(model) = obj else { panic!() };
        assert_eq!(model.chunking, None);
        assert_eq!(model.effective_chunking(), ChunkingMode::Fixed);

        let mut reassembled = Vec::new();
        model.copy_to(&store, &mut reassembled).unwrap();
        assert_eq!(reassembled, data);
    }
}
