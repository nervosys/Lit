//! Pack file format — many objects in one file, with a hash→offset index.
//!
//! A pack is written by `lit gc` and read back through [`ObjectStore`], which
//! consults packs whenever a hash has no loose object on disk. Both sides live
//! here so the format is defined in one place: a reader and a writer that drift
//! apart is how packed objects become unreadable.
//!
//! Layout, all integers big-endian:
//!
//! ```text
//! pack:  "LITP" version:u32 count:u32
//!        then per object: type:u8 uncompressed_len:u64 stored_len:u64 stored-bytes
//! index: "LITI" version:u32 count:u32
//!        then per object, sorted by hash: hash_len:u32 hash offset:u64 crc32:u32
//! ```
//!
//! `stored_len` and the bytes it counts are compressed *and then encrypted*,
//! which is why this says `stored` and not `compressed`: in an encrypted
//! repository the two differ, and the `crc32` in the index covers the stored
//! bytes — what is actually on disk — so it can be checked without the key.
//!
//! [`ObjectStore`]: crate::storage::ObjectStore

use crate::core::{Object, ObjectHash};
use crate::crypto::encryption::EncryptionManager;
use byteorder::{BigEndian, ReadBytesExt, WriteBytesExt};
use crc32fast::Hasher as Crc32Hasher;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

/// Magic header for IronVCS pack files
pub const PACK_MAGIC: &[u8; 4] = b"LITP";
/// Pack version
pub const PACK_VERSION: u32 = 1;

/// Index magic header
pub const INDEX_MAGIC: &[u8; 4] = b"LITI";
/// Index version
pub const INDEX_VERSION: u32 = 1;

/// Pack index entry - maps hash to offset in pack
#[derive(Debug, Clone)]
pub struct PackIndexEntry {
    pub hash: ObjectHash,
    pub offset: u64,
    pub crc32: u32,
}

/// The directory holding a repository's packs.
pub fn packs_dir(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("packs")
}

/// Write a pack file from a set of objects.
///
/// `encryption` must be the same manager the loose objects were written
/// through. A packed object gets the identical compress-then-encrypt treatment,
/// so packing an encrypted repository cannot quietly put its contents on disk
/// in the clear. When encryption is disabled the manager passes bytes through
/// untouched and the pack is plain zlib.
pub fn write_pack(
    objects: &[(ObjectHash, Object)],
    pack_path: &Path,
    encryption: &EncryptionManager,
) -> Result<Vec<PackIndexEntry>, crate::errors::LitError> {
    let mut buf: Vec<u8> = Vec::new();
    let mut index_entries = Vec::new();

    // Header: magic + version + count
    buf.extend_from_slice(PACK_MAGIC);
    buf.write_u32::<BigEndian>(PACK_VERSION)
        .map_err(|e| format!("Write error: {}", e))?;
    buf.write_u32::<BigEndian>(objects.len() as u32)
        .map_err(|e| format!("Write error: {}", e))?;

    for (hash, obj) in objects {
        let offset = buf.len() as u64;

        let type_byte = match obj {
            Object::Blob(_) => 1u8,
            Object::Model(_) => 5,
            Object::Chunk(_) => 6,
            Object::Tree(_) => 2u8,
            Object::Commit(_) => 3u8,
            Object::Tag(_) => 4u8,
        };

        let raw = obj.to_bytes();
        let uncompressed_size = raw.len() as u64;

        // Compress data
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        encoder
            .write_all(&raw)
            .map_err(|e| format!("Compress error: {}", e))?;
        let compressed = encoder
            .finish()
            .map_err(|e| format!("Compress finish error: {}", e))?;

        // Same treatment the loose objects get: compress, then encrypt.
        let stored = encryption.encrypt(&compressed)?;

        // CRC32 covers what is actually on disk
        let mut crc32 = Crc32Hasher::new();
        crc32.update(&stored);
        let crc_val = crc32.finalize();

        // Write entry header: type(1) + uncompressed_size(8) + stored_size(8)
        buf.push(type_byte);
        buf.write_u64::<BigEndian>(uncompressed_size)
            .map_err(|e| format!("Write error: {}", e))?;
        buf.write_u64::<BigEndian>(stored.len() as u64)
            .map_err(|e| format!("Write error: {}", e))?;
        buf.extend_from_slice(&stored);

        index_entries.push(PackIndexEntry {
            hash: hash.clone(),
            offset,
            crc32: crc_val,
        });
    }

    fs::write(pack_path, &buf).map_err(|e| format!("Failed to write pack: {}", e))?;

    Ok(index_entries)
}

