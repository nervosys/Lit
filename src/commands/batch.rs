use crate::core::find_repo_root;
use crate::response::{BatchOperationResult, BatchResponse};
use serde::Deserialize;
use std::io::{self, BufRead};

/// Maximum size of a single JSONL request line (1 MiB). A larger line is
/// rejected without being fully buffered, so a malformed or hostile stream
/// (e.g. a very long line with no newline) cannot exhaust memory.
const MAX_LINE_BYTES: usize = 1_048_576;

/// Read a single newline-terminated record from `reader`, capping buffering at
/// `max_bytes`. Returns `Ok(None)` at end of input, otherwise the line bytes
/// (without the trailing newline) and a flag indicating the line exceeded
/// `max_bytes` and was truncated (the remainder is drained from the stream).
fn read_capped_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<(Vec<u8>, bool)>> {
    let mut buf = Vec::new();
    let mut oversized = false;
    let mut saw_any = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            if !saw_any {
                return Ok(None);
            }
            return Ok(Some((buf, oversized)));
        }
        saw_any = true;
        let newline = available.iter().position(|&b| b == b'\n');
        let chunk_len = newline.unwrap_or(available.len());
        let room = max_bytes.saturating_sub(buf.len());
        let take = room.min(chunk_len);
        buf.extend_from_slice(&available[..take]);
        if chunk_len > room {
            oversized = true;
        }
        match newline {
            Some(idx) => {
                reader.consume(idx + 1);
                return Ok(Some((buf, oversized)));
            }
            None => {
                let consumed = available.len();
                reader.consume(consumed);
            }
        }
    }
}

/// A single operation in a batch JSONL stream
#[derive(Debug, Deserialize)]
struct BatchOperation {
    command: String,
    #[serde(default)]
    args: serde_json::Value,
}

