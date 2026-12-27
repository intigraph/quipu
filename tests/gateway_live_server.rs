//! Owner CLI changes are visible to the same running server, without restart.
#![cfg(all(unix, feature = "shacl", feature = "onnx", feature = "server"))]
use base64::Engine as _;
use quipu::{Store, attest_gateway::Grant, store::attested_write::Proposal};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server(Child, SocketAddr);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Server {
    fn request(&self, method: &str, path: &str, body: &Value) -> std::io::Result<(u16, String)> {
        let mut stream = TcpStream::connect_timeout(&self.1, Duration::from_secs(1))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let body = body.to_string();
        let auth = if path == "/health" {
            ""
        } else {
            "Authorization: Bearer fixture-gateway\r\n"
        };
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        Ok((
            reply.split_whitespace().nth(1).unwrap().parse().unwrap(),
            reply,
        ))
    }
    fn challenge(&self, proposal: &Proposal, admitted: bool) {
        let (code, reply) = self
            .request("POST", "/attest/challenge", &json!(proposal))
            .unwrap();
        assert_eq!(code == 200, admitted, "{reply}");
    }
}
fn cli(root: &Path, args: &[&str]) {
    let out = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .arg("signer")
        .args(args)
        .arg("--db")
        .arg(root.join("store.db"))
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}
fn apply(root: &Path, grant: &Grant, proposal: &Proposal) {
    use std::os::unix::fs::PermissionsExt;
    let packet = root.join("packet.json");
    std::fs::write(
        &packet,
        serde_json::to_vec(&json!({"grant":grant,"proposal":proposal})).unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(&packet, std::fs::Permissions::from_mode(0o600)).unwrap();
    cli(root, &["gateway-grant", packet.to_str().unwrap()]);
}

#[test]
fn gateway_live_cli_apply_revoke_enable_disable_without_restart() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::create_dir(root.join(".bobbin")).unwrap();
    std::fs::write(
        root.join("gateway.json"),
        serde_json::to_vec(&json!({
            "version":1,"credentials":[{"credential_id":"gateway-v1","principal":"urn:test:gateway",
            "audience":"quipu","token_sha256":format!("{:x}",Sha256::digest(b"fixture-gateway"))}]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(root.join(".bobbin/config.toml"), format!(
        "[quipu]\nbase_ns='https://example.org/ontology/'\n[quipu.embedding]\nauto_embed=false\n[quipu.server]\nauth_token='fixture-operator'\nattest_http=true\nattest_gateway_max_lifetime_secs=1800\nattest_gateway_credentials_file='{}'\n", root.join("gateway.json").display())).unwrap();
    let mut cose = vec![0xa4, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21, 0x58, 0x20];
    cose.extend(1..=32u8);
    let cose = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(cose);
    let expiry = (quipu::time::epoch_secs() + 86400).to_string();
    cli(
        &root,
        &[
            "enroll",
            "--credential-id",
            "dGVzdA",
            "--cose-key",
            &cose,
            "--scheme",
            "webauthn-eddsa",
            "--origin",
            "https://signer.example.org",
            "--rp-id",
            "signer.example.org",
            "--actor",
            "fixture-human",
            "--expires-at",
            &expiry,
            "--graph",
            "https://example.org/answers",
        ],
    );
    cli(&root, &["protect-graph", "https://example.org/answers"]);
    let (mut grant, proposal) = {
        let store = Store::open(root.join("store.db").to_str().unwrap()).unwrap();
        store.graph_create("https://example.org/requests").unwrap();
        let proposal: Proposal = serde_json::from_value(json!({"signer":"dGVzdA","graph":"https://example.org/answers",
            "datums":[{"s":"urn:test:decision","p":"urn:test:choice","o":{"kind":"str","value":"yes"}}],
            "expect":[{"graph":"https://example.org/requests","s":"urn:test:request","p":"urn:test:revision","o":null}]})).unwrap();
        let now = quipu::time::epoch_secs();
        let grant = Grant {
            version: 1,
            id: "live-grant".into(),
            revision: 1,
            principal: "urn:test:gateway".into(),
            credential_id: "gateway-v1".into(),
            signer: proposal.signer.clone(),
            pattern: None,
            proposal_sha256: quipu::attest_gateway::proposal_digest(&proposal).unwrap(),
            answer: store.writer_graph_instance(&proposal.graph).unwrap(),
            context: vec![
                store
                    .writer_graph_instance("https://example.org/requests")
                    .unwrap(),
            ],
            valid_from: now,
            valid_until: now + 1800,
            revoked: false,
        };
        (grant, proposal)
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let child = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
        .args(["--bind", &address.to_string(), "--db"])
        .arg(root.join("store.db"))
        .current_dir(&root)
        .env_clear()
        .env("HOME", &root)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(root.join("server.log")).unwrap())
        .spawn()
        .unwrap();
    let mut server = Server(child, address);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(root.join("server.log")).unwrap()
        );
        if server
            .request("GET", "/health", &json!({}))
            .is_ok_and(|r| r.0 == 200)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server did not start: {}",
            std::fs::read_to_string(root.join("server.log")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    cli(&root, &["enable"]);
    server.challenge(&proposal, false);
    apply(&root, &grant, &proposal);
    server.challenge(&proposal, true);
    server.challenge(&proposal, true); // The first one was never signed.
    grant.revision += 1;
    apply(&root, &grant, &proposal);
    cli(&root, &["disable"]);
    server.challenge(&proposal, false);
    cli(&root, &["enable"]);
    server.challenge(&proposal, true);
    grant.revision += 1;
    apply(&root, &grant, &proposal); // Fresh revision isolates revocation.
    grant.revision += 1;
    grant.revoked = true;
    apply(&root, &grant, &proposal);
    server.challenge(&proposal, false);
    grant.revision += 1;
    grant.revoked = false;
    apply(&root, &grant, &proposal);
    server.challenge(&proposal, true);
    assert!(server.0.try_wait().unwrap().is_none());
}
