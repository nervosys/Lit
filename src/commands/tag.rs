use crate::core::{find_repo_root, read_head, read_ref, write_ref, Object, ObjectHash, Tag};
use crate::response::TagResponse;
use crate::storage::ObjectStore;

#[allow(clippy::too_many_arguments)]
pub fn execute(
    name: Option<String>,
    message: Option<String>,
    annotate: bool,
    delete: bool,
    sign: bool,
    verify: bool,
    list: bool,
    commit: Option<String>,
) -> Result<TagResponse, crate::errors::LitError> {
    execute_at(
        find_repo_root()?,
        name,
        message,
        annotate,
        delete,
        sign,
        verify,
        list,
        commit,
    )
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
#[allow(clippy::too_many_arguments)]
pub fn execute_at(
    repo_root: std::path::PathBuf,
    name: Option<String>,
    message: Option<String>,
    annotate: bool,
    delete: bool,
    sign: bool,
    verify: bool,
    list: bool,
    commit: Option<String>,
) -> Result<TagResponse, crate::errors::LitError> {
    // List tags: `lit tag` with no args, or `lit tag --list`
    if list || (name.is_none() && !delete && !verify) {
        return list_tags(&repo_root);
    }

    let tag_name = name.ok_or("Tag name is required")?;

    if delete {
        crate::identity::ucan::authorize_action(&repo_root, &format!("tag:{}", tag_name), "tag")?;
        return delete_tag(&repo_root, &tag_name);
    }

    if verify {
        return verify_tag(&repo_root, &tag_name);
    }

    crate::identity::ucan::authorize_action(&repo_root, &format!("tag:{}", tag_name), "tag")?;

    // Create tag
    let target_hash = resolve_target(&repo_root, commit)?;

    if annotate || sign || message.is_some() {
        create_annotated_tag(&repo_root, &tag_name, &target_hash, message, sign)
    } else {
        create_lightweight_tag(&repo_root, &tag_name, &target_hash)
    }
}

fn resolve_target(
    repo_root: &std::path::Path,
    commit: Option<String>,
) -> Result<String, crate::errors::LitError> {
    match commit {
        Some(rev) => {
            // Try as branch ref first, then as raw hash
            read_ref(repo_root, &format!("heads/{}", rev))
                .or_else(|_| read_ref(repo_root, &format!("tags/{}", rev)))
                .or_else(|_| {
                    // Verify it looks like a hash
                    if rev.len() >= 16 && rev.chars().all(|c| c.is_ascii_hexdigit()) {
                        Ok(rev)
                    } else {
                        Err(format!("Cannot resolve '{}' to a commit", rev).into())
                    }
                })
        }
        None => Ok(read_head(repo_root)?),
    }
}

fn create_lightweight_tag(
    repo_root: &std::path::Path,
    tag_name: &str,
    target_hash: &str,
) -> Result<TagResponse, crate::errors::LitError> {
    // Check tag doesn't already exist
    if crate::core::refs::read_ref(repo_root, &format!("tags/{}", tag_name)).is_ok() {
        return Err(format!("tag '{}' already exists", tag_name).into());
    }

    write_ref(repo_root, &format!("tags/{}", tag_name), target_hash)?;

    Ok(TagResponse::Create {
        name: tag_name.to_string(),
        hash: target_hash.to_string(),
        annotated: false,
        signed: false,
        message: format!("Created lightweight tag '{}'", tag_name),
    })
}

fn create_annotated_tag(
    repo_root: &std::path::Path,
    tag_name: &str,
    target_hash: &str,
    message: Option<String>,
    sign: bool,
) -> Result<TagResponse, crate::errors::LitError> {
    // Check tag doesn't already exist
    if crate::core::refs::read_ref(repo_root, &format!("tags/{}", tag_name)).is_ok() {
        return Err(format!("tag '{}' already exists", tag_name).into());
    }

    let tagger = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "Unknown".to_string());

    let msg = message.unwrap_or_default();
    let store = ObjectStore::new(repo_root);

    let mut tag = Tag::new(
        ObjectHash::from_hex(target_hash.to_string()),
        "commit".to_string(),
        tag_name.to_string(),
        tagger,
        msg,
    );

    if sign {
        let keypair = crate::crypto::signatures::PQKeyPair::generate().map_err(|e| {
            crate::errors::LitError::General(format!("Failed to generate signing key: {}", e))
        })?;
        tag.sign(&keypair)
            .map_err(|e| crate::errors::LitError::General(format!("Failed to sign tag: {}", e)))?;
    }

    let tag_obj = Object::Tag(tag);
    let tag_hash = store.write(&tag_obj)?;

    write_ref(repo_root, &format!("tags/{}", tag_name), tag_hash.as_str())?;

    Ok(TagResponse::Create {
        name: tag_name.to_string(),
        hash: tag_hash.as_str().to_string(),
        annotated: true,
        signed: sign,
        message: if sign {
            format!("Created signed tag '{}' (PQ: ML-DSA-87)", tag_name)
        } else {
            format!("Created annotated tag '{}'", tag_name)
        },
    })
}

