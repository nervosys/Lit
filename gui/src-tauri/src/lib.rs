use ironvcs::commands;

/// The payload a command rejects with: the sanitized error object.
///
/// Every command here used to reject with `e.to_string()`, which is
/// `LitError`'s `Display` -- a fixed category phrase per variant. Nothing
/// leaked, because `Display` is sanitized for exactly that reason, but the
/// code, the suggestions and the details were discarded on the way out, and
/// those are the parts a caller can act on.
///
/// What that cost is clearest in the one place it matters most. A checkout
/// refused because it would overwrite uncommitted work computes the list of
/// files at risk, puts it in `details.paths`, and explains that committing,
/// stashing or forcing are the three ways forward. Through `to_string()` all
/// of that arrived in the window as "Operation failed" -- a user told only
/// that something did not work, about the one refusal in this codebase that
/// exists to prevent data loss.
///
/// `error_object` is the builder the CLI, both HTTP servers and the MCP server
/// already share. Deriving the GUI payload from it rather than authoring a
/// second shape here is the whole point: nearly every defect fixed in this
/// release was one contract that two pieces of code derived separately.
fn gui_error(e: &ironvcs::errors::LitError) -> serde_json::Value {
    ironvcs::errors::error_object(e)
}

/// A response of ours that would not serialize.
///
/// Rejecting with the same shape as every other failure matters more here than
/// the contents. A caller that must first ask whether this rejection is a
/// string or an object is back to branching on the shape of a failure, which
/// is what the string payload forced on it; and a `serde_json::Error` from our
/// own response struct is the server's fault, not the request's, so it belongs
/// in the internal message and not in the window.
fn serialize_error(e: &serde_json::Error) -> serde_json::Value {
    gui_error(&ironvcs::errors::LitError::general(format!(
        "Failed to serialize a GUI response: {}",
        e
    )))
}

// ─── Status ──────────────────────────────────────────────

#[tauri::command]
fn get_status() -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::status::execute().map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Branches ────────────────────────────────────────────

#[tauri::command]
fn list_branches() -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::branch::execute(None, false, false).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn create_branch(name: String) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::branch::execute(Some(name), false, false).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn delete_branch(name: String) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::branch::execute(Some(name), true, false).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn checkout_branch(target: String) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::checkout::execute(target, false, false).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Log ─────────────────────────────────────────────────

#[tauri::command]
fn get_log(count: Option<usize>) -> Result<serde_json::Value, serde_json::Value> {
    let n = count.unwrap_or(50);
    let resp = commands::log::execute(n, false).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Diff ────────────────────────────────────────────────

#[tauri::command]
fn get_diff(staged: bool) -> Result<serde_json::Value, serde_json::Value> {
    let resp =
        commands::diff::execute(staged, false, false, None, None).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Commit ──────────────────────────────────────────────

#[tauri::command]
fn create_commit(message: String) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::commit::execute(message, None).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Add / Stage ─────────────────────────────────────────

#[tauri::command]
fn stage_files(paths: Vec<String>) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::add::execute(paths).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Stash ───────────────────────────────────────────────

#[tauri::command]
fn stash_save(message: Option<String>) -> Result<serde_json::Value, serde_json::Value> {
    let cmd = ironvcs::StashCommands::Push { message };
    let resp = commands::stash::execute(Some(cmd)).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn stash_list() -> Result<serde_json::Value, serde_json::Value> {
    let resp =
        commands::stash::execute(Some(ironvcs::StashCommands::List)).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn stash_pop() -> Result<serde_json::Value, serde_json::Value> {
    let resp =
        commands::stash::execute(Some(ironvcs::StashCommands::Pop)).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn stash_apply(index: Option<usize>) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::stash::execute(Some(ironvcs::StashCommands::Apply { index }))
        .map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn stash_drop(index: Option<usize>) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::stash::execute(Some(ironvcs::StashCommands::Drop { index }))
        .map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Undo ────────────────────────────────────────────────

#[tauri::command]
fn undo_list() -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::undo::execute_list(50).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn undo_undo() -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::undo::execute_undo(None).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

#[tauri::command]
fn undo_redo() -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::undo::execute_redo(None).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Stack ───────────────────────────────────────────────

#[tauri::command]
fn stack_list() -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::stack::execute_list().map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Search ──────────────────────────────────────────────

#[tauri::command]
fn search_commits(query: String) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::search::execute(query, false, None, 50).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Amend ───────────────────────────────────────────────

#[tauri::command]
fn amend_commit(message: Option<String>) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::amend::execute(message, None).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Reword ──────────────────────────────────────────────

#[tauri::command]
fn reword_commit(message: String) -> Result<serde_json::Value, serde_json::Value> {
    let resp = commands::reword::execute(message, None).map_err(|e| gui_error(&e))?;
    serde_json::to_value(&resp).map_err(|e| serialize_error(&e))
}

// ─── Application entry ──────────────────────────────────

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![
            get_status,
            list_branches,
            create_branch,
            delete_branch,
            checkout_branch,
            get_log,
            get_diff,
            create_commit,
            stage_files,
            stash_save,
            stash_list,
            stash_pop,
            stash_apply,
            stash_drop,
            undo_list,
            undo_undo,
            undo_redo,
            stack_list,
            search_commits,
            amend_commit,
            reword_commit,
        ])
        .run(tauri::generate_context!())
        .expect("error while running IronVCS GUI");
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironvcs::errors::{ErrorDetails, LitError};

    /// A rejection carries the parts a user can act on.
    ///
    /// The payload was `e.to_string()`, which for a `General` error is the
    /// three words "Operation failed" and nothing else. This is the regression
    /// guard for that: the code, the suggestions and the subjects all have to
    /// survive the trip to the window, because the message deliberately does
    /// not carry them -- authored text stays in the secure log.
    #[test]
    fn a_rejection_carries_more_than_a_category_phrase() {
        let err = LitError::general("Checking out 'feature' would overwrite 1 file(s)")
            .with_details(ErrorDetails {
                paths: vec!["src/main.rs".to_string()],
                names: vec![],
            });

        // What the old payload was, kept here so the comparison is not a
        // claim about history but a thing the test can see.
        assert_eq!(err.to_string(), "Operation failed");

        let payload = gui_error(&err);
        assert_eq!(payload["message"], "Operation failed");
        assert!(payload["code"].is_string(), "no code: {}", payload);
        assert_eq!(payload["details"]["paths"][0], "src/main.rs");
        assert!(
            !payload["suggestions"].as_array().unwrap().is_empty(),
            "nothing for the user to do: {}",
            payload
        );
    }

    /// A failure to serialize our own response rejects in the same shape.
    ///
    /// Not for its contents -- which are the server's business and stay in the
    /// internal message -- but so that a caller never has to ask which shape
    /// this particular rejection took.
    #[test]
    fn every_rejection_has_the_same_shape() {
        let serde_err = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let payload = serialize_error(&serde_err);

        assert!(payload["code"].is_string());
        assert!(payload["message"].is_string());
        assert!(
            !payload["message"].as_str().unwrap().contains("line 1"),
            "serde's own text reached the window: {}",
            payload
        );
    }
}
