//! A CLI-materialized mini is the main store of a private HTTP server.
use super::{Fixture, TIME};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const TOKEN: &str = "FAKE_mini_main_bearer";
const OTHER: &str = "FAKE_other_store_bearer";
const ID: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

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
    fn start(f: &Fixture, token: &str) -> Self {
        let root = f.root.path();
        std::fs::create_dir_all(root.join(".bobbin")).unwrap();
        std::fs::write(
            root.join(".bobbin/config.toml"),
            format!("[quipu.server]\nauth_token='{token}'\nread_auth='bearer'\n"),
        )
        .unwrap();
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        drop(socket);
        let child = Command::new(env!("CARGO_BIN_EXE_quipu-server"))
            .args(["--bind", &address.to_string(), "--db"])
            .arg(root.join("minis/seat.db"))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(root.join("server.log")).unwrap())
            .spawn()
            .unwrap();
        let mut server = Self { child, address };
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            assert!(
                server.child.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(root.join("server.log")).unwrap()
            );
            if server
                .request(None, "GET", "/health", &json!({}), None)
                .is_ok_and(|r| r.0 == 200)
            {
                return server;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("server did not become healthy");
    }

    fn request(
        &self,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: &Value,
        id: Option<&str>,
    ) -> std::io::Result<(u16, Value)> {
        let mut socket = TcpStream::connect_timeout(&self.address, Duration::from_secs(1))?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
        let id = id.map_or_else(String::new, |id| format!("X-Quipu-Write-Id: {id}\r\n"));
        let body = body.to_string();
        write!(
            socket,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{auth}{id}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        let mut reply = String::new();
        socket.read_to_string(&mut reply)?;
        let code = reply.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = reply.split_once("\r\n\r\n").unwrap().1;
        Ok((code, serde_json::from_str(body).unwrap_or(Value::Null)))
    }

    fn ok(&self, method: &str, path: &str, body: &Value, id: Option<&str>) -> Value {
        let (code, result) = self.request(Some(TOKEN), method, path, body, id).unwrap();
        assert_eq!(code, 200, "{path}: {result}");
        result
    }
}

#[test]
fn materialized_mini_main_supports_private_orchestrator_surface() {
    let f = Fixture::new(quipu::schema::ROOT_GRAPH_IRI);
    let descriptor = f.create("materialize");
    let other = Fixture::new(quipu::schema::ROOT_GRAPH_IRI);
    other.create("materialize");
    let second = Server::start(&other, OTHER);
    let server = Server::start(&f, TOKEN);
    assert_eq!(
        second
            .request(Some(OTHER), "GET", "/watermark", &json!({}), None)
            .unwrap()
            .0,
        200
    );
    for path in ["/health", "/version"] {
        assert_eq!(
            server
                .request(None, "GET", path, &json!({}), None)
                .unwrap()
                .0,
            200
        );
    }
    let write = json!({"turtle":"<urn:proposal> <urn:value> \"first\" .", "timestamp":TIME});
    let status = json!({"write_id":ID,"request":write});
    let validate = json!({"shapes":"", "data":""});
    let query = json!({"query":"SELECT ?s WHERE { ?s <urn:value> ?o } ORDER BY ?s"});
    for (method, path, body, id) in [
        ("POST", "/knot", &write, Some(ID)),
        ("POST", "/knot/status", &status, None),
        ("POST", "/validate", &validate, None),
        ("POST", "/query", &query, None),
        ("GET", "/watermark", &json!({}), None),
    ] {
        for token in [None, Some(OTHER)] {
            assert_eq!(
                server.request(token, method, path, body, id).unwrap().0,
                401,
                "{path}"
            );
        }
    }
    let initial = server.ok("GET", "/watermark", &json!({}), None);
    assert_eq!(initial["store_id"], descriptor["mini"]["store_id"]);
    let before = initial["watermark_tx"].as_i64().unwrap();
    assert_eq!(
        server.ok("POST", "/query", &query, None)["rows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Discard the answer as a client with a lost response would; recover by ID.
    server.ok("POST", "/knot", &write, Some(ID));
    let proof = server.ok("POST", "/knot/status", &status, None);
    assert_eq!(proof["state"], "finished");
    let tx = proof["receipt"]["tx_id"].as_i64().unwrap();
    assert!(tx > before);
    let watermark = server.ok("GET", "/watermark", &json!({}), None);
    assert_eq!(watermark["watermark_tx"], tx);
    // The native contract refuses retained IDs rather than executing again.
    assert_eq!(
        server
            .request(Some(TOKEN), "POST", "/knot", &write, Some(ID))
            .unwrap()
            .0,
        400
    );
    assert_eq!(server.ok("GET", "/watermark", &json!({}), None), watermark);
    assert_eq!(server.ok("POST", "/knot/status", &status, None), proof);
    server.ok("POST", "/validate", &validate, None);
    let mut pinned = query.clone();
    pinned["tx"] = json!(tx);
    let pinned_before = server.ok("POST", "/query", &pinned, None);
    for token in [None, Some(OTHER)] {
        assert_eq!(
            server
                .request(token, "POST", "/query", &pinned, None)
                .unwrap()
                .0,
            401
        );
    }
    server.ok(
        "POST",
        "/knot",
        &json!({"turtle":"<urn:later> <urn:value> \"later\" .", "timestamp":TIME}),
        None,
    );
    assert_eq!(
        server.ok("POST", "/query", &query, None)["rows"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let past = server.ok("POST", "/query", &pinned, None);
    assert_eq!(past["rows"], pinned_before["rows"]);
    assert_eq!(past["rows"], json!([{"s":"urn:proposal"},{"s":"urn:seed"}]));
    assert!(
        server.ok("GET", "/watermark", &json!({}), None)["watermark_tx"]
            .as_i64()
            .unwrap()
            > tx
    );
}
