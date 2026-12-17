use crate::core::{find_repo_root, list_refs, read_head, Object, ObjectHash};
use crate::response::ExportGitResponse;
use crate::storage::ObjectStore;
use ic_hash::Sha1Dc;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Export a Lit repository to Git format.
/// Converts IronVCS objects (SHA-512 or legacy composite IDs) back to Git objects (SHA-1).
pub fn execute(destination: String) -> Result<ExportGitResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;
    let dest_path = PathBuf::from(&destination);

    // Create bare Git repository structure
    fs::create_dir_all(&dest_path).map_err(|e| format!("Failed to create destination: {}", e))?;
    for dir in &["objects", "refs/heads", "refs/tags"] {
        fs::create_dir_all(dest_path.join(dir))
            .map_err(|e| format!("Failed to create {}: {}", dir, e))?;
    }

    // Write HEAD
    fs::write(dest_path.join("HEAD"), "ref: refs/heads/main\n")
        .map_err(|e| format!("Failed to write HEAD: {}", e))?;

    let store = ObjectStore::new(&repo_root);
    let mut hash_map: HashMap<String, String> = HashMap::new(); // lit_hash -> git_hash
    let mut objects_exported = 0u64;
    let mut refs_exported = 0u64;

    // Export all objects.
    //
    // Git trees, commits and tags embed the SHA-1 of the objects they point at,
    // so an object can only be serialized once everything it references has
    // been written and its Lit -> Git mapping recorded. `list()` returns
    // objects in filesystem order, which puts no such guarantee on the caller,
    // so walk the object graph in dependency order instead.
    let all_objects = store
        .list()
        .map_err(|e| format!("Failed to list objects: {}", e))?;

    let mut scheduled: HashSet<String> = HashSet::new();
    let mut warnings: Vec<String> = Vec::new();
    for lit_hash in &all_objects {
        objects_exported += export_subgraph(
            &store,
            lit_hash,
            &dest_path,
            &mut hash_map,
            &mut scheduled,
            &mut warnings,
        )?;
    }

    // Export refs
    // Branches
    let branches =
        list_refs(&repo_root, "heads").map_err(|e| format!("Failed to list branches: {}", e))?;
    for branch_ref in &branches {
        if let Some(git_hash) = hash_map.get(&branch_ref.hash) {
            let ref_path = dest_path.join("refs").join("heads").join(&branch_ref.name);
            if let Some(parent) = ref_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::write(&ref_path, format!("{}\n", git_hash))
                .map_err(|e| format!("Failed to write ref: {}", e))?;
            refs_exported += 1;
        }
    }

    // Tags
    let tags = list_refs(&repo_root, "tags").map_err(|e| format!("Failed to list tags: {}", e))?;
    for tag_ref in &tags {
        if let Some(git_hash) = hash_map.get(&tag_ref.hash) {
            let ref_path = dest_path.join("refs").join("tags").join(&tag_ref.name);
            if let Some(parent) = ref_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::write(&ref_path, format!("{}\n", git_hash))
                .map_err(|e| format!("Failed to write ref: {}", e))?;
            refs_exported += 1;
        }
    }

    // Remote-tracking refs
    //
    // `unwrap_or_default()` turned an unreadable ref store into zero remote
    // refs, and the loop below then exported none of them while
    // `refs_exported` counted only what it wrote -- so the response reported a
    // successful export with a short ref set and no indication that anything
    // had been skipped. An export whose purpose is to hand the repository to
    // git is the worst place to silently omit refs.
    let remotes = list_refs(&repo_root, "remotes").map_err(|e| {
        format!(
            "the remote-tracking refs could not be read, so this export would be \
             incomplete without saying so: {}",
            e
        )
    })?;
    for remote_ref in &remotes {
        if let Some(git_hash) = hash_map.get(&remote_ref.hash) {
            let ref_path = dest_path
                .join("refs")
                .join("remotes")
                .join(&remote_ref.name);
            if let Some(parent) = ref_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::write(&ref_path, format!("{}\n", git_hash))
                .map_err(|e| format!("Failed to write remote ref: {}", e))?;
            refs_exported += 1;
        }
    }

    // Write packed-refs for efficiency (Git optimization)
    let mut packed_refs = String::from("# pack-refs with: peeled fully-peeled sorted \n");
    let mut has_packed = false;
    for branch_ref in &branches {
        if let Some(git_hash) = hash_map.get(&branch_ref.hash) {
            packed_refs.push_str(&format!("{} refs/heads/{}\n", git_hash, branch_ref.name));
            has_packed = true;
        }
    }
    for tag_ref in &tags {
        if let Some(git_hash) = hash_map.get(&tag_ref.hash) {
            packed_refs.push_str(&format!("{} refs/tags/{}\n", git_hash, tag_ref.name));
            has_packed = true;
        }
    }
    if has_packed {
        fs::write(dest_path.join("packed-refs"), &packed_refs)
            .map_err(|e| format!("Failed to write packed-refs: {}", e))?;
    }

    // HEAD, which has to say what the source repository's HEAD said.
    //
    // This block was three defects wrapped around a comment that described
    // none of them.
    //
    // `read_head` resolves HEAD to a hash in both cases -- it follows the
    // symbolic ref -- so it can never answer "which branch". The test here was
    // `head.contains('/') || head.len() > 50`, meant to ask "is this a hash",
    // and the answer is *always* a hash, so every export took the detached
    // path and wrote a bare commit. Driven: a source repository on `main`,
    // with `refs/heads/main` exported correctly right beside it, produced an
    // export in which `git rev-parse --abbrev-ref HEAD` answers `HEAD` --
    // git's own spelling of detached. The comment used to read "Update HEAD to
    // point to current branch". It never did, for any repository.
    //
    // Second, when the hash could not be mapped the write was simply skipped,
    // so the destination was a directory with no HEAD file at all. That is not
    // a git repository, and the response still said `"status":"ok"`.
    //
    // Third, `unwrap_or_else(|_| "main")` was the only way the `else` branch
    // could ever be reached, since "main" is the one plausible value under 50
    // characters with no slash -- so an unreadable HEAD was the sole path to
    // the one branch that wrote a symbolic ref, and it wrote a branch name it
    // had invented.
    //
    // `get_current_branch` is the function that answers the question, and it
    // fails exactly when HEAD is detached, which is precisely the distinction
    // wanted. Same function, same reasoning as the detached-HEAD class fixed
    // earlier in this release; this is its twelfth site and the only one that
    // writes into another tool's repository format.
    match crate::core::get_current_branch(&repo_root) {
        Ok(branch) if branches.iter().any(|b| b.name == branch) => {
            fs::write(
                dest_path.join("HEAD"),
                format!("ref: refs/heads/{}\n", branch),
            )
            .map_err(|e| format!("Failed to write HEAD: {}", e))?;
        }
        Ok(branch) => {
            return Err(format!(
                "the current branch '{}' is not among the {} branch(es) that were exported, \
                 so there is no ref for the exported HEAD to name. Refusing rather than \
                 leaving a destination with no HEAD, which is not a git repository.",
                branch,
                branches.len()
            )
            .into());
        }
        Err(_) => {
            // Detached in the source, so detached in the export: a bare hash
            // is both correct and what git itself writes.
            let head = read_head(&repo_root)?;
            match hash_map.get(&head) {
                Some(git_hash) => {
                    fs::write(dest_path.join("HEAD"), format!("{}\n", git_hash))
                        .map_err(|e| format!("Failed to write HEAD: {}", e))?;
                }
                None => {
                    return Err(format!(
                        "HEAD is detached on {}, which is not among the exported objects, so \
                         there is nothing for the exported HEAD to point at. Refusing rather \
                         than leaving a destination with no HEAD, which is not a git \
                         repository.",
                        head
                    )
                    .into());
                }
            }
        }
    }

    // Copy the ignore file across as .gitignore, under whichever name it has.
    let litignore =
        crate::core::layout::first_existing(&repo_root, &crate::core::layout::IGNORE_FILES);
    let gitignore = dest_path.parent().unwrap_or(&dest_path).join(".gitignore");
    if let (Some(litignore), false) = (litignore, gitignore.exists()) {
        let _ = fs::copy(&litignore, &gitignore);
    }

    Ok(ExportGitResponse {
        warnings,
        destination: destination.clone(),
        objects_exported,
        refs_exported,
        message: format!(
            "Exported {} objects and {} refs to Git repository",
            objects_exported, refs_exported
        ),
    })
}

