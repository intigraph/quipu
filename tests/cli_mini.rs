//! Disposable process-level adapter acceptance; no configured service access.
#![cfg(all(unix, feature = "shacl"))]
use quipu::{
    Store,
    store::Datum,
    store::graph_owner::mini_fork::{local::MiniQuipu, mini_fork_entry},
    types::{Op, Value as TermValue},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const TIME: &str = "2026-01-01T00:00:00Z";

#[cfg(all(feature = "onnx", feature = "server"))]
#[path = "support/mini_main_server.rs"]
mod mini_main_server;

#[path = "support/mini_cli_budget.rs"]
mod budget;

#[path = "support/mini_cli_recovery.rs"]
mod recovery;

#[path = "support/mini_cli_shape_drift.rs"]
mod shape_drift;

#[test]
fn merge_refuses_changed_declarations_without_home_or_receipt_effect() {
    for graph in [quipu::schema::ROOT_GRAPH_IRI, "urn:mini-data"] {
        let f = Fixture::new(graph);
        f.create("register");
        f.write();
        let mini = Connection::open(f.root.path().join("minis/seat.db")).unwrap();
        mini.execute(
            "INSERT OR REPLACE INTO transaction_declarations (tx, declarations) \
             SELECT id, ?1 FROM transactions WHERE actor='local-fixture'",
            [r#"{"agent":"another-writer","session":"changed"}"#],
        )
        .unwrap();
        drop(mini);
        let before = f.snapshot();
        let (exit, result) = f.call(&["merge", "--timestamp", TIME]);
        assert_eq!(exit, 43, "{result}");
        assert_eq!(result["error"]["code"], "declaration-binding-mismatch");
        assert!(result["receipt"].is_null());
        assert_eq!(f.snapshot(), before);
    }
}

struct Fixture {
    root: tempfile::TempDir,
    graph: String,
}
impl Fixture {
    fn new(graph: &str) -> Self {
        Self::with_shapes(graph, None)
    }
    fn with_shapes(graph: &str, shapes: Option<&str>) -> Self {
        Self::with_count(graph, shapes, 1)
    }
    fn with_count(graph: &str, shapes: Option<&str>, count: usize) -> Self {
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let home = root.path().join("home.db");
        let mut store = Store::open(home.to_str().unwrap()).unwrap();
        if graph != quipu::schema::ROOT_GRAPH_IRI {
            store.graph_create(graph).unwrap();
        }
        if let Some(shapes) = shapes {
            store.load_shapes("fixture", shapes, TIME).unwrap();
        }
        let seed = Datum {
            entity: store.intern("urn:seed").unwrap(),
            attribute: store.intern("urn:value").unwrap(),
            value: TermValue::Str("base".into()),
            valid_from: TIME.into(),
            valid_to: None,
            op: Op::Assert,
        };
        let g = if graph == quipu::schema::ROOT_GRAPH_IRI {
            0
        } else {
            store.committed_graph_id(graph).unwrap().unwrap()
        };
        let mut rows = Vec::new();
        for i in 0..count {
            let mut row = seed.clone();
            if i > 0 {
                row.entity = store.intern(&format!("urn:seed:{i}")).unwrap();
            }
            rows.push(row);
        }
        store.transact_to_graph(&rows, TIME, None, None, g).unwrap();
        drop(store);
        Store::adopt(home.to_str().unwrap()).unwrap();
        // Adoption rotates the epoch. Publish the catalog only afterward.
        let store = Store::open_cold_read_only(&home).unwrap();
        let pin = json!({"graph":quipu::schema::ROOT_GRAPH_IRI,"file_id":"home",
            "store_id":store.store_id().unwrap(),"log_epoch":store.log_epoch().unwrap(),
            "generation":1,"policy":"local-v1"});
        drop(store);
        let minis = root.path().join("minis");
        fs::create_dir(&minis).unwrap();
        fs::set_permissions(&minis, fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = root.path().join("catalog.json");
        let graphs = if graph == quipu::schema::ROOT_GRAPH_IRI {
            vec![graph]
        } else {
            vec![quipu::schema::ROOT_GRAPH_IRI, graph]
        };
        private_json(
            &catalog,
            &json!({"version":1,"revision":1,"legacy_store_id":pin["store_id"],
            "max_graphs":8,"sets":[],"legacy":{"participant":pin,"graphs":graphs},
            "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,"max_queued":1,"max_connections":8}}),
        );
        private_json(
            &root.path().join("owners.json"),
            &json!({"version":1,"owners":{"local":{
            "kind":"legacy","catalog_file":catalog,"root":root.path(),"graph":quipu::schema::ROOT_GRAPH_IRI,
            "mini_directory":minis,"installed_policy":"local-v1","catalog_revision":1,"owner_generation":1,
            "policy":{},"actor":"fixture-owner","enrolled":null}}}),
        );
        Self {
            root,
            graph: graph.into(),
        }
    }
    fn call(&self, args: &[&str]) -> (i32, Value) {
        self.call_named(args, "seat")
    }
    fn call_named(&self, args: &[&str], name: &str) -> (i32, Value) {
        let result = Command::new(env!("CARGO_BIN_EXE_quipu"))
            .arg("mini")
            .args(args)
            .args(["--owner", "local", "--name", name])
            .env("QUIPU_MINI_OWNERS", self.root.path().join("owners.json"))
            .current_dir(self.root.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert_eq!(
            stdout.lines().count(),
            1,
            "stdout={stdout:?}, stderr={:?}",
            result.stderr
        );
        let value: Value = serde_json::from_str(&stdout).unwrap();
        assert!(!stdout.contains(self.root.path().to_str().unwrap()));
        (result.status.code().unwrap(), value)
    }
    fn create(&self, verb: &str) -> Value {
        let (code, v) = self.call(&[verb, "--writable", &self.graph, "--timestamp", TIME]);
        assert_eq!(code, 0, "{v}");
        assert_eq!(v["schema"], "quipu-mini-descriptor/v1");
        v
    }
    fn write(&self) {
        let home = Store::open_cold_read_only(&self.root.path().join("home.db")).unwrap();
        let entry = mini_fork_entry(&home, "seat").unwrap().unwrap();
        drop(home);
        let mut mini = MiniQuipu::open(&self.root.path().join("minis/seat.db"), &entry).unwrap();
        let datum = Datum {
            entity: mini.store().intern("urn:item").unwrap(),
            attribute: mini.store().intern("urn:value").unwrap(),
            value: TermValue::Str("new".into()),
            valid_from: TIME.into(),
            valid_to: None,
            op: Op::Assert,
        };
        mini.transact(&self.graph, &[datum], TIME, Some("local-fixture"))
            .unwrap();
    }
    fn snapshot(&self) -> BTreeMap<String, Value> {
        let mut files = BTreeMap::new();
        for dir in [self.root.path().to_owned(), self.root.path().join("minis")] {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                if metadata.is_dir() {
                    continue;
                }
                let name = path
                    .strip_prefix(self.root.path())
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned();
                if metadata.file_type().is_symlink() {
                    files.insert(name, json!({"symlink":fs::read_link(path).unwrap()}));
                } else if !metadata.is_file() {
                    files.insert(name, json!({"kind":format!("{:?}",metadata.file_type())}));
                } else if path.extension().is_some_and(|s| s == "db") {
                    files.insert(
                        name,
                        json!({
                            "sha256": format!("{:x}", Sha256::digest(fs::read(&path).unwrap())),
                            "logical": logical(&path),
                        }),
                    );
                } else {
                    files.insert(name, json!(fs::read(path).unwrap()));
                }
            }
        }
        files
    }
    fn refuses(&self, args: &[&str], exit: i32) -> Value {
        let before = self.snapshot();
        let (code, value) = self.call(args);
        assert_eq!(code, exit, "{value}");
        let after = self.snapshot();
        let changed = before
            .keys()
            .chain(after.keys())
            .filter(|k| before.get(*k) != after.get(*k))
            .collect::<Vec<_>>();
        assert!(before == after, "refusal changed {changed:?}: {value}");
        value
    }
}

fn private_json(path: &Path, value: &Value) {
    fs::write(path, value.to_string()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn logical(path: &Path) -> Value {
    let escaped = path
        .to_str()
        .unwrap()
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let conn = Connection::open_with_flags(
        format!("file:{escaped}?immutable=1"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .unwrap();
    let mut stmt = conn
        .prepare("SELECT name,sql FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    let tables = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let mut output = BTreeMap::new();
    for (name, schema) in tables {
        let mut stmt = conn
            .prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\"")))
            .unwrap();
        let count = stmt.column_count();
        let mut rows = stmt
            .query_map([], |r| {
                (0..count)
                    .map(|i| Ok(format!("{:?}", r.get_ref(i)?)))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows.sort();
        output.insert(name, json!({"schema":schema,"rows":rows}));
    }
    json!(output)
}

#[test]
fn native_legacy_fixture_matches_the_adapter_oracle() {
    use quipu::store::graph_owner::mini_fork::{
        MemberRole, MiniForkMember,
        local::{MaterializeSpec, materialize_confined_on_legacy},
    };
    let f = Fixture::new("urn:work");
    let catalog =
        quipu::graph_catalog::GraphSetCatalog::load_file(&f.root.path().join("catalog.json"))
            .unwrap();
    let mut home = Store::open(f.root.path().join("home.db").to_str().unwrap()).unwrap();
    materialize_confined_on_legacy(
        &catalog,
        &mut home,
        &MaterializeSpec {
            base_row_budget: 10_000,
            name: "seat".into(),
            created_at: TIME.into(),
            members: vec![MiniForkMember {
                iri: f.graph.clone(),
                role: MemberRole::Writable,
            }],
        },
        &f.root.path().join("minis"),
        "seat.db",
    )
    .unwrap();
}

#[test]
fn lifecycle_and_lost_reply_reconciliation_under_renamed_graphs() {
    for graph in ["urn:work-items", "https://example.invalid/renamed/work"] {
        let f = Fixture::new(graph);
        let descriptor = f.create("register");
        f.write();
        let before = f.snapshot();
        let (code, status) = f.call(&["status"]);
        assert_eq!(code, 0, "{status}");
        assert_eq!(before, f.snapshot());
        let head = &status["mini_head"];
        let incoming = format!(
            "{}@{}#{}",
            head["store_id"].as_str().unwrap(),
            head["log_epoch"].as_str().unwrap(),
            head["tx"]
        );
        // Discard the successful merge reply: reconciliation has only frozen
        // incoming/mode and never resubmits a merge to discover its ID.
        let (code, lost_reply) = f.call(&["merge", "--timestamp", TIME]);
        assert_eq!(code, 0, "{lost_reply}");
        drop(lost_reply);
        let before = f.snapshot();
        let (code, recovered) = f.call(&["receipt", "--incoming", &incoming]);
        assert_eq!(code, 0, "{recovered}");
        assert_eq!(before, f.snapshot());
        f.refuses(&["receipt", "--incoming", "urn:foreign@urn:epoch#2"], 27);
        let id = recovered["merge_id"].as_str().unwrap();
        let (code, by_id) = f.call(&["receipt", "--merge-id", id]);
        assert_eq!(code, 0);
        assert_eq!(by_id["receipt"], recovered["receipt"]);
        assert_eq!(before, f.snapshot());
        let (code, repeat) = f.call(&["merge", "--timestamp", TIME]);
        assert_eq!(code, 0, "{repeat}");
        assert_eq!(repeat["outcome"], "ALREADY_APPLIED");
        assert_eq!(repeat["receipt"], recovered["receipt"]);
        assert_eq!(before, f.snapshot());
        let (code, retired) = f.call(&["retire", "--reason", "final-merge", "--timestamp", TIME]);
        assert_eq!(code, 0, "{retired}");
        assert_eq!(retired["state"]["registry"], "retired");
        assert_eq!(retired["state"]["mini_fenced"], true);
        let before = f.snapshot();
        let (code, status) = f.call(&["status"]);
        assert_eq!(code, 0, "{status}");
        assert_eq!(before, f.snapshot());
        assert_eq!(status["descriptor"]["mini"], descriptor["mini"]);
        f.refuses(
            &["retire", "--reason", "abandoned", "--timestamp", TIME],
            31,
        );
        fs::remove_file(f.root.path().join("minis/seat.db")).unwrap();
        let (code, receipt) = f.call(&["receipt", "--incoming", &incoming]);
        assert_eq!(code, 0, "{receipt}");
    }
}

#[test]
fn refusals_preserve_every_table_and_destination_entry() {
    let f = Fixture::new("urn:work");
    f.refuses(&["status"], 31);
    f.refuses(&["plan", "--timestamp", TIME], 31);
    f.refuses(
        &["merge", "--timestamp", TIME, "--decisions", "private.json"],
        37,
    );
    f.refuses(&["status", "--mini", "../escape.db"], 64);
    f.create("materialize");
    f.refuses(
        &["materialize", "--writable", &f.graph, "--timestamp", TIME],
        42,
    );
    f.refuses(&["receipt", "--merge-id", "unknown"], 75);
    f.refuses(
        &["retire", "--reason", "final-merge", "--timestamp", TIME],
        41,
    );
    std::os::unix::fs::symlink("seat.db", f.root.path().join("minis/alias.db")).unwrap();
    f.refuses(&["status", "--mini", "alias.db"], 64);
}

#[test]
fn stale_configuration_and_wrong_home_refuse_without_writes() {
    let f = Fixture::new("urn:work");
    let path = f.root.path().join("owners.json");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut stale = original.clone();
    stale["owners"]["local"]["catalog_revision"] = json!(2);
    private_json(&path, &stale);
    f.refuses(&["status"], 29);
    private_json(&path, &original);
    let catalog_path = f.root.path().join("catalog.json");
    let mut catalog: Value = serde_json::from_slice(&fs::read(&catalog_path).unwrap()).unwrap();
    catalog["legacy_store_id"] = json!("urn:wrong-home");
    catalog["legacy"]["participant"]["store_id"] = json!("urn:wrong-home");
    private_json(&catalog_path, &catalog);
    f.refuses(&["status"], 30);
}

#[test]
fn snapshot_detects_header_changes_without_table_changes() {
    let f = Fixture::new("urn:work");
    let before = f.snapshot();
    let conn = Connection::open(f.root.path().join("home.db")).unwrap();
    conn.pragma_update(None, "user_version", 17).unwrap();
    drop(conn);
    let after = f.snapshot();
    assert_eq!(before["home.db"]["logical"], after["home.db"]["logical"]);
    assert_ne!(before["home.db"]["sha256"], after["home.db"]["sha256"]);
    assert_ne!(before, after);
}

#[test]
fn logical_snapshot_detects_dictionary_and_registry_only_changes() {
    let f = Fixture::new("urn:work");
    f.create("register");
    let before = f.snapshot();
    let store = Store::open(f.root.path().join("home.db").to_str().unwrap()).unwrap();
    store.intern("urn:sabotage-dictionary-only").unwrap();
    drop(store);
    assert_ne!(before, f.snapshot());
    let before = f.snapshot();
    let conn = Connection::open(f.root.path().join("home.db")).unwrap();
    conn.execute(
        "UPDATE mini_quipu_forks SET status='retired' WHERE name='seat'",
        [],
    )
    .unwrap();
    drop(conn);
    assert_ne!(before, f.snapshot());
}

#[test]
fn dotted_creation_components_refuse_before_any_write() {
    for verb in ["register", "materialize"] {
        for (name, file) in [("seat.", None), ("a..b", None), ("seat", Some("a..b.db"))] {
            let f = Fixture::new("urn:dotted-work");
            let before = f.snapshot();
            let mut args = vec![verb, "--writable", &f.graph, "--timestamp", TIME];
            if let Some(file) = file {
                args.extend(["--mini", file]);
            }
            let (code, value) = f.call_named(&args, name);
            assert_eq!(code, 64, "{verb} {name}: {value}");
            assert_eq!(value["error"]["code"], "invalid-argv");
            assert_eq!(value["error"]["writes"], "NONE");
            assert_eq!(before, f.snapshot(), "{verb} {name} wrote files");
        }
        let f = Fixture::new("urn:dotted-work");
        let (code, value) = f.call_named(
            &[
                verb,
                "--writable",
                &f.graph,
                "--timestamp",
                TIME,
                "--mini",
                "a.b.db",
            ],
            "a.b",
        );
        assert_eq!(code, 0, "{verb}: {value}");
        assert!(f.root.path().join("minis/a.b.db").is_file());
    }
}

#[path = "support/mini_cli_decisions.rs"]
mod decisions;
#[test]
fn register_adopted_store_and_name_invalid_input_branches() {
    let f = Fixture::new("urn:fixture:project");
    let (exit, descriptor) = f.call_named(
        &["register", "--writable", &f.graph, "--timestamp", TIME],
        "agent-a",
    );
    assert_eq!(exit, 0, "{descriptor}");
    assert_eq!(descriptor["outcome"], "OK");
    assert_ne!(
        descriptor["home"]["store_id"],
        descriptor["mini"]["store_id"]
    );
    assert_ne!(
        descriptor["home"]["log_epoch"],
        descriptor["mini"]["log_epoch"]
    );

    let duplicate = Fixture::new("urn:fixture:project");
    let value = duplicate.refuses(
        &[
            "register",
            "--writable",
            &duplicate.graph,
            "--reference",
            &duplicate.graph,
            "--timestamp",
            TIME,
        ],
        64,
    );
    assert_eq!(value["error"]["code"], "invalid-mini-input");
    assert_eq!(value["error"]["detail"], "duplicate graph-set member");

    // A catalog declaration alone does not create the member in the home.
    let absent = Fixture::new("urn:fixture:project");
    let conn = Connection::open(absent.root.path().join("home.db")).unwrap();
    conn.execute(
        "UPDATE terms SET iri='urn:other' WHERE iri=?1",
        [&absent.graph],
    )
    .unwrap();
    drop(conn);
    let value = absent.refuses(
        &["register", "--writable", &absent.graph, "--timestamp", TIME],
        64,
    );
    assert_eq!(value["error"]["code"], "invalid-mini-input");
    assert_eq!(
        value["error"]["detail"],
        "member graph is absent from the home owner"
    );
}
