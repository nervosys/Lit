use crate::crypto::encryption::{
    default_key_file, prompt_for_passphrase_confirmation, EncryptionConfig, EncryptionManager,
};
use crate::response::InitResponse;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub fn execute(bare: bool, path: Option<String>) -> Result<InitResponse, crate::errors::LitError> {
    execute_with_options(
        bare,
        path,
        crate::core::layout::Layout::default_for_new(),
        false,
    )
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
    execute_with_options(bare, path, layout, false)
}

/// Initialize a repository with explicit layout and encryption options.
///
/// When `encrypt` is true, encryption is configured before `HEAD` or the index
/// is written, so `.ironvcs/HEAD` and `.ironvcs/index` are AES-256-GCM
/// encrypted from the moment the repository is created (no plaintext `HEAD`
/// window).
pub fn execute_with_options(
    bare: bool,
    path: Option<String>,
    layout: crate::core::layout::Layout,
    encrypt: bool,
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

    // Acquire and validate the passphrase up front when initializing with
    // encryption so a missing or weak passphrase refuses before any files are
    // created on disk.
    let passphrase = if encrypt {
        Some(prompt_for_passphrase_confirmation(
            "Enter passphrase for new encrypted repository: ",
        )?)
    } else {
        None
    };

    // The metadata directory, in the layout asked for rather than whichever
    // one happens to exist -- nothing exists yet.
    let lit_dir = repo_path.join(layout.dir_name());
    fs::create_dir_all(&lit_dir)
        .map_err(|e| format!("Failed to create {} directory: {}", layout.dir_name(), e))?;

    let init_res: Result<(), crate::errors::LitError> = (|| {
        // Create subdirectories
        fs::create_dir_all(lit_dir.join("objects"))
            .map_err(|e| format!("Failed to create objects directory: {}", e))?;

        fs::create_dir_all(lit_dir.join("refs").join("heads"))
            .map_err(|e| format!("Failed to create refs/heads directory: {}", e))?;

        fs::create_dir_all(lit_dir.join("refs").join("tags"))
            .map_err(|e| format!("Failed to create refs/tags directory: {}", e))?;

        fs::create_dir_all(lit_dir.join("refs").join("remotes"))
            .map_err(|e| format!("Failed to create refs/remotes directory: {}", e))?;

        // Configure encryption before writing HEAD or index so both are
        // encrypted from byte one when `--encrypt` is enabled.
        let enc_manager = if let Some(ref pass) = passphrase {
            let enc_config = EncryptionConfig {
                enabled: true,
                key_file: default_key_file(&repo_path),
                fips_mode: true,
                cache_timeout_secs: 300,
            };
            enc_config.save(&repo_path)?;
            let mut manager = EncryptionManager::new(enc_config);
            manager.initialize(pass)?;
            Some(Arc::new(Mutex::new(manager)))
        } else {
            None
        };

        // Create HEAD through the ref layer so it is encrypted whenever
        // encryption is active at init time.
        if !bare {
            if let Some(ref enc) = enc_manager {
                crate::core::refs::update_head_encrypted(&repo_path, "main", enc)?;
            } else {
                crate::core::refs::update_head(&repo_path, "main")?;
            }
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
        index.save_with_encryption(&repo_path, passphrase.as_deref().map(String::as_str))?;

        Ok(())
    })();

    if let Err(e) = init_res {
        let _ = fs::remove_dir_all(&lit_dir);
        return Err(e);
    }

    Ok(InitResponse {
        path: lit_dir.display().to_string(),
        bare,
    })
}
