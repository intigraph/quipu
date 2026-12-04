//! Writable allocated stores mounted by a second, live server.
#![cfg(all(unix, feature = "shacl", feature = "onnx", feature = "server"))]
use quipu::{Store, store::attach::Attachment};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const GRAPH: &str = "https://example.org/graphs/library";
const TOKEN: &str = "fixture-write-bearer";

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
    fn start(root: &Path, db: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let child = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
            .args(["--bind", &address.to_string(), "--db"])
            .arg(db)
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(root.join("server.log")).unwrap())
            .spawn()
            .unwrap();
        let mut server = Self { child, address };
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(
                server.child.try_wait().unwrap().is_none(),
                "server exited: {}",
                std::fs::read_to_string(root.join("server.log")).unwrap()
            );
            if server
                .request("/health", None, &Value::Null)
                .is_ok_and(|r| r.0 == 200)
            {
                return server;
            }
            assert!(Instant::now() < until, "server startup timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn request(
        &self,
        path: &str,
        token: Option<&str>,
        input: &Value,
    ) -> std::io::Result<(u16, Value)> {
        let mut stream = TcpStream::connect_timeout(&self.address, Duration::from_secs(1))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let (method, body) = if path == "/health" {
            ("GET", String::new())
        } else {
            ("POST", input.to_string())
        };
        let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        let status = reply.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = reply.split_once("\r\n\r\n").unwrap().1;
        Ok((status, serde_json::from_str(body).unwrap_or(Value::Null)))
    }
    fn post(&self, path: &str, input: Value) -> Value {
        let (status, out) = self.request(path, Some(TOKEN), &input).unwrap();
        assert_eq!(status, 200, "{path}: {out}");
        out
    }
}

fn configure(root: &Path, attachment: Option<&Path>) {
    std::fs::create_dir_all(root.join(".bobbin")).unwrap();
    let mut config = format!(
        "[quipu.server]\nauth_token='{TOKEN}'\n[quipu.search]\nkeyword=true\nhybrid=true\nnamed_graphs=true\nparallel=true\n"
    );
    if let Some(path) = attachment {
        config.push_str(&format!(
            "[[quipu.attachments]]\nalias='library'\npath={:?}\n",
            path.to_str().unwrap()
        ));
    }
    std::fs::write(root.join(".bobbin/config.toml"), config).unwrap();
}

fn init(root: &Path, db: &Path, flags: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args(["store", "init", "--db"])
        .arg(db)
        .args(flags)
        .current_dir(root)
        .env("HOME", root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn allocated_graph_store_serves_authenticated_writes_and_live_home_reads() {
    let dir = tempfile::tempdir().unwrap();
    let home_root = dir.path().join("home");
    let graph_root = dir.path().join("graph");
    std::fs::create_dir_all(&home_root).unwrap();
    std::fs::create_dir_all(&graph_root).unwrap();
    let h = home_root.join("home.db");
    let g = graph_root.join("graph.db");
    assert_eq!(init(dir.path(), &h, &[])["space"], 0);
    let allocated = init(dir.path(), &g, &["--home", h.to_str().unwrap()]);
    assert_eq!(allocated["space"], 1);
    let second = dir.path().join("second.db");
    assert_eq!(
        init(dir.path(), &second, &["--home", h.to_str().unwrap()])["space"],
        2
    );
    {
        let store = Store::open(g.to_str().unwrap()).unwrap();
        store.graph_create(GRAPH).unwrap();
    }
    configure(&graph_root, None);
    let graph = Server::start(&graph_root, &g);
    let write = |name: &str| {
        json!({"graph":GRAPH,"turtle":format!(
        "<https://example.org/{name}> <http://www.w3.org/2000/01/rdf-schema#label> \"clockwork {name}\" ; <https://example.org/related> <https://example.org/catalog> .")})
    };
    assert_eq!(
        graph.request("/knot", None, &write("denied")).unwrap().0,
        401
    );
    let written = graph.post("/knot", write("first"));
    let direct = graph.post("/query", json!({"query":format!("SELECT ?s ?p ?o FROM <{GRAPH}> WHERE {{ ?s ?p ?o }}"),"verbose":true}));
    assert_eq!(direct["count"], 2, "write={written}; direct={direct}");
    configure(&home_root, Some(&g));
    let home = Server::start(&home_root, &h);
    let query = json!({"query":format!("SELECT ?s ?o FROM <{GRAPH}> WHERE {{ ?s <https://example.org/related> ?o }}"),"verbose":true});
    let initial = home.post("/query", query.clone());
    assert_eq!(
        initial["count"],
        1,
        "write={written}; direct={direct}; home={initial}; graphs={}",
        home.post(
            "/query",
            json!({"query":"SELECT ?g ?s ?p ?o WHERE { GRAPH ?g { ?s ?p ?o } }","verbose":true})
        )
    );
    assert_eq!(initial["rows"][0]["s"], "https://example.org/first");
    assert_eq!(initial["rows"][0]["o"], "https://example.org/catalog");
    let search =
        json!({"query":"clockwork", "mode":"hybrid", "alpha":0, "graph":GRAPH,"verbose":true});
    let out = home.post("/search", search.clone());
    assert_eq!(
        out["search_scope"]["execution"], "parallel-graphs/v1",
        "{out}"
    );
    assert_eq!(out["count"], 1, "{out}");
    assert_eq!(out["results"][0]["entity"], "https://example.org/first");
    assert_eq!(out["results"][0]["provenance"][0]["store"], "library");
    // Warm both the query pool and shard reader before appending in G's WAL.
    graph.post("/knot", write("later"));
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = home.post("/query", query.clone());
        let hits = home.post("/search", search.clone());
        if rows["count"] == 2 && hits["count"] == 2 {
            assert!(
                rows["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["s"] == "https://example.org/later")
            );
            assert!(
                hits["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["entity"] == "https://example.org/later")
            );
            break;
        }
        assert!(
            Instant::now() < until,
            "WAL visibility bound: {rows}; {hits}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(home);
    drop(graph);
    let collision = dir.path().join("collision.db");
    Store::create_in_space(collision.to_str().unwrap(), 0).unwrap();
    let error = Store::open_with_attachments(
        h.to_str().unwrap(),
        &[Attachment::read_only(
            "collision",
            collision.to_str().unwrap(),
        )],
    )
    .err()
    .unwrap()
    .to_string();
    assert!(error.contains("term space 0"), "{error}");
    let store = Store::open(g.to_str().unwrap()).unwrap();
    for name in ["first", "later"] {
        let id = store
            .lookup(&format!("https://example.org/{name}"))
            .unwrap()
            .unwrap();
        assert_eq!(id / quipu::schema::SPACE_SIZE, 1);
    }
}
