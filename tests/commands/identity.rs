//! End-to-end CLI tests for `ironvcs did` and `ironvcs ucan`.

use ironvcs::identity::did::{DidKeyPair, DidMethod};
use ironvcs::identity::ucan::{Capability, UcanToken};
use serde_json::Value;
use std::process::Command;
use tempfile::TempDir;

fn ironvcs_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ironvcs")
}

fn run_json_with_env(dir: &std::path::Path, args: &[&str], env: &[(&str, &str)]) -> (bool, Value) {
    let mut cmd = Command::new(ironvcs_bin());
    cmd.current_dir(dir).args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let output = cmd.output().expect("failed to run ironvcs binary");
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

fn run_json(dir: &std::path::Path, args: &[&str]) -> (bool, Value) {
    run_json_with_env(dir, args, &[])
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

#[test]
fn ucan_policy_enforces_writes_delegation_trusted_roots_and_ancestor_revocation() {
    let temp = TempDir::new().unwrap();
    let (ok, _) = run_json(temp.path(), &["init"]);
    assert!(ok);

    // Seed initial commit before enforcement is turned on.
    std::fs::write(temp.path().join("init.txt"), "base\n").unwrap();
    assert!(run_json(temp.path(), &["add", "init.txt"]).0);
    assert!(run_json(temp.path(), &["commit", "-m", "initial"]).0);

    // Three distinct ML-DSA-87 identities: trusted root, intermediate delegate, worker, plus untrusted attacker.
    let root = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    let delegate = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    let worker = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();
    let attacker = DidKeyPair::generate(DidMethod::MlDsa87).unwrap();

    // Enable UCAN enforcement rooted at `root` and register `delegate`'s public key.
    let (ok, en) = run_json(
        temp.path(),
        &[
            "ucan",
            "policy",
            "enable",
            "--root-did",
            &root.did,
            "--public-key",
            &root.public_key,
        ],
    );
    assert!(ok, "policy enable failed: {en}");
    let (ok, tk) = run_json(
        temp.path(),
        &[
            "ucan",
            "policy",
            "trust-key",
            &delegate.did,
            &delegate.public_key,
        ],
    );
    assert!(ok, "trust-key failed: {tk}");

    // Mismatched public key for a DID must be refused cleanly.
    let (ok, bad_key) = run_json(
        temp.path(),
        &[
            "ucan",
            "policy",
            "trust-key",
            &worker.did,
            &attacker.public_key,
        ],
    );
    assert!(!ok);
    assert_eq!(bad_key["error"]["code"].as_str(), Some("INVALID_INPUT"));

    // 1. Without a UCAN token, `commit` and `branch create` are refused with AUTH_FAILED.
    std::fs::write(temp.path().join("a.txt"), "blocked\n").unwrap();
    assert!(run_json(temp.path(), &["add", "a.txt"]).0);
    let (ok, denied_commit) = run_json(temp.path(), &["commit", "-m", "no ucan"]);
    assert!(!ok, "commit without UCAN must fail when policy is enforced");
    assert_eq!(denied_commit["error"]["code"].as_str(), Some("AUTH_FAILED"));
    assert!(denied_commit["error"]["suggestions"]
        .to_string()
        .contains("IRONVCS_UCAN"));

    let (ok, denied_branch) = run_json(temp.path(), &["branch", "feature"]);
    assert!(!ok, "branch create without UCAN must fail");
    assert_eq!(denied_branch["error"]["code"].as_str(), Some("AUTH_FAILED"));

    // Read-only `branch` list remains allowed without a UCAN.
    assert!(run_json(temp.path(), &["branch"]).0);

    // 2. Root mints a branch-creation UCAN and a parent commit UCAN (`branch:*` / `commit`) for `delegate`.
    let mut branch_ucan = UcanToken::new(
        root.did.clone(),
        worker.did.clone(),
        vec![Capability {
            resource: "branch:feature".to_string(),
            action: "branch".to_string(),
            caveats: None,
        }],
        3600,
    );
    branch_ucan
        .sign(root.private_key.as_deref().unwrap())
        .unwrap();
    let branch_cid = ironvcs::identity::ucan::save_token(temp.path(), &branch_ucan).unwrap();

    // Creating `feature` with the branch UCAN succeeds!
    let (ok, br_ok) = run_json_with_env(
        temp.path(),
        &["branch", "feature"],
        &[("IRONVCS_UCAN", &branch_cid)],
    );
    assert!(ok, "branch create with valid UCAN failed: {br_ok}");

    // Multi-hop delegation: root -> delegate (`branch:*:commit`) -> worker (`branch:feature:commit`).
    let mut parent = UcanToken::new(
        root.did.clone(),
        delegate.did.clone(),
        vec![Capability {
            resource: "branch:*".to_string(),
            action: "commit".to_string(),
            caveats: None,
        }],
        3600,
    );
    parent.sign(root.private_key.as_deref().unwrap()).unwrap();
    let parent_cid = ironvcs::identity::ucan::save_token(temp.path(), &parent).unwrap();

    let child = parent
        .delegate(
            &root.public_key,
            &delegate,
            worker.did.clone(),
            vec![Capability {
                resource: "branch:feature".to_string(),
                action: "commit".to_string(),
                caveats: None,
            }],
            1800,
        )
        .unwrap();
    let child_cid = ironvcs::identity::ucan::save_token(temp.path(), &child).unwrap();
    // Save an external copy of the child token outside `.ironvcs/ucan/` to test revocation durability.
    let external_child = temp.path().join("worker-ucan.json");
    std::fs::write(&external_child, serde_json::to_string(&child).unwrap()).unwrap();

    // `ironvcs ucan verify` validates the 2-hop ML-DSA-87 proof chain.
    let (ok, verified) = run_json(
        temp.path(),
        &[
            "ucan",
            "verify",
            &child_cid,
            "--resource",
            "branch:feature",
            "--action",
            "commit",
        ],
    );
    assert!(ok, "ucan verify failed: {verified}");
    assert_eq!(verified["details"]["chain_depth"], 1);
    assert_eq!(verified["details"]["root_issuer"], root.did);

    // 3. Using the `branch:feature` child UCAN while still on `main` is DENIED!
    let (ok, wrong_branch) = run_json_with_env(
        temp.path(),
        &["commit", "-m", "wrong branch"],
        &[("IRONVCS_UCAN", &child_cid)],
    );
    assert!(!ok, "feature-scoped UCAN must not authorize commit on main");
    assert_eq!(wrong_branch["error"]["code"].as_str(), Some("AUTH_FAILED"));

    // 4. Switch to `feature` and commit with the delegated child UCAN -> SUCCEEDS!
    assert!(run_json(temp.path(), &["checkout", "feature"]).0);
    std::fs::write(temp.path().join("feat.txt"), "allowed\n").unwrap();
    assert!(run_json(temp.path(), &["add", "feat.txt"]).0);
    let (ok, ok_commit) = run_json_with_env(
        temp.path(),
        &["commit", "-m", "authorized by delegated UCAN"],
        &[("IRONVCS_UCAN", &child_cid)],
    );
    assert!(ok, "commit with valid delegated UCAN failed: {ok_commit}");

    // 5. Self-signed wildcard UCAN from an untrusted attacker DID is DENIED!
    let mut forged = UcanToken::new(
        attacker.did.clone(),
        worker.did.clone(),
        vec![Capability {
            resource: "*".to_string(),
            action: "*".to_string(),
            caveats: None,
        }],
        3600,
    );
    forged
        .sign(attacker.private_key.as_deref().unwrap())
        .unwrap();
    let forged_json = serde_json::to_string(&forged).unwrap();
    std::fs::write(temp.path().join("feat2.txt"), "forged\n").unwrap();
    assert!(run_json(temp.path(), &["add", "feat2.txt"]).0);
    let (ok, denied_forged) = run_json_with_env(
        temp.path(),
        &["commit", "-m", "untrusted root"],
        &[("IRONVCS_UCAN", &forged_json)],
    );
    assert!(!ok, "untrusted-root UCAN must be rejected");
    assert_eq!(denied_forged["error"]["code"].as_str(), Some("AUTH_FAILED"));

    // 6. Revoking the PARENT UCAN immediately invalidates the child UCAN (even from an external copy!).
    let (ok, rev) = run_json(temp.path(), &["ucan", "revoke", &parent_cid]);
    assert!(ok, "parent revoke failed: {rev}");
    let (ok, denied_revoked) = run_json_with_env(
        temp.path(),
        &["commit", "-m", "after parent revoke"],
        &[("IRONVCS_UCAN", external_child.to_str().unwrap())],
    );
    assert!(
        !ok,
        "child UCAN must fail immediately once its parent proof is revoked"
    );
    assert_eq!(
        denied_revoked["error"]["code"].as_str(),
        Some("AUTH_FAILED")
    );

    // 7. Disabling policy restores normal unguarded commit flow.
    assert!(run_json(temp.path(), &["ucan", "policy", "disable"]).0);
    let (ok, after_disable) = run_json(temp.path(), &["commit", "-m", "policy disabled"]);
    assert!(ok, "commit after policy disable failed: {after_disable}");
}
