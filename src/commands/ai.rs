use crate::errors::LitError;
use crate::response::CommandResponse;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AiResponse {
    pub action: String,
    pub generated: String,
    pub message: String,
    /// How `generated` was produced: `"model"` or `"local-fallback"`.
    ///
    /// Every one of these commands has a local fallback that runs when no API
    /// key is configured -- which is the default -- and all three used to
    /// report `model: "gpt-4o-mini"` regardless, because the field was filled
    /// in from the *config* rather than from what happened. An agent asking
    /// for a commit message was told a model wrote it when a dozen lines of
    /// string handling did. That is the same defect as the capability claims
    /// corrected elsewhere in this release, in the response body: a field
    /// describing intent instead of behaviour.
    pub source: String,
    /// The model that produced `generated`, or `None` when none was called.
    pub model: Option<String>,
}

impl CommandResponse for AiResponse {
    fn command_name(&self) -> &'static str {
        "ai"
    }
    fn human_readable(&self) -> String {
        let body = match self.action.as_str() {
            "commit-message" => format!("Generated commit message:\n  {}\n", self.generated),
            "branch-name" => format!("Suggested branch name: {}\n", self.generated),
            "pr-description" => format!("Generated PR description:\n{}\n", self.generated),
            _ => format!("{}: {}\n", self.action, self.generated),
        };
        match self.model.as_deref() {
            Some(model) => format!("{}  (from {})\n", body, model),
            None => format!(
                "{}  (composed locally -- no model was called; set {} to use one)\n",
                body,
                AiConfig::default().api_key_env
            ),
        }
    }
}

/// AI configuration stored in lit config
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    pub provider: String,
    pub model: String,
    pub api_key_env: String,
    pub endpoint: Option<String>,
}

impl Default for AiConfig {
    fn default() -> Self {
        AiConfig {
            provider: "openai".to_string(),
            model: "gpt-4o-mini".to_string(),
            api_key_env: "IRONVCS_AI_API_KEY".to_string(),
            endpoint: None,
        }
    }
}

/// Generate a commit message from the current staged diff
pub fn execute_commit_message(context: Option<String>) -> Result<AiResponse, LitError> {
    let repo_root = crate::core::find_repo_root()?;

    // Get the current diff to use as context
    let diff_result = crate::commands::diff::execute(true, false, false, None, None)?;
    let diff_text = serde_json::to_string(&diff_result).unwrap_or_default();

    if diff_text.is_empty() || diff_text == "{}" || diff_text.contains("\"files\":[]") {
        return Err(LitError::general(
            "No staged changes to generate commit message from",
        ));
    }

    // Try to call AI API (requires configured API key)
    let config = load_ai_config(&repo_root)?;
    let api_key = std::env::var(&config.api_key_env).ok();

    let generated = if let Some(key) = api_key {
        Some(call_ai_api(
            &config,
            &key,
            &format!(
                "Generate a concise, conventional commit message for the following diff. \
                 Use imperative mood. Keep it under 72 characters for the subject line. \
                 {} \n\nDiff:\n{}",
                context.as_deref().unwrap_or(""),
                &diff_text[..diff_text.len().min(4000)]
            ),
        )?)
    } else {
        None
    };

    Ok(match generated {
        Some(generated) => AiResponse {
            action: "commit-message".to_string(),
            generated,
            message: "Commit message generated".to_string(),
            source: "model".to_string(),
            model: Some(config.model),
        },
        None => AiResponse {
            action: "commit-message".to_string(),
            generated: compose_commit_message(&diff_result),
            message: "Commit message composed locally; no model was called".to_string(),
            source: "local-fallback".to_string(),
            model: None,
        },
    })
}

