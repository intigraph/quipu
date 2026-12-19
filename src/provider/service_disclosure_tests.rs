//! `SERVICE` discloses no local bindings to the remote.
//!
//! cross-store-links.md proposes a bounded `VALUES` bind join (F5) governed by
//! a per-endpoint `disclose_from` rule. Until that exists, the remote must
//! receive only the inner pattern written in the query: never IRIs or
//! literals that the local side of the join produced.
use std::io::{Read, Write};

use crate::store::{Datum, Store};
use crate::types::{Op, Value};

/// Accept one request, answer `body`, and return the raw request text.
fn capture_once(body: &'static str) -> (String, std::thread::JoinHandle<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = sock.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&bytes);
            let Some(head_end) = text.find("\r\n\r\n") else {
                continue;
            };
            let length = text[..head_end]
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if bytes.len() >= head_end + 4 + length {
                break;
            }
        }
        let request = String::from_utf8_lossy(&bytes).to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        sock.write_all(response.as_bytes()).unwrap();
        request
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn service_sends_no_local_join_bindings_to_the_remote() {
    let (url, server) = capture_once(
        r#"{"head":{"vars":["x","n"]},"results":{"bindings":[{"x":{"type":"uri","value":"http://example.org/remote-only"},"n":{"type":"literal","value":"r"}}]}}"#,
    );
    let mut store = Store::open_in_memory().unwrap();
    let local = store.intern("urn:local:private-subject").unwrap();
    let marker = store.intern("http://example.org/marker").unwrap();
    store
        .transact(
            &[Datum {
                entity: local,
                attribute: marker,
                value: Value::Str("LOCAL-ONLY-LITERAL".into()),
                valid_from: "2026-01-01".into(),
                valid_to: None,
                op: Op::Assert,
            }],
            "2026-01-01T00:00:00Z",
            None,
            Some("test"),
        )
        .unwrap();
    let cfg = crate::config::FederationConfig {
        remotes: vec![crate::config::RemoteEndpoint::new("partner", &url)],
        ..Default::default()
    };
    // The local pattern binds ?x before the SERVICE block in the written
    // order; a bind join would push that binding to the remote.
    let input = serde_json::json!({
        "query": format!(
            "SELECT ?x ?n WHERE {{ ?x <http://example.org/marker> ?m . \
             SERVICE <{url}/query> {{ ?x <http://example.org/name> ?n }} }}"
        )
    });
    let _ =
        crate::mcp::query_result_with_federation(&store, &input, Some(std::sync::Arc::new(cfg)))
            .unwrap();
    let request = server.join().unwrap();
    assert!(request.contains("SELECT * WHERE"), "{request}");
    assert!(
        !request.contains("private-subject") && !request.contains("LOCAL-ONLY-LITERAL"),
        "a local binding reached the remote: {request}"
    );
    assert!(!request.contains("VALUES"), "{request}");
}