pub fn execute(atomic: bool, dry_run: bool) -> Result<BatchResponse, crate::errors::LitError> {
    let repo_root = find_repo_root()?;

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut operations: Vec<BatchOperation> = Vec::new();
    let mut line_no = 0usize;
    while let Some((raw, oversized)) = read_capped_line(&mut reader, MAX_LINE_BYTES)
        .map_err(|e| crate::errors::LitError::io(e.to_string()))?
    {
        line_no += 1;
        // An oversized line is still refused rather than skipped. The reader
        // never buffered more than MAX_LINE_BYTES, so the cap still holds --
        // what changes is that the caller is told, instead of receiving a
        // batch quietly missing an operation.
        if oversized {
            return Err(format!(
                "batch: line {} is longer than the {}-byte limit, so the batch was not run",
                line_no, MAX_LINE_BYTES
            )
            .into());
        }
        let line = String::from_utf8_lossy(&raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Previously `if let Ok(op) = ...`, which dropped an unparseable
        // line and ran the rest: three lines in gave `total: 2, succeeded:
        // 2, status: ok`, so an agent was told a batch succeeded that had
        // silently lost an operation. A batch is a unit; if it cannot be
        // read in full, none of it runs.
        match serde_json::from_str(trimmed) {
            Ok(op) => operations.push(op),
            Err(e) => {
                return Err(format!(
                    "batch: line {} is not a readable operation ({}), so the batch was not \
                     run. Each line needs a `command` field naming one of: {}",
                    line_no,
                    e,
                    BATCH_COMMANDS.join(", ")
                )
                .into())
            }
        }
    }

    if operations.is_empty() {
        return Err("No operations provided on stdin (expected JSONL)".into());
    }

    let total = operations.len();
    let mut results = Vec::with_capacity(total);
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    // When `--atomic` is requested on a real run and no caller-managed
    // transaction is already open, wrap the batch in an internal WAL
    // transaction so a failure rolls back every earlier operation.
    let owned_tx = if atomic && !dry_run && !crate::commands::transaction::is_active(&repo_root) {
        crate::commands::transaction::begin_at(&repo_root)?;
        true
    } else {
        false
    };

    for (i, op) in operations.iter().enumerate() {
        if dry_run {
            // `validate` is the same check `execute_single_operation` runs
            // first, so a dry-run answers the question it is for. It used to
            // mark every parsed operation "ok" without calling anything:
            // an unknown command, a `commit` with no message and a
            // `checkout` with an integer `target` all came back as
            // `succeeded: 3, failed: 0`.
            match validate(op) {
                Ok(()) => {
                    results.push(BatchOperationResult {
                        index: i,
                        command: op.command.clone(),
                        status: "ok".to_string(),
                        result: Some(serde_json::json!({"dry_run": true})),
                        error: None,
                        error_detail: None,
                    });
                    succeeded += 1;
                }
                Err(e) => {
                    results.push(BatchOperationResult {
                        index: i,
                        command: op.command.clone(),
                        status: "error".to_string(),
                        result: None,
                        error: Some(e.user_message().to_string()),
                        error_detail: Some(crate::errors::error_object(&e)),
                    });
                    failed += 1;
                }
            }
            continue;
        }

        match execute_single_operation(op) {
            Ok(value) => {
                results.push(BatchOperationResult {
                    index: i,
                    command: op.command.clone(),
                    status: "ok".to_string(),
                    result: Some(value),
                    error: None,
                    error_detail: None,
                });
                succeeded += 1;
            }
            Err(e) => {
                results.push(BatchOperationResult {
                    index: i,
                    command: op.command.clone(),
                    status: "error".to_string(),
                    result: None,
                    error: Some(e.user_message().to_string()),
                    error_detail: Some(crate::errors::error_object(&e)),
                });
                failed += 1;

                if atomic {
                    let (rolled_back, skip_message) = if owned_tx {
                        match crate::commands::transaction::rollback_at(&repo_root) {
                            Ok(rb) => (
                                true,
                                format!(
                                    "Skipped after operation {} failed; --atomic rolled back \
                                     preceding operations ({}).",
                                    i, rb.message
                                ),
                            ),
                            Err(rb_err) => (
                                false,
                                format!(
                                    "Not attempted: operation {} failed and --atomic rollback \
                                     also failed ({}). The {} operation(s) before it may remain \
                                     applied.",
                                    i, rb_err, i
                                ),
                            ),
                        }
                    } else {
                        (
                            false,
                            format!(
                                "Not attempted: operation {} failed under an outer transaction. \
                                 Run '{} tx rollback' to undo the {} preceding operation(s).",
                                i,
                                crate::progname::get(),
                                i
                            ),
                        )
                    };
                    for (j, op) in operations.iter().enumerate().skip(i + 1) {
                        results.push(BatchOperationResult {
                            index: j,
                            command: op.command.clone(),
                            status: "skipped".to_string(),
                            result: Some(serde_json::json!({"rolled_back": rolled_back})),
                            error: Some(skip_message.clone()),
                            error_detail: None,
                        });
                    }
                    break;
                }
            }
        }
    }

    if owned_tx && failed == 0 {
        crate::commands::transaction::commit_at(&repo_root)?;
    }

    Ok(BatchResponse {
        total,
        succeeded,
        failed,
        atomic,
        dry_run,
        results,
    })
}

/// Every command a batch line may name.
///
/// One list, used by `validate`, by the parse error, and by a test that
/// checks it against the dispatcher's own match arms. Two separately
/// maintained copies of this set is the defect this release has now found
/// five times; see `batch_command_list_tests`.
pub(crate) const BATCH_COMMANDS: [&str; 7] = [
    "add", "commit", "status", "branch", "checkout", "log", "snapshot",
];

fn wrong_type(
    command: &str,
    name: &str,
    expected: &str,
    got: &serde_json::Value,
) -> crate::errors::LitError {
    format!(
        "batch {}: `{}` must be {}, not {}. A wrongly typed argument is refused rather than \
         ignored, because ignoring it would run a different operation than the one asked for \
         and report success.",
        command, name, expected, got
    )
    .into()
}

/// Read an optional boolean strictly.
fn flag(op: &BatchOperation, name: &str) -> Result<bool, crate::errors::LitError> {
    match op.args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(b)) => Ok(*b),
        Some(other) => Err(wrong_type(&op.command, name, "true or false", other)),
    }
}

