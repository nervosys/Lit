/// File-based transport for local and file:// repositories
///
/// Handles object and ref transfer between local repositories.
/// Supports direct paths and file:// URLs. For HTTPS, SSH, and lit://
/// URLs, delegates to the corresponding transport module.
use crate::core::{Object, ObjectHash};
use crate::storage::ObjectStore;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

/// Transport protocol type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Local,
    Https,
    Ssh,
    Lit,
    /// A `<scheme>://` URL whose scheme this tool has no transport for.
    ///
    /// This used to be `Local`, because `Local` was the `else` arm.
    Unsupported,
}

/// The `<scheme>` of a `<scheme>://` URL, if it has a well-formed one.
///
/// A bare filesystem path has no `://` and so has no scheme: `E:/repos/x`,
/// `../other-repo` and `\\server\share\repo` all answer `None` and stay
/// local. So does `user@host:path`, the SCP form, which `is_ssh_url` claims
/// before this is reached.
pub fn url_scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
    {
        return None;
    }
    Some(scheme)
}

/// Detect the transport protocol from a URL.
///
/// `Local` is now chosen *positively*. It used to be the `else` arm, which
/// meant any scheme this tool does not handle was classified as a local
/// filesystem path: `resolve_path` then did `PathBuf::from("gopher://host/p")`
/// and `canonicalize()`, so the failure arrived as "Cannot resolve remote
/// path", which has no `suggestions()` arm and therefore reached the caller as
/// `"message":"Operation failed"`.
///
/// Driven: `remote add weird gopher://192.168.1.50/repo` returned
/// `"status":"ok"` and the remote was listed by `remote list`. The first sign
/// of trouble came at `fetch`, as an opaque `GENERAL_ERROR` -- a remote
/// recorded at one moment and discovered to be unusable at another, with
/// nothing in between saying why. A typo like `htps://` or `ironvc://` took
/// the same path.
///
/// A scheme is only ever matched here, never guessed at: `file://` is local
/// because `resolve_path` strips it, a bare path is local because it has no
/// scheme at all, and anything else with a `scheme://` is
/// [`TransportKind::Unsupported`].
pub fn detect_transport(url: &str) -> TransportKind {
    if crate::network::https::is_https_url(url) {
        TransportKind::Https
    } else if crate::network::ssh::is_ssh_url(url) {
        TransportKind::Ssh
    } else if crate::network::lit_protocol::is_lit_url(url) {
        TransportKind::Lit
    } else if url.starts_with("file://") {
        TransportKind::Local
    } else if url_scheme(url).is_some() {
        TransportKind::Unsupported
    } else {
        TransportKind::Local
    }
}

/// Refuse a URL whose scheme has no transport, naming the ones that do.
pub fn refuse_unsupported_scheme(url: &str) -> String {
    format!(
        "'{}' uses the scheme '{}://', which this tool has no transport for, so it could \
         never be fetched from or pushed to. The schemes it does have are ironvcs:// and \
         lit:// (the same protocol under two names), https://, http://, ssh://, file://, \
         the SCP form user@host:path, and a plain filesystem path with no scheme at all. \
         Nothing was recorded.",
        url,
        url_scheme(url).unwrap_or("")
    )
}

/// Validate and resolve a remote URL, returning a local path for file-based
/// transports. For network transports (HTTPS, SSH, lit://), use
/// `RemoteRepo::open()` instead — this function only resolves local paths.
pub fn resolve_url(url: &str) -> Result<PathBuf, String> {
    match detect_transport(url) {
        TransportKind::Local => resolve_path(url),
        TransportKind::Https => Err(format!(
            "HTTPS URLs cannot be resolved to a local path. \
             Use RemoteRepo::open() for '{}' instead.",
            url
        )),
        TransportKind::Ssh => Err(format!(
            "SSH URLs cannot be resolved to a local path. \
             Use RemoteRepo::open() for '{}' instead.",
            url
        )),
        TransportKind::Lit => Err(format!(
            "lit:// URLs cannot be resolved to a local path. \
             Use RemoteRepo::open() for '{}' instead.",
            url
        )),
        TransportKind::Unsupported => Err(refuse_unsupported_scheme(url)),
    }
}

