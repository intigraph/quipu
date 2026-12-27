//! The search indexes of a moved set: what the stop refuses, and what the real
//! server does with enrolled files that have or lack them.
use super::*;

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
        Self::prepared_from(fixture()).0
    }

    /// The prepared pair and the receipt of its preparation.
    fn prepared_from(lab: Lab) -> (Self, serde_json::Value) {
        let receipt = lab.ok(&[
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
        (Self { lab, witnesses }, receipt)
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
            self.send(head, "Content-Type: application/json\r\n", body)
        }

        fn send(&self, head: &str, headers: &str, body: &str) -> String {
            let mut stream = std::net::TcpStream::connect(self.1).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(60)))
                .unwrap();
            write!(
                stream,
                "{head} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
                 {headers}Content-Length: {}\r\n\r\n{body}",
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
        serve_with(stop, search, "", "", "")
    }

    /// [`serve`] with a server table, more `graph_sets` keys and more tables.
    fn serve_with(
        stop: &Stop,
        search: &str,
        server: &str,
        sets: &str,
        tables: &str,
    ) -> (Server, String) {
        let l = &stop.lab;
        let root = l.dir.path().canonicalize().unwrap();
        let root = root.display();
        let config = format!(
            r#"[quipu]
base_ns = "https://example.org/"
[quipu.server]
{server}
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
{sets}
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
{tables}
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

    /// The measured failure: a client that requires the substring index in every
    /// file got HTTP 400 after the move, because the new owner had none.
    #[test]
    fn a_required_substring_query_finds_old_and_new_rows_after_the_move() {
        const TOKEN: &str = "fixture-token";
        let lab = fixture_with(|lab, legacy| {
            while !legacy.backfill_substring_batch(100).unwrap().complete {}
            // Composed reads need the owner in a term space of its own.
            for suffix in ["", "-wal", "-shm", ".writer-lease"] {
                let _ = std::fs::remove_file(lab.path(&format!("owner.db{suffix}")));
            }
            drop(Store::create_in_space(&lab.s("owner.db"), 3).unwrap());
        });
        let (stop, receipt) = Stop::prepared_from(lab);
        assert_eq!(receipt["substring_index"]["source_complete"], true);
        assert_eq!(receipt["substring_index"]["owner_complete"], true);
        stop.enroll();
        stop.ok("set-move", &["--execute"]);

        let l = &stop.lab;
        let root = l.dir.path().canonicalize().unwrap();
        let root = root.display();
        quipu::read_authorization::OwnerReadPolicy::open(&l.s("policy.db"), "urn:test:owner")
            .unwrap();
        for (name, credentials) in [
            ("registry.json", json!([])),
            (
                "crew.json",
                json!([{"credential_id":"reader","principal":"urn:test:reader",
                    "audience":"quipu","token_sha256":sha256(b"fixture-reader")}]),
            ),
        ] {
            let text = json!({"version":1,"credentials":credentials}).to_string();
            std::fs::write(l.path(name), text).unwrap();
            let owner_only = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(l.path(name), owner_only).unwrap();
        }
        let (server, _) = serve_with(
            &stop,
            "",
            &format!("auth_token = \"{TOKEN}\"\ncrew_credentials_file = \"{root}/crew.json\""),
            "central_reads = true",
            &format!(
                r#"[quipu.graph_sets.reads]
policy_file = "{root}/policy.db"
owner = "urn:test:owner"
registry_file = "{root}/registry.json"
timeout_secs = 30
concurrency = 1
runtime_mib = 16
view_mib = 16
query_mib = 64
max_response_mib = 1"#
            ),
        );
        let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
        let written = server.send(
            "POST /update",
            &format!("{bearer}Content-Type: application/sparql-update\r\n"),
            &format!(
                "INSERT DATA {{ GRAPH <{}> {{ <urn:slice:new> <urn:slice:path> \"src/new.rs\" }} }}",
                GRAPHS[0]
            ),
        );
        assert!(written.starts_with("HTTP/1.1 200"), "{written}");
        let search = |needle: &str| {
            let query = format!(
                "SELECT ?s FROM <{}> FROM <{}> WHERE {{ ?s <urn:slice:path> ?v \
                 FILTER(isLiteral(?v) && sameTerm(?v, STR(?v)) && \
                 CONTAINS(LCASE(STR(?v)), \"{needle}\")) }}",
                quipu::schema::ROOT_GRAPH_IRI,
                GRAPHS[0]
            );
            let response = server.send(
                "POST /query",
                &format!(
                    "{bearer}Content-Type: application/json\r\nX-Quipu-Require-Substring: v6\r\n"
                ),
                &json!({"query":query}).to_string(),
            );
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            assert!(
                response.contains("x-quipu-substring-index: v6"),
                "{response}"
            );
            response
        };
        assert!(search("lib.rs").contains("urn:slice:file"));
        assert!(search("new.rs").contains("urn:slice:new"));
    }

    fn sha256(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(bytes))
    }
}
