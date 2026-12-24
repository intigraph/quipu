//! Candidate validation must finish without touching a store or listener.
#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]

use std::{
    fs,
    net::TcpListener,
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const OPERATOR: &str = "fixture-operator-credential";

fn run(root: &Path, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
        .args(args)
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("check-config started serving or hung: {:?}", output.status);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn fixture(root: &Path, server: &str) -> std::path::PathBuf {
    let path = root.join("candidate.toml");
    fs::write(
        &path,
        format!(
            "[quipu]\nstore_path = '{}'\n[quipu.server]\n{server}\n",
            root.join("never-created/store.db").display()
        ),
    )
    .unwrap();
    path
}

fn check(root: &Path, path: &Path, accepted: bool) -> Output {
    let bytes = fs::read(path).unwrap();
    let output = run(root, &["--check-config", path.to_str().unwrap()]);
    assert_eq!(
        output.status.success(),
        accepted,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert!(!root.join("never-created").exists(), "opened the store");
    assert!(
        !root.join(".bobbin/quipu").exists(),
        "opened fallback store"
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains(OPERATOR));
    output
}

#[test]
fn explicit_candidate_ignores_fallback_and_never_binds_or_opens_store() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    // A real listener already owns the configured port: validation still passes.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    fs::create_dir(root.join(".bobbin")).unwrap();
    fs::write(root.join(".bobbin/config.toml"), "invalid fallback [").unwrap();
    let path = fixture(
        root,
        &format!("bind = '{}'", listener.local_addr().unwrap()),
    );
    let output = check(root, &path, true);
    assert!(String::from_utf8_lossy(&output.stdout).contains("configuration valid"));
}

#[test]
fn incident_profile_and_registry_fail_closed_without_store_access() {
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let registry = root.join("registry.json");
    fs::write(
        &registry,
        serde_json::to_vec(&serde_json::json!({
            "version": 1, "credentials": [{"credential_id": "gateway-test",
            "principal": "urn:test:gateway", "audience": "quipu",
            "token_sha256": format!("{:x}", Sha256::digest(b"distinct-fixture-gateway"))}]
        }))
        .unwrap(),
    )
    .unwrap();
    let authority = format!(
        "auth_token = '{OPERATOR}'\nattest_gateway_credentials_file = '{}'",
        registry.display()
    );
    let path = fixture(root, &authority);
    let output = check(root, &path, false);
    assert!(String::from_utf8_lossy(&output.stderr).contains("native attest HTTP is disabled"));
    let path = fixture(root, &format!("{authority}\nattest_http = true"));
    check(root, &path, true);
    let path = fixture(
        root,
        &format!("{authority}\nattest_http = true\nread_only = true"),
    );
    check(root, &path, false);
    fs::write(&registry, "malformed registry").unwrap();
    let path = fixture(root, &format!("{authority}\nattest_http = true"));
    check(root, &path, false);
    fs::remove_file(&registry).unwrap();
    check(root, &path, false);
}

/// The block as a deployment template renders it: the verifier registry, then
/// the nested policy table, after the writer's own server keys.
#[test]
fn rendered_scoped_replication_block_is_accepted_and_a_misspelling_refused() {
    use quipu::read_authorization::OwnerReadPolicy;
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (registry, policy) = (root.join("registry.json"), root.join("policy.db"));
    let owner = "urn:example:read-authority";
    fs::write(
        &registry,
        serde_json::to_vec(&serde_json::json!({
            "version": 1, "credentials": [{"credential_id": "relay-test",
            "principal": "urn:example:relay", "audience": "quipu",
            "token_sha256": format!("{:x}", Sha256::digest(b"distinct-fixture-relay"))}]
        }))
        .unwrap(),
    )
    .unwrap();
    OwnerReadPolicy::open(policy.to_str().unwrap(), owner).unwrap();
    // The source store must exist, so that the check can prove the policy
    // database is a different file. It is never opened.
    let store = root.join("source.db");
    fs::write(&store, "sentinel, not a database").unwrap();
    let rendered = format!(
        "[quipu]\nstore_path = \"{}\"\n\
         [quipu.server]\n\
         auth_token = \"{OPERATOR}\"\n\
         [quipu.server.scoped_replication]\n\
         credentials_file = \"{}\"\n\
         [quipu.server.scoped_replication.policy]\n\
         policy_path = \"{}\"\n\
         owner = \"{owner}\"\n",
        store.display(),
        registry.display(),
        policy.display()
    );
    let path = root.join("candidate.toml");
    fs::write(&path, &rendered).unwrap();
    let output = check(root, &path, true);
    assert!(String::from_utf8_lossy(&output.stdout).contains("configuration valid"));

    // Each misspelling would otherwise start a source with no scoped profile.
    for (from, to) in [
        ("server.scoped_replication", "server.scoped_replicaton"),
        ("server.scoped_replication", "server.scoped-replication"),
        (
            "quipu.server.scoped_replication",
            "quipu.scoped_replication",
        ),
        ("credentials_file", "credential_file"),
        ("policy_path", "policy_file"),
    ] {
        fs::write(&path, rendered.replace(from, to)).unwrap();
        check(root, &path, false);
    }
    // The accepted block is validated, not merely tolerated.
    let shared = rendered.replace("policy.db", "source.db");
    fs::write(&path, shared).unwrap();
    check(root, &path, false);
    fs::write(&path, &rendered).unwrap();
    check(root, &path, true);
    fs::remove_file(&registry).unwrap();
    check(root, &path, false);
    assert_eq!(fs::read(&store).unwrap(), b"sentinel, not a database");
}

#[test]
fn missing_malformed_and_mixed_arguments_never_fall_through_to_serving() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let missing = root.join("missing.toml");
    for args in [
        vec!["--check-config"],
        vec!["--check-config", missing.to_str().unwrap()],
        vec!["--check-config", "candidate.toml", "--version"],
        vec!["--check-config=candidate.toml"],
    ] {
        assert!(!run(root, &args).status.success());
    }
    let path = root.join("candidate.toml");
    fs::write(
        &path,
        format!("[quipu.server]\nauth_token = '{OPERATOR}'\nattest_http = 'not a bool'\n"),
    )
    .unwrap();
    check(root, &path, false);
    // The serving loader's misplaced scoped-profile refusal is shared too.
    fs::write(&path, "[quipu.server]\nscoped_read = {}\n").unwrap();
    check(root, &path, false);
    assert!(!root.join(".bobbin").exists());
}