/// A step in the iterative post-order walk of the Lit object graph.
enum Step {
    /// Expand this object's dependencies before writing it.
    Visit(ObjectHash),
    /// Every dependency has been written; serialize and write this object.
    Emit(ObjectHash),
}

/// Export `root` and everything it references, dependencies first.
///
/// Returns the number of objects written. Objects already exported are
/// skipped, so this can be driven over every hash in the store without
/// writing anything twice. The walk is iterative rather than recursive
/// because commit chains are as deep as the repository is long.
fn export_subgraph(
    store: &ObjectStore,
    root: &ObjectHash,
    dest: &Path,
    hash_map: &mut HashMap<String, String>,
    scheduled: &mut HashSet<String>,
    warnings: &mut Vec<String>,
) -> Result<u64, crate::errors::LitError> {
    let mut exported = 0u64;
    let mut stack = vec![Step::Visit(root.clone())];

    while let Some(step) = stack.pop() {
        match step {
            Step::Visit(hash) => {
                if hash_map.contains_key(hash.as_str())
                    || !scheduled.insert(hash.as_str().to_string())
                {
                    continue;
                }
                let deps = match dependencies_of(store, &hash) {
                    Ok(Some(deps)) => deps,
                    Ok(None) => continue, // Model chunks are internal storage.
                    Err(e) => {
                        // An unreadable object stays unmapped. Anything
                        // referencing it now fails loudly in the serializers
                        // below instead of being written against a made-up
                        // hash, which would corrupt the exported repository.
                        warnings.push(format!(
                            "Object {} could not be read and was not exported: {}",
                            hash.short(),
                            e
                        ));
                        continue;
                    }
                };
                stack.push(Step::Emit(hash));
                for dep in deps {
                    stack.push(Step::Visit(dep));
                }
            }
            Step::Emit(hash) => {
                export_object(store, &hash, dest, hash_map)?;
                exported += 1;
            }
        }
    }

    Ok(exported)
}