/// Write a pack index file
pub fn write_pack_index(
    entries: &[PackIndexEntry],
    index_path: &Path,
) -> Result<(), crate::errors::LitError> {
    let mut buf: Vec<u8> = Vec::new();

    // Header
    buf.extend_from_slice(INDEX_MAGIC);
    buf.write_u32::<BigEndian>(INDEX_VERSION)
        .map_err(|e| format!("Write error: {}", e))?;
    buf.write_u32::<BigEndian>(entries.len() as u32)
        .map_err(|e| format!("Write error: {}", e))?;

    // Write sorted entries: hash_len(4) + hash + offset(8) + crc32(4)
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.hash.as_str().cmp(b.hash.as_str()));

    for entry in &sorted {
        let hash_bytes = entry.hash.as_str().as_bytes();
        buf.write_u32::<BigEndian>(hash_bytes.len() as u32)
            .map_err(|e| format!("Write error: {}", e))?;
        buf.extend_from_slice(hash_bytes);
        buf.write_u64::<BigEndian>(entry.offset)
            .map_err(|e| format!("Write error: {}", e))?;
        buf.write_u32::<BigEndian>(entry.crc32)
            .map_err(|e| format!("Write error: {}", e))?;
    }

    fs::write(index_path, &buf).map_err(|e| format!("Failed to write index: {}", e))?;
    Ok(())
}

/// Read a single object from a pack file by offset
pub fn read_pack_object(
    pack_path: &Path,
    offset: u64,
    encryption: &EncryptionManager,
) -> Result<Object, crate::errors::LitError> {
    let pack_data = fs::read(pack_path).map_err(|e| format!("Failed to read pack: {}", e))?;
    let mut cursor = Cursor::new(&pack_data);
    cursor.set_position(offset);

    // Read type
    let _type_byte = cursor.read_u8().map_err(|e| format!("Read error: {}", e))?;

    // Read sizes
    let _uncompressed_size = cursor
        .read_u64::<BigEndian>()
        .map_err(|e| format!("Read error: {}", e))?;
    let compressed_size = cursor
        .read_u64::<BigEndian>()
        .map_err(|e| format!("Read error: {}", e))?;

    // Read compressed data
    let pos = cursor.position() as usize;
    let end = pos
        .checked_add(compressed_size as usize)
        .ok_or("Pack entry length overflows")?;
    if end > pack_data.len() {
        return Err("Pack data truncated".into());
    }
    let stored = &pack_data[pos..end];

    // Undo the write path: decrypt, then decompress.
    let compressed = encryption.decrypt(stored)?;

    // Decompress
    let mut decoder = ZlibDecoder::new(&compressed[..]);
    let mut raw = Vec::new();
    decoder
        .read_to_end(&mut raw)
        .map_err(|e| format!("Decompress error: {}", e))?;

    Object::from_bytes(&raw).map_err(Into::into)
}

/// Bytes of per-entry header in a pack: type(1) + uncompressed_len(8) + stored_len(8).
///
/// The `offset` an index records points at the type byte, so an entry's stored
/// bytes begin at `offset + ENTRY_HEADER_LEN`.
const ENTRY_HEADER_LEN: usize = 17;

/// Parse a pack index into its entries, with the path of the pack they index.
///
/// Both the hash→offset lookup and the checksum check are built from this, so
/// there is one parser for the index format rather than two that can drift
/// apart — the same reason the reader and writer live in this one file.
fn read_index_entries(index_path: &Path) -> Result<(PathBuf, Vec<PackIndexEntry>), String> {
    let data = fs::read(index_path).map_err(|e| format!("Failed to read index: {}", e))?;
    let mut cursor = Cursor::new(&data);

    // Verify header
    let mut magic = [0u8; 4];
    cursor
        .read_exact(&mut magic)
        .map_err(|e| format!("Read error: {}", e))?;
    if &magic != INDEX_MAGIC {
        return Err("Invalid pack index magic".into());
    }

    let _version = cursor
        .read_u32::<BigEndian>()
        .map_err(|e| format!("Read error: {}", e))?;
    let count = cursor
        .read_u32::<BigEndian>()
        .map_err(|e| format!("Read error: {}", e))?;

    let pack_path = index_path.with_extension("pack");
    let mut entries = Vec::with_capacity(count as usize);

    for _ in 0..count {
        let hash_len = cursor
            .read_u32::<BigEndian>()
            .map_err(|e| format!("Read error: {}", e))? as usize;

        let pos = cursor.position() as usize;
        let hash_end = pos
            .checked_add(hash_len)
            .ok_or("Index hash length overflows")?;
        if hash_end > data.len() {
            return Err("Index data truncated".into());
        }
        let hash_str = String::from_utf8(data[pos..hash_end].to_vec())
            .map_err(|e| format!("Invalid hash UTF-8: {}", e))?;
        cursor.set_position(hash_end as u64);

        let offset = cursor
            .read_u64::<BigEndian>()
            .map_err(|e| format!("Read error: {}", e))?;
        let crc32 = cursor
            .read_u32::<BigEndian>()
            .map_err(|e| format!("Read error: {}", e))?;

        entries.push(PackIndexEntry {
            hash: ObjectHash::from_hex(hash_str),
            offset,
            crc32,
        });
    }

    Ok((pack_path, entries))
}