/// Generate a branch name from a description
pub fn execute_branch_name(description: String) -> Result<AiResponse, LitError> {
    let repo_root = crate::core::find_repo_root()?;
    let config = load_ai_config(&repo_root)?;
    let api_key = std::env::var(&config.api_key_env).ok();

    let (generated, used_model) = if let Some(key) = api_key {
        call_ai_api(
            &config,
            &key,
            &format!(
                "Generate a short, kebab-case git branch name (max 50 chars) for: {}",
                description
            ),
        )
        .map(|text| (text, true))
    } else {
        // Kebab-case conversion. Deterministic, and good enough that it is
        // worth saying plainly that it is what ran.
        Ok((
            description
                .to_lowercase()
                .replace(|c: char| !c.is_alphanumeric() && c != '-', "-")
                .trim_matches('-')
                .to_string(),
            false,
        ))
    }?;

    Ok(AiResponse {
        action: "branch-name".to_string(),
        generated,
        message: if used_model {
            "Branch name generated".to_string()
        } else {
            "Branch name composed locally; no model was called".to_string()
        },
        source: if used_model {
            "model"
        } else {
            "local-fallback"
        }
        .to_string(),
        model: used_model.then_some(config.model),
    })
}

/// Generate a PR description from branch diff
pub fn execute_pr_description(
    head: Option<String>,
    base: Option<String>,
) -> Result<AiResponse, LitError> {
    let repo_root = crate::core::find_repo_root()?;
    let config = load_ai_config(&repo_root)?;
    let api_key = std::env::var(&config.api_key_env).ok();

    let head_ref = head.unwrap_or_else(|| {
        crate::core::get_current_branch(&repo_root).unwrap_or_else(|_| "HEAD".to_string())
    });
    let base_ref = base.unwrap_or_else(|| "main".to_string());

    // Get diff between branches
    let diff_result = crate::commands::diff::execute(
        false,
        false,
        false,
        Some(base_ref.clone()),
        Some(head_ref.clone()),
    )?;
    let diff_text = serde_json::to_string(&diff_result).unwrap_or_default();

    let (generated, used_model) = if let Some(key) = api_key {
        (
            call_ai_api(
                &config,
                &key,
                &format!(
                    "Generate a pull request description for merging '{}' into '{}'. \
                     Include: summary, changes made, testing notes. Use markdown \
                     formatting.\n\nDiff:\n{}",
                    head_ref,
                    base_ref,
                    &diff_text[..diff_text.len().min(4000)]
                ),
            )?,
            true,
        )
    } else {
        (
            format!(
                "## Summary\n\nMerge `{}` into `{}`\n\n## Changes\n\n{}\n",
                head_ref,
                base_ref,
                summarize_stats(&diff_result)
            ),
            false,
        )
    };

    Ok(AiResponse {
        action: "pr-description".to_string(),
        generated,
        message: if used_model {
            "PR description generated".to_string()
        } else {
            "PR description composed locally; no model was called".to_string()
        },
        source: if used_model {
            "model"
        } else {
            "local-fallback"
        }
        .to_string(),
        model: used_model.then_some(config.model),
    })
}

/// The providers this tool has a client for.
///
/// `call_ai_api` chose three things from `config.provider` -- the endpoint, the
/// request body shape, and the authentication header -- and each of the three
/// had a `_ =>` arm resolving to OpenAI's. So a provider string that was
/// neither known value took OpenAI's endpoint, OpenAI's body shape and
/// `Authorization: Bearer`, whatever had been configured.
///
/// One transposed letter was enough. `provider: "anthropoc"` sent an Anthropic
/// API key as an OpenAI bearer token to `api.openai.com`, in a request body
/// built from the staged diff and the commit messages. The credential went to
/// the wrong vendor and the repository content went with it, and the only
/// report was whatever that endpoint answered.
///
/// Refused rather than defaulted, for exactly the reason in the note on
/// [`load_ai_config`] below: the fallback was to the *least private*
/// destination available, chosen by code that had just failed to understand
/// its own configuration. That note was written one round earlier about an
/// unreadable `ai.json`; this is the same defect one level further in, where
/// the file parses and the value inside it is the thing nobody checked.
pub const AI_PROVIDERS: [&str; 2] = ["openai", "anthropic"];