/// The objects a given object references, all of which must be exported first.
fn dependencies_of(
    store: &ObjectStore,
    hash: &ObjectHash,
) -> Result<Option<Vec<ObjectHash>>, crate::errors::LitError> {
    Ok(Some(match store.read(hash)? {
        Object::Chunk(_) => return Ok(None),
        Object::Blob(_) | Object::Model(_) => Vec::new(),
        Object::Tree(tree) => tree.entries.iter().map(|e| e.hash.clone()).collect(),
        Object::Commit(commit) => std::iter::once(commit.tree.clone())
            .chain(commit.parents.iter().cloned())
            .collect(),
        Object::Tag(tag) => vec![tag.target.clone()],
    }))
}

/// Look up the Git hash that a referenced Lit object was exported as.
///
/// A miss means the object was never written. Substituting a placeholder here
/// would produce a Git repository whose trees and commits point at objects
/// that do not exist, so an incomplete graph is reported rather than encoded.
fn lookup_git_hash(
    hash_map: &HashMap<String, String>,
    lit_hash: &ObjectHash,
    context: &str,
) -> Result<String, crate::errors::LitError> {
    hash_map.get(lit_hash.as_str()).cloned().ok_or_else(|| {
        crate::errors::LitError::general(format!(
            "Cannot export {}: referenced object {} is missing from this repository",
            context,
            lit_hash.short()
        ))
    })
}