/// Resolve a remote URL to a local path
pub fn resolve_path(url: &str) -> Result<PathBuf, String> {
    let path = if let Some(stripped) = url.strip_prefix("file://") {
        PathBuf::from(stripped)
    } else {
        PathBuf::from(url)
    };

    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Cannot resolve remote path '{}': {}", url, e))?;

    if !crate::core::layout::metadata_dir(&canonical).exists() {
        return Err(format!(
            "'{}' does not appear to be an IronVCS repository",
            canonical.display()
        ));
    }

    Ok(canonical)
}

/// Find all objects reachable from a commit (commits, trees, blobs).
pub fn walk_commit_graph(
    store: &ObjectStore,
    start: &ObjectHash,
    known: &HashSet<String>,
) -> Result<Vec<ObjectHash>, String> {
    walk_commit_graph_depth(store, start, known, None)
}

/// Find all objects reachable from `start`, optionally bounding commit ancestry
/// to `max_depth` commits (shallow clone semantics).
///
/// When `max_depth` is `Some(d)` (`d >= 1`), BFS traversal ensures each
/// reachable commit within `d` commits of `start` downloads its full tree,
/// blob, and chunk closure while stopping before the parents of commits at
/// depth `d`.
pub fn walk_commit_graph_depth(
    store: &ObjectStore,
    start: &ObjectHash,
    known: &HashSet<String>,
    max_depth: Option<usize>,
) -> Result<Vec<ObjectHash>, String> {
    if max_depth == Some(0) {
        return Err("Clone depth must be at least 1".to_string());
    }

    let mut queue: VecDeque<(ObjectHash, Option<usize>)> = VecDeque::new();
    queue.push_back((start.clone(), max_depth));

    // Track visited non-commit objects and best remaining depth per commit.
    let mut visited_non_commit: HashSet<String> = known.clone();
    let mut best_commit_rem: HashMap<String, usize> = HashMap::new();
    let mut emitted: HashSet<String> = known.clone();
    let mut result = Vec::new();

    while let Some((hash, rem)) = queue.pop_front() {
        let key = hash.as_str();
        if known.contains(key) {
            continue;
        }
        if rem.is_none() && visited_non_commit.contains(key) {
            continue;
        }
        if let Some(cur_rem) = rem {
            if best_commit_rem
                .get(key)
                .is_some_and(|&prev| prev >= cur_rem)
            {
                continue;
            }
        }

        let obj = store.read(&hash)?;
        if emitted.insert(key.to_string()) {
            result.push(hash.clone());
        }

        match &obj {
            Object::Commit(commit) => {
                if let Some(cur_rem) = rem {
                    best_commit_rem.insert(key.to_string(), cur_rem);
                } else {
                    visited_non_commit.insert(key.to_string());
                }

                // Every included commit requires its complete tree/blob closure.
                queue.push_back((commit.tree.clone(), None));

                match rem {
                    None => {
                        for parent in &commit.parents {
                            queue.push_back((parent.clone(), None));
                        }
                    }
                    Some(r) if r > 1 => {
                        for parent in &commit.parents {
                            queue.push_back((parent.clone(), Some(r - 1)));
                        }
                    }
                    Some(_) => {
                        // Shallow boundary reached: do not traverse parents.
                    }
                }
            }
            Object::Tree(tree) => {
                visited_non_commit.insert(key.to_string());
                for entry in &tree.entries {
                    queue.push_back((entry.hash.clone(), None));
                }
            }
            Object::Tag(tag) => {
                if let Some(cur_rem) = rem {
                    best_commit_rem.insert(key.to_string(), cur_rem);
                } else {
                    visited_non_commit.insert(key.to_string());
                }
                queue.push_back((tag.target.clone(), rem));
            }
            Object::Model(model) => {
                visited_non_commit.insert(key.to_string());
                for chunk in &model.chunks {
                    queue.push_back((chunk.clone(), None));
                }
            }
            Object::Blob(_) | Object::Chunk(_) => {
                visited_non_commit.insert(key.to_string());
            }
        }
    }

    Ok(result)
}

