/// Command tests for `lit mcp-serve`
///
/// NOTE: These tests modify the current working directory and must be run with
/// `cargo test --test command_tests -- --test-threads=1` to avoid test interference.
///
/// The mcp-serve command starts a blocking JSON-RPC server. We test the HTTP
/// mode by spawning in a thread and verifying it starts without errors.
use tempfile::TempDir;

fn init_test_repo() -> TempDir {
    let temp = TempDir::new().unwrap();
    let repo_path = temp.path().to_str().unwrap().to_string();
    ironvcs::commands::init::execute(false, Some(repo_path)).unwrap();
    temp
}

#[test]
fn test_mcp_serve_http_starts() {
    let temp = init_test_repo();
    let _cwd = super::test_helpers::CwdGuard::new(temp.path());

    let handle = std::thread::spawn(|| ironvcs::commands::mcp_serve::execute_http(19384));

    std::thread::sleep(std::time::Duration::from_millis(200));

    assert!(
        !handle.is_finished(),
        "MCP HTTP server should still be running"
    );
}

#[test]
fn mcp_stdio_exposes_and_executes_lfs_remote_tx_and_swarm_tools() {
    use serde_json::{json, Value};
    use std::io::Write;
    use std::process::{Command, Stdio};

    let repo = init_test_repo();
    let remote_repo = init_test_repo();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .current_dir(repo.path())
        .args(["mcp-serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn ironvcs mcp-serve --stdio");

    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "ironvcs_lfs_track",
                "arguments": { "patterns": ["*.glb", "*.step"] }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "ironvcs_remote",
                "arguments": {
                    "command": "add",
                    "name": "backup",
                    "url": remote_repo.path().to_str().unwrap()
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "ironvcs_remote",
                "arguments": { "command": "list", "verbose": true }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "ironvcs_tx_begin", "arguments": {} }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "ironvcs_tx_rollback", "arguments": {} }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "ironvcs_swarm_register",
                "arguments": { "agent_id": "agent-mcp" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": "ironvcs_swarm_list", "arguments": {} }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "ironvcs_lfs_track",
                "arguments": { "patterns": "*.glb" }
            }
        }),
    ];

    {
        let stdin = child.stdin.as_mut().unwrap();
        for req in &requests {
            writeln!(stdin, "{}", req).unwrap();
        }
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "mcp-serve --stdio failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let responses: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v.get("jsonrpc").is_some())
        .collect();
    assert_eq!(responses.len(), 9, "expected 9 JSON-RPC replies: {stdout}");

    // 1. tools/list publishes `ironvcs_lfs_track` with array schema for `patterns`
    let tools = responses[0]["result"]["tools"].as_array().unwrap();
    let lfs_track = tools
        .iter()
        .find(|t| t["name"] == "ironvcs_lfs_track")
        .expect("ironvcs_lfs_track missing from tools/list");
    assert_eq!(
        lfs_track["inputSchema"]["properties"]["patterns"]["type"],
        "array"
    );
    for expected in [
        "ironvcs_remote",
        "ironvcs_bisect",
        "ironvcs_lfs_migrate",
        "ironvcs_import_git",
        "ironvcs_export_git",
        "ironvcs_tx_begin",
        "ironvcs_tx_commit",
        "ironvcs_tx_rollback",
        "ironvcs_swarm_register",
        "ironvcs_swarm_lease_acquire",
    ] {
        assert!(
            tools.iter().any(|t| t["name"] == expected),
            "{expected} missing from tools/list"
        );
    }

    // 2. LFS track wrote .ironvcsattributes
    assert!(responses[1]["result"]["isError"].is_null());
    let attrs = std::fs::read_to_string(repo.path().join(".ironvcsattributes")).unwrap();
    assert!(attrs.contains("*.glb") && attrs.contains("*.step"));

    // 3-4. Remote add + list succeeded
    assert!(responses[2]["result"]["isError"].is_null());
    let remote_list = responses[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(remote_list.contains("backup"));

    // 5-6. Transaction begin + rollback succeeded
    assert!(responses[4]["result"]["isError"].is_null());
    assert!(responses[5]["result"]["isError"].is_null());

    // 7-8. Swarm register + list succeeded
    assert!(responses[6]["result"]["isError"].is_null());
    let swarm_list = responses[7]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(swarm_list.contains("agent-mcp"));

    // 9. Wrongly typed `patterns` (string instead of array) is refused with isError=true
    assert_eq!(responses[8]["result"]["isError"], true);
}
