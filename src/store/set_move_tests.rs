//! The one-process stop against the two separate commands: same rows, same
//! journal, same refusals, at every durable step.
use super::*;
use crate::config::IngestPilotConfig;
use crate::ownership_handoff_model::witness::s3_emulator::Emulator;
use crate::ownership_handoff_model::witness::s3_tls_bridge::TlsBridge;
use crate::store::set_lifecycle::{Admit, admission, admit};
use crate::store::{PilotEnroll, enroll_pilot_owner, set_reverse};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[path = "set_move_lock_tests.rs"]
mod lock;

/// One enrolled pair. Its files can be put back to the moment before the stop
/// in place, because the preparation and the enrollment pin their inodes.
pub(super) struct Enrolled {
    pub(super) dir: tempfile::TempDir,
    pub(super) catalog: Vec<u8>,
    legacy: IngestPilotConfig,
    owner: IngestPilotConfig,
    members: Vec<String>,
    saved: Vec<(PathBuf, Vec<u8>)>,
    _witnesses: Vec<(TlsBridge, Emulator)>,
}

impl Enrolled {
    pub(super) fn new(lab: Lab) -> Self {
        let Lab {
            dir,
            legacy,
            owner,
            catalog,
            ..
        } = lab;
        drop((legacy, owner));
        let mut witnesses = Vec::new();
        let mut config = |name: &str| {
            let emulator = Emulator::start();
            let bridge = TlsBridge::start(&emulator.endpoint);
            let mut c = witness::config(dir.path(), name, &bridge, GRAPHS[0], "test-policy");
            // Hundreds of enrolled opens: a busy machine is not a lost witness.
            c.timeout_secs = 30;
            witnesses.push((bridge, emulator));
            c
        };
        let configs = [config("legacy"), config("owner")];
        for (name, config) in ["legacy", "owner"].iter().zip(&configs) {
            enroll_pilot_owner(
                config,
                &PilotEnroll {
                    db: &dir.path().join(format!("{name}.db")),
                    journal: &dir.path().join(format!("{name}.journal")),
                    unit: "full-store",
                    principal: "urn:test:operator",
                    execute: true,
                },
            )
            .unwrap();
        }
        let plan = dir.path().join("plan.json");
        std::fs::write(&plan, &catalog).unwrap();
        std::fs::set_permissions(&plan, std::fs::Permissions::from_mode(0o600)).unwrap();
        let [legacy, owner] = configs;
        let mut enrolled = Self {
            dir,
            catalog,
            legacy,
            owner,
            members: GRAPHS.map(String::from).to_vec(),
            saved: Vec::new(),
            _witnesses: witnesses,
        };
        enrolled.saved = ["legacy.db", "owner.db"]
            .map(|name| {
                let path = enrolled.file(name);
                let bytes = std::fs::read(&path).unwrap();
                (path, bytes)
            })
            .to_vec();
        enrolled
    }

    pub(super) fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Back to the enrolled pair before the stop.
    fn restore(&self) {
        for (path, bytes) in &self.saved {
            for sidecar in ["-wal", "-shm"] {
                let mut name = path.clone().into_os_string();
                name.push(sidecar);
                let _ = std::fs::remove_file(name);
            }
            std::fs::write(path, bytes).unwrap();
        }
        for name in ["coordinator.json", "published.json", "next.json"] {
            let _ = std::fs::remove_file(self.file(name));
        }
    }

    fn with<T>(
        &self,
        execute: bool,
        f: impl FnOnce(&CutoverFile<'_>, &CutoverFile<'_>, &Admit<'_>, &Cutover<'_>) -> T,
    ) -> T {
        let [ldb, odb, li, oi, plan, journal, published] = [
            "legacy.db",
            "owner.db",
            "legacy.inventory",
            "owner.inventory",
            "plan.json",
            "coordinator.json",
            "published.json",
        ]
        .map(|name| self.file(name));
        let legacy = CutoverFile {
            db: &ldb,
            inventory: &li,
            witness: &self.legacy,
        };
        let owner = CutoverFile {
            db: &odb,
            inventory: &oi,
            witness: &self.owner,
        };
        let admit = Admit {
            legacy: &ldb,
            owner: &odb,
            legacy_inventory: &li,
            owner_inventory: &oi,
            catalog: &plan,
            journal: &journal,
            graph: GRAPHS[0],
            members: &self.members,
            execute,
        };
        let cutover = Cutover {
            catalog: &self.catalog,
            journal: &journal,
            publish_catalog: &published,
            execute,
        };
        f(&legacy, &owner, &admit, &cutover)
    }