/// Decode a 40-character Git SHA-1 hex string into its 20 raw bytes.
fn decode_sha1(git_hex: &str) -> Result<Vec<u8>, crate::errors::LitError> {
    let bytes = hex::decode(git_hex).map_err(|e| format!("Invalid Git hash hex: {}", e))?;
    if bytes.len() != 20 {
        return Err(format!(
            "Expected a 20-byte Git SHA-1, got {} bytes from '{}'",
            bytes.len(),
            git_hex
        )
        .into());
    }
    Ok(bytes)
}

// Git hashes the uncompressed header and payload. Feed both to the hash
// and compressor as each verified chunk arrives.
struct GitBlobWriter<W: Write> {
    compressor: flate2::write::ZlibEncoder<W>,
    hash: Sha1Dc,
}

impl<W: Write> Write for GitBlobWriter<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.compressor.write(data)?;
        self.hash.update(&data[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.compressor.flush()
    }
}

/// Export a single Lit object to Git format
fn export_object(
    store: &ObjectStore,
    lit_hash: &ObjectHash,
    dest: &Path,
    hash_map: &mut HashMap<String, String>,
) -> Result<(), crate::errors::LitError> {
    let obj = store.read(lit_hash)?;

    let (type_name, content) = match &obj {
        Object::Blob(blob) => ("blob", blob.content.clone()),
        Object::Chunk(_) => return Err("Unexpected standalone model chunk".into()),
        Object::Model(model) => {
            let objects = dest.join("objects");
            let temp = tempfile::NamedTempFile::new_in(&objects).map_err(|e| e.to_string())?;
            let mut writer = GitBlobWriter {
                compressor: flate2::write::ZlibEncoder::new(temp, flate2::Compression::default()),
                hash: Sha1Dc::new(),
            };
            write!(writer, "blob {}\0", model.size).map_err(|e| e.to_string())?;
            model.copy_to(store, &mut writer)?;
            let temp = writer.compressor.finish().map_err(|e| e.to_string())?;
            let id = hex::encode(writer.hash.finalize().map_err(|e| {
                if e == ic_hash::sha1dc::COLLISION {
                    crate::errors::LitError::repository(format!(
                        "SHA-1 collision attack detected while exporting Git blob: {}",
                        e
                    ))
                } else {
                    crate::errors::LitError::encryption(format!("SHA-1 export failed: {}", e))
                }
            })?);
            let folder = objects.join(&id[..2]);
            fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            temp.persist(folder.join(&id[2..]))
                .map_err(|e| e.to_string())?;
            hash_map.insert(lit_hash.to_string(), id);
            return Ok(());
        }
        Object::Tree(tree) => {
            let content = serialize_git_tree(tree, hash_map)?;
            ("tree", content)
        }
        Object::Commit(commit) => {
            let content = serialize_git_commit(commit, hash_map)?;
            ("commit", content)
        }
        Object::Tag(tag) => {
            let content = serialize_git_tag(tag, hash_map)?;
            ("tag", content)
        }
    };

    // Compute Git SHA-1 with collision detection
    let header = format!("{} {}\0", type_name, content.len());
    let mut sha1 = Sha1Dc::new();
    sha1.update(header.as_bytes());
    sha1.update(&content);
    let git_hash = hex::encode(sha1.finalize().map_err(|e| {
        if e == ic_hash::sha1dc::COLLISION {
            crate::errors::LitError::repository(format!(
                "SHA-1 collision attack detected while exporting Git {}: {}",
                type_name, e
            ))
        } else {
            crate::errors::LitError::encryption(format!("SHA-1 export failed: {}", e))
        }
    })?);

    // Write as loose Git object
    let obj_dir = dest.join("objects").join(&git_hash[..2]);
    let obj_path = obj_dir.join(&git_hash[2..]);
    fs::create_dir_all(&obj_dir).map_err(|e| format!("Failed to create object dir: {}", e))?;

    let mut raw = Vec::new();
    raw.extend_from_slice(header.as_bytes());
    raw.extend_from_slice(&content);

    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(&raw)
        .map_err(|e| format!("Compress error: {}", e))?;
    let compressed = encoder
        .finish()
        .map_err(|e| format!("Compress finish error: {}", e))?;

    fs::write(&obj_path, &compressed).map_err(|e| format!("Failed to write object: {}", e))?;

    hash_map.insert(lit_hash.as_str().to_string(), git_hash);
    Ok(())
}