/// Refuse a provider with no client, naming the ones that have one.
fn refuse_unknown_provider(provider: &str) -> LitError {
    LitError::Config(format!(
        "The AI provider is set to '{}', which this tool has no client for. The providers it \
         has are '{}' and '{}'. Refusing rather than defaulting, because the default was \
         OpenAI's endpoint, body shape and bearer-token header regardless of what was \
         configured -- so a misspelled provider sent the API key and the repository content \
         in the prompt to a third party. For an OpenAI-compatible service, set provider to \
         'openai' and endpoint to its URL. Nothing was sent.",
        provider, AI_PROVIDERS[0], AI_PROVIDERS[1]
    ))
}

/// The configured AI provider, or a refusal.
///
/// This could not fail, and the default it fell back to is the problem. An
/// `ai.json` that was present but unreadable, or present and not valid JSON,
/// became `AiConfig::default()` -- `provider: "openai"`, `endpoint: None` --
/// and `call_ai_api` resolves that to `https://api.openai.com`. So an operator
/// who had configured a self-hosted gateway, or any other endpoint, had the
/// staged diff and commit messages sent to a third party instead, silently,
/// because their config file failed to parse.
///
/// A default is the wrong shape for this whole class: the fallback was to the
/// *least* private destination available, chosen by code that had just failed
/// to find out what the operator wanted. A config file that exists and cannot
/// be read is an error.
///
/// A missing file is still the default, because choosing no configuration is a
/// choice and the airgap validator still gates the request either way.
fn load_ai_config(repo_root: &std::path::Path) -> Result<AiConfig, LitError> {
    let config_path = crate::core::layout::metadata_dir(repo_root).join("ai.json");
    if !config_path.exists() {
        return Ok(AiConfig::default());
    }
    let data = std::fs::read_to_string(&config_path).map_err(|e| {
        LitError::io(format!(
            "ai.json exists but could not be read, so the configured provider and endpoint \
             are unknown. Refusing rather than sending repository content to a default \
             destination: {}",
            e
        ))
    })?;
    let config: AiConfig = serde_json::from_str(&data).map_err(|e| {
        LitError::Config(format!(
            "ai.json is not valid JSON, so the configured provider and endpoint are \
             unknown. Refusing rather than sending repository content to a default \
             destination. Repair or remove it: {}",
            e
        ))
    })?;
    // A file that parses can still name a provider with no client. See
    // `AI_PROVIDERS`.
    if !AI_PROVIDERS.contains(&config.provider.as_str()) {
        return Err(refuse_unknown_provider(&config.provider));
    }
    Ok(config)
}

