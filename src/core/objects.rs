use crate::crypto::signatures::PQSignature;
use blake3;
use ic_core::traits::Digest;
use ic_hash::Sha3_512;
use serde::{Deserialize, Serialize};
use std::fmt;

/// New IDs are SHA-512. Legacy IDs concatenate SHA3-512 and BLAKE3.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjectHash(pub String);

impl ObjectHash {
    pub const HEX_LEN: usize = 128;
    pub const LEGACY_HEX_LEN: usize = 192;

    pub fn from_bytes(data: &[u8]) -> Self {
        Self::with_version(data, crate::crypto::CryptoConfig::load().hash_version)
    }

    /// Preserve the ID scheme of an existing reference, including in mixed histories.
    pub(crate) fn recompute(data: &[u8], expected: &str) -> Self {
        if expected.len() == Self::LEGACY_HEX_LEN {
            Self::with_version(data, crate::crypto::HashVersion::CompositeV1)
        } else {
            Self::from_bytes(data)
        }
    }

    fn with_version(data: &[u8], version: crate::crypto::HashVersion) -> Self {
        if version == crate::crypto::HashVersion::Sha512Fips {
            return Self(hex::encode(
                ic_hash::Sha512::digest(data).expect("cannot compute object ID"),
            ));
        }
        // SHA3-512 (NIST standard, quantum-resistant hash function)
        let mut sha3_hasher = Sha3_512::new();
        sha3_hasher.update(data);
        let sha3_result = sha3_hasher.finalize().expect("cannot compute object ID");

        // BLAKE3 (additional quantum-resistant security)
        let blake3_result = blake3::hash(data);

        // Combine both hashes for maximum security
        let combined = format!(
            "{}{}",
            hex::encode(sha3_result),
            hex::encode(blake3_result.as_bytes())
        );
        ObjectHash(combined)
    }

    /// Get the hash as a string
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Create from a hex string
    ///
    /// Validates nothing: the string becomes the key the object store is asked
    /// for. Call [`ObjectHash::is_valid_hex`] first on anything a caller
    /// supplied, or a typo is reported as a missing object, which reads as a
    /// corrupt repository rather than as a name that does not exist.
    pub fn from_hex(hex: String) -> Self {
        ObjectHash(hex)
    }

    /// Could `candidate` be a commit ID at all?
    ///
    /// The object store looks hashes up by exact key -- it resolves no
    /// prefixes -- so anything that is not the full hex form was never going to
    /// be found, and saying so beats reporting a missing object.
    ///
    /// This was `checkout::is_object_hash`, private, while the three revision
    /// resolvers accepted any 16-or-more hex characters and then failed with
    /// "Reference not found", whose suggestions point the caller at branch and
    /// tag listings for what was clearly a commit prefix.
    pub fn is_valid_hex(candidate: &str) -> bool {
        matches!(candidate.len(), Self::HEX_LEN | Self::LEGACY_HEX_LEN)
            && candidate.chars().all(|c| c.is_ascii_hexdigit())
    }

    /// Get short hash (first 16 characters for quantum-resistant display)
    pub fn short(&self) -> String {
        self.0.chars().take(16).collect()
    }

    /// Get hash length in characters
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod hex_len_tests {
    use super::*;

    /// If the hash composition changes, this fails rather than letting
    /// `HEX_LEN` quietly describe the old format.
    #[test]
    fn the_published_length_matches_a_real_hash() {
        let h = ObjectHash::from_bytes(b"whatever");
        assert_eq!(
            h.as_str().len(),
            ObjectHash::HEX_LEN,
            "HEX_LEN must match what from_bytes produces"
        );
        assert!(h.as_str().chars().all(|c| c.is_ascii_hexdigit()));
    }
}

impl fmt::Display for ObjectHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// IronVCS object types
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Object {
    /// File content
    Blob(Blob),
    /// Binary model manifest. Trees refer to this as a file ("blob").
    Model(crate::storage::model::Model),
    /// A fixed-size piece of a model, stored without JSON byte expansion.
    Chunk(Vec<u8>),
    /// Directory structure
    Tree(Tree),
    /// Commit snapshot
    Commit(Commit),
    /// Annotated tag
    Tag(Tag),
}

impl Object {
    /// Get the object type name
    pub fn type_name(&self) -> &str {
        match self {
            Object::Blob(_) | Object::Model(_) => "blob",
            Object::Chunk(_) => "chunk",
            Object::Tree(_) => "tree",
            Object::Commit(_) => "commit",
            Object::Tag(_) => "tag",
        }
    }

