//! A started server never makes a request replay the shape history.
//!
//! The server's own statement log says whether a query read that history, so
//! the counts are exact and do not depend on how fast the host is.
#![cfg(all(unix, feature = "shacl", feature = "onnx", feature = "server"))]
use quipu::Store;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Barrier,
    time::{Duration, Instant},
};

const REPLAY: &str = "SELECT turtle";
const CLIENTS: usize = 16;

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

impl Server {
    fn start(root: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let child = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
            .args(["--bind", &address.to_string(), "--db", "lab.db"])
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(root.join("server.log")).unwrap())
            .spawn()
            .unwrap();
        let mut server = Self { child, address };
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            assert!(server.child.try_wait().unwrap().is_none(), "{}", log(root));
            if server
                .request("GET", "/health", "")
                .is_ok_and(|r| r.0 == 200)
            {
                return server;
            }
            assert!(Instant::now() < until, "server startup timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn request(&self, method: &str, path: &str, body: &str) -> std::io::Result<(u16, String)> {
        let mut stream = TcpStream::connect_timeout(&self.address, Duration::from_secs(5))?;
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        let status = reply.split_whitespace().nth(1).unwrap().parse().unwrap();
        Ok((status, reply.split_once("\r\n\r\n").unwrap().1.to_owned()))
    }

    /// `CLIENTS` different compact queries, all in flight together.
    fn burst(&self, wave: usize) {
        let start = Barrier::new(CLIENTS);
        std::thread::scope(|scope| {
            for client in 0..CLIENTS {
                let start = &start;
                scope.spawn(move || {
                    let limit = 1 + wave * CLIENTS + client;
                    let query =
                        format!("SELECT ?o WHERE {{ <urn:lab:s> <urn:lab:p> ?o }} LIMIT {limit}");
                    start.wait();
                    let (status, body) = self
                        .request("POST", "/query", &json!({ "query": query }).to_string())
                        .unwrap();
                    assert_eq!(status, 200, "{body}");
                    let body: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(body["rows"][0]["o"], "lab:o", "{body}");
                });
            }
        });
    }
}

fn log(root: &Path) -> String {
    std::fs::read_to_string(root.join("server.log")).unwrap()
}

/// Queries the log finished, and how many times they read the shape history.
/// Each worker logs its record before its response is written.
fn replays(root: &Path) -> (usize, u64) {
    let ends: Vec<Value> = log(root)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|record| record["event"] == "query_observation_end")
        .collect();
    let reads = ends
        .iter()
        .flat_map(|end| end["sqlite_top"].as_array().expect("statement totals"))
        .filter(|entry| entry["sql"].as_str().unwrap().starts_with(REPLAY))
        .map(|entry| entry["count"].as_u64().unwrap())
        .sum();
    (ends.len(), reads)
}

/// Closed shape versions large enough that a replay is the costliest
/// statement of any query that runs one.
fn fixture(root: &Path) {
    let mut store = Store::open(root.join("lab.db").to_str().unwrap()).unwrap();
    quipu::rdf::ingest_rdf(
        &mut store,
        b"<urn:lab:s> <urn:lab:p> <urn:lab:o> .".as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-09-03T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    for version in 0..5 {
        let mut turtle = String::from("@prefix lab: <urn:lab:> .\n");
        for n in 0..2_000 {
            turtle.push_str(&format!("lab:s{n} lab:p lab:v{version} .\n"));
        }
        let at = format!("2026-09-03T00:00:{version:02}Z");
        store.load_shapes("lab", &turtle, &at).unwrap();
    }
    store.remove_shapes("lab").unwrap();
    std::fs::create_dir(root.join(".bobbin")).unwrap();
    std::fs::write(
        root.join(".bobbin/config.toml"),
        "[quipu.search]\nstartup_warm_wait_ms = 50000\n\
         [quipu.server]\nread_pool_size = 8\nquery_singleflight = true\n\
         log_query_phases = true\nlog_query_admission = true\n",
    )
    .unwrap();
}

#[test]
fn the_first_simultaneous_queries_after_a_start_replay_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let server = Server::start(dir.path());
    assert!(log(dir.path()).contains("query single-flight: ACTIVE"));
    server.burst(0);
    assert_eq!(replays(dir.path()), (CLIENTS, 0), "first burst");
    server.burst(1);
    assert_eq!(replays(dir.path()), (2 * CLIENTS, 0), "second burst");
}

#[test]
fn a_failed_startup_replay_is_reported_once_and_does_not_stop_the_server() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let database = rusqlite::Connection::open(dir.path().join("lab.db")).unwrap();
    database
        .execute(
            "INSERT INTO shapes(name,turtle,loaded_at,valid_from) VALUES('bad','<urn:','x','x')",
            [],
        )
        .unwrap();
    drop(database);
    let server = Server::start(dir.path());
    let query = json!({"query": "SELECT ?o WHERE { <urn:lab:s> <urn:lab:p> ?o }", "verbose": true});
    let (status, body) = server
        .request("POST", "/query", &query.to_string())
        .unwrap();
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("urn:lab:o"), "{body}");
    let (_, metrics) = server.request("GET", "/metrics", "").unwrap();
    for (outcome, count) in [("ready", 0), ("late", 0), ("failed", 1)] {
        let line = format!("quipu_prefix_warm_total{{outcome=\"{outcome}\"}} {count}\n");
        assert!(metrics.contains(&line), "{line}");
    }
    let log = log(dir.path());
    let lines: Vec<_> = log
        .lines()
        .filter(|line| line.starts_with("prefix bindings: "))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("startup replay failed"), "{lines:?}");
}
