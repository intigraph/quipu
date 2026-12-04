//! Two actual listeners: a materialized identity store and a live read-only commons.
#![cfg(all(unix, feature = "shacl", feature = "onnx", feature = "server"))]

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

fn spawn(root: &std::path::Path, db: &std::path::Path) -> Server {
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let log = std::fs::File::create(root.join("server.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
        .args(["--bind", &address.to_string(), "--db"])
        .arg(db)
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
    let content_type = if path == "/update" {
        "application/sparql-update"
    } else {
        "application/json"
    };
    let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    write!(
        socket,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{auth}Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    let mut reply = String::new();
    socket.read_to_string(&mut reply)?;
    let status = reply.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = reply.split_once("\r\n\r\n").unwrap().1;
    Ok((
        status,
        serde_json::from_str(body).unwrap_or_else(|_| serde_json::Value::String(body.into())),
    ))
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

use quipu::Store;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

const AT: &str = "2026-01-01T00:00:00Z";
const GRAPH: &str = "https://example.org/commons";
const SEAT: &str = "FAKE_SEAT_BEARER";
const COMMONS: &str = "FAKE_COMMONS_BEARER";

fn call(server: &Server, token: &str, path: &str, body: Value) -> (u16, Value) {
    request(server, Some(token), "POST", path, &body.to_string()).unwrap()
}

fn config(root: &Path, bearer: &str, attachment: Option<&Path>) {
    fs::create_dir_all(root.join(".bobbin")).unwrap();
    let mut text = format!(
        "[quipu]\nbase_ns='https://example.org/'\n[quipu.embedding]\nauto_embed=false\n[quipu.search]\nkeyword=true\nshard_timeout_ms=5000\n[quipu.server]\nauth_token='{bearer}'\nread_auth='bearer'\n"
    );
    if let Some(path) = attachment {
        text += &format!(
            "[[quipu.attachments]]\nalias='commons'\npath='{}'\n",
            path.display()
        );
    }
    fs::write(root.join(".bobbin/config.toml"), text).unwrap();
}

fn mini(root: &Path) -> std::path::PathBuf {
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let home = root.join("home.db");
    let mut store = Store::open(home.to_str().unwrap()).unwrap();
    store.set_base_ns("https://example.org/");
    quipu::tool_knot(&mut store, &json!({"turtle":"<https://example.org/seed> <https://example.org/value> \"base\" .", "timestamp":AT})).unwrap();
    drop(store);
    Store::adopt(home.to_str().unwrap()).unwrap();
    let store = Store::open_cold_read_only(&home).unwrap();
    let graph = quipu::schema::ROOT_GRAPH_IRI;
    let pin = json!({"graph":graph,"file_id":"home","store_id":store.store_id().unwrap(),
        "log_epoch":store.log_epoch().unwrap(),"generation":1,"policy":"local-v1"});
    drop(store);
    let catalog = root.join("catalog.json");
    let minis = root.join("minis");
    fs::create_dir(&minis).unwrap();
    fs::set_permissions(&minis, fs::Permissions::from_mode(0o700)).unwrap();
    let owners = root.join("owners.json");
    for (path, value) in [
        (
            &catalog,
            json!({"version":1,"revision":1,"legacy_store_id":pin["store_id"],
            "max_graphs":8,"sets":[],"legacy":{"participant":pin,"graphs":[graph]},
            "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,"max_queued":1,"max_connections":8}}),
        ),
        (
            &owners,
            json!({"version":1,"owners":{"local":{"kind":"legacy","catalog_file":catalog,
            "root":root,"graph":graph,"mini_directory":minis,"installed_policy":"local-v1",
            "catalog_revision":1,"owner_generation":1,"policy":{},"actor":"example-owner","enrolled":null}}}),
        ),
    ] {
        fs::write(path, value.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args([
            "mini",
            "materialize",
            "--owner",
            "local",
            "--name",
            "seat",
            "--writable",
            graph,
            "--timestamp",
            AT,
        ])
        .env_clear()
        .env("HOME", root)
        .env("QUIPU_MINI_OWNERS", owners)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    minis.join("seat.db")
}

#[test]
fn materialized_identity_serves_live_read_only_commons() {
    let dir = tempfile::tempdir().unwrap();
    let seat_dir = dir.path().join("seat");
    let commons_dir = dir.path().join("commons");
    fs::create_dir(&seat_dir).unwrap();
    fs::create_dir(&commons_dir).unwrap();
    let seat_db = mini(&seat_dir);
    // Materialization copies facts, not the derived lexical index. Prepare
    // existing files explicitly before requesting hybrid search.
    {
        let store = Store::open(seat_db.to_str().unwrap()).unwrap();
        store.initialize_lexical_index().unwrap();
        while !store.backfill_lexical_batch(100).unwrap().complete {}
    }
    let raw = commons_dir.join("raw.db");
    let commons_db = commons_dir.join("commons.db");
    {
        let mut store = Store::open(raw.to_str().unwrap()).unwrap();
        store.set_base_ns("https://example.org/");
        store.graph_create(GRAPH).unwrap();
        store.initialize_lexical_index().unwrap();
        quipu::tool_knot(&mut store, &json!({"graph":GRAPH,"turtle":"<https://example.org/shared> <http://www.w3.org/2000/01/rdf-schema#label> \"shared compass\" .", "timestamp":AT})).unwrap();
        let id = store.lookup("https://example.org/shared").unwrap().unwrap();
        store
            .vector_store()
            .embed_entity(id, "shared compass", &[1.0, 0.0], AT)
            .unwrap();
        store.backfill_lexical_batch(100).unwrap();
    }
    // Independent stores need disjoint term spaces before composition.
    quipu::store::respace::respace_file(&raw, &commons_db, 3).unwrap();
    config(&commons_dir, COMMONS, None);
    let mut commons = spawn(&commons_dir, &commons_db);
    ready(&mut commons, &commons_dir);
    config(&seat_dir, SEAT, Some(&commons_db));
    let mut seat = spawn(&seat_dir, &seat_db);
    ready(&mut seat, &seat_dir);
    let query =
        json!({"query":format!("SELECT ?s FROM <{GRAPH}> WHERE {{ ?s ?p ?o }}"),"verbose":true});
    let shared = call(&seat, SEAT, "/query", query.clone());
    assert_eq!(shared.0, 200, "{shared:?}");
    assert_eq!(shared.1["count"], 1, "{shared:?}");
    let seed = call(
        &seat,
        SEAT,
        "/query",
        json!({"query":"SELECT ?s WHERE { ?s <https://example.org/value> ?o }"}),
    );
    assert_eq!(seed.0, 200, "{seed:?}");
    assert_eq!(seed.1["count"], 1);
    let shapes = json!({"action":"load","name":"example","turtle":"@prefix sh: <http://www.w3.org/ns/shacl#> . <https://example.org/Shape> a sh:NodeShape ; sh:targetClass <https://example.org/Thing> ."});
    assert_eq!(call(&seat, SEAT, "/shapes", shapes).0, 200);
    let local =
        json!({"turtle":"<https://example.org/local> <https://example.org/value> \"local\" ."});
    assert_eq!(call(&seat, SEAT, "/knot", local).0, 200);
    let written = call(
        &seat,
        SEAT,
        "/query",
        json!({"query":"SELECT ?o WHERE { <https://example.org/local> <https://example.org/value> ?o }"}),
    );
    assert_eq!(written.1["count"], 1, "{written:?}");
    let search = json!({"query":"shared compass","embedding":[1.0,0.0],"mode":"hybrid","all_graphs":true,"verbose":true});
    let found = call(&seat, SEAT, "/search", search.clone());
    assert_eq!(found.0, 200, "{found:?}");
    assert_eq!(found.1["search_scope"]["execution"], "parallel-graphs/v1");
    assert_eq!(found.1["search_scope"]["partial"], false, "{found:?}");
    let hit = found.1["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["entity"] == "https://example.org/shared")
        .unwrap();
    assert_eq!(hit["provenance"][0]["store"], "commons");
    assert_eq!(hit["provenance"][0]["graph"], GRAPH);
    for (path, body) in [("/query", query.clone()), ("/search", search.clone())] {
        for token in [None, Some(COMMONS)] {
            assert_eq!(
                request(&seat, token, "POST", path, &body.to_string())
                    .unwrap()
                    .0,
                401
            );
        }
    }
    for path in ["/health", "/version"] {
        assert_eq!(request(&seat, None, "GET", path, "").unwrap().0, 200);
    }
    let refused = call(
        &seat,
        SEAT,
        "/knot",
        json!({"graph":GRAPH,"turtle":"<https://example.org/forbidden> <https://example.org/value> \"no\" ."}),
    );
    assert!(refused.0 >= 400, "{refused:?}");
    assert!(
        refused.1.to_string().to_lowercase().contains("read-only"),
        "{refused:?}"
    );
    assert_eq!(call(&seat, SEAT, "/query", query.clone()).1["count"], 1);
    // A mixed request must not commit its local prefix before refusing the attachment.
    let mixed = format!(
        "INSERT DATA {{ <https://example.org/partial> <https://example.org/value> \"no\" . GRAPH <{GRAPH}> {{ <https://example.org/forbidden> <https://example.org/value> \"no\" . }} }}"
    );
    let rejected = request(&seat, Some(SEAT), "POST", "/update", &mixed).unwrap();
    assert!(rejected.0 >= 400, "{rejected:?}");
    assert!(rejected.1.to_string().contains("read-only"), "{rejected:?}");
    let partial = json!({"query":"SELECT ?o WHERE { <https://example.org/partial> ?p ?o }"});
    assert_eq!(call(&seat, SEAT, "/query", partial).1["count"], 0);
    let absent =
        json!({"query":"SELECT ?s WHERE { GRAPH ?g { <https://example.org/forbidden> ?p ?s } }"});
    assert_eq!(call(&seat, SEAT, "/query", absent).1["count"], 0);
    assert_eq!(
        call(&commons, COMMONS, "/query", query.clone()).1["count"],
        1
    );
    let connection = rusqlite::Connection::open_with_flags(
        &commons_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mode: String = connection
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode.to_lowercase(), "wal");
    // Warm attachment readers above, then commit through the other process.
    let committed = call(
        &commons,
        COMMONS,
        "/knot",
        json!({"graph":GRAPH,"turtle":"<https://example.org/later> <http://www.w3.org/2000/01/rdf-schema#label> \"shared compass later\" ."}),
    );
    assert_eq!(committed.0, 200, "{committed:?}");
    let started = Instant::now();
    let visible = call(&seat, SEAT, "/query", query);
    assert_eq!(visible.1["count"], 2, "{visible:?}");
    let fresh = call(&seat, SEAT, "/search", search);
    assert_eq!(fresh.0, 200, "{fresh:?}");
    assert_eq!(fresh.1["search_scope"]["partial"], false, "{fresh:?}");
    assert!(
        fresh.1["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["entity"] == "https://example.org/later"),
        "{fresh:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    eprintln!(
        "commons commit visible on first subsequent query in {:?}",
        started.elapsed()
    );
}