/// Read shallow boundary commit hashes recorded in `<metadata_dir>/shallow`.
pub fn read_shallow_commits(repo_path: &Path) -> HashSet<String> {
    let path = crate::core::layout::metadata_dir(repo_path).join("shallow");
    let Ok(content) = fs::read_to_string(path) else {
        return HashSet::new();
    };
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// Record shallow boundary commit hashes in `<metadata_dir>/shallow`.
pub fn write_shallow_commits(repo_path: &Path, commits: &[String]) -> Result<(), String> {
    let path = crate::core::layout::metadata_dir(repo_path).join("shallow");
    if commits.is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    let mut unique: Vec<&str> = commits.iter().map(String::as_str).collect();
    unique.sort_unstable();
    unique.dedup();
    let mut body = unique.join("\n");
    body.push('\n');
    fs::write(&path, body).map_err(|e| format!("Failed to write shallow file: {}", e))
}

/// Copy objects from source store to destination store, skipping those already present
pub fn transfer_objects(
    src_store: &ObjectStore,
    dst_store: &ObjectStore,
    objects: &[ObjectHash],
) -> Result<usize, String> {
    let mut count = 0;
    for hash in objects {
        if !dst_store.exists(hash) {
            let obj = src_store.read(hash)?;
            dst_store.write_existing(&obj, hash.as_str())?;
            count += 1;
        }
    }
    Ok(count)
}

/// List all ref hashes that a destination already has (for negotiation)
pub fn collect_known_hashes(repo_path: &Path) -> HashSet<String> {
    let mut known = HashSet::new();

    // Collect from heads
    if let Ok(refs) = crate::core::refs::list_refs(repo_path, "heads") {
        for r in refs {
            known.insert(r.hash);
        }
    }

    // Collect from remotes
    let remotes_dir = crate::core::layout::metadata_dir(repo_path)
        .join("refs")
        .join("remotes");
    if remotes_dir.exists() {
        if let Ok(entries) = fs::read_dir(&remotes_dir) {
            for entry in entries.flatten() {
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    let remote_name = entry.file_name().to_string_lossy().to_string();
                    if let Ok(refs) =
                        crate::core::refs::list_refs(repo_path, &format!("remotes/{}", remote_name))
                    {
                        for r in refs {
                            known.insert(r.hash);
                        }
                    }
                }
            }
        }
    }

    known
}

/// Read a remote's ref (branch tip)
/// Does a `read_branch_ref` error mean the remote simply does not have the
/// branch, as opposed to the branch being unreadable?
///
/// All four transports report absence as an `Err(String)` and each words it
/// differently, which is why `push` reached for `.ok()` and lost the
/// distinction. The four shapes are pinned by a test inside each transport's
/// own module, so a producer cannot reword its 404 without failing in the
/// file where that wording lives.
pub fn ref_error_means_absent(err: &str) -> bool {
    // file:// remote, via core::refs::read_ref
    err.contains("not found")
        // https
        || err.contains("HTTP 404")
        // ssh and lit://, both of which parenthesise the status
        || err.contains("(404)")
}

pub fn read_remote_ref(remote_path: &Path, branch: &str) -> Result<String, String> {
    crate::core::refs::read_ref(remote_path, &format!("heads/{}", branch))
}

/// List all branches on a remote
pub fn list_remote_branches(remote_path: &Path) -> Result<Vec<(String, String)>, String> {
    let refs = crate::core::refs::list_refs(remote_path, "heads")?;
    Ok(refs.into_iter().map(|r| (r.name, r.hash)).collect())
}

/// Update a remote-tracking ref
pub fn update_remote_tracking_ref(
    repo_path: &Path,
    remote_name: &str,
    branch: &str,
    hash: &str,
) -> Result<(), String> {
    crate::core::refs::write_ref(
        repo_path,
        &format!("remotes/{}/{}", remote_name, branch),
        hash,
    )
}

/// Update a ref on the remote repository
pub fn update_remote_branch_ref(
    remote_path: &Path,
    branch: &str,
    hash: &str,
) -> Result<(), String> {
    crate::core::refs::write_ref(remote_path, &format!("heads/{}", branch), hash)
}