    /// The operation behind its real authenticated opens, with a fault seam.
    fn stop(&self, edge: impl FnMut(&str) -> Result<()>) -> Result<Moved> {
        self.with(true, |legacy, owner, admit, cutover| {
            let (mut l, mut o) = io::open_pair(legacy, owner, cutover.catalog, true)?;
            admission::exclusive(&mut l)?;
            admission::exclusive(&mut o)?;
            set_move::run(&mut l, &mut o, admit, cutover, edge)
        })
    }

    pub(super) fn whole(&self, execute: bool) -> Result<serde_json::Value> {
        self.with(execute, |legacy, owner, admit, cutover| {
            move_pilot_set(
                legacy,
                owner,
                &Move {
                    catalog: admit.catalog,
                    journal: admit.journal,
                    publish_catalog: cutover.publish_catalog,
                    graph: admit.graph,
                    members: admit.members,
                    execute,
                },
            )
        })
    }

    pub(super) fn admit(&self) -> Result<serde_json::Value> {
        self.with(true, |_, _, request, _| {
            admit(&self.legacy, &self.owner, request)
        })
    }

    pub(super) fn cutover(&self) -> Result<CutoverStatus> {
        self.with(true, |legacy, owner, _, request| {
            cutover_pilot_set(legacy, owner, request)
        })
    }

    /// Finish with the two older commands, as the coordinator status advises.
    fn two_commands(&self) -> CutoverStatus {
        let advice = coordinator_status(
            &self.file("owner.db"),
            &self.catalog,
            &self.file("coordinator.json"),
        );
        if advice.map_or(true, |s| s["next_command"] == "set-admit") {
            self.admit().unwrap();
        }
        self.cutover().unwrap()
    }

    fn read(&self, name: &str) -> Store {
        Store::open_read_only(self.file(name).to_str().unwrap()).unwrap()
    }

    fn outcome(&self) -> Outcome {
        let rows = |s: &Store, table: &str| -> i64 {
            s.conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        let journal = std::fs::read_to_string(self.file("coordinator.json")).unwrap();
        let [legacy, owner] = ["legacy.db", "owner.db"].map(|name| {
            let s = self.read(name);
            (
                rows(&s, "facts"),
                rows(&s, "transactions"),
                s.member_migration_boundaries().unwrap().len(),
                GRAPHS.map(|g| current_digest(&s, g).unwrap()),
            )
        });
        Outcome {
            legacy,
            owner,
            steps: GRAPHS.map(|graph| {
                journal
                    .lines()
                    .skip(1)
                    .map(|line| serde_json::from_str::<Record>(line).unwrap())
                    .filter(|r| r.member_graph_iri == graph)
                    .map(|r| format!("{:?} {:?}", r.step, r.legacy_current_digest))
                    .collect()
            }),
            published: std::fs::read(self.file("published.json")).ok(),
        }
    }

    /// Roll the finished move back and prove that legacy holds the same facts.
    fn reverse(&self, expected: &Outcome) {
        let mut next: serde_json::Value = serde_json::from_slice(&self.catalog).unwrap();
        next["revision"] = json!(4);
        next["sets"] = json!([]);
        next["legacy"]["graphs"] = json!([
            crate::schema::ROOT_GRAPH_IRI,
            OTHER,
            GRAPHS[0],
            GRAPHS[1],
            GRAPHS[2]
        ]);
        let next = serde_json::to_vec(&next).unwrap();
        let status = set_reverse::reverse_pilot_set(
            &self.owner,
            Some(&self.legacy),
            &self.file("legacy.db"),
            &self.file("owner.db"),
            &set_reverse::Request {
                graph_set: &self.catalog,
                next_catalog: &next,
                graph: GRAPHS[0],
                journal: &self.file("coordinator.json"),
                catalog: &self.file("published.json"),
                execute: true,
            },
        )
        .unwrap();
        assert!(status.catalog_published);
        let legacy = self.read("legacy.db");
        assert_eq!(
            GRAPHS.map(|g| current_digest(&legacy, g).unwrap()),
            expected.legacy.3
        );
    }
}

type File = (i64, i64, usize, [String; 3]);

/// Everything the stop leaves behind, without times and file-local numbers.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    legacy: File,
    owner: File,
    steps: [Vec<String>; 3],
    published: Option<Vec<u8>>,
}

