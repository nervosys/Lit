//! Intent-based workflow for agentic development
//!
//! Intents replace the branch+PR model with declared units of work that have
//! explicit scope, agent attribution, priority, and hierarchical decomposition.
//! Multiple intents can be active simultaneously on the same working tree
//! because they declare non-overlapping scopes.

use crate::core::find_repo_root;
use crate::errors::LitError;
use crate::response::IntentResponse;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

// ── Data types ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum IntentStatus {
    Active,
    Converged,
    Abandoned,
}

impl std::fmt::Display for IntentStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IntentStatus::Active => write!(f, "active"),
            IntentStatus::Converged => write!(f, "converged"),
            IntentStatus::Abandoned => write!(f, "abandoned"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum IntentPriority {
    Low,
    Medium,
    High,
    Critical,
}

impl std::fmt::Display for IntentPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IntentPriority::Low => write!(f, "low"),
            IntentPriority::Medium => write!(f, "medium"),
            IntentPriority::High => write!(f, "high"),
            IntentPriority::Critical => write!(f, "critical"),
        }
    }
}

/// A scope-checked conflict between two active intents
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeConflict {
    pub intent_id: String,
    pub agent: String,
    pub overlapping_paths: Vec<String>,
}

/// A declared unit of work with scope, agent, and hierarchy
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Intent {
    pub id: String,
    pub title: String,
    pub agent: String,
    pub scope: Vec<String>,
    pub priority: IntentPriority,
    pub status: IntentStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default)]
    pub commits: Vec<String>,
    #[serde(default)]
    pub children: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ucan_proof: Option<String>,
    pub created: String,
    pub updated: String,
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn intents_dir(repo_root: &Path) -> PathBuf {
    crate::core::layout::metadata_dir(repo_root).join("intents")
}

fn save_intent(repo_root: &Path, intent: &Intent) -> Result<(), LitError> {
    let dir = intents_dir(repo_root);
    fs::create_dir_all(&dir).map_err(|e| LitError::io(format!("Create intents dir: {}", e)))?;
    let path = dir.join(format!("{}.json", intent.id));
    let json = serde_json::to_string_pretty(intent)
        .map_err(|e| LitError::general(format!("Serialize intent: {}", e)))?;
    fs::write(&path, json).map_err(|e| LitError::io(format!("Write intent: {}", e)))?;
    Ok(())
}

pub fn load_intent(repo_root: &Path, id: &str) -> Result<Intent, LitError> {
    let path = intents_dir(repo_root).join(format!("{}.json", id));
    if !path.exists() {
        return Err(LitError::general(format!("Intent not found: {}", id)));
    }
    let json = fs::read_to_string(&path).map_err(|e| LitError::io(format!("Read: {}", e)))?;
    serde_json::from_str(&json).map_err(|e| LitError::general(format!("Parse intent: {}", e)))
}

fn load_all_intents(repo_root: &Path) -> Result<Vec<Intent>, LitError> {
    let dir = intents_dir(repo_root);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut intents = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| LitError::io(e.to_string()))? {
        let entry = entry.map_err(|e| LitError::io(e.to_string()))?;
        if entry
            .path()
            .extension()
            .map(|e| e == "json")
            .unwrap_or(false)
        {
            let json = fs::read_to_string(entry.path()).map_err(|e| LitError::io(e.to_string()))?;
            if let Ok(intent) = serde_json::from_str::<Intent>(&json) {
                intents.push(intent);
            }
        }
    }
    Ok(intents)
}

/// Check whether two scope patterns overlap.
/// Patterns use simple prefix/glob matching: `src/auth/**` overlaps with `src/auth/jwt.rs`.
fn scopes_overlap(a: &[String], b: &[String]) -> Vec<String> {
    let mut overlaps = Vec::new();
    for pa in a {
        let pa_base = pa.trim_end_matches("/**").trim_end_matches("/*");
        for pb in b {
            let pb_base = pb.trim_end_matches("/**").trim_end_matches("/*");
            // Overlap if one is a prefix of the other, or they are the same
            if pa_base.starts_with(pb_base) || pb_base.starts_with(pa_base) || pa == pb {
                overlaps.push(format!("{} <-> {}", pa, pb));
            }
        }
    }
    overlaps
}