/// Read an optional string strictly.
fn text<'a>(
    op: &'a BatchOperation,
    name: &str,
) -> Result<Option<&'a str>, crate::errors::LitError> {
    match op.args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(other) => Err(wrong_type(&op.command, name, "a string", other)),
    }
}

/// Read a required string, distinguishing absent from wrongly typed.
fn required_text<'a>(
    op: &'a BatchOperation,
    name: &str,
) -> Result<&'a str, crate::errors::LitError> {
    match op.args.get(name) {
        None | Some(serde_json::Value::Null) => Err(format!(
            "batch {}: `{}` is required and was not sent",
            op.command, name
        )
        .into()),
        Some(serde_json::Value::String(s)) => Ok(s),
        Some(other) => Err(wrong_type(&op.command, name, "a string", other)),
    }
}

/// Read an optional count strictly.
fn count(
    op: &BatchOperation,
    name: &str,
    default: usize,
) -> Result<usize, crate::errors::LitError> {
    match op.args.get(name) {
        None | Some(serde_json::Value::Null) => Ok(default),
        Some(value) => match value.as_u64() {
            Some(n) => Ok(n as usize),
            None => Err(wrong_type(
                &op.command,
                name,
                "a non-negative whole number",
                value,
            )),
        },
    }
}

/// Check an operation's command name and arguments without running it.
///
/// `--dry-run` calls this and nothing else, and `execute_single_operation`
/// calls it first, so the two cannot disagree about what a valid operation
/// is. Before this existed, `--dry-run` marked every parsed line "ok"
/// without calling anything: an unknown command, a `commit` with no
/// message, and a `checkout` whose `target` was the number 12345 all came
/// back `succeeded: 3, failed: 0`. A dry run that cannot fail answers no
/// question worth asking.
fn validate(op: &BatchOperation) -> Result<(), crate::errors::LitError> {
    match op.command.as_str() {
        "add" => {
            let files = op.args.get("files");
            let ok = files
                .and_then(|v| v.as_array())
                .map(|a| !a.is_empty() && a.iter().all(|f| f.is_string()))
                .unwrap_or(false);
            if !ok {
                return Err(match files {
                    None | Some(serde_json::Value::Null) => {
                        "batch add: `files` is required and was not sent".into()
                    }
                    Some(other) => {
                        wrong_type(&op.command, "files", "a non-empty array of strings", other)
                    }
                });
            }
            Ok(())
        }
        "commit" => {
            required_text(op, "message")?;
            text(op, "author")?;
            Ok(())
        }
        "status" => Ok(()),
        "branch" => {
            text(op, "name")?;
            flag(op, "delete")?;
            flag(op, "all")?;
            Ok(())
        }
        "checkout" => {
            required_text(op, "target")?;
            flag(op, "create")?;
            Ok(())
        }
        "log" => {
            count(op, "count", 10)?;
            flag(op, "oneline")?;
            Ok(())
        }
        "snapshot" => {
            required_text(op, "message")?;
            text(op, "author")?;
            Ok(())
        }
        other => Err(format!(
            "batch: '{}' is not a batch command. Use one of: {}",
            other,
            BATCH_COMMANDS.join(", ")
        )
        .into()),
    }
}

