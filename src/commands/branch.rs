use crate::core::{
    delete_ref, find_repo_root, get_current_branch, list_refs, read_head, write_ref,
};
use crate::response::{BranchEntry, BranchResponse};

/// Refuse to create a branch whose name is already taken.
///
/// Four commands create a branch at HEAD -- `branch <name>`, `checkout -b`,
/// `stack push` and `workspace create` -- and all four end in a `write_ref` to
/// `heads/<name>`, which writes unconditionally. `branch` was the only one
/// that looked first, so the other three silently moved an existing branch's
/// tip to HEAD and left its commits reachable only from the reflog.
///
/// A shared function rather than three more copies of the two lines that used
/// to live inline here. The copies are how this happened: the check was
/// written once, with a comment explaining exactly why it was needed, for the
/// one command whose name says "create a branch" -- and the three other ways
/// to create a branch did not get it. `workspace create` is the clearest
/// case, because it does check for a duplicate and checks the wrong thing:
/// the virtual-branch list in `workspace.json`, not the ref on disk.
///
/// The branch name goes in `details.names`. Without it the caller gets
/// `General`'s "Operation failed", which is what the inline version produced
/// -- so the one command that did refuse could not say what it was refusing.
pub fn refuse_if_branch_exists(
    repo_root: &std::path::Path,
    branch: &str,
) -> Result<(), crate::errors::LitError> {
    if crate::core::read_ref(repo_root, &format!("heads/{}", branch)).is_ok() {
        return Err(crate::errors::LitError::general(format!(
            "Branch '{}' already exists. Creating it again would move it to HEAD, and its \
             commits would be reachable only from the reflog. Switch to it instead, or \
             choose another name.",
            branch
        ))
        .with_details(crate::errors::ErrorDetails::names([branch.to_string()])));
    }
    Ok(())
}

pub fn execute(
    name: Option<String>,
    delete: bool,
    all: bool,
) -> Result<BranchResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, name, delete, all)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    name: Option<String>,
    delete: bool,
    all: bool,
) -> Result<BranchResponse, crate::errors::LitError> {
    if delete {
        if let Some(branch_name) = name {
            crate::identity::ucan::authorize_action(
                &repo_root,
                &format!("branch:{}", branch_name),
                "branch",
            )?;
            // Check if trying to delete current branch
            if let Ok(current) = get_current_branch(&repo_root) {
                if current == branch_name {
                    return Err("Cannot delete the currently checked out branch".into());
                }
            }
            delete_ref(&repo_root, &format!("heads/{}", branch_name))?;
            Ok(BranchResponse::Delete { name: branch_name })
        } else {
            Err("Branch name required for deletion".into())
        }
    } else if let Some(branch_name) = name {
        crate::identity::ucan::authorize_action(
            &repo_root,
            &format!("branch:{}", branch_name),
            "branch",
        )?;
        refuse_if_branch_exists(&repo_root, &branch_name)?;
        let head_hash = read_head(&repo_root)?;
        write_ref(&repo_root, &format!("heads/{}", branch_name), &head_hash)?;
        Ok(BranchResponse::Create { name: branch_name })
    } else {
        let current = get_current_branch(&repo_root).ok();
        let mut branches: Vec<BranchEntry> = list_refs(&repo_root, "heads")?
            .into_iter()
            .map(|r| BranchEntry {
                name: r.name.clone(),
                is_current: Some(&r.name) == current.as_ref(),
            })
            .collect();

        // `all` was accepted and discarded as `_all`, so `branch --all`
        // returned the local list and reported success -- an advertised flag
        // that changed nothing. `refs/remotes` is a real namespace here;
        // `checkout` already searches it to resolve a name.
        if all {
            branches.extend(
                list_refs(&repo_root, "remotes")?
                    .into_iter()
                    .map(|r| BranchEntry {
                        name: format!("remotes/{}", r.name),
                        is_current: false,
                    }),
            );
        }

        Ok(BranchResponse::List { branches })
    }
}
