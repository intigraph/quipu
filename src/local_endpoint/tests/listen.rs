//! The Unix socket and loopback listener: UID plus token, fail closed.
use std::io::{Read, Write};
use std::sync::Arc;

use super::*;
use crate::local_endpoint::listen::{
    LocalAuth, LocalCredential, bind_unix, check_loopback, serve_loopback, serve_unix, token_digest,
};

const TOKEN_A: &str = "local-token-for-lead-a";
const TOKEN_B: &str = "local-token-for-lead-b";

struct Served {
    _runtime: tokio::runtime::Runtime,
    socket: PathBuf,
    tcp: std::net::SocketAddr,
    _f: Fixture,
}

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

fn credential(principal: &str, token: &str, uid: Option<u32>, loopback: bool) -> LocalCredential {
    LocalCredential {
        principal: principal.into(),
        token_sha256: token_digest(token),
        uid,
        loopback,
    }
}

fn serve() -> Served {
    let f = fixture();
    let e = Arc::new(endpoint(&f.manifest));
    let auth = Arc::new(
        LocalAuth::new(vec![
            credential("lead-a", TOKEN_A, Some(uid()), true),
            // B's credential belongs to another UID and never to loopback.
            credential("lead-b", TOKEN_B, Some(uid().wrapping_add(1)), false),
        ])
        .unwrap(),
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let socket = f.root.join("q.sock");
    let (unix, tcp) = runtime.block_on(async {
        let unix = bind_unix(&socket).unwrap();
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        (unix, tcp)
    });
    let addr = tcp.local_addr().unwrap();
    runtime.spawn(serve_unix(unix, e.clone(), auth.clone()));
    runtime.spawn(serve_loopback(tcp, e, auth));
    Served {
        _runtime: runtime,
        socket,
        tcp: addr,
        _f: f,
    }
}

/// Send one HTTP/1.1 request; return the status, the raw head and the body.
fn send(
    stream: &mut impl ReadWrite,
    method: &str,
    path: &str,
    headers: &[&str],
    body: &str,
) -> (u16, String, String) {
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: local\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for header in headers {
        request.push_str(header);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head[9..12].parse().unwrap();
    (status, head.to_ascii_lowercase(), body.to_owned())
}

trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

fn unix(
    s: &Served,
    method: &str,
    path: &str,
    headers: &[&str],
    body: &str,
) -> (u16, String, String) {
    let mut stream = std::os::unix::net::UnixStream::connect(&s.socket).unwrap();
    send(&mut stream, method, path, headers, body)
}

fn tcp(
    s: &Served,
    method: &str,
    path: &str,
    headers: &[&str],
    body: &str,
) -> (u16, String, String) {
    let mut stream = std::net::TcpStream::connect(s.tcp).unwrap();
    send(&mut stream, method, path, headers, body)
}

fn bearer(token: &str) -> String {
    format!("Authorization: Bearer {token}")
}

fn reason(body: &str) -> String {
    serde_json::from_str::<Value>(body).unwrap()["reason"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn the_socket_requires_the_peer_uid_and_a_token_and_fails_closed() {
    let s = serve();
    let query = select(A_DRAFT).to_string();
    let a = bearer(TOKEN_A);
    let refused: [(&[&str], &str); 5] = [
        (&[], "no credential"),
        (&["Authorization: Bearer wrong-token"], "unknown token"),
        (&["Authorization: Basic Zm9vOmJhcg=="], "wrong scheme"),
        (&[&a, &a], "repeated credential"),
        (&[&bearer(TOKEN_B)], "token presented by another UID"),
    ];
    for (headers, case) in refused {
        let (status, _, body) = unix(&s, "POST", "/query", headers, &query);
        assert_eq!(
            (status, reason(&body).as_str()),
            (401, "local_identity_required"),
            "{case}"
        );
        assert!(!body.contains(TOKEN_A) && !body.contains(TOKEN_B), "{case}");
    }
    // An unauthenticated caller learns nothing about operations either.
    assert_eq!(unix(&s, "GET", "/version", &[], "").0, 401);

    let (status, _, body) = unix(&s, "POST", "/query", &[&a], &query);
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = unix(&s, "GET", "/version", &[&a], "");
    assert_eq!(status, 200);
    assert!(body.contains("POST /episode"));
    let (status, _, body) = unix(&s, "POST", "/set", &[&a], "{}");
    assert_eq!(
        (status, reason(&body).as_str()),
        (404, "operation_not_local")
    );
    let (status, _, body) = unix(&s, "POST", "/knot", &[&a], "not json");
    assert_eq!((status, reason(&body).as_str()), (400, "invalid_request"));

    let mode = std::fs::metadata(&s.socket).unwrap();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
        0o600
    );
}

#[test]
fn loopback_accepts_only_loopback_credentials() {
    let s = serve();
    let query = select(A_DRAFT).to_string();
    let (status, _, body) = tcp(&s, "POST", "/query", &[&bearer(TOKEN_A)], &query);
    assert_eq!(status, 200, "{body}");
    for headers in [vec![], vec![bearer(TOKEN_B)], vec![bearer("wrong")]] {
        let headers: Vec<&str> = headers.iter().map(String::as_str).collect();
        let (status, _, body) = tcp(&s, "POST", "/query", &headers, &query);
        assert_eq!(
            (status, reason(&body).as_str()),
            (401, "local_identity_required")
        );
    }
    assert!(check_loopback("0.0.0.0:3031".parse().unwrap()).is_err());
    assert!(check_loopback("[::1]:3031".parse().unwrap()).is_ok());
}

#[test]
fn routes_carry_admission_headers_and_metrics_over_http() {
    let s = serve();
    let a = bearer(TOKEN_A);
    let governed = json!({"name": "governed", "graph": A_DRAFT,
                          "nodes": [{"name": "d", "type": "urn:example:Directive"}]});
    let (status, _, body) = unix(&s, "POST", "/episode", &[&a], &governed.to_string());
    assert_eq!((status, reason(&body).as_str()), (403, "home_required"));

    let note = knot(
        A_DRAFT,
        "ex:item1 ex:draftNote \"n\" . ex:item1 a ex:Note .",
    );
    assert_eq!(unix(&s, "POST", "/knot", &[&a], &note.to_string()).0, 200);
    let join = json!({"query": format!(
        "SELECT ?t FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> WHERE {{ ?s <urn:example:title> ?t ; <urn:example:draftNote> ?n }}"
    )})
    .to_string();
    let (status, head, body) = unix(&s, "POST", "/query", &[&a], &join);
    assert_eq!(status, 200, "{body}");
    assert!(head.contains("x-quipu-replica-source-tx: 41"), "{head}");
    assert!(body.contains("row_graphs"));
    let (status, _, body) = unix(
        &s,
        "POST",
        "/query",
        &[&a, "X-Quipu-Min-Source-Tx: 42"],
        &join,
    );
    assert_eq!(
        (status, reason(&body).as_str()),
        (409, "min_source_tx_not_covered")
    );
    let repeated = [
        a.as_str(),
        "X-Quipu-Min-Source-Tx: 41",
        "X-Quipu-Min-Source-Tx: 41",
    ];
    let (status, _, body) = unix(&s, "POST", "/query", &repeated, &join);
    assert_eq!(
        (status, reason(&body).as_str()),
        (400, "invalid_min_source_tx")
    );

    let (status, head, body) = unix(&s, "GET", "/metrics", &[&a], "");
    assert_eq!(status, 200);
    assert!(head.contains("text/plain"));
    assert!(body.contains("quipu_local_relay_lag_samples 1"), "{body}");
}

#[test]
fn the_principal_map_is_validated_and_never_prints_a_credential() {
    let good = credential("lead-a", TOKEN_A, Some(1), false);
    assert!(!format!("{good:?}").contains(&good.token_sha256));
    let dup = credential("lead-b", TOKEN_A, Some(2), false);
    assert!(LocalAuth::new(vec![good.clone(), dup]).is_err());
    let mut bad = good.clone();
    bad.token_sha256 = "ABC".into();
    assert!(LocalAuth::new(vec![bad]).is_err());
    let nowhere = credential("lead-a", TOKEN_A, None, false);
    assert!(LocalAuth::new(vec![nowhere]).is_err());

    let dir = tempfile::tempdir().unwrap();
    let taken = dir.path().join("taken");
    std::fs::write(&taken, b"").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async { assert!(bind_unix(&taken).is_err()) });
}
