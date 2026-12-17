//! End-to-end CLI tests for `ironvcs did` and `ironvcs ucan`.

use ironvcs::identity::ucan::UcanToken;
use serde_json::Value;
use std::process::Command;
use tempfile::TempDir;

fn ironvcs_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ironvcs")
}

fn run_json(dir: &std::path::Path, args: &[&str]) -> (bool, Value) {
    let output = Command::new(ironvcs_bin())
        .current_dir(dir)
        .args(args)
        .output()
        .expect("failed to run ironvcs binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let body = if !stdout.trim().is_empty() {
        stdout.as_ref()
    } else {
        stderr.as_ref()
    };
    let parsed: Value = serde_json::from_str(body).unwrap_or_else(|e| {
        panic!(
            "expected JSON output from `ironvcs {:?}`: {}\nstdout: {}\nstderr: {}",
            args, e, stdout, stderr
        )
    });
    (output.status.success(), parsed)
}

#[test]
fn did_generate_defaults_to_ml_dsa_87_and_issues_verifiable_ucan() {
    let temp = TempDir::new().unwrap();
    let (ok, _) = run_json(temp.path(), &["init"]);
    assert!(ok, "init failed");

    // Default `did generate` uses ML-DSA-87 (FIPS 204)
    let (ok, gen) = run_json(temp.path(), &["did", "generate"]);
    assert!(ok, "did generate failed: {}", gen);
    let issuer_did = gen["did"].as_str().unwrap().to_string();
    assert!(issuer_did.starts_with("did:ironvcs:"));
    let vm = &gen["details"]["verification_method"][0];
    assert_eq!(vm["type"].as_str().unwrap(), "MlDsa87VerificationKey2024");
    let pub_hex = vm["public_key_hex"].as_str().unwrap().to_string();
    assert_eq!(hex::decode(&pub_hex).unwrap().len(), 2592);

    // Issue a UCAN token and verify its ML-DSA-87 signature against the DID public key
    let audience_did = "did:ironvcs:TargetAgentDidForTest";
    let (ok, issued) = run_json(
        temp.path(),
        &[
            "ucan",
            "issue",
            audience_did,
            "--resource",
            "branch:main",
            "--action",
            "push",
            "--duration",
            "600",
        ],
    );
    assert!(ok, "ucan issue failed: {}", issued);
    let cid = issued["token_cid"].as_str().unwrap().to_string();
    assert_eq!(cid.len(), 64);

    let token: UcanToken = serde_json::from_value(issued["details"].clone()).unwrap();
    assert_eq!(token.issuer, issuer_did);
    assert_eq!(token.audience, audience_did);
    assert!(token.verify(&pub_hex).unwrap());
    assert!(token.has_capability("branch:main", "push"));
    assert!(!token.has_capability("branch:main-prod", "push"));

    // List all tokens without an audience argument
    let (ok, listed) = run_json(temp.path(), &["ucan", "list"]);
    assert!(ok, "ucan list failed: {}", listed);
    assert_eq!(listed["details"].as_array().unwrap().len(), 1);

    // Revoke by full 64-char CID
    let (ok, revoked) = run_json(temp.path(), &["ucan", "revoke", &cid]);
    assert!(ok, "ucan revoke failed: {}", revoked);

    let (ok, after) = run_json(temp.path(), &["ucan", "list"]);
    assert!(ok, "ucan list after revoke failed: {}", after);
    assert!(after["details"].as_array().unwrap().is_empty());
}

#[test]
fn did_generate_refuses_unimplemented_ed25519_and_unknown_methods() {
    let temp = TempDir::new().unwrap();
    let (ok, _) = run_json(temp.path(), &["init"]);
    assert!(ok);

    let (ok, ed_resp) = run_json(temp.path(), &["did", "generate", "--method", "ed25519"]);
    assert!(!ok, "ed25519 should fail honestly");
    assert_eq!(ed_resp["error"]["code"].as_str(), Some("NOT_IMPLEMENTED"));

    let (ok, bad_resp) = run_json(temp.path(), &["did", "generate", "--method", "rsa"]);
    assert!(!ok, "unknown method should fail");
    assert_eq!(bad_resp["error"]["code"].as_str(), Some("INVALID_INPUT"));
}

#[test]
fn ucan_revoke_rejects_path_traversal() {
    let temp = TempDir::new().unwrap();
    let (ok, _) = run_json(temp.path(), &["init"]);
    assert!(ok);

    let (ok, resp) = run_json(temp.path(), &["ucan", "revoke", "../../config"]);
    assert!(!ok, "path traversal CID must be rejected");
    assert_eq!(resp["error"]["code"].as_str(), Some("INVALID_INPUT"));
}