/// The lease file name for a scope path.
fn lease_file_name(path: &str) -> String {
    let sanitized: String = path
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{}.json", sanitized)
}

/// Auto-acquire swarm leases for intent scope paths.
///
/// Returns the paths it could **not** lease, each with the reason. The caller
/// reports them, because an intent whose leases were not taken is not the
/// intent the caller asked for and nothing else would say so.
///
/// This used to fail open, in two places at once. `if let Ok(data)` and
/// `if let Ok(existing)` both fell through to the write on a read or parse
/// error, so a lease file that could not be read was treated as absent and
/// the lease was granted over the top of another agent's -- the same defect
/// fixed in `swarm::lease-acquire` earlier in this release, in a second file
/// that was not grepped for the pattern. The write itself was
/// `let _ = fs::write(...)`, so a lease that was never written was
/// indistinguishable from one that was.
fn auto_acquire_leases(repo_root: &Path, agent: &str, scope: &[String]) -> Vec<String> {
    let leases_dir = crate::core::layout::metadata_dir(repo_root)
        .join("swarm")
        .join("leases");
    let mut unleased = Vec::new();
    if let Err(e) = fs::create_dir_all(&leases_dir) {
        return scope
            .iter()
            .map(|p| format!("{} (the lease directory could not be created: {})", p, e))
            .collect();
    }
    let now = chrono::Utc::now().timestamp();
    let duration = 3600i64; // 1 hour default
    for path in scope {
        let lease_file = leases_dir.join(lease_file_name(path));
        if lease_file.exists() {
            // A lease file that cannot be read or parsed must not be read as
            // absent: whether another agent holds the path is unknown, and
            // granting on unknown is how two agents end up on one file.
            let existing = match fs::read_to_string(&lease_file) {
                Ok(data) => match serde_json::from_str::<serde_json::Value>(&data) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        unleased.push(format!(
                            "{} (its lease file cannot be parsed, so whether another agent \
                             holds it is unknown: {})",
                            path, e
                        ));
                        continue;
                    }
                },
                Err(e) => {
                    unleased.push(format!(
                        "{} (its lease file cannot be read, so whether another agent holds \
                         it is unknown: {})",
                        path, e
                    ));
                    continue;
                }
            };
            if let Some(existing) = existing {
                if existing.get("agent_id").and_then(|v| v.as_str()) != Some(agent)
                    && existing
                        .get("expires_at")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0)
                        > now
                {
                    unleased.push(format!("{} (already leased by another agent)", path));
                    continue;
                }
            }
        }
        let lease = serde_json::json!({
            "agent_id": agent,
            "path": path,
            "acquired_at": now,
            "expires_at": now + duration,
        });
        let body = match serde_json::to_string_pretty(&lease) {
            Ok(b) => b,
            Err(e) => {
                unleased.push(format!(
                    "{} (its lease could not be serialized: {})",
                    path, e
                ));
                continue;
            }
        };
        if let Err(e) = fs::write(&lease_file, body) {
            unleased.push(format!(
                "{} (its lease file could not be written: {})",
                path, e
            ));
        }
    }
    unleased
}