/// Check if a push would be a fast-forward
pub fn is_fast_forward_push(
    store: &ObjectStore,
    new_hash: &ObjectHash,
    old_hash: &ObjectHash,
) -> Result<bool, String> {
    crate::core::merge::is_ancestor(store, old_hash, new_hash)
}

/// Read HEAD from a remote repo (for clone)
pub fn read_remote_head(remote_path: &Path) -> Result<String, String> {
    let head_path = crate::core::layout::metadata_dir(remote_path).join("HEAD");
    if !head_path.exists() {
        return Err("Remote HEAD not found".to_string());
    }
    let content =
        fs::read_to_string(&head_path).map_err(|e| format!("Failed to read remote HEAD: {}", e))?;
    Ok(content.trim().to_string())
}

// ── RemoteRepo — unified abstraction for file and HTTP remotes ──

/// A reference on a remote (name + hash)
#[derive(Debug, Clone)]
pub struct RemoteRef {
    pub kind: String,
    pub name: String,
    pub hash: String,
}

/// A remote repository that can be accessed via filesystem, HTTP, SSH, or lit://
pub enum RemoteRepo {
    File {
        path: PathBuf,
    },
    Http {
        base_url: String,
        token: Option<String>,
    },
    Ssh {
        pipe: RefCell<crate::network::ssh::SshPipe>,
    },
    Lit {
        conn: RefCell<crate::network::lit_protocol::LitConnection>,
    },
}

impl RemoteRepo {
    /// Create a RemoteRepo from a URL, auto-detecting transport type
    pub fn open(url: &str) -> Result<Self, String> {
        match detect_transport(url) {
            TransportKind::Local => {
                let path = resolve_path(url)?;
                Ok(RemoteRepo::File { path })
            }
            TransportKind::Https => {
                // Strip trailing slash
                let base = url.trim_end_matches('/').to_string();
                // Check for token in IRONVCS_TOKEN env var
                let token = std::env::var("IRONVCS_TOKEN").ok();
                Ok(RemoteRepo::Http {
                    base_url: base,
                    token,
                })
            }
            TransportKind::Ssh => {
                let parsed = crate::network::ssh::parse_ssh_url(url)?;
                let pipe = crate::network::ssh::SshPipe::open(&parsed)?;
                Ok(RemoteRepo::Ssh {
                    pipe: RefCell::new(pipe),
                })
            }
            TransportKind::Lit => {
                let parsed = crate::network::lit_protocol::parse_lit_url(url)?;
                let conn = crate::network::lit_protocol::LitConnection::open(&parsed)?;
                Ok(RemoteRepo::Lit {
                    conn: RefCell::new(conn),
                })
            }
            TransportKind::Unsupported => Err(refuse_unsupported_scheme(url)),
        }
    }

    /// List refs (branches and/or tags) on the remote
    pub fn list_refs(&self, kind: &str) -> Result<Vec<RemoteRef>, String> {
        match self {
            RemoteRepo::File { path } => {
                let mut result = Vec::new();
                if kind == "all" || kind == "heads" {
                    if let Ok(refs) = crate::core::refs::list_refs(path, "heads") {
                        for r in refs {
                            result.push(RemoteRef {
                                kind: "heads".into(),
                                name: r.name,
                                hash: r.hash,
                            });
                        }
                    }
                }
                if kind == "all" || kind == "tags" {
                    if let Ok(refs) = crate::core::refs::list_refs(path, "tags") {
                        for r in refs {
                            result.push(RemoteRef {
                                kind: "tags".into(),
                                name: r.name,
                                hash: r.hash,
                            });
                        }
                    }
                }
                Ok(result)
            }
            RemoteRepo::Http { base_url, token } => {
                crate::network::https::list_refs_http(base_url, kind, token.as_deref())
            }
            RemoteRepo::Ssh { pipe } => {
                crate::network::ssh::list_refs_ssh(&mut pipe.borrow_mut(), kind)
            }
            RemoteRepo::Lit { conn } => {
                crate::network::lit_protocol::list_refs_lit(&mut conn.borrow_mut(), kind)
            }
        }
    }

    /// List branches on the remote (convenience method)
    pub fn list_branches(&self) -> Result<Vec<(String, String)>, String> {
        let refs = self.list_refs("heads")?;
        Ok(refs.into_iter().map(|r| (r.name, r.hash)).collect())
    }

