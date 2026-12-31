//! `quipu follow --from-backup` through the real binary, against a small HTTP
//! source whose log holds an old retraction the change feed refuses.
#![cfg(all(feature = "shacl", feature = "remote"))]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use quipu::store::{Datum, changes::Capture};
use quipu::{Op, Store, Value};
use serde_json::json;
use sha2::Digest as _;

fn write(store: &mut Store, entity: &str, op: Op, at: &str) {
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("https://example.org/p").unwrap(),
        value: Value::Str("value".into()),
        valid_from: at.into(),
        valid_to: None,
        op,
    };
    store.transact(&[datum], at, Some("test"), None).unwrap();
}

fn answer(store: &Mutex<Store>, mut stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    let mut header = String::new();
    while reader.read_line(&mut header).unwrap() > 2 {
        header.clear();
    }
    let target = request.split(' ').nth(1).unwrap_or_default().to_owned();
    let number = |name: &str| {
        let url = url::Url::parse(&format!("http://source{target}")).unwrap();
        let value = url.query_pairs().find(|(k, _)| k == name).unwrap().1;
        value.parse::<i64>().unwrap()
    };
    let (status, body) = if target.starts_with("/changes?") {
        let (since, limit) = (number("since"), number("limit"));
        let page = store.lock().unwrap().changes_after(
            since,
            usize::try_from(limit).unwrap(),
            Capture::OldAndNewValues,
            None,
        );
        match page {
            Ok(page) => ("200 OK", page.to_json()),
            Err(e) => ("400 Bad Request", json!({"error": e.to_string()})),
        }
    } else {
        ("200 OK", json!({"graphs": []}))
    };
    let body = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

struct Lab {
    dir: tempfile::TempDir,
    source: Arc<Mutex<Store>>,
    url: String,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.db");
        let mut store = Store::open(path.to_str().unwrap()).unwrap();
        write(
            &mut store,
            "https://example.org/a",
            Op::Assert,
            "2024-01-01",
        );
        write(
            &mut store,
            "https://example.org/a",
            Op::Retract,
            "2024-01-02",
        );
        write(
            &mut store,
            "https://example.org/b",
            Op::Assert,
            "2024-01-03",
        );
        // The recorded close is missing, as in a store from before it existed.
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("UPDATE facts SET retracted_tx = NULL", [])
            .unwrap();
        let source = Arc::new(Mutex::new(store));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = source.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(&served, stream);
            }
        });
        Self { dir, source, url }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn backup(&self) {
        let backup = self.path("backup.db");
        let source = rusqlite::Connection::open(self.path("source.db")).unwrap();
        source
            .execute("VACUUM INTO ?1", [backup.to_str().unwrap()])
            .unwrap();
        let store = self.source.lock().unwrap();
        let sha256: String = sha2::Sha256::digest(std::fs::read(&backup).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let receipt = json!({
            "schema": "quipu-backup-receipt/v1", "sha256": sha256, "integrity_check": "ok",
            "store_id": store.store_id().unwrap(), "log_epoch": store.log_epoch().unwrap(),
            "latest_tx": store.latest_tx_id().unwrap(),
        });
        std::fs::write(self.path("receipt.json"), receipt.to_string()).unwrap();
    }

    fn quipu(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_quipu"))
            .current_dir(self.dir.path())
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env_remove("QUIPU_CONFIG")
            .args(args)
            .output()
            .unwrap()
    }

    /// Run `follow` and require its exit status and a text on stderr.
    fn follow(&self, db: &str, more: &[&str], exit: i32, says: &str) {
        let mut args = vec![
            "follow",
            "--primary",
            &self.url,
            "--db",
            db,
            "--bootstrap-only",
        ];
        args.extend(more);
        let output = self.quipu(&args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(exit), "{more:?}: {stderr}");
        assert!(stderr.contains(says), "{more:?} wants {says:?}: {stderr}");
    }
}

const FROM: [&str; 4] = ["--from-backup", "backup.db", "--receipt", "receipt.json"];

fn facts(path: &Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_follower_starts_from_a_backup_continues_and_refuses_writes() {
    let lab = Lab::new();
    lab.backup();
    // From nothing: the source's reason, once, instead of a retry for ever.
    lab.follow("empty.db", &[], 3, "retraction in tx 2 has no unambiguous");
    lab.follow("new.db", &FROM, 0, "started from the backup at source tx 3");
    assert_eq!(facts(&lab.path("new.db")), 3);
    // Later runs name no backup; naming one again is refused.
    write(
        &mut lab.source.lock().unwrap(),
        "https://example.org/c",
        Op::Assert,
        "2024-01-04",
    );
    lab.follow("new.db", &[], 0, "current at source tx 4");
    lab.follow("new.db", &FROM, 3, "already follows");

    std::fs::write(
        lab.path("mine.ttl"),
        "<https://example.org/x> <https://example.org/p> \"mine\" .\n",
    )
    .unwrap();
    for write in [
        ["knot", "mine.ttl", "--db", "new.db"].as_slice(),
        &["graph", "create", "https://example.org/g", "--db", "new.db"],
    ] {
        let output = lab.quipu(write);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{write:?}");
        assert!(stderr.contains("read-only replica"), "{write:?}: {stderr}");
    }
    assert_eq!(facts(&lab.path("new.db")), 4);
    let read = lab.quipu(&[
        "read",
        "SELECT ?s WHERE { ?s <https://example.org/p> ?o }",
        "--db",
        "new.db",
    ]);
    let stdout = String::from_utf8_lossy(&read.stdout);
    assert!(read.status.success(), "{read:?}");
    assert!(stdout.contains("https://example.org/c"), "{stdout}");
}

#[test]
fn a_refused_or_unfinished_start_never_falls_back_to_an_empty_one() {
    let lab = Lab::new();
    lab.backup();
    for part in [&FROM[..2], &FROM[2..]] {
        lab.follow("new.db", part, 2, "together");
    }
    lab.follow(
        "new.db",
        &["--from-backup", "--receipt", "receipt.json"],
        2,
        "",
    );
    let receipt = std::fs::read_to_string(lab.path("receipt.json")).unwrap();
    std::fs::write(lab.path("receipt.json"), receipt.replace("\"ok\"", "\"\"")).unwrap();
    lab.follow("new.db", &FROM, 3, "does not state integrity_check");
    assert!(!lab.path("new.db").exists());
    // What a killed start leaves stops a plain run as well.
    std::fs::create_dir(lab.path("new.db.follow-start")).unwrap();
    lab.follow("new.db", &[], 3, "was interrupted");
    lab.follow("new.db", &FROM, 3, "was interrupted");
    assert!(!lab.path("new.db").exists());
}