/// Release swarm leases held by an agent for given scope paths
/// Release this agent's leases on the intent's scope paths.
///
/// Returns the paths whose lease could **not** be released. A lease left
/// behind blocks another agent for as long as it has to run, so "leases
/// released" must not be said unless they were.
fn auto_release_leases(repo_root: &Path, agent: &str, scope: &[String]) -> Vec<String> {
    let leases_dir = crate::core::layout::metadata_dir(repo_root)
        .join("swarm")
        .join("leases");
    let mut unreleased = Vec::new();
    if !leases_dir.exists() {
        return unreleased;
    }
    for path in scope {
        let lease_file = leases_dir.join(lease_file_name(path));
        if !lease_file.exists() {
            continue;
        }
        let data = match fs::read_to_string(&lease_file) {
            Ok(d) => d,
            Err(e) => {
                unreleased.push(format!("{} (its lease file cannot be read: {})", path, e));
                continue;
            }
        };
        let existing = match serde_json::from_str::<serde_json::Value>(&data) {
            Ok(v) => v,
            Err(e) => {
                unreleased.push(format!("{} (its lease file cannot be parsed: {})", path, e));
                continue;
            }
        };
        if existing.get("agent_id").and_then(|v| v.as_str()) != Some(agent) {
            // Another agent's lease is not ours to remove, and that is not a
            // failure to report as one.
            continue;
        }
        if let Err(e) = fs::remove_file(&lease_file) {
            unreleased.push(format!(
                "{} (its lease file could not be removed: {})",
                path, e
            ));
        }
    }
    unreleased
}

// ── Public API ──────────────────────────────────────────────────────────────

/// Create a new intent — checks for scope conflicts with other active intents
pub fn execute_create(
    title: String,
    agent: String,
    scope: Vec<String>,
    priority: IntentPriority,
    parent: Option<String>,
    ucan_proof: Option<String>,
) -> Result<IntentResponse, LitError> {
    let repo_root = find_repo_root()?;
    let now = chrono::Utc::now().to_rfc3339();
    let id = format!("intent-{}", chrono::Utc::now().timestamp_millis());

    // Check scope conflicts with other active intents
    let all = load_all_intents(&repo_root)?;
    let mut conflicts = Vec::new();
    for existing in &all {
        if existing.status != IntentStatus::Active {
            continue;
        }
        let overlaps = scopes_overlap(&scope, &existing.scope);
        if !overlaps.is_empty() {
            conflicts.push(ScopeConflict {
                intent_id: existing.id.clone(),
                agent: existing.agent.clone(),
                overlapping_paths: overlaps,
            });
        }
    }

    // If there's a parent intent, register this as a child
    if let Some(ref parent_id) = parent {
        let mut parent_intent = load_intent(&repo_root, parent_id)?;
        parent_intent.children.push(id.clone());
        parent_intent.updated = now.clone();
        save_intent(&repo_root, &parent_intent)?;
    }

    let intent = Intent {
        id: id.clone(),
        title: title.clone(),
        agent: agent.clone(),
        scope: scope.clone(),
        priority,
        status: IntentStatus::Active,
        parent,
        commits: Vec::new(),
        children: Vec::new(),
        ucan_proof,
        created: now.clone(),
        updated: now,
    };

    save_intent(&repo_root, &intent)?;

    // Auto-acquire leases for the scoped paths. Whatever could not be leased
    // is reported: an intent is not holding what it was not given.
    let unleased = auto_acquire_leases(&repo_root, &agent, &scope);

    let has_conflicts = !conflicts.is_empty();
    let details = serde_json::json!({
        "intent": intent,
        "conflicts": conflicts,
        "unleased": unleased,
    });

    Ok(IntentResponse {
        action: "create".into(),
        intent_id: Some(id),
        // `unleased` was computed, placed in `details`, and then ignored by
        // this message, which announced "leases acquired" whenever the scope
        // overlap check came back empty. A path lands in `unleased` when the
        // lease directory cannot be created, when a lease file cannot be read
        // or parsed, or when another agent holds a live lease on it -- so an
        // agent was told it held exclusive leases on paths that another agent
        // was actively holding, which is the one thing the lease exists to
        // prevent. The comment above `auto_acquire_leases` says it: an intent
        // is not holding what it was not given.
        message: if has_conflicts || !unleased.is_empty() {
            format!(
                "Intent '{}' created, but it does not hold its whole scope: {} scope \
                 conflict(s) and {} path(s) not leased. Read details.unleased and \
                 details.conflicts before writing to any scoped path.",
                title,
                conflicts.len(),
                unleased.len()
            )
        } else {
            format!(
                "Intent '{}' created — scope clear, and a lease was acquired on every \
                 scoped path",
                title
            )
        },
        details: Some(details),
    })
}