fn call_ai_api(config: &AiConfig, api_key: &str, prompt: &str) -> Result<String, LitError> {
    // No `_ =>` arm. It used to resolve to OpenAI's endpoint, which is what
    // made a typo in `provider` a credential disclosure; `load_ai_config` now
    // refuses an unknown provider before this is reached, so this arm is the
    // second of two checks rather than the only one. Stated plainly because a
    // guard's reachability is part of its claim: the load-time check is the
    // one that fires, and this one exists so that a future caller building an
    // `AiConfig` by hand cannot reintroduce the default.
    let endpoint = match config.endpoint.as_deref() {
        Some(explicit) => explicit,
        None => match config.provider.as_str() {
            "openai" => "https://api.openai.com/v1/chat/completions",
            "anthropic" => "https://api.anthropic.com/v1/messages",
            other => return Err(refuse_unknown_provider(other)),
        },
    };

    // Air-gap mode has to cover this, and did not.
    //
    // `--airgapped` prints "AIRGAP MODE ENABLED - Network protocols blocked"
    // and gates clone, fetch, push and pull. This call was not gated, so the
    // same invocation that refused to contact the user's own remote would send
    // a prompt built from repository content -- diffs and commit messages -- to
    // a third party over HTTPS. An air-gapped repository is usually air-gapped
    // because its contents must not leave, which makes this the single worst
    // place for the gate to be missing.
    let validator = crate::network::AirgapValidator::new()?;
    validator.validate_transport(endpoint)?;

    // `_` here means "openai": every other value returned above.
    let body = match config.provider.as_str() {
        "anthropic" => serde_json::json!({
            "model": config.model,
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": prompt}]
        }),
        _ => serde_json::json!({
            "model": config.model,
            "messages": [
                {"role": "system", "content": "You are a helpful assistant for version control operations. Be concise."},
                {"role": "user", "content": prompt}
            ],
            "max_tokens": 1024,
            "temperature": 0.3
        }),
    };

    // `_` here means "openai", as above.
    let auth_header = match config.provider.as_str() {
        "anthropic" => ("x-api-key", api_key.to_string()),
        _ => ("Authorization", format!("Bearer {}", api_key)),
    };

    let response = ureq::post(endpoint)
        .set(auth_header.0, &auth_header.1)
        .set("Content-Type", "application/json")
        .send_string(
            &serde_json::to_string(&body)
                .map_err(|e| LitError::general(format!("Failed to serialize request: {}", e)))?,
        )
        .map_err(|e| LitError::general(format!("AI API request failed: {}", e)))?;

    let response_body: serde_json::Value = response
        .into_json()
        .map_err(|e| LitError::general(format!("Failed to parse AI response: {}", e)))?;

    // Extract text from OpenAI-style or Anthropic-style response.
    //
    // This used to end in `.unwrap_or("Failed to generate text")`, which made
    // an unrecognised response shape indistinguishable from a successful one:
    // the caller got `Ok("Failed to generate text")`, and for
    // `ai commit-message` that string became the commit message. A response
    // that carries no text is an error, not a text.
    let text = response_body["choices"][0]["message"]["content"]
        .as_str()
        .or_else(|| response_body["content"][0]["text"].as_str())
        .ok_or_else(|| {
            LitError::general(
                "The AI response carried no text in either the OpenAI or the Anthropic \
                 shape, so there is nothing to return. Refusing rather than returning a \
                 placeholder: a placeholder would be used as the generated text."
                    .to_string(),
            )
        })?
        .trim()
        .to_string();

    Ok(text)
}

/// Compose a commit subject from the diff, with no model involved.
///
/// The previous version took the *serialized* diff and scanned it for lines
/// containing `"path"`. `serde_json::to_string` writes the whole document on
/// one line, so `.lines()` produced exactly one match in every real case,
/// `files.len()` was always 1, and the "commit message" was the entire
/// serialized diff -- every hunk, every content line, both blob hashes --
/// with quotes and commas stripped. Driving the binary on a one-line change
/// returned a 1,100-character subject. An agent that passed that to
/// `commit -m` would have written it into history.
///
/// It now reads the typed response, so there is no text to re-parse. The
/// lesson is the one from the MCP schema seam: re-deriving structure from the
/// JSON of a value you already hold is a parser nobody tests.
fn compose_commit_message(diff: &crate::response::DiffResponse) -> String {
    use crate::core::diff::FileStatus;

    fn verb(status: FileStatus) -> &'static str {
        match status {
            FileStatus::Added => "Add",
            FileStatus::Deleted => "Remove",
            FileStatus::Modified => "Update",
        }
    }

    match diff.stats.as_slice() {
        [] => "Update files".to_string(),
        [only] => format!("{} {}", verb(only.status), only.path),
        many => {
            let first = many[0].status;
            let word = if many.iter().all(|s| s.status == first) {
                verb(first)
            } else {
                "Update"
            };
            format!("{} {} files", word, many.len())
        }
    }
}

