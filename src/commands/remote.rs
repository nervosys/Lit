use crate::core::find_repo_root;
use crate::network::{AirgapConfig, AirgapValidator, NetworkValidator};
use crate::response::{RemoteEntry, RemoteResponse};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Remote {
    url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemoteConfig {
    remotes: HashMap<String, Remote>,
}

impl RemoteConfig {
    fn load(repo_path: &std::path::Path) -> Result<Self, crate::errors::LitError> {
        let config_path = crate::core::layout::metadata_dir(repo_path).join("remotes");

        if !config_path.exists() {
            return Ok(RemoteConfig {
                remotes: HashMap::new(),
            });
        }

        let content = fs::read_to_string(&config_path)
            .map_err(|e| format!("Failed to read remotes config: {}", e))?;

        serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse remotes config: {}", e).into())
    }

    fn save(&self, repo_path: &std::path::Path) -> Result<(), crate::errors::LitError> {
        let config_path = crate::core::layout::metadata_dir(repo_path).join("remotes");

        let content = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize remotes config: {}", e))?;

        fs::write(&config_path, content)
            .map_err(|e| format!("Failed to write remotes config: {}", e).into())
    }
}

pub fn execute(
    command: Option<crate::RemoteCommands>,
) -> Result<RemoteResponse, crate::errors::LitError> {
    execute_at(find_repo_root()?, command)
}

/// Like [`execute`], but against an explicit repository root instead of
/// searching from the process's working directory.
///
/// The server needs this: it is handed the repository to serve, and a
/// long-lived process must not depend on where it happened to be started.
pub fn execute_at(
    repo_root: std::path::PathBuf,
    command: Option<crate::RemoteCommands>,
) -> Result<RemoteResponse, crate::errors::LitError> {
    match command {
        Some(crate::RemoteCommands::Add { name, url }) => {
            // Always ask the validator, the way fetch and push do.
            //
            // This used to test `is_airgap_mode()` first, which reads a
            // process-global set either by `--airgapped` at startup or inside
            // `AirgapValidator::new`. With only `airgap.enabled = true` in the
            // config and no flag, nothing had constructed a validator yet, so
            // the global was still false and the check was skipped entirely --
            // an http or ssh remote was recorded without complaint in a
            // repository configured to be air-gapped. The validator returns
            // Ok when neither source is enabled, so asking unconditionally is
            // correct and is what the other commands do.
            let validator = AirgapValidator::new()?;
            validator.validate_transport(&url)?;

            // Refuse a scheme with no transport here, rather than recording
            // the remote and failing at the first fetch. `detect_transport`
            // used to classify any unknown scheme as a local path, so
            // `gopher://host/repo` was accepted, listed by `remote list`, and
            // only became a problem later -- as an opaque GENERAL_ERROR, at a
            // point far from the command that caused it.
            if crate::network::transport::detect_transport(&url)
                == crate::network::transport::TransportKind::Unsupported
            {
                return Err(crate::network::transport::refuse_unsupported_scheme(&url).into());
            }

            if !AirgapConfig::is_airgap_mode() && crate::network::lit_protocol::is_lit_url(&url) {
                let validator = NetworkValidator::new()?;
                validator.validate_url(&url)?;
            }

            let mut config = RemoteConfig::load(&repo_root)?;
            if config.remotes.contains_key(&name) {
                return Err(format!("Remote '{}' already exists", name).into());
            }
            config
                .remotes
                .insert(name.clone(), Remote { url: url.clone() });
            config.save(&repo_root)?;
            Ok(RemoteResponse::Add { name, url })
        }
        Some(crate::RemoteCommands::Remove { name }) => {
            let mut config = RemoteConfig::load(&repo_root)?;
            if config.remotes.remove(&name).is_none() {
                return Err(format!("Remote '{}' not found", name).into());
            }
            config.save(&repo_root)?;
            Ok(RemoteResponse::Remove { name })
        }
        Some(crate::RemoteCommands::List { verbose: _ }) | None => {
            let config = RemoteConfig::load(&repo_root)?;
            let remotes = config
                .remotes
                .into_iter()
                .map(|(name, remote)| RemoteEntry {
                    name,
                    url: remote.url,
                })
                .collect();
            Ok(RemoteResponse::List { remotes })
        }
    }
}