    /// Read a branch ref on the remote
    /// Read a branch ref, distinguishing "the remote does not have this
    /// branch" from "the branch could not be read".
    ///
    /// `push` needs that distinction and `.ok()` destroyed it: a read error
    /// became `None`, `None` meant "the remote has no such branch", and that
    /// skipped the fast-forward check entirely. For a `file://` remote the
    /// check in `push` is the only protection there is, because
    /// `update_remote_branch_ref` ignores `force` -- so an unreadable remote
    /// ref silently overwrote remote history.
    pub fn read_branch_ref_optional(&self, branch: &str) -> Result<Option<String>, String> {
        match self.read_branch_ref(branch) {
            Ok(hash) => Ok(Some(hash)),
            Err(e) if ref_error_means_absent(&e) => Ok(None),
            Err(e) => Err(format!(
                "The branch '{}' could not be read on the remote ({}), so it is not known \
                 whether the remote already has it. Refusing rather than treating it as a \
                 new branch: a push that skips the fast-forward check can overwrite remote \
                 history.",
                branch, e
            )),
        }
    }

    pub fn read_branch_ref(&self, branch: &str) -> Result<String, String> {
        match self {
            RemoteRepo::File { path } => read_remote_ref(path, branch),
            RemoteRepo::Http { base_url, token } => {
                crate::network::https::read_ref_http(base_url, branch, token.as_deref())
            }
            RemoteRepo::Ssh { pipe } => {
                crate::network::ssh::read_ref_ssh(&mut pipe.borrow_mut(), branch)
            }
            RemoteRepo::Lit { conn } => {
                crate::network::lit_protocol::read_ref_lit(&mut conn.borrow_mut(), branch)
            }
        }
    }

    /// Read HEAD from the remote
    pub fn read_head(&self) -> Result<String, String> {
        match self {
            RemoteRepo::File { path } => read_remote_head(path),
            RemoteRepo::Http { base_url, token } => {
                crate::network::https::read_head_http(base_url, token.as_deref())
            }
            RemoteRepo::Ssh { pipe } => crate::network::ssh::read_head_ssh(&mut pipe.borrow_mut()),
            RemoteRepo::Lit { conn } => {
                crate::network::lit_protocol::read_head_lit(&mut conn.borrow_mut())
            }
        }
    }

    /// Update a branch ref on the remote
    pub fn update_branch_ref(&self, branch: &str, hash: &str, force: bool) -> Result<(), String> {
        match self {
            RemoteRepo::File { path } => update_remote_branch_ref(path, branch, hash),
            RemoteRepo::Http { base_url, token } => crate::network::https::update_ref_http(
                base_url,
                branch,
                hash,
                force,
                token.as_deref(),
            ),
            RemoteRepo::Ssh { pipe } => {
                crate::network::ssh::update_ref_ssh(&mut pipe.borrow_mut(), branch, hash, force)
            }
            RemoteRepo::Lit { conn } => crate::network::lit_protocol::update_ref_lit(
                &mut conn.borrow_mut(),
                branch,
                hash,
                force,
            ),
        }
    }

    /// Negotiate which objects need to be transferred (returns hashes of needed objects)
    pub fn negotiate_download(
        &self,
        local_store: &ObjectStore,
        wants: &[String],
    ) -> Result<Vec<ObjectHash>, String> {
        self.negotiate_download_with_depth(local_store, wants, None)
    }