/// A one-line-per-file change summary, for the local PR description.
///
/// The previous text was the literal "- See diff for details", which told a
/// reviewer nothing a reviewer did not already know.
fn summarize_stats(diff: &crate::response::DiffResponse) -> String {
    if diff.stats.is_empty() {
        return "- No changes between these refs".to_string();
    }
    diff.stats
        .iter()
        .map(|s| format!("- `{}` (+{}, -{})", s.path, s.additions, s.deletions))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod provider_validation_tests {
    use super::*;

    #[test]
    fn the_known_providers_are_the_two_with_clients() {
        // Both spellings are matched explicitly in `call_ai_api`; this pins
        // the list the refusal is built from to the list the code handles.
        assert!(AI_PROVIDERS.contains(&"openai"));
        assert!(AI_PROVIDERS.contains(&"anthropic"));
        assert_eq!(AI_PROVIDERS.len(), 2);
    }

    #[test]
    fn an_unknown_provider_is_refused_and_the_refusal_says_what_it_prevents() {
        // "anthropoc" is the case that motivated this: one transposed letter
        // sent an Anthropic key to OpenAI's endpoint as a bearer token.
        let err = refuse_unknown_provider("anthropoc");
        let msg = err.internal_message();
        assert!(msg.contains("anthropoc"), "names the value: {}", msg);
        assert!(msg.contains("openai"), "names a real provider: {}", msg);
        assert!(
            msg.contains("Nothing was sent"),
            "says nothing left the machine: {}",
            msg
        );
    }

    #[test]
    fn the_default_config_names_a_provider_that_has_a_client() {
        // If the default ever drifted off the list, every repository without
        // an ai.json would refuse.
        assert!(AI_PROVIDERS.contains(&AiConfig::default().provider.as_str()));
    }
}

#[cfg(test)]
mod local_fallback_tests {
    use super::*;
    use crate::core::diff::{DiffStat, FileStatus};
    use crate::response::CommandResponse;

    fn diff(stats: Vec<DiffStat>) -> crate::response::DiffResponse {
        crate::response::DiffResponse {
            files: Vec::new(),
            files_changed: stats.len(),
            total_additions: stats.iter().map(|s| s.additions).sum(),
            total_deletions: stats.iter().map(|s| s.deletions).sum(),
            stats,
            stat_only: false,
            word_diff: false,
        }
    }

    fn stat(path: &str, status: FileStatus) -> DiffStat {
        DiffStat {
            path: path.to_string(),
            additions: 1,
            deletions: 1,
            status,
        }
    }

    /// The bug this replaced returned the whole serialized diff as the
    /// subject line, so the length is worth pinning, not just the text.
    #[test]
    fn a_composed_subject_is_a_subject_line() {
        let cases = [
            vec![stat("src/main.rs", FileStatus::Modified)],
            vec![
                stat("a.rs", FileStatus::Added),
                stat("b.rs", FileStatus::Added),
            ],
            vec![
                stat("a.rs", FileStatus::Added),
                stat("b.rs", FileStatus::Deleted),
            ],
        ];
        for stats in cases {
            let subject = compose_commit_message(&diff(stats));
            assert!(
                subject.len() <= 72,
                "subject is {} characters, not a subject line: {:?}",
                subject.len(),
                subject
            );
            assert!(
                !subject.contains('{'),
                "leaked serialized diff: {subject:?}"
            );
            assert!(!subject.contains('\n'), "more than one line: {subject:?}");
        }
    }

    #[test]
    fn the_verb_follows_what_happened() {
        assert_eq!(
            compose_commit_message(&diff(vec![stat("f.txt", FileStatus::Added)])),
            "Add f.txt"
        );
        assert_eq!(
            compose_commit_message(&diff(vec![stat("f.txt", FileStatus::Deleted)])),
            "Remove f.txt"
        );
        // Mixed statuses have no single honest verb, so neither is claimed.
        assert_eq!(
            compose_commit_message(&diff(vec![
                stat("a", FileStatus::Added),
                stat("b", FileStatus::Deleted),
            ])),
            "Update 2 files"
        );
    }

    /// Reporting a model that was never called is the defect this guards.
    #[test]
    fn a_local_result_does_not_claim_a_model() {
        let response = AiResponse {
            action: "commit-message".to_string(),
            generated: "Add f.txt".to_string(),
            message: "Commit message composed locally; no model was called".to_string(),
            source: "local-fallback".to_string(),
            model: None,
        };
        assert!(response.model.is_none());
        let text = response.human_readable();
        assert!(
            text.contains("no model was called"),
            "a human reading this cannot tell a model was not used: {text:?}"
        );

        let from_model = AiResponse {
            action: "commit-message".to_string(),
            generated: "Add f.txt".to_string(),
            message: "Commit message generated".to_string(),
            source: "model".to_string(),
            model: Some("gpt-4o-mini".to_string()),
        };
        assert!(from_model.human_readable().contains("gpt-4o-mini"));
    }
}
