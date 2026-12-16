//! Model weights are opaque. Only the ordered manifest and one chunk need to
//! fit in memory. Chunks follow the repository's normal encryption policy.
use crate::core::{Blob, Object, ObjectHash};
use crate::storage::ObjectStore;
use ic_core::traits::Digest;
use ic_hash::Sha512;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use tempfile::NamedTempFile;

/// Fits the 1 MiB HTTP request limit after compression and base64.
pub const CHUNK_SIZE: usize = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Model {
    pub size: u64,
    pub sha512: String,
    pub chunks: Vec<ObjectHash>,
}

impl Model {
    pub fn validate(&self) -> Result<(), String> {
        let valid = |s: &str| s.len() == 128 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if self.size.div_ceil(CHUNK_SIZE as u64) != self.chunks.len() as u64
            || !valid(&self.sha512)
            || self.chunks.iter().any(|h| !valid(h.as_str()))
        {
            return Err("Invalid model manifest".into());
        }
        Ok(())
    }

    fn scan(mut source: impl Read, store: Option<&ObjectStore>) -> Result<Self, String> {
        let mut chunks = Vec::new();
        let mut size = 0;
        let mut digest = Sha512::new();
        loop {
            let mut buf = Vec::with_capacity(CHUNK_SIZE);
            source
                .by_ref()
                .take(CHUNK_SIZE as u64)
                .read_to_end(&mut buf)
                .map_err(|e| e.to_string())?;
            if buf.is_empty() {
                break;
            }
            size += buf.len() as u64;
            digest.update(&buf);
            let chunk = Object::Chunk(buf);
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
        })
    }

    pub fn inspect(path: &Path) -> Result<Self, String> {
        Self::scan(File::open(path).map_err(|e| e.to_string())?, None)
    }

    pub fn copy_to(&self, store: &ObjectStore, mut dest: impl Write) -> Result<(), String> {
        self.validate()?;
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
            if bytes.len() as u64 != remaining.min(CHUNK_SIZE as u64) {
                return Err("Wrong model chunk length".into());
            }
            digest.update(&bytes);
            dest.write_all(&bytes).map_err(|e| e.to_string())?;
            remaining -= bytes.len() as u64;
        }
        if hex::encode(digest.finalize().map_err(|e| e.to_string())?) != self.sha512 {
            return Err("Reassembled model failed SHA-512 verification".into());
        }
        Ok(())
    }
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
            return self.write(&Object::Model(Model::scan(file, Some(self))?));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        self.write(&Object::Blob(Blob::new(bytes)))
    }

    pub fn file_matches(&self, path: &Path, hash: &ObjectHash) -> Result<bool, String> {
        match self.read(hash)? {
            Object::Model(model) => Ok(fs::metadata(path).map_err(|e| e.to_string())?.len()
                == model.size
                && Model::inspect(path)?.sha512 == model.sha512),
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
