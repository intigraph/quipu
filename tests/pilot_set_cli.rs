//! Offline set preparation through the real witness-feature CLI.
#![cfg(all(unix, feature = "shacl", feature = "ownership-witness-s3"))]
#[path = "support/pilot_lab.rs"]
mod lab;
use lab::{Lab, hash};
use quipu::Store;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const GRAPHS: [&str; 3] = ["urn:set:project", "urn:set:ephemeral", "urn:set:provenance"];

fn fixture() -> Lab {
    let lab = Lab::new();
    let mut legacy = Store::open(&lab.s("legacy.db")).unwrap();
    for graph in GRAPHS {
        legacy
            .graph_create_recorded(graph, lab::TS, Some("fixture"))
            .unwrap();
        quipu::tool_knot(
            &mut legacy,
            &json!({"graph":graph,"turtle":lab::CODE,
            "replace_snapshot":true,"snapshot":"fixture","source":"fixture"}),
        )
        .unwrap();
    }
    drop(legacy);
    Store::adopt(&lab.s("legacy.db")).unwrap();
    Store::adopt(&lab.s("owner.db")).unwrap();
    let legacy = Store::open_read_only(&lab.s("legacy.db")).unwrap();
    let owner = Store::open_read_only(&lab.s("owner.db")).unwrap();
    let route = |s: &Store, graph: &str, file: &str| {
        json!({"graph":graph,"file_id":file,
        "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),
        "generation":1,"policy":"fixture"})
    };
    let cat = json!({"version":1,"revision":1,"legacy_store_id":legacy.store_id().unwrap(),
        "max_graphs":8,"budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,
            "max_queued":1,"max_connections":4},
        "sets":[{"owner":route(&owner,GRAPHS[0],"owner"),"graphs":GRAPHS}],
        "legacy":{"participant":route(&legacy,quipu::schema::ROOT_GRAPH_IRI,"legacy"),
            "graphs":[quipu::schema::ROOT_GRAPH_IRI]}});
    std::fs::write(
        lab.path("plan.json"),
        serde_json::to_vec_pretty(&cat).unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(
        lab.path("plan.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    lab
}

#[test]
fn dry_run_preparation_status_recovery_and_abort_preserve_legacy_authority() {
    let l = fixture();
    let (legacy, owner, catalog) = (l.s("legacy.db"), l.s("owner.db"), l.s("plan.json"));
    let args = [
        "set-prepare",
        "--db",
        &legacy,
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--graph",
        GRAPHS[0],
    ];
    let source_before = hash(&l.path("legacy.db"));
    let owner_before = hash(&l.path("owner.db"));
    let dry = l.ok(&args);
    assert_eq!(dry["mode"], "dry-run");
    assert_eq!(dry["journal"]["phase"], "intent");
    assert_eq!(dry["journal"]["members"].as_array().unwrap().len(), 3);
    assert_eq!(hash(&l.path("owner.db")), owner_before);
    assert_eq!(dry["before"], dry["after"]);
    let mut execute = args.to_vec();
    execute.push("--execute");
    let prepared = l.ok(&execute);
    assert_eq!(prepared["journal"]["phase"], "awaiting-admission");
    assert_eq!(prepared["legacy_authoritative"], true);
    assert!(
        prepared["next_command"].is_null(),
        "offline P1 must not invent a P2 admission"
    );
    assert_eq!(prepared["before"]["legacy"], prepared["after"]["legacy"]);
    let state = l.ok(&[
        "set-status",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
    ]);
    assert_eq!(state["journal"], prepared["journal"]);
    assert_eq!(state["before"], state["after"]);
    let recovered = l.ok(&[
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--execute",
    ]);
    assert_eq!(recovered["journal"], prepared["journal"]);
    let dry_abort = l.ok(&[
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--abort",
    ]);
    assert_eq!(dry_abort["journal"]["phase"], "awaiting-admission");
    assert_eq!(dry_abort["before"], dry_abort["after"]);
    let abandoned = l.ok(&[
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--abort",
        "--execute",
    ]);
    assert_eq!(abandoned["journal"]["phase"], "abandoned");
    assert!(l.path("owner.db").exists());
    assert_eq!(source_before, hash(&l.path("legacy.db")));
    let source = Store::open_read_only(&legacy).unwrap();
    assert!(source.routed_graphs_fenced().unwrap().is_empty());
}

#[test]
fn exact_flags_and_protected_catalog_refuse_before_import() {
    let l = fixture();
    let (legacy, owner, catalog) = (l.s("legacy.db"), l.s("owner.db"), l.s("plan.json"));
    l.refuses(
        "owner.db",
        &[
            "set-prepare",
            "--db",
            &legacy,
            "--owner-file",
            &owner,
            "--graph-set",
            &catalog,
            "--graph",
            GRAPHS[0],
            "--token",
            "do-not-echo",
        ],
        "secrets are never accepted",
    );
    l.refuses(
        "owner.db",
        &["set-status", "--owner-file", &owner, "--execute"],
        "unknown argument",
    );
    std::fs::set_permissions(l.path("plan.json"), std::fs::Permissions::from_mode(0o666)).unwrap();
    l.refuses(
        "owner.db",
        &[
            "set-prepare",
            "--db",
            &legacy,
            "--owner-file",
            &owner,
            "--graph-set",
            &catalog,
            "--graph",
            GRAPHS[0],
            "--execute",
        ],
        "protected regular file",
    );
}

#[test]
fn coordinator_uses_explicit_phase_and_preserves_each_verbs_flag_checks() {
    let l = fixture();
    for phase in [
        "set-admit",
        "set-cutover",
        "set-move",
        "set-reverse",
        "set-retire",
    ] {
        l.refuses(
            "owner.db",
            &["set-recover", "--resume", phase, "--execute"],
            "is required",
        );
    }
    l.refuses(
        "owner.db",
        &["set-retire", "--execute"],
        "--witness-config is required",
    );
    l.refuses(
        "owner.db",
        &["set-retire", "--legacy-db", "legacy.db"],
        "--journal is required",
    );
    l.refuses(
        "owner.db",
        &[
            "set-retire",
            "--legacy-db",
            "legacy.db",
            "--set-journal",
            "j",
        ],
        "unknown argument `--set-journal`",
    );
    l.refuses(
        "owner.db",
        &["set-recover", "--resume", "retire"],
        "expected set-admit",
    );
    l.refuses(
        "owner.db",
        &[
            "set-status",
            "--set-journal",
            "missing",
            "--owner-file",
            &l.s("owner.db"),
        ],
        "--graph-set is required",
    );
}

#[path = "../src/server/owner_pilot_s3_fixture.rs"]
mod s3;
#[path = "../src/ownership_handoff_model/witness/s3_tls_bridge.rs"]
mod tls;
#[path = "support/set_witness.rs"]
mod witness;
use quipu::config::IngestPilotConfig;
use tls::TlsBridge;

#[test]
fn resume_reverse_publishes_only_the_missing_successor() {
    use quipu::store::{PilotEnroll, enroll_pilot_owner};
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    let l = fixture();
    let legacy = l.s("legacy.db");
    let owner = l.s("owner.db");
    let plan = l.s("plan.json");
    let live = l.s("published.json");
    let journal = l.s("coordinator.json");
    let next = l.s("next.json");
    let current = fs::read(&plan).unwrap();
    let mut successor: serde_json::Value = serde_json::from_slice(&current).unwrap();
    successor["revision"] = json!(2);
    successor["sets"] = json!([]);
    successor["legacy"]["graphs"] = json!([
        quipu::schema::ROOT_GRAPH_IRI,
        GRAPHS[0],
        GRAPHS[1],
        GRAPHS[2]
    ]);
    let successor = serde_json::to_vec(&successor).unwrap();
    fs::write(&next, &successor).unwrap();
    fs::set_permissions(&next, fs::Permissions::from_mode(0o600)).unwrap();
    l.ok(&[
        "set-prepare",
        "--db",
        &legacy,
        "--owner-file",
        &owner,
        "--graph-set",
        &plan,
        "--graph",
        GRAPHS[0],
        "--execute",
    ]);
    let enroll = |name: &str| {
        let emulator = s3::Emulator::start();
        let tls = TlsBridge::start(&emulator.endpoint);
        let config = witness::config(l.dir.path(), name, &tls, GRAPHS[0], "fixture");
        enroll_pilot_owner(
            &config,
            &PilotEnroll {
                db: &l.path(&format!("{name}.db")),
                journal: &l.path(&format!("{name}.journal")),
                unit: "full-store",
                principal: "urn:test:operator",
                execute: true,
            },
        )
        .unwrap();
        (emulator, tls)
    };
    let _legacy = enroll("legacy");
    let _owner = enroll("owner");
    let lc = l.s("legacy.toml");
    let oc = l.s("owner.toml");
    let common = [
        "--db",
        &legacy,
        "--owner-file",
        &owner,
        "--graph-set",
        &plan,
        "--legacy-witness-config",
        &lc,
        "--execute",
    ];
    let run = |args: &[&str]| l.ok(&[args, &common].concat());
    let members = l.s("members.json");
    fs::write(&members, serde_json::to_vec(&GRAPHS).unwrap()).unwrap();
    let li = l.s("legacy.inventory");
    let oi = l.s("owner.inventory");
    let forward = [
        "--journal",
        &journal,
        "--owner-witness-config",
        &oc,
        "--legacy-inventory",
        &li,
        "--owner-inventory",
        &oi,
    ];
    run(&[
        &["set-admit", "--graph", GRAPHS[0], "--members", &members][..],
        &forward,
    ]
    .concat());
    // The one-stop operation finishes the admitted set; the separate command
    // then finds nothing left to do.
    let whole = [
        "set-move",
        "--publish-catalog",
        &live,
        "--graph",
        GRAPHS[0],
        "--members",
        &members,
    ];
    let moved = run(&[&whole[..], &forward].concat());
    assert_eq!(moved["move"]["cutover"]["published"], true);
    assert_eq!(moved["move"]["legacy_full_reads"], 1);
    assert_eq!(moved["move"]["owner_full_reads"], 1);
    let journaled = fs::read(&journal).unwrap();
    run(&[&["set-cutover", "--publish-catalog", &live][..], &forward].concat());
    assert_eq!(fs::read(&journal).unwrap(), journaled);
    let reverse = [
        "set-reverse",
        "--set-journal",
        &journal,
        "--witness-config",
        &oc,
        "--graph",
        GRAPHS[0],
        "--catalog",
        &live,
        "--next-catalog",
        &next,
    ];
    let first = run(&reverse);
    assert_eq!(fs::read(&live).unwrap(), successor);
    // Restore the durable state just before the final atomic catalog rename.
    fs::write(&live, current).unwrap();
    let status = l.ok(&[
        "set-status",
        "--owner-file",
        &owner,
        "--graph-set",
        &plan,
        "--set-journal",
        &journal,
    ]);
    assert!(
        status["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["last"]["step"] == "Reversed")
    );
    assert_eq!(status["next_command"], json!(null));
    assert_eq!(status["resume_if_live"]["plan"], "set-reverse");
    let identities = || {
        let mut files = json!({});
        for (key, path) in [
            ("legacy", &legacy),
            ("owner", &owner),
            ("catalog", &live),
            ("set_journal", &journal),
        ] {
            let m = fs::metadata(path).unwrap();
            files[key] = json!({"path":path,"exists":true,"device":m.dev(),"inode":m.ino(),"len":m.len(),
                "mode":format!("{:o}",m.mode() & 0o7777),
                "sha256":hex::encode(Sha256::digest(fs::read(path).unwrap())),"wal_sha256":null});
        }
        files
    };
    let before = identities();
    let receipt = run(&[&["set-recover", "--resume"][..], &reverse].concat());
    assert_eq!(receipt["verb"], "set-reverse");
    assert_eq!(receipt["mode"], "execute");
    assert_eq!(receipt["reverse"]["catalog_published"], true);
    assert_eq!(receipt["reverse"]["catalog_revision"], 2);
    assert_eq!(receipt["reverse"]["members"].as_array().unwrap().len(), 3);
    assert_eq!(receipt["reverse"], first["reverse"]);
    assert_eq!(receipt["before"], before);
    assert_eq!(receipt["after"], identities());
    for key in ["legacy", "owner", "set_journal"] {
        assert_eq!(receipt["after"][key], before[key]);
    }
    assert_eq!(fs::read(&live).unwrap(), successor);
}

/// The three trigger names and the table, as a file from before the
/// preparation installed them.
fn without_mirror(path: &std::path::Path) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER vectors_current_ai; DROP TRIGGER vectors_current_au;
             DROP TRIGGER vectors_current_ad; DROP TABLE vectors_current;",
        )
        .unwrap();
}

/// A prepared pair with its witnesses and the arguments of the stop.
struct Stop {
    lab: Lab,
    witnesses: Vec<(s3::Emulator, TlsBridge)>,
}

impl Stop {
    fn prepared() -> Self {
        let lab = fixture();
        lab.ok(&[
            "set-prepare",
            "--db",
            &lab.s("legacy.db"),
            "--owner-file",
            &lab.s("owner.db"),
            "--graph-set",
            &lab.s("plan.json"),
            "--graph",
            GRAPHS[0],
            "--execute",
        ]);
        let members = serde_json::to_vec(&GRAPHS).unwrap();
        std::fs::write(lab.path("members.json"), members).unwrap();
        let witnesses = ["legacy", "owner"]
            .map(|name| {
                let emulator = s3::Emulator::start();
                let tls = TlsBridge::start(&emulator.endpoint);
                witness::config(lab.dir.path(), name, &tls, GRAPHS[0], "fixture");
                // A busy machine is not a lost witness.
                let file = lab.path(&format!("{name}.toml"));
                let text = std::fs::read_to_string(&file).unwrap();
                let text = text.replace("timeout_secs = 1\n", "timeout_secs = 30\n");
                std::fs::write(&file, text).unwrap();
                (emulator, tls)
            })
            .into();
        Self { lab, witnesses }
    }

    fn enroll(&self) {
        for name in ["legacy", "owner"] {
            let text = std::fs::read_to_string(self.lab.path(&format!("{name}.toml"))).unwrap();
            quipu::store::enroll_pilot_owner(
                &toml::from_str(&text).unwrap(),
                &quipu::store::PilotEnroll {
                    db: &self.lab.path(&format!("{name}.db")),
                    journal: &self.lab.path(&format!("{name}.journal")),
                    unit: "full-store",
                    principal: "urn:test:operator",
                    execute: true,
                },
            )
            .unwrap();
        }
    }

    fn args(&self, verb: &str, more: &[&str]) -> Vec<String> {
        let mut args = vec![verb.to_owned()];
        for (flag, file) in [
            ("--db", "legacy.db"),
            ("--owner-file", "owner.db"),
            ("--graph-set", "plan.json"),
            ("--members", "members.json"),
            ("--journal", "coordinator.json"),
            ("--publish-catalog", "published.json"),
            ("--legacy-inventory", "legacy.inventory"),
            ("--owner-inventory", "owner.inventory"),
            ("--legacy-witness-config", "legacy.toml"),
            ("--owner-witness-config", "owner.toml"),
        ] {
            if verb == "set-move" || flag != "--publish-catalog" {
                args.extend([flag.to_owned(), self.lab.s(file)]);
            }
        }
        args.extend(["--graph".to_owned(), GRAPHS[0].to_owned()]);
        args.extend(more.iter().map(|s| (*s).to_owned()));
        args
    }

    fn ok(&self, verb: &str, more: &[&str]) -> serde_json::Value {
        let args = self.args(verb, more);
        self.lab
            .ok(&args.iter().map(String::as_str).collect::<Vec<_>>())
    }
}

/// `--compact-vectors` tells the stop what the server configuration needs. A
/// prepared file from before the mirror is refused before any fence, and the
/// refusal names the step that is still possible.
#[test]
fn the_stop_refuses_an_owner_without_the_mirror_before_any_fence() {
    let stop = Stop::prepared();
    let l = &stop.lab;
    let plan = stop.ok("set-move", &["--compact-vectors"]);
    assert_eq!(plan["owner_compact_vectors"], true);
    without_mirror(&l.path("owner.db"));
    assert_eq!(stop.ok("set-move", &[])["owner_compact_vectors"], false);
    let refuses = |more: &[&str], why: &str| {
        for verb in ["set-move", "set-admit"] {
            let args = stop.args(verb, more);
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            let legacy = hash(&l.path("legacy.db"));
            l.refuses("owner.db", &args, why);
            let resumed = [&["set-recover", "--resume"][..], &args].concat();
            l.refuses("owner.db", &resumed, why);
            assert_eq!(hash(&l.path("legacy.db")), legacy);
            assert!(!l.path("coordinator.json").exists());
        }
    };
    refuses(&["--compact-vectors"], "quipu pilot set-recover");

    // The step that the refusal names, then the same loss after enrollment.
    let (owner, catalog) = (l.s("owner.db"), l.s("plan.json"));
    let recover = [
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--execute",
    ];
    l.ok(&recover);
    let plan = stop.ok("set-move", &["--compact-vectors"]);
    assert_eq!(plan["owner_compact_vectors"], true);
    without_mirror(&l.path("owner.db"));
    stop.enroll();
    refuses(
        &["--compact-vectors", "--execute"],
        "prepare and enroll a new owner file",
    );
    let legacy = Store::open_read_only(&l.s("legacy.db")).unwrap();
    assert!(legacy.routed_graphs_fenced().unwrap().is_empty());
}

#[cfg(all(feature = "onnx", feature = "server"))]
mod served {
    use super::*;
    use std::io::{Read, Write};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    struct Server(Child, std::net::SocketAddr);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Server {
        fn call(&self, head: &str, body: &str) -> String {
            let mut stream = std::net::TcpStream::connect(self.1).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(60)))
                .unwrap();
            write!(
                stream,
                "{head} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        }

        fn ok(&self, head: &str, body: &str) -> String {
            let response = self.call(head, body);
            assert!(response.starts_with("HTTP/1.1 200"), "{head}: {response}");
            response
        }
    }

    /// Start the routed server on the moved pair; its log once it listens.
    fn serve(stop: &Stop, search: &str) -> (Server, String) {
        let l = &stop.lab;
        let root = l.dir.path().canonicalize().unwrap();
        let root = root.display();
        let config = format!(
            r#"[quipu]
base_ns = "https://example.org/"
[quipu.search]
{search}
[quipu.shacl]
validate_on_write = true
[quipu.governance]
enforce_on_write = true
[quipu.resolution]
enabled = true
[[quipu.current_projections]]
name = "paths"
key = "urn:slice:path"
validity = true
[quipu.graph_sets]
enabled = true
legacy_witness_config = "{root}/legacy.toml"
root = "{root}"
installed_policy = "fixture"
memory_mib = 1024
inventory = "{root}/owner.inventory"
profile = "test-witness"
endpoint = "{}"
bucket = "witness"
region = "us-east-1"
timeout_secs = 30
witness_ca_file = "{root}/owner.der"
credentials_file = "{root}/owner.credentials"
catalog_file = "{root}/published.json"
[quipu.graph_sets.prefixes]
"{}" = "lineage/test"
"#,
            stop.witnesses[1].1.endpoint, GRAPHS[0],
        );
        std::fs::create_dir_all(l.path(".bobbin")).unwrap();
        std::fs::write(l.path(".bobbin/config.toml"), config).unwrap();
        let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = reservation.local_addr().unwrap();
        drop(reservation);
        let log = l.path("server.log");
        let mut server = Server(
            Command::new(env!("CARGO_BIN_EXE_quipu-server"))
                .args(["--bind", &address.to_string(), "--db"])
                .arg(l.dir.path().canonicalize().unwrap().join("legacy.db"))
                .current_dir(l.dir.path())
                .env_clear()
                .env("HOME", l.dir.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(std::fs::File::create(&log).unwrap())
                .spawn()
                .unwrap(),
            address,
        );
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let text = std::fs::read_to_string(&log).unwrap();
            if text.contains("listening on") {
                return (server, text);
            }
            assert!(server.0.try_wait().unwrap().is_none(), "exited: {text}");
            assert!(Instant::now() < until, "never listened: {text}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn metric(server: &Server, index: &str) -> String {
        let name = format!("quipu_search_index_missing_files{{index=\"{index}\"}} ");
        server
            .ok("GET /metrics", "")
            .lines()
            .find_map(|line| line.strip_prefix(&name).map(str::to_owned))
            .unwrap()
    }

    fn answers(server: &Server) {
        let query = r#"{"query":"SELECT ?s WHERE { ?s ?p ?o } LIMIT 1"}"#;
        assert!(server.ok("POST /query", query).contains("urn:slice:file"));
    }

    #[test]
    fn a_set_prepared_with_the_mirror_is_served_with_it_after_the_move() {
        let stop = Stop::prepared();
        // The live file was served with the setting before it was enrolled.
        let legacy = Store::open(&stop.lab.s("legacy.db")).unwrap();
        legacy.ensure_compact_vectors().unwrap();
        drop(legacy);
        stop.enroll();
        let moved = stop.ok("set-move", &["--compact-vectors", "--execute"]);
        assert_eq!(moved["owner_compact_vectors"], true);
        let (server, log) = serve(&stop, "compact_vectors = true");
        assert_eq!(log.matches("compact vector mirror active").count(), 2);
        assert!(!log.contains("serving without it"), "{log}");
        assert_eq!(metric(&server, "compact_vectors"), "0");
        assert_eq!(metric(&server, "keyword"), "0");
        answers(&server);
    }

    /// Neither file has either index, and every startup setting that writes is
    /// on. Before, the first of them ended the process.
    #[test]
    fn enrolled_files_without_search_indexes_are_served_with_a_warning() {
        let stop = Stop::prepared();
        without_mirror(&stop.lab.path("owner.db"));
        stop.enroll();
        stop.ok("set-move", &["--execute"]);
        let (server, log) = serve(&stop, "compact_vectors = true\nkeyword = true");
        for index in ["compact_vectors", "keyword"] {
            for file in ["legacy.db", "owner.db"] {
                let warnings = log
                    .lines()
                    .filter(|line| {
                        line.starts_with(&format!("warning: [quipu.search] {index} = true"))
                            && line.contains(file)
                    })
                    .count();
                assert_eq!(warnings, 1, "{index} {file}: {log}");
            }
            assert_eq!(metric(&server, index), "2");
        }
        assert!(!log.contains("mirror active"), "{log}");
        assert!(log.contains("projections NOT installed"), "{log}");
        answers(&server);
        // A search says that the index is missing, not that it is turned off.
        server.ok("POST /search", r#"{"query":"file"}"#);
        let keyword = server.call("POST /search", r#"{"query":"file","mode":"keyword"}"#);
        assert!(keyword.contains("keyword index is not ready"), "{keyword}");
    }
}