    /// Serialize the object to bytes
    pub fn to_bytes(&self) -> Vec<u8> {
        if let Self::Chunk(bytes) = self {
            return [Self::CHUNK_PREFIX, bytes.as_slice()].concat();
        }
        serde_json::to_vec(self).expect("Failed to serialize object")
    }

    const CHUNK_PREFIX: &'static [u8] = b"\0ironvcs-model-chunk-v1\0";

    /// Deserialize from bytes
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if let Some(data) = bytes.strip_prefix(Self::CHUNK_PREFIX) {
            if data.is_empty() || data.len() > crate::storage::model::CHUNK_SIZE {
                return Err("Invalid model chunk size".into());
            }
            return Ok(Self::Chunk(data.to_vec()));
        }
        let obj: Self = serde_json::from_slice(bytes)
            .map_err(|e| format!("Failed to deserialize object: {}", e))?;
        match &obj {
            Self::Chunk(_) => return Err("Noncanonical chunk encoding".into()),
            Self::Model(model) => model.validate()?,
            _ => {}
        }
        Ok(obj)
    }

    /// Calculate the hash of this object
    pub fn hash(&self) -> ObjectHash {
        ObjectHash::from_bytes(&self.to_bytes())
    }
}

/// Blob - stores file content
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Blob {
    pub content: Vec<u8>,
}

impl Blob {
    pub fn new(content: Vec<u8>) -> Self {
        Blob { content }
    }
}

/// Tree entry - represents a file or subdirectory in a tree
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeEntry {
    pub mode: String,
    pub name: String,
    pub hash: ObjectHash,
    pub object_type: String,
}

/// Tree - represents a directory structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tree {
    pub entries: Vec<TreeEntry>,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    pub fn new() -> Self {
        Tree {
            entries: Vec::new(),
        }
    }

    pub fn add_entry(&mut self, mode: String, name: String, hash: ObjectHash, object_type: String) {
        self.entries.push(TreeEntry {
            mode,
            name,
            hash,
            object_type,
        });
    }
}