/// Change a file behind the operation's back. A raw connection takes no
/// writer lease. The fence would stop it, so it is lifted and put back: only
/// the counters and the digests can notice this change.
fn tamper(path: &Path, sql: &str) {
    let raw = rusqlite::Connection::open(path).unwrap();
    let fences: Vec<(String, String)> = raw
        .prepare("SELECT name, sql FROM sqlite_master WHERE type='trigger' AND tbl_name='facts'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    for (name, _) in &fences {
        raw.execute_batch(&format!("DROP TRIGGER \"{name}\""))
            .unwrap();
    }
    assert_eq!(raw.execute(sql, []).unwrap(), 1, "{sql}");
    for (_, create) in &fences {
        raw.execute_batch(create).unwrap();
    }
}

/// A fact that the preparation copied, so both files hold it.
const LOSE_A_FACT: &str = "DELETE FROM facts WHERE rowid = (SELECT min(f.rowid) FROM facts f \
     JOIN terms t ON t.id = f.g WHERE t.iri = 'urn:set:b' AND f.op = 1 AND f.valid_to IS NULL)";

#[test]
fn one_operation_leaves_exactly_what_the_two_commands_leave_and_reads_once() {
    let e = Enrolled::new(Lab::changed(false, false));
    let before = e.saved.clone();
    // The plan is read-only and says which command's state it starts from.
    let plan = e.whole(false).unwrap();
    assert_eq!(plan["resumes"], "set-admit");
    assert!(!e.file("coordinator.json").exists());
    for (path, bytes) in &before {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }

    e.admit().unwrap();
    assert!(e.cutover().unwrap().published);
    let expected = e.outcome();
    e.restore();

    let receipt = e.whole(true).unwrap();
    assert_eq!(e.outcome(), expected);
    assert_eq!(expected.legacy.3, expected.owner.3);
    assert_eq!(receipt["move"]["legacy_full_reads"], 1);
    assert_eq!(receipt["move"]["owner_full_reads"], 1);
    assert_eq!(receipt["move"]["cutover"]["published"], true);

    // A repeated operation changes nothing and does not read the owner.
    assert_eq!(e.whole(false).unwrap()["resumes"], "set-cutover");
    let again = e.whole(true).unwrap();
    assert_eq!(again["move"]["cutover"], receipt["move"]["cutover"]);
    assert_eq!(again["move"]["owner_full_reads"], 0);
    assert_eq!(e.outcome(), expected);
    e.reverse(&expected);
}

#[test]
fn interruption_at_every_step_is_finished_by_either_way_with_the_same_result() {
    check_interruption_at_every_step(|| ());
}

fn check_interruption_at_every_step<T>(on_interrupt: impl Fn() -> T) {
    let e = Enrolled::new(Lab::changed(false, false));
    let mut steps = Vec::new();
    e.stop(|step| {
        steps.push(step.to_owned());
        Ok(())
    })
    .unwrap();
    let expected = e.outcome();
    // Read, three records with their fence for each member, one crossing of
    // the owner, two edges for each member, publication, three records, end.
    assert_eq!(steps.len(), 1 + 9 + 1 + 6 + 1 + 3 + 1, "{steps:?}");
    for (stop, step) in steps.iter().enumerate() {
        for two_commands in [false, true] {
            e.restore();
            let mut n = 0;
            let mut held = None;
            let crash = e.stop(|_| {
                n += 1;
                if n == stop + 1 {
                    held = Some(on_interrupt());
                    return Err(refused("injected crash"));
                }
                Ok(())
            });
            let crash = crash.unwrap_err().to_string();
            assert!(crash.contains("injected crash"), "{step}: {crash}");
            if stop < 17 {
                assert!(!e.file("published.json").exists(), "{step}");
            }
            let status = if two_commands {
                e.two_commands()
            } else {
                e.stop(|_| Ok(())).unwrap().cutover
            };
            assert!(status.published);
            assert_eq!(e.outcome(), expected, "{step}, two: {two_commands}");
            e.reverse(&expected);
            drop(held);
        }
    }
}