/// List intents, optionally filtered by status or agent
pub fn execute_list(
    status_filter: Option<String>,
    agent_filter: Option<String>,
) -> Result<IntentResponse, LitError> {
    let repo_root = find_repo_root()?;
    let mut intents = load_all_intents(&repo_root)?;

    if let Some(ref status) = status_filter {
        intents.retain(|i| i.status.to_string() == *status);
    }
    if let Some(ref agent) = agent_filter {
        intents.retain(|i| i.agent == *agent);
    }

    let count = intents.len();
    Ok(IntentResponse {
        action: "list".into(),
        intent_id: None,
        message: format!("{} intent(s)", count),
        details: Some(serde_json::to_value(&intents).unwrap_or_default()),
    })
}

/// Show details of a specific intent
pub fn execute_show(intent_id: String) -> Result<IntentResponse, LitError> {
    let repo_root = find_repo_root()?;
    let intent = load_intent(&repo_root, &intent_id)?;

    Ok(IntentResponse {
        action: "show".into(),
        intent_id: Some(intent.id.clone()),
        message: format!(
            "{} [{}] — {} commit(s), {} child(ren)",
            intent.title,
            intent.status,
            intent.commits.len(),
            intent.children.len()
        ),
        details: Some(serde_json::to_value(&intent).unwrap_or_default()),
    })
}

/// Close (abandon) an intent — releases leases
pub fn execute_close(intent_id: String) -> Result<IntentResponse, LitError> {
    let repo_root = find_repo_root()?;
    let mut intent = load_intent(&repo_root, &intent_id)?;

    if intent.status != IntentStatus::Active {
        return Err(LitError::general(format!(
            "Intent {} is already {}",
            intent_id, intent.status
        )));
    }

    intent.status = IntentStatus::Abandoned;
    intent.updated = chrono::Utc::now().to_rfc3339();
    save_intent(&repo_root, &intent)?;

    // Release leases. The message said "leases released" unconditionally,
    // which was a claim about work whose result had been discarded.
    let unreleased = auto_release_leases(&repo_root, &intent.agent, &intent.scope);

    Ok(IntentResponse {
        action: "close".into(),
        intent_id: Some(intent_id),
        message: if unreleased.is_empty() {
            format!("Intent '{}' abandoned, leases released", intent.title)
        } else {
            format!(
                "Intent '{}' abandoned. {} lease(s) could not be released and still block \
                 other agents: {}",
                intent.title,
                unreleased.len(),
                unreleased.join(", ")
            )
        },
        details: if unreleased.is_empty() {
            None
        } else {
            Some(serde_json::json!({ "unreleased": unreleased }))
        },
    })
}

/// Attach a commit hash to an intent (called by `lit commit --intent`)
pub fn attach_commit(repo_root: &Path, intent_id: &str, commit_hash: &str) -> Result<(), LitError> {
    let mut intent = load_intent(repo_root, intent_id)?;
    if intent.status != IntentStatus::Active {
        return Err(LitError::general(format!(
            "Cannot commit to intent {} — status is {}",
            intent_id, intent.status
        )));
    }
    intent.commits.push(commit_hash.to_string());
    intent.updated = chrono::Utc::now().to_rfc3339();
    save_intent(repo_root, &intent)?;
    Ok(())
}

/// Mark an intent as converged (called by `lit converge`)
pub fn mark_converged(repo_root: &Path, intent_id: &str) -> Result<Intent, LitError> {
    let mut intent = load_intent(repo_root, intent_id)?;
    intent.status = IntentStatus::Converged;
    intent.updated = chrono::Utc::now().to_rfc3339();
    save_intent(repo_root, &intent)?;

    // Release leases. This returns an `Intent` and so has nowhere to report
    // a lease it could not release, but a lease left behind blocks another
    // agent until it expires, which is not something to pass over in silence.
    let unreleased = auto_release_leases(repo_root, &intent.agent, &intent.scope);
    if !unreleased.is_empty() {
        eprintln!(
            "WARNING: {} lease(s) could not be released and still block other agents: {}",
            unreleased.len(),
            unreleased.join(", ")
        );
    }

    Ok(intent)
}
