//! Exercise startup and write authorization through the actual server binary.
#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    address: std::net::SocketAddr,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(root: &std::path::Path) -> Server {
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let log = std::fs::File::create(root.join("server.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
        .args(["--bind", &address.to_string(), "--db"])
        .arg(root.join("store.db"))
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    Server { child, address }
}

fn request(
    server: &Server,
    token: Option<&str>,
    method: &str,
    path: &str,
    body: &str,
) -> std::io::Result<(u16, serde_json::Value)> {
    let mut socket = TcpStream::connect_timeout(&server.address, Duration::from_secs(1))?;
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    write!(
        socket,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    let mut reply = String::new();
    socket.read_to_string(&mut reply)?;
    let status = reply.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = reply.split_once("\r\n\r\n").unwrap().1;
    Ok((
        status,
        serde_json::from_str(body).unwrap_or(serde_json::Value::Null),
    ))
}

fn configure(root: &std::path::Path, policy: &str) {
    std::fs::create_dir_all(root.join(".bobbin")).unwrap();
    std::fs::write(
        root.join(".bobbin/config.toml"),
        format!("[quipu.server]\nauth_token='own-fixture'\n{policy}\n"),
    )
    .unwrap();
}

fn ready(server: &mut Server, root: &std::path::Path) {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        assert!(
            server.child.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(root.join("server.log")).unwrap()
        );
        if request(server, None, "GET", "/health", "")
            .ok()
            .is_some_and(|r| r.0 == 200)
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("server did not become healthy");
}

#[test]
fn writable_private_store_refuses_leaks_and_preserves_pinned_reads() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), "read_auth='bearer'");
    let mut server = spawn(dir.path());
    ready(&mut server, dir.path());
    let own = Some("own-fixture");
    let turtle = r#"{"turtle":"<urn:read-auth:one> <urn:label> \"one\" ."}"#;
    assert_eq!(
        request(&server, own, "POST", "/knot", turtle).unwrap().0,
        200
    );
    let watermark = request(&server, own, "GET", "/watermark", "").unwrap();
    assert_eq!(watermark.0, 200);
    let tx = watermark.1["watermark_tx"].as_i64().unwrap();
    let query = r#"{"query":"SELECT ?s WHERE { ?s <urn:label> ?o }"}"#;
    let pinned = format!(r#"{{"query":"SELECT ?s WHERE {{ ?s <urn:label> ?o }}", "tx":{tx}}}"#);
    for (method, path, body) in [
        ("POST", "/query", query),
        ("POST", "/query", pinned.as_str()),
        ("GET", "/watermark", ""),
        ("POST", "/validate", r#"{"shapes":"", "data":""}"#),
        ("GET", "/stats", ""),
    ] {
        for token in [None, Some("another-store-fixture")] {
            let response = request(&server, token, method, path, body).unwrap();
            assert_eq!(response.0, 401, "{path}: {response:?}");
            assert_eq!(response.1["reason"], "missing_or_invalid_bearer_token");
            let error = response.1["error"].as_str().unwrap_or_default();
            assert!(
                !error.contains("Read endpoints") && error.contains("for reads as well"),
                "{path}: 401 claims reads are open: {error}"
            );
        }
        assert_eq!(
            request(&server, own, method, path, body).unwrap().0,
            200,
            "{path}"
        );
    }
    assert_eq!(
        request(&server, None, "POST", "/knot", turtle).unwrap().0,
        401
    );
    let second = turtle.replace("one", "two");
    assert_eq!(
        request(&server, own, "POST", "/knot", &second).unwrap().0,
        200
    );
    let head = request(&server, own, "POST", "/query", query).unwrap().1;
    let past = request(&server, own, "POST", "/query", &pinned).unwrap().1;
    assert_eq!(head["rows"].as_array().unwrap().len(), 2);
    assert_eq!(past["rows"].as_array().unwrap().len(), 1);
}

#[test]
fn default_profile_keeps_reads_open() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), "");
    let mut server = spawn(dir.path());
    ready(&mut server, dir.path());
    for token in [None, Some("another-store-fixture")] {
        assert_eq!(
            request(&server, token, "GET", "/watermark", "").unwrap().0,
            200
        );
    }
}

#[test]
fn preflight_and_startup_refuse_invalid_read_auth() {
    for settings in [
        "read_auth='bearer'",
        "auth_token='fixture'\nread_auth='bearer'\nread_auth_exempt_paths=['/query']",
        "auth_token='fixture'\nread_auth='bearer'\n[quipu.server.relay]\nupstream_url='https://example.org'\nupstream_store_id='fixture'\nupstream_key='fixture'\ngraphs=[]\n",
        "auth_token='fixture'\nread_auth='bearer'\n[quipu.server.replica]\nprimary_url='https://example.org'",
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".bobbin")).unwrap();
        let config = dir.path().join(".bobbin/config.toml");
        std::fs::write(&config, format!("[quipu.server]\n{settings}\n")).unwrap();
        for args in [vec!["--check-config", config.to_str().unwrap()], vec![]] {
            let output = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
                .args(args)
                .current_dir(dir.path())
                .env_clear()
                .env("HOME", dir.path())
                .output()
                .unwrap();
            assert!(!output.status.success());
        }
    }
}