#[test]
fn it_finishes_what_either_older_command_left() {
    let e = Enrolled::new(Lab::changed(false, false));
    e.stop(|_| Ok(())).unwrap();
    let expected = e.outcome();
    // After the last fence, and after each edge of the older cutover, whose
    // members cross one by one.
    for stop in 0..=13 {
        e.restore();
        e.admit().unwrap();
        if stop > 0 {
            let mut n = 0;
            e.with(true, |legacy, owner, _, cutover| {
                let (mut l, mut o) = io::open_pair(legacy, owner, cutover.catalog, true).unwrap();
                run(&mut l, &mut o, cutover, |_| {
                    n += 1;
                    if n == stop {
                        return Err(refused("injected crash"));
                    }
                    Ok(())
                })
                .unwrap_err()
            });
        }
        assert!(e.stop(|_| Ok(())).unwrap().cutover.published);
        assert_eq!(e.outcome(), expected, "edge {stop}");
    }
}

/// One row changed through a second connection, after the read that covers it
/// and at every later step before the publication.
#[test]
fn a_file_changed_between_two_phases_is_refused_and_never_published() {
    let e = Enrolled::new(Lab::changed(false, false));
    let mut steps = Vec::new();
    e.stop(|step| {
        steps.push(step.to_owned());
        Ok(())
    })
    .unwrap();
    let publication = steps.iter().position(|s| s == "catalog-published").unwrap();
    let crossing = steps.iter().position(|s| s == "owner-commit").unwrap();
    for (name, first) in [("legacy.db", 0), ("owner.db", crossing)] {
        for (at, step) in steps.iter().enumerate().take(publication).skip(first) {
            e.restore();
            let mut n = 0;
            let refusal = e
                .stop(|_| {
                    if n == at {
                        tamper(&e.file(name), LOSE_A_FACT);
                    }
                    n += 1;
                    Ok(())
                })
                .unwrap_err();
            assert!(
                matches!(
                    refusal,
                    Error::GraphSetAdmission { .. } | Error::PolicyDenied(_)
                ),
                "{refusal}"
            );
            assert!(!e.file("published.json").exists(), "{name} {step}");
        }
    }
}

/// A failed proof means another full read, not a refusal and not a skip.
#[test]
fn a_change_outside_the_set_costs_a_second_full_read() {
    let e = Enrolled::new(Lab::changed(false, false));
    let outside = "UPDATE transactions SET timestamp = timestamp WHERE id = 1";
    for (name, reads) in [("legacy.db", (2, 1)), ("owner.db", (1, 2))] {
        e.restore();
        let moved = e
            .stop(|step| {
                if step == "owner-commit" {
                    tamper(&e.file(name), outside);
                }
                Ok(())
            })
            .unwrap();
        assert!(moved.cutover.published);
        assert_eq!((moved.legacy_full_reads, moved.owner_full_reads), reads);
    }
}