    /// Negotiate which objects need to be transferred with an optional commit
    /// ancestry depth limit (`Some(d)` for shallow clones, `d >= 1`).
    pub fn negotiate_download_with_depth(
        &self,
        local_store: &ObjectStore,
        wants: &[String],
        depth: Option<usize>,
    ) -> Result<Vec<ObjectHash>, String> {
        match self {
            RemoteRepo::File { path } => {
                let remote_store = ObjectStore::new(path);
                let known = collect_known_hashes_from_store(local_store);
                let mut all = Vec::new();
                for want in wants {
                    let hash = ObjectHash::from_hex(want.clone());
                    let needed = walk_commit_graph_depth(&remote_store, &hash, &known, depth)?;
                    for h in needed {
                        if !all.iter().any(|x: &ObjectHash| x.as_str() == h.as_str()) {
                            all.push(h);
                        }
                    }
                }
                Ok(all)
            }
            RemoteRepo::Http { base_url, token } => {
                let known = collect_known_hashes_from_store(local_store);
                let haves: Vec<String> = known.into_iter().collect();
                crate::network::https::negotiate_http_with_depth(
                    base_url,
                    wants,
                    &haves,
                    depth,
                    token.as_deref(),
                )
            }
            RemoteRepo::Ssh { pipe } => {
                let known = collect_known_hashes_from_store(local_store);
                let haves: Vec<String> = known.into_iter().collect();
                crate::network::ssh::negotiate_ssh_with_depth(
                    &mut pipe.borrow_mut(),
                    wants,
                    &haves,
                    depth,
                )
            }
            RemoteRepo::Lit { conn } => {
                let known = collect_known_hashes_from_store(local_store);
                let haves: Vec<String> = known.into_iter().collect();
                crate::network::lit_protocol::negotiate_lit_with_depth(
                    &mut conn.borrow_mut(),
                    wants,
                    &haves,
                    depth,
                )
            }
        }
    }

    /// Download objects from remote into local store
    pub fn download_objects(
        &self,
        local_store: &ObjectStore,
        hashes: &[ObjectHash],
    ) -> Result<usize, String> {
        match self {
            RemoteRepo::File { path } => {
                let remote_store = ObjectStore::new(path);
                transfer_objects(&remote_store, local_store, hashes)
            }
            RemoteRepo::Http { base_url, token } => crate::network::https::download_objects_http(
                base_url,
                local_store,
                hashes,
                token.as_deref(),
            ),
            RemoteRepo::Ssh { pipe } => crate::network::ssh::download_objects_ssh(
                &mut pipe.borrow_mut(),
                local_store,
                hashes,
            ),
            RemoteRepo::Lit { conn } => crate::network::lit_protocol::download_objects_lit(
                &mut conn.borrow_mut(),
                local_store,
                hashes,
            ),
        }
    }

    /// Upload objects from local store to remote
    pub fn upload_objects(
        &self,
        local_store: &ObjectStore,
        hashes: &[ObjectHash],
    ) -> Result<usize, String> {
        match self {
            RemoteRepo::File { path } => {
                let remote_store = ObjectStore::new(path);
                transfer_objects(local_store, &remote_store, hashes)
            }
            RemoteRepo::Http { base_url, token } => crate::network::https::upload_objects_http(
                base_url,
                local_store,
                hashes,
                token.as_deref(),
            ),
            RemoteRepo::Ssh { pipe } => {
                crate::network::ssh::upload_objects_ssh(&mut pipe.borrow_mut(), local_store, hashes)
            }
            RemoteRepo::Lit { conn } => crate::network::lit_protocol::upload_objects_lit(
                &mut conn.borrow_mut(),
                local_store,
                hashes,
            ),
        }
    }

    /// Negotiate which objects need to be uploaded (walk local graph, exclude known remote objects)
    pub fn negotiate_upload(
        &self,
        local_store: &ObjectStore,
        wants: &[String],
        remote_has: &HashSet<String>,
    ) -> Result<Vec<ObjectHash>, String> {
        let mut all = Vec::new();
        for want in wants {
            let hash = ObjectHash::from_hex(want.clone());
            let needed = walk_commit_graph(local_store, &hash, remote_has)?;
            for h in needed {
                if !all.iter().any(|x: &ObjectHash| x.as_str() == h.as_str()) {
                    all.push(h);
                }
            }
        }
        Ok(all)
    }

    /// Check if a push would be fast-forward
    pub fn check_fast_forward(
        &self,
        local_store: &ObjectStore,
        new_hash: &ObjectHash,
        old_hash: &ObjectHash,
    ) -> Result<bool, String> {
        // For both file and HTTP, we check locally since we should have
        // downloaded the remote's objects first (or they share an ancestor)
        is_fast_forward_push(local_store, new_hash, old_hash)
    }
}

