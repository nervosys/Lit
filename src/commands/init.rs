use crate::response::InitResponse;
use std::fs;
use std::path::PathBuf;

pub fn execute(bare: bool, path: Option<String>) -> Result<InitResponse, crate::errors::LitError> {
    execute_with_layout(bare, path, crate::core::layout::Layout::default_for_new())
}

/// Initialize a repository, choosing which metadata directory it gets.
///
/// `init` normally creates `.ironvcs`. Passing [`Layout::Legacy`] creates
/// `.lit` instead, which is what an IronVCS 2.x or Lit binary can read: an
/// older binary does not know `.ironvcs` exists and reports "not a
/// repository", so a tool that creates a repository for an older consumer
/// needs to be able to say so up front. The alternative — create, then rename
/// the directory afterwards — is the same operation with a window in which the
/// repository is the wrong shape.
///
/// [`Layout::Legacy`]: crate::core::layout::Layout::Legacy
pub fn execute_with_layout(
    bare: bool,
    path: Option<String>,
    layout: crate::core::layout::Layout,
) -> Result<InitResponse, crate::errors::LitError> {
    let repo_path = if let Some(p) = path {
        PathBuf::from(p)
    } else {
        std::env::current_dir().map_err(|e| format!("Failed to get current directory: {}", e))?
    };

    // Already a repository in either layout.
    if crate::core::layout::is_repo(&repo_path) {
        return Err(format!("Repository already exists at {}", repo_path.display()).into());
    }

    // The metadata directory, in the layout asked for rather than whichever
    // one happens to exist -- nothing exists yet.
    let lit_dir = repo_path.join(layout.dir_name());
    fs::create_dir_all(&lit_dir)
        .map_err(|e| format!("Failed to create {} directory: {}", layout.dir_name(), e))?;

    // Create subdirectories
    fs::create_dir_all(lit_dir.join("objects"))
        .map_err(|e| format!("Failed to create objects directory: {}", e))?;

    fs::create_dir_all(lit_dir.join("refs").join("heads"))
        .map_err(|e| format!("Failed to create refs/heads directory: {}", e))?;

    fs::create_dir_all(lit_dir.join("refs").join("tags"))
        .map_err(|e| format!("Failed to create refs/tags directory: {}", e))?;

    fs::create_dir_all(lit_dir.join("refs").join("remotes"))
        .map_err(|e| format!("Failed to create refs/remotes directory: {}", e))?;

    // Create HEAD
    if !bare {
        fs::write(lit_dir.join("HEAD"), "ref: refs/heads/main\n")
            .map_err(|e| format!("Failed to create HEAD: {}", e))?;
    }

    // Create config file
    let config_content = if bare {
        "[core]\n    bare = true\n"
    } else {
        "[core]\n    bare = false\n"
    };

    fs::write(lit_dir.join("config"), config_content)
        .map_err(|e| format!("Failed to create config: {}", e))?;

    // Create description
    fs::write(lit_dir.join("description"), "Unnamed IronVCS repository.\n")
        .map_err(|e| format!("Failed to create description: {}", e))?;

    // Create empty index
    use crate::storage::Index;
    let index = Index::new();
    index.save(&repo_path)?;

    Ok(InitResponse {
        path: lit_dir.display().to_string(),
        bare,
    })
}