/// Serialize a Lit tree into Git tree binary format
fn serialize_git_tree(
    tree: &crate::core::Tree,
    hash_map: &HashMap<String, String>,
) -> Result<Vec<u8>, crate::errors::LitError> {
    let mut buf = Vec::new();
    for entry in &tree.entries {
        // mode SP name NUL sha1-bytes
        buf.extend_from_slice(entry.mode.as_bytes());
        buf.push(b' ');
        buf.extend_from_slice(entry.name.as_bytes());
        buf.push(0);

        // Git stores the referenced object's SHA-1 as 20 raw bytes.
        let git_hex = lookup_git_hash(
            hash_map,
            &entry.hash,
            &format!("tree entry '{}'", entry.name),
        )?;
        buf.extend_from_slice(&decode_sha1(&git_hex)?);
    }
    Ok(buf)
}

/// Serialize a Lit commit into Git commit text format
fn serialize_git_commit(
    commit: &crate::core::Commit,
    hash_map: &HashMap<String, String>,
) -> Result<Vec<u8>, crate::errors::LitError> {
    let mut lines = Vec::new();

    // tree
    let tree_hash = lookup_git_hash(hash_map, &commit.tree, "commit tree")?;
    lines.push(format!("tree {}", tree_hash));

    // parents
    for parent in &commit.parents {
        let parent_hash = lookup_git_hash(hash_map, parent, "commit parent")?;
        lines.push(format!("parent {}", parent_hash));
    }

    // author and committer. A commit imported from Git carries the offset it
    // was written with; Lit's own commits are UTC.
    let timezone = commit.timezone.as_deref().unwrap_or("+0000");
    lines.push(format!(
        "author {} {} {}",
        commit.author, commit.timestamp, timezone
    ));
    lines.push(format!(
        "committer {} {} {}",
        commit.committer, commit.timestamp, timezone
    ));

    // Lit metadata as Git notes (appended to message)
    let mut message = commit.message.clone();
    if let Some(ref meta) = commit.metadata {
        message.push_str(&format!("\n\nLit-Metadata: {}", meta));
    }

    lines.push(String::new()); // empty line before message
    lines.push(message);

    Ok(lines.join("\n").into_bytes())
}

/// Serialize a Lit tag into Git tag text format
fn serialize_git_tag(
    tag: &crate::core::Tag,
    hash_map: &HashMap<String, String>,
) -> Result<Vec<u8>, crate::errors::LitError> {
    let target_hash = lookup_git_hash(hash_map, &tag.target, "tag target")?;

    // As for commits, a tag imported from Git carries the offset it was
    // written with; Lit's own tags are UTC.
    let timezone = tag.timezone.as_deref().unwrap_or("+0000");

    let mut lines = Vec::new();
    lines.push(format!("object {}", target_hash));
    lines.push(format!("type {}", tag.target_type));
    lines.push(format!("tag {}", tag.tag_name));
    lines.push(format!(
        "tagger {} {} {}",
        tag.tagger, tag.timestamp, timezone
    ));
    lines.push(String::new());
    lines.push(tag.message.clone());

    Ok(lines.join("\n").into_bytes())
}