/// Collect known hashes from a local ObjectStore (for negotiation)
fn collect_known_hashes_from_store(store: &ObjectStore) -> HashSet<String> {
    store
        .list()
        .unwrap_or_default()
        .into_iter()
        .map(|h| h.as_str().to_string())
        .collect()
}

#[cfg(test)]
mod transport_kind_tests {
    use super::*;

    #[test]
    fn an_unknown_scheme_is_not_a_local_path() {
        // `Local` used to be the `else` arm, so every one of these was
        // classified as a filesystem path and failed later, opaquely.
        for url in [
            "gopher://192.168.1.50/repo",
            "ftp://example.com/repo",
            "s3://bucket/repo",
            "htps://example.com/repo",
            "ironvc://example.com/repo",
        ] {
            assert_eq!(
                detect_transport(url),
                TransportKind::Unsupported,
                "{} must not be taken for a local path",
                url
            );
        }
    }

    #[test]
    fn the_schemes_with_transports_are_still_detected() {
        assert_eq!(detect_transport("https://e.com/r"), TransportKind::Https);
        assert_eq!(detect_transport("http://e.com/r"), TransportKind::Https);
        assert_eq!(detect_transport("ssh://e.com/r"), TransportKind::Ssh);
        assert_eq!(detect_transport("git@e.com:r"), TransportKind::Ssh);
        assert_eq!(detect_transport("ironvcs://e.com/r"), TransportKind::Lit);
        assert_eq!(detect_transport("lit://e.com/r"), TransportKind::Lit);
        assert_eq!(detect_transport("file:///tmp/r"), TransportKind::Local);
    }

    #[test]
    fn a_path_without_a_scheme_is_still_local() {
        // The reason `Local` could not simply become an error: these are
        // legitimate remotes and none of them has a scheme.
        for url in [
            "../other-repo",
            "/srv/repos/thing",
            "E:/repos/thing",
            r"\\server\share\repo",
            "relative/path",
        ] {
            assert_eq!(
                detect_transport(url),
                TransportKind::Local,
                "{} is a path and must stay local",
                url
            );
        }
    }

    #[test]
    fn the_refusal_names_the_scheme_and_the_alternatives() {
        let msg = refuse_unsupported_scheme("gopher://host/repo");
        assert!(msg.contains("gopher://"), "names the scheme: {}", msg);
        assert!(
            msg.contains("ironvcs://"),
            "names the native scheme: {}",
            msg
        );
        assert!(msg.contains("Nothing was recorded"), "says so: {}", msg);
    }

    #[test]
    fn url_scheme_only_matches_a_well_formed_scheme() {
        assert_eq!(url_scheme("gopher://h/p"), Some("gopher"));
        assert_eq!(url_scheme("git+ssh://h/p"), Some("git+ssh"));
        assert_eq!(url_scheme("../path"), None);
        assert_eq!(url_scheme("E:/path"), None);
        assert_eq!(url_scheme("://nohost"), None);
        assert_eq!(url_scheme("has space://h/p"), None);
    }
}

#[cfg(test)]
mod absence_wording_tests {
    use super::ref_error_means_absent;

    /// The `file://` half of the classifier, pinned against the real error
    /// `core::refs::read_ref` produces for a ref that is not there. No
    /// filesystem is touched: the path does not exist, which is the case
    /// under test.
    #[test]
    fn a_missing_file_ref_reads_as_absent() {
        let err = crate::core::refs::read_ref(
            std::path::Path::new("Z:/nonexistent-ironvcs-root-for-tests"),
            "heads/main",
        )
        .expect_err("a ref under a path that does not exist cannot be read");
        assert!(ref_error_means_absent(&err), "{}", err);
    }

    /// The point of the classifier is the negative case: anything that is not
    /// absence must propagate, because `push` skips the fast-forward check on
    /// absence and that check is a `file://` remote's only protection.
    #[test]
    fn an_unreadable_ref_does_not_read_as_absent() {
        for err in [
            "Failed to read reference: permission denied",
            "Invalid UTF-8 in decrypted reference: invalid utf-8 sequence",
            "Failed to lock encryption manager",
            "Connection error: connection reset by peer",
        ] {
            assert!(!ref_error_means_absent(err), "{}", err);
        }
    }
}