#[test]
fn an_owner_changed_after_preparation_is_refused_before_any_write() {
    let e = Enrolled::new(Lab::changed(false, false));
    tamper(&e.file("owner.db"), LOSE_A_FACT);
    let refusal = e.whole(true).unwrap_err().to_string();
    assert!(refusal.contains("changed before admission"), "{refusal}");
    assert!(!e.file("coordinator.json").exists());
    assert!(
        e.read("legacy.db")
            .routed_graphs_fenced()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn empty_and_untracked_changes_cross_in_the_same_transaction() {
    for arrive in [false, true] {
        let e = Enrolled::new(Lab::changed(true, arrive));
        assert!(e.stop(|_| Ok(())).unwrap().cutover.published);
        let owner = e.read("owner.db");
        assert_eq!(
            owner.export_routed_graph(GRAPHS[2]).unwrap().len(),
            usize::from(arrive)
        );
    }
    // Rows deleted without a transaction are found by the full comparison.
    let e = Enrolled::new(Lab::changed(false, false));
    tamper(&e.file("legacy.db"), LOSE_A_FACT);
    let moved = e.stop(|_| Ok(())).unwrap();
    assert!(moved.cutover.published);
    assert_eq!(moved.owner_full_reads, 2);
    let outcome = e.outcome();
    assert_eq!(outcome.legacy.3, outcome.owner.3);
}

/// The counters: a write that is not announced, or that is larger than
/// announced, ends the proof; an announced one does not.
#[test]
fn only_announced_ledger_rows_keep_a_proof() {
    use crate::store::set_lifecycle::proof::{Proven, Watch};
    let mut l = Lab::prepared(false, None);
    let mut watch = Watch::start(&l.legacy).unwrap();
    let marker = |s: &mut Store| {
        s.conn
            .execute("INSERT INTO transactions(timestamp) VALUES (?1)", [AT])?;
        Ok(())
    };
    watch.allow(&mut l.legacy, 1, marker).unwrap();
    assert!(watch.holds(&l.legacy).unwrap());
    let mut small = watch;
    small.allow(&mut l.legacy, 0, marker).unwrap();
    assert!(!small.holds(&l.legacy).unwrap());

    let mut read = Proven::read(&l.legacy, &GRAPHS).unwrap();
    let old = read.current(&l.legacy).unwrap().clone();
    assert_eq!(read.reads, 1);
    write(&mut l.legacy, GRAPHS[0], Value::Str("late".into()));
    assert_ne!(read.current(&l.legacy).unwrap(), &old);
    assert_eq!(read.reads, 2);
}

/// The measured failure: an enrolled file refuses the install of a search
/// index. The stop finds this out before its first fence, and a preparation of
/// this release has the mirror, which the enrolled owner then maintains.
#[test]
fn an_enrolled_owner_has_the_compact_mirror_from_its_preparation_or_never() {
    use crate::store::set_lifecycle::check_compact_vectors;
    use crate::vector::KnowledgeVectorStore as _;
    let open = |e: &Enrolled| {
        e.with(true, |legacy, owner, _, cutover| {
            io::open_pair(legacy, owner, cutover.catalog, true).unwrap()
        })
    };

    let e = Enrolled::new(Lab::changed(false, false));
    assert!(check_compact_vectors(&e.file("owner.db"), true).unwrap());
    assert!(e.whole(true).unwrap()["move"]["cutover"]["published"] == true);
    let (_legacy, mut owner) = open(&e);
    assert!(owner.is_enrolled().unwrap());
    assert_eq!(owner.ensure_compact_vectors().unwrap(), 0);
    owner
        .ownership_operation(|s| s.embed_entity(1, "e", &[1.0, 0.0], AT))
        .unwrap();
    assert_eq!(owner.ensure_compact_vectors().unwrap(), 1);

    let lab = Lab::changed(false, false);
    lab.owner.drop_compact_vectors().unwrap();
    let path = lab.dir.path().join("owner.db");
    let refusal = |path: &Path| check_compact_vectors(path, true).unwrap_err().to_string();
    let why = refusal(&path);
    assert!(why.contains("pilot set-recover"), "{why}");
    let e = Enrolled::new(lab);
    let why = refusal(&e.file("owner.db"));
    assert!(why.contains("prepare and enroll a new owner file"), "{why}");
    assert!(!check_compact_vectors(&e.file("owner.db"), false).unwrap());
    // Without the option the set still moves, and the file still refuses.
    e.whole(true).unwrap();
    let (_legacy, owner) = open(&e);
    let error = owner.ensure_compact_vectors().unwrap_err().to_string();
    assert!(error.contains("constraint failed"), "{error}");
    let error = owner.initialize_lexical_index().unwrap_err().to_string();
    assert!(error.contains("constraint failed"), "{error}");
    assert!(!owner.compact_vectors_installed().unwrap());
    assert!(!owner.lexical_index_installed().unwrap());
}

/// A composed read can require the substring index in every mounted file. The
/// owner has it from its preparation, keeps it complete after the enrollment,
/// and both a reverse and the copy that follows it leave every file complete.
#[test]
fn the_substring_index_survives_the_move_a_later_write_a_reverse_and_a_new_copy() {
    use crate::store::composition::CompositionPool;
    let index_legacy = |s: &Store| {
        if s.file_path().is_some_and(|p| p.ends_with("legacy.db")) {
            while !s.backfill_substring_batch(100).unwrap().complete {}
        }
    };
    let found = |s: &Store, needle: &str| -> i64 {
        s.conn
            .query_row(
                "SELECT count(*) FROM substring_fts WHERE substring_fts MATCH ?1",
                [format!("\"{needle}\"")],
                |r| r.get(0),
            )
            .unwrap()
    };
    let text = |text: &str| Value::Str(text.into());
    let mut lab = Lab::prepared_with(false, None, &index_legacy, &|l, g| {
        write(l, g, Value::Str("Copied text".into()));
    });
    // Written after the sealed cut: the stop itself brings it to the owner.
    write(&mut lab.legacy, GRAPHS[1], text("Caught up text"));
    let e = Enrolled::new(lab);
    assert_eq!(e.whole(true).unwrap()["move"]["cutover"]["published"], true);

    let (legacy, mut owner) = e.with(true, |legacy, owner, _, cutover| {
        io::open_pair(legacy, owner, cutover.catalog, true).unwrap()
    });
    assert!(owner.is_enrolled().unwrap());
    owner
        .ownership_operation(|s| {
            write(s, GRAPHS[0], text("Later text"));
            Ok(())
        })
        .unwrap();
    drop((legacy, owner));
    let owner = e.read("owner.db");
    assert!(owner.substring_index_ready().unwrap());
    for (needle, rows) in [("copied text", 3), ("caught up", 1), ("later text", 1)] {
        assert_eq!(found(&owner, needle), rows, "{needle}");
    }
    drop(owner);
    let path = |name: &str| e.file(name).to_str().unwrap().to_owned();
    // The check of a composed read, on each file that it would mount.
    for name in ["legacy.db", "owner.db"] {
        let pool = CompositionPool::new(&path(name), 1, 1).unwrap();
        let mut checkout = pool.checkout().unwrap();
        checkout.begin(&[]).unwrap();
        checkout.require_substring().unwrap();
    }

    let mut expected = e.outcome();
    expected.legacy.3 = expected.owner.3.clone();
    e.reverse(&expected);
    let legacy = e.read("legacy.db");
    assert!(legacy.substring_index_ready().unwrap());
    assert_eq!(found(&legacy, "later text"), 1);

    // The next move starts with a new file from the file that took them back.
    drop(Store::open(&path("second.db")).unwrap());
    Store::adopt(&path("second.db")).unwrap();
    let mut second = Store::open(&path("second.db")).unwrap();
    let mut catalog: serde_json::Value = serde_json::from_slice(&e.catalog).unwrap();
    catalog["revision"] = json!(5);
    let pin = &mut catalog["sets"][0]["owner"];
    pin["file_id"] = json!("second");
    pin["store_id"] = json!(second.store_id().unwrap());
    pin["log_epoch"] = json!(second.log_epoch().unwrap());
    catalog["legacy"]["participant"]["log_epoch"] = json!(legacy.log_epoch().unwrap());
    let catalog = serde_json::to_vec(&catalog).unwrap();
    let plan = second
        .plan_graph_set_prepare(&legacy, &catalog, GRAPHS[0])
        .unwrap();
    second.begin_graph_set_prepare(&plan).unwrap();
    second.recover_graph_set_prepare(&catalog, false).unwrap();
    assert!(second.substring_index_ready().unwrap());
    for (needle, rows) in [("copied text", 3), ("caught up", 1), ("later text", 1)] {
        assert_eq!(found(&second, needle), rows, "{needle}");
    }
}