fn list_tags(repo_root: &std::path::Path) -> Result<TagResponse, crate::errors::LitError> {
    let refs = crate::core::refs::list_refs(repo_root, "tags")?;
    let tags: Vec<String> = refs.into_iter().map(|r| r.name).collect();
    Ok(TagResponse::List { tags })
}

fn delete_tag(
    repo_root: &std::path::Path,
    tag_name: &str,
) -> Result<TagResponse, crate::errors::LitError> {
    crate::core::refs::delete_ref(repo_root, &format!("tags/{}", tag_name))?;
    Ok(TagResponse::Delete {
        name: tag_name.to_string(),
        message: format!("Deleted tag '{}'", tag_name),
    })
}

fn verify_tag(
    repo_root: &std::path::Path,
    tag_name: &str,
) -> Result<TagResponse, crate::errors::LitError> {
    let hash_str = crate::core::refs::read_ref(repo_root, &format!("tags/{}", tag_name))?;
    let hash = ObjectHash::from_hex(hash_str);
    let store = ObjectStore::new(repo_root);
    let obj = store.read(&hash)?;

    match obj {
        Object::Tag(tag) => {
            // Asked before verifying, rather than inferred from the text of
            // the failure.
            //
            // `verify_signature` returns `Err("Tag is not signed")` when
            // there is no signature at all, and this call site rendered that
            // as "Bad signature on tag 'v1.0': Tag is not signed". Those are
            // opposite findings with opposite responses: a bad signature means
            // the tag may have been modified and an agent checking a release
            // should refuse it, while an unsigned tag means no signature was
            // ever made and the answer is to ask whoever cut it to sign. The
            // first is a security event; the second is a missing step.
            if tag.pq_signature.is_none() {
                return Ok(TagResponse::Verify {
                    name: tag_name.to_string(),
                    valid: false,
                    algorithm: String::new(),
                    message: format!(
                        "Tag '{}' is annotated but carries no signature, so there is \
                         nothing to verify. This is not a failed check: nothing about \
                         the tag has been shown to be wrong.",
                        tag_name
                    ),
                });
            }

            match tag.verify_signature() {
                Ok(()) => Ok(TagResponse::Verify {
                    name: tag_name.to_string(),
                    valid: true,
                    algorithm: tag
                        .pq_signature
                        .as_ref()
                        .map(|s| s.algorithm.clone())
                        .unwrap_or_default(),
                    message: format!("Good signature on tag '{}' (PQ)", tag_name),
                }),
                Err(e) => {
                    // `e` is a `String` from `Tag::verify_signature`, authored
                    // at the point of failure, and one of its branches
                    // interpolates serde text. Every other caller-facing path
                    // in this crate sends a fixed phrase, and this one went to
                    // stdout and to an MCP caller through `ironvcs_tag`.
                    //
                    // The branches it collapses -- a malformed key, a
                    // malformed signature field, a signature that does not
                    // verify -- differ in cause and not in what a caller does
                    // about it: the tag cannot be shown to be intact, so do
                    // not rely on it. The cause goes to the log.
                    eprintln!("tag: signature check failed on '{}': {}", tag_name, e);
                    Ok(TagResponse::Verify {
                        name: tag_name.to_string(),
                        valid: false,
                        algorithm: String::new(),
                        message: format!(
                            "The signature on tag '{}' did not verify, so the tag cannot \
                             be shown to be intact. Do not rely on it; the reason is in \
                             the server log.",
                            tag_name
                        ),
                    })
                }
            }
        }
        // A lightweight tag is a ref, not an object, so there is no signature
        // to check and no annotation either. This stays an error -- `verify`
        // must not report success for something it did not verify -- but the
        // sentence went into `LitError::General`, whose `user_message` is
        // "Operation failed", so a caller asking whether a tag was signed got
        // three words that do not answer the question. Naming the tag in
        // `details` is the channel that survives sanitization.
        _ => Err(crate::errors::LitError::general(format!(
            "Tag '{}' is a lightweight tag: it is a ref pointing straight at a commit, \
             with no annotation and no signature, so there is nothing to verify.",
            tag_name
        ))
        .with_details(crate::errors::ErrorDetails::names([tag_name.to_string()]))),
    }
}