/// What checking one pack's recorded checksums found.
#[derive(Debug, Clone)]
pub struct PackCrcReport {
    /// Entries whose stored bytes matched the checksum the index recorded.
    pub verified: usize,
    /// Hashes whose stored bytes did not match, or could not be read at all.
    ///
    /// An unreadable entry is reported here rather than as an `Err`: the
    /// question a caller asks is "which objects in this pack are not what was
    /// written", and a truncated pack fails that for a specific object just as
    /// a flipped byte does.
    pub mismatched: Vec<String>,
}

impl PackCrcReport {
    /// Whether every entry matched.
    pub fn is_intact(&self) -> bool {
        self.mismatched.is_empty()
    }
}

/// Check that every entry's stored bytes still match the CRC32 its index recorded.
///
/// This needs no encryption key, and that is the point of it rather than an
/// accident. The checksum is computed over `stored` — post-compression and
/// post-encryption, exactly the bytes [`write_pack`] puts on disk — so the
/// check reads the file and hashes it without decrypting, decompressing, or
/// taking the encryption lock. Two callers depend on that:
///
///   - `gc` verifies the pack it has just written *before* deleting the loose
///     objects, which are the only other copy at that moment. It already holds
///     the encryption lock while packing, and a check that needed the lock
///     again would have to be sequenced around that scope.
///   - `verify` can report on a repository whose passphrase the caller does not
///     hold. A full decrypt-and-decompress round trip would be the wrong
///     instrument there: it would turn a diagnostic into a gate, failing for
///     anyone without the key rather than reporting what it could establish.
///
/// What this does NOT establish: that an object's content hashes to the name it
/// is stored under, or that a pack holds the objects a repository needs. It
/// establishes that the bytes on disk are the bytes that were written.
pub fn verify_pack_crcs(index_path: &Path) -> Result<PackCrcReport, String> {
    let (pack_path, entries) = read_index_entries(index_path)?;
    let pack_data = fs::read(&pack_path)
        .map_err(|e| format!("Failed to read pack {}: {}", pack_path.display(), e))?;

    let mut verified = 0usize;
    let mut mismatched = Vec::new();

    for entry in &entries {
        let start = entry.offset as usize;

        // The stored length is the header's third field. Read it from the pack
        // rather than trusting the index: the index records the offset and the
        // checksum, and nothing else about the entry's shape.
        let data_at = match start.checked_add(ENTRY_HEADER_LEN) {
            Some(n) if n <= pack_data.len() => n,
            _ => {
                mismatched.push(entry.hash.as_str().to_string());
                continue;
            }
        };
        let mut len_bytes = [0u8; 8];
        len_bytes.copy_from_slice(&pack_data[start + 9..data_at]);
        let stored_len = u64::from_be_bytes(len_bytes) as usize;

        let end = match data_at.checked_add(stored_len) {
            Some(n) if n <= pack_data.len() => n,
            _ => {
                mismatched.push(entry.hash.as_str().to_string());
                continue;
            }
        };

        let mut crc32 = Crc32Hasher::new();
        crc32.update(&pack_data[data_at..end]);
        if crc32.finalize() == entry.crc32 {
            verified += 1;
        } else {
            mismatched.push(entry.hash.as_str().to_string());
        }
    }

    Ok(PackCrcReport {
        verified,
        mismatched,
    })
}

/// Load a pack index and build a hash→(pack_path, offset) map
///
/// The recorded checksums are dropped here because a lookup has no use for
/// them; [`verify_pack_crcs`] is what reads them.
pub fn load_pack_index(index_path: &Path) -> Result<HashMap<String, (PathBuf, u64)>, String> {
    let (pack_path, entries) = read_index_entries(index_path)?;
    Ok(entries
        .into_iter()
        .map(|entry| {
            (
                entry.hash.as_str().to_string(),
                (pack_path.clone(), entry.offset),
            )
        })
        .collect())
}

/// Merge every pack index in `packs_dir` into one hash→(pack, offset) map.
///
/// A pack whose index will not parse is skipped rather than failing the whole
/// lookup: one damaged pack should not make the objects in the others
/// unreachable. Missing directory means no packs, which is not an error.
pub fn load_all(packs_dir: &Path) -> HashMap<String, (PathBuf, u64)> {
    let mut map = HashMap::new();

    let entries = match fs::read_dir(packs_dir) {
        Ok(entries) => entries,
        Err(_) => return map,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("idx") {
            continue;
        }
        match load_pack_index(&path) {
            Ok(entries) => map.extend(entries),
            Err(e) => eprintln!("Warning: ignoring unreadable pack index {:?}: {}", path, e),
        }
    }

    map
}