/// Commit - represents a snapshot in history with quantum-resistant signatures
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Commit {
    pub tree: ObjectHash,
    pub parents: Vec<ObjectHash>,
    pub author: String,
    pub committer: String,
    pub timestamp: i64,
    pub message: String,
    /// Optional post-quantum signature (ML-DSA/Dilithium)
    /// Provides quantum-resistant verification of commit authenticity
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pq_signature: Option<PQSignature>,
    /// Optional metadata (agent annotations, tool context, etc.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
    /// Original Git timezone offset (e.g. `-0700`) for a commit imported from
    /// Git, so re-exporting it reproduces the same Git hash. Commits IronVCS
    /// creates itself record UTC and leave this unset — and because the field
    /// is skipped when absent, their serialization is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

impl Commit {
    /// A new commit, which stands in for no earlier one.
    ///
    /// `metadata` is a required argument rather than a field to set
    /// afterwards, and that is the whole point of it. It used to default to
    /// `None` here, so a command that should have attached something and
    /// forgot compiled and ran and silently produced an unannotated commit.
    /// That is how four rewrite paths came to destroy metadata (see
    /// [`Commit::rewriting`]): the preserved set was a thing to remember, so
    /// each caller remembered a different subset. Making it a parameter means
    /// a new commit-creating command cannot be written without answering the
    /// question, and a reviewer can see the answer at the call site.
    ///
    /// Pass `crate::config::active().agent.default_metadata.clone()` for a
    /// commit the agent is authoring, or whatever the caller was given
    /// explicitly. Pass `None` only when a commit genuinely carries nothing.
    pub fn new(
        tree: ObjectHash,
        parents: Vec<ObjectHash>,
        author: String,
        message: String,
        metadata: Option<serde_json::Value>,
    ) -> Self {
        let timestamp = chrono::Utc::now().timestamp();
        Commit {
            tree,
            parents,
            author: author.clone(),
            committer: author,
            timestamp,
            message,
            pq_signature: None, // Can be added after creation
            metadata,
            timezone: None, // IronVCS's own commits are UTC
        }
    }

    /// A commit that stands in for an earlier one: new content, same metadata.
    ///
    /// `amend`, `cherry-pick` and `rebase` each produce a commit that replaces
    /// a source commit, and each used [`Commit::new`] and then hand-copied
    /// whichever fields it remembered -- `amend` message, author and parents;
    /// `cherry-pick` message only; `rebase` message and author. All three
    /// forgot `metadata`, so an agent's annotations were destroyed by any
    /// rewrite:
    ///
    /// ```text
    /// ironvcs snapshot -m x --metadata '{"team":"infra"}'
    /// ironvcs search x --metadata team=infra   -> 1 match
    /// ironvcs amend -m y
    /// ironvcs search x --metadata team=infra   -> 0 matches
    /// ```
    ///
    /// A constructor that cannot say "like this one, but with new content"
    /// forces every caller to enumerate the fields, and a field added later is
    /// then dropped by all of them until someone remembers. This exists so the
    /// default is to carry provenance forward, and so there is one place to
    /// change when a field is added.
    ///
    /// Two things are deliberately **not** carried:
    ///
    /// - `pq_signature`, because it covers contents that just changed. Copying
    ///   it would produce a commit that claims to be signed and cannot
    ///   verify, which is worse than one that is honestly unsigned. The
    ///   existing paths already dropped it, but by accident rather than on
    ///   purpose.
    /// - `timezone`, because [`Commit::new`] stamps `timestamp` with the
    ///   current UTC time and no rewrite path preserves the original. An
    ///   offset describes a particular instant, so pairing the source's
    ///   `-0700` with a fresh UTC timestamp would make `export-git` assert an
    ///   offset that does not describe the time beside it. That turns a silent
    ///   loss into a false statement. Preserving Git's author date across a
    ///   rewrite -- timestamp, timezone and `committer` together -- is a real
    ///   gap, but it is one decision about Git fidelity and not three fields
    ///   to fix one at a time.
    pub fn rewriting(
        source: &Commit,
        tree: ObjectHash,
        parents: Vec<ObjectHash>,
        author: String,
        message: String,
    ) -> Self {
        // The source's metadata, not the configured default: a rewrite carries
        // the original commit's annotations forward rather than restamping it
        // with whatever this process happens to be configured for now.
        Commit::new(tree, parents, author, message, source.metadata.clone())
    }

    /// Sign this commit with post-quantum signature
    pub fn sign(&mut self, keypair: &crate::crypto::signatures::PQKeyPair) -> Result<(), String> {
        // Serialize commit data (excluding signature)
        let mut commit_data = self.clone();
        commit_data.pq_signature = None;
        let data = serde_json::to_vec(&commit_data).expect("Failed to serialize commit");

        // Generate quantum-resistant signature
        self.pq_signature = Some(keypair.sign(&data)?);
        Ok(())
    }

    /// Verify post-quantum signature
    pub fn verify_signature(&self) -> Result<(), String> {
        match &self.pq_signature {
            Some(sig) => {
                // Reconstruct commit without signature
                let mut commit_data = self.clone();
                commit_data.pq_signature = None;
                let data = serde_json::to_vec(&commit_data)
                    .map_err(|e| format!("Failed to serialize: {}", e))?;

                sig.verify(&data)
            }
            None => Err("Commit is not signed".to_string()),
        }
    }
}

/// Tag - annotated tag object with metadata and optional signature
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tag {
    /// Hash of the tagged object (usually a commit)
    pub target: ObjectHash,
    /// Type of the tagged object
    pub target_type: String,
    /// Tag name
    pub tag_name: String,
    /// Tagger identity
    pub tagger: String,
    /// Creation timestamp
    pub timestamp: i64,
    /// Tag message
    pub message: String,
    /// Optional post-quantum signature
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pq_signature: Option<PQSignature>,
    /// Optional metadata (agent annotations, tool context, etc.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
    /// Original Git timezone offset for a tag imported from Git, so that
    /// re-exporting it reproduces the same Git hash. See `Commit::timezone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

impl Tag {
    pub fn new(
        target: ObjectHash,
        target_type: String,
        tag_name: String,
        tagger: String,
        message: String,
    ) -> Self {
        Tag {
            target,
            target_type,
            tag_name,
            tagger,
            timestamp: chrono::Utc::now().timestamp(),
            message,
            pq_signature: None,
            metadata: None,
            timezone: None, // IronVCS's own tags are UTC
        }
    }

    /// Sign this tag with post-quantum signature
    pub fn sign(&mut self, keypair: &crate::crypto::signatures::PQKeyPair) -> Result<(), String> {
        let mut tag_data = self.clone();
        tag_data.pq_signature = None;
        let data = serde_json::to_vec(&tag_data).expect("Failed to serialize tag");
        self.pq_signature = Some(keypair.sign(&data)?);
        Ok(())
    }

    /// Verify post-quantum signature
    pub fn verify_signature(&self) -> Result<(), String> {
        match &self.pq_signature {
            Some(sig) => {
                let mut tag_data = self.clone();
                tag_data.pq_signature = None;
                let data = serde_json::to_vec(&tag_data)
                    .map_err(|e| format!("Failed to serialize: {}", e))?;
                sig.verify(&data)
            }
            None => Err("Tag is not signed".to_string()),
        }
    }
}

#[cfg(test)]
mod rewriting_tests {
    use super::*;

    fn source() -> Commit {
        let mut c = Commit::new(
            ObjectHash::from_bytes(b"old tree"),
            vec![ObjectHash::from_bytes(b"parent")],
            "author".to_string(),
            "old message".to_string(),
            None,
        );
        c.metadata = Some(serde_json::json!({"team": "infra"}));
        c.timezone = Some("-0700".to_string());
        c
    }

    #[test]
    fn metadata_is_carried_forward() {
        let old = source();
        let new = Commit::rewriting(
            &old,
            ObjectHash::from_bytes(b"new tree"),
            vec![],
            "author".to_string(),
            "new message".to_string(),
        );
        assert_eq!(new.metadata, old.metadata);
    }

    #[test]
    fn the_new_content_is_the_new_content() {
        // Preserving provenance must not also preserve what changed.
        let old = source();
        let new = Commit::rewriting(
            &old,
            ObjectHash::from_bytes(b"new tree"),
            vec![],
            "author".to_string(),
            "new message".to_string(),
        );
        assert_eq!(new.message, "new message");
        assert_eq!(new.tree, ObjectHash::from_bytes(b"new tree"));
        assert!(new.parents.is_empty());
    }

    #[test]
    fn a_signature_is_not_carried_forward() {
        // It covers contents that just changed. A commit that claims to be
        // signed and cannot verify is worse than one that is honestly not.
        let mut old = source();
        old.pq_signature = Some(crate::crypto::signatures::PQSignature {
            signature: vec![1, 2, 3],
            public_key: vec![4, 5, 6],
            algorithm: "ML-DSA-87".to_string(),
        });
        assert!(old.pq_signature.is_some(), "control: the source has one");
        let new = Commit::rewriting(
            &old,
            ObjectHash::from_bytes(b"new tree"),
            vec![],
            "author".to_string(),
            "new message".to_string(),
        );
        assert!(new.pq_signature.is_none());
    }

    #[test]
    fn a_timezone_is_not_carried_forward() {
        // Deliberate: the timestamp below is a fresh UTC one, so pairing it
        // with the source's offset would assert an offset that does not
        // describe it. See `Commit::rewriting`.
        let old = source();
        assert!(old.timezone.is_some(), "control: the source has one");
        let new = Commit::rewriting(
            &old,
            ObjectHash::from_bytes(b"new tree"),
            vec![],
            "author".to_string(),
            "new message".to_string(),
        );
        assert!(new.timezone.is_none());
    }

    #[test]
    fn a_source_without_metadata_produces_one_without_metadata() {
        let old = Commit::new(
            ObjectHash::from_bytes(b"t"),
            vec![],
            "a".to_string(),
            "m".to_string(),
            None,
        );
        let new = Commit::rewriting(
            &old,
            ObjectHash::from_bytes(b"t2"),
            vec![],
            "a".to_string(),
            "m2".to_string(),
        );
        assert!(new.metadata.is_none(), "must not invent metadata");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_object_hash() {
        let data = b"test content";
        let hash = ObjectHash::from_bytes(data);
        assert_eq!(hash.len(), 128);
        assert_eq!(
            hash.as_str(),
            hex::encode(ic_hash::Sha512::digest(data).unwrap())
        );
        let old = ObjectHash::recompute(data, &"a".repeat(192));
        assert_eq!(old.len(), 192);
        assert!(ObjectHash::is_valid_hex(old.as_str()));
        assert!(ObjectHash::is_valid_hex(hash.as_str()));
        assert!(!ObjectHash::is_valid_hex(&"a".repeat(127)));
    }

    #[test]
    fn test_blob() {
        let content = b"Hello, world!".to_vec();
        let blob = Blob::new(content.clone());
        assert_eq!(blob.content, content);
    }

    #[test]
    fn test_tree() {
        let mut tree = Tree::new();
        let hash = ObjectHash::from_hex("abc123".to_string());
        tree.add_entry(
            "100644".to_string(),
            "file.txt".to_string(),
            hash,
            "blob".to_string(),
        );
        assert_eq!(tree.entries.len(), 1);
    }
}