fn execute_single_operation(
    op: &BatchOperation,
) -> Result<serde_json::Value, crate::errors::LitError> {
    // The same gate `--dry-run` uses, so a dry run that passes and a real
    // run that fails on its arguments cannot disagree.
    validate(op)?;
    match op.command.as_str() {
        "add" => {
            let files: Vec<String> = op
                .args
                .get("files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let resp = crate::commands::add::execute(files)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "commit" => {
            let message = required_text(op, "message")?.to_string();
            let author = text(op, "author")?.map(str::to_string);
            let resp = crate::commands::commit::execute(message, author)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "status" => {
            let resp = crate::commands::status::execute()?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "branch" => {
            let name = text(op, "name")?.map(str::to_string);
            let delete = flag(op, "delete")?;
            let all = flag(op, "all")?;
            let resp = crate::commands::branch::execute(name, delete, all)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "checkout" => {
            let target = required_text(op, "target")?.to_string();
            let create = flag(op, "create")?;
            let resp = crate::commands::checkout::execute(target, create, false)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "log" => {
            let count = count(op, "count", 10)?;
            let oneline = flag(op, "oneline")?;
            let resp = crate::commands::log::execute(count, oneline)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        "snapshot" => {
            let message = required_text(op, "message")?.to_string();
            let author = text(op, "author")?.map(str::to_string);
            let metadata = op.args.get("metadata").cloned();
            let resp = crate::commands::snapshot::execute(message, author, metadata)?;
            serde_json::to_value(&resp).map_err(|e| e.to_string().into())
        }
        // `validate` has already refused anything else.
        other => unreachable!("validate accepted {other}"),
    }
}

#[cfg(test)]
mod batch_command_list_tests {
    use super::*;

    fn op(command: &str, args: serde_json::Value) -> BatchOperation {
        BatchOperation {
            command: command.to_string(),
            args,
        }
    }

    /// `BATCH_COMMANDS` is published in the parse error and the CLI help, so
    /// a name missing from it is a name agents are told does not exist.
    #[test]
    fn the_published_list_matches_the_dispatcher() {
        let source = include_str!("batch.rs");
        let body = source
            .split_once("fn execute_single_operation(")
            .expect("the dispatcher is still called that")
            .1;
        for name in BATCH_COMMANDS {
            assert!(
                body.contains(&format!("        \"{name}\" => {{")),
                "`{name}` is published in BATCH_COMMANDS and has no arm in the dispatcher"
            );
        }
        // And the other direction: an arm not in the list is a command no
        // caller can discover.
        for line in body.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix('"') {
                if let Some(name) = rest.split('"').next() {
                    if t.ends_with("=> {") {
                        assert!(
                            BATCH_COMMANDS.contains(&name),
                            "the dispatcher handles `{name}`, which BATCH_COMMANDS does not \
                             list, so the parse error and the help text both deny it exists"
                        );
                    }
                }
            }
        }
    }

    /// A dry run that cannot fail answers no question. These are the three
    /// cases that came back `succeeded: 3, failed: 0` before `validate`.
    #[test]
    fn a_dry_run_refuses_what_a_real_run_would_refuse() {
        assert!(validate(&op("totally-not-a-command", serde_json::json!({}))).is_err());
        assert!(validate(&op("commit", serde_json::json!({}))).is_err());
        assert!(validate(&op("checkout", serde_json::json!({"target": 12345}))).is_err());
        assert!(validate(&op("status", serde_json::json!({}))).is_ok());
        assert!(validate(&op("commit", serde_json::json!({"message": "m"}))).is_ok());
    }

    /// Same reasoning as the MCP accessors: `"true"` is not `true`, and
    /// reading it as `false` runs a different operation than the one asked
    /// for while reporting success.
    #[test]
    fn a_wrongly_typed_flag_is_refused_not_defaulted() {
        let bad = op("branch", serde_json::json!({"all": "true"}));
        assert!(
            validate(&bad).is_err(),
            "`\"true\"` was accepted as a boolean"
        );
        assert!(!flag(&op("branch", serde_json::json!({})), "all").unwrap());
        assert!(flag(&op("branch", serde_json::json!({"all": true})), "all").unwrap());
    }

    /// A required argument that was sent with the wrong type must not be
    /// reported as missing: the caller would add it and be refused again.
    #[test]
    fn a_wrongly_typed_required_argument_is_not_called_missing() {
        let err = required_text(
            &op("checkout", serde_json::json!({"target": 12345})),
            "target",
        )
        .expect_err("12345 was accepted as a string");
        let msg = err.internal_message().to_string();
        assert!(
            !msg.contains("was not sent"),
            "a wrongly typed `target` was reported as absent: {msg}"
        );
        assert!(msg.contains("must be a string"), "got: {msg}");
    }
}
