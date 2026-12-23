//! The real server loads the shared vector copy before it opens its listener.
#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]

use quipu::vector::KnowledgeVectorStore as _;
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start the server on a store of `vectors` entities; its log once listening.
fn startup_log(vectors: usize) -> String {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    {
        let store = quipu::Store::open(db.to_str().unwrap()).unwrap();
        for n in 0..vectors {
            let id = store.intern(&format!("urn:warm:{n}")).unwrap();
            store
                .embed_entity(id, "e", &[1.0, n as f32], "2026-01-01")
                .unwrap();
        }
    }
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let log = dir.path().join("server.log");
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_quipu-server"))
            .args(["--bind", &address.to_string(), "--db"])
            .arg(&db)
            .current_dir(dir.path())
            .env_clear()
            .env("HOME", dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let text = std::fs::read_to_string(&log).unwrap();
        if text.contains("listening on") {
            return text;
        }
        assert!(server.0.try_wait().unwrap().is_none(), "exited: {text}");
        assert!(Instant::now() < until, "never listened: {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_vector_copy_is_loaded_and_searched_before_the_listener_opens() {
    let log = startup_log(300);
    let loaded = log
        .find("vector copy: loaded 300 vectors")
        .unwrap_or_else(|| panic!("no load reported: {log}"));
    assert!(loaded < log.find("listening on").unwrap(), "{log}");
    assert!(
        !log.contains("search_outcome"),
        "not a caller's search: {log}"
    );
    // The load holds a read transaction, which would block the reset.
    assert!(
        log.contains("wal: reset at startup (log truncated)"),
        "{log}"
    );
}

#[test]
fn a_store_without_vectors_starts_without_a_load() {
    let log = startup_log(0);
    assert!(!log.contains("vector copy:"), "{log}");
}
