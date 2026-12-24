use super::super::digest;
use super::*;
use crate::ownership_handoff_model::AuthorityUnit;
use crate::ownership_handoff_model::witness::{
    ObjectWitness, s3::S3Objects, s3_emulator::Emulator,
};
use crate::store::ownership_enroll::{EnrollRequest, EnrollWitness, VerifySource, enroll_owner};
use crate::{Datum, Op, Value};
use std::path::PathBuf;

const MEMBERS: [&str; 3] = ["urn:set:a", "urn:set:b", "urn:set:c"];
const AT: &str = "2026-11-01T00:00:00Z";
const PROFILE: &str = "set-test";
/// A graph an earlier pilot routed, fenced before `claim_owners` existed.
const PRIOR: &str = "urn:pilot:earlier";

struct Lab {
    dir: tempfile::TempDir,
    legacy: PathBuf,
    owner: PathBuf,
    catalog: PathBuf,
    journal: PathBuf,
    legacy_inventory: PathBuf,
    owner_inventory: PathBuf,
    _legacy_emu: Emulator,
    _owner_emu: Emulator,
    legacy_backend: S3Objects,
    owner_backend: S3Objects,
    bytes: Vec<u8>,
    legacy_id: String,
    owner_id: String,
    members: Vec<String>,
}

fn write(s: &mut Store, graph: &str, v: Value) {
    let g = if graph == crate::schema::ROOT_GRAPH_IRI {
        0
    } else {
        s.graph_create(graph).unwrap()
    };
    let datum = Datum {
        entity: s.intern("urn:subject").unwrap(),
        attribute: s.intern("urn:predicate").unwrap(),
        value: v,
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    s.transact_to_graph(&[datum], AT, None, Some("arbitrary-source"), g)
        .unwrap();
}

fn enroll(db: &Path, journal: &Path, backend: &S3Objects) {
    enroll_owner(&EnrollRequest {
        db_path: db,
        journal_path: journal,
        unit: AuthorityUnit::FullStore,
        profile: PROFILE,
        principal: "test-owner",
        policy: "test-v1",
        witness: EnrollWitness {
            profile: PROFILE,
            objects: backend,
        },
    })
    .unwrap();
}

impl Lab {
    fn new() -> Self {
        Self::with_empty(false)
    }

    fn with_empty(empty: bool) -> Self {
        Self::build(empty, false)
    }

    /// `prior_fence` shapes the legacy file like production: one graph was
    /// fenced while the schema had no `claim_owners`, which a later migration
    /// then created on open, without its fence triggers.
    fn build(empty: bool, prior_fence: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("legacy.db");
        let owner = dir.path().join("owner.db");
        {
            let mut s = Store::open(legacy.to_str().unwrap()).unwrap();
            for graph in MEMBERS {
                if empty && graph == MEMBERS[2] {
                    continue;
                }
                write(
                    &mut s,
                    graph,
                    Value::Typed {
                        lexical: "001".into(),
                        datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
                    },
                );
            }
            write(
                &mut s,
                crate::schema::ROOT_GRAPH_IRI,
                Value::Str("root".into()),
            );
            if prior_fence {
                write(&mut s, PRIOR, Value::Str("pilot".into()));
                s.conn.execute_batch("DROP TABLE claim_owners").unwrap();
                s.fence_routed_graph(PRIOR, 1, 1).unwrap();
            }
            drop(Store::open(owner.to_str().unwrap()).unwrap());
        }
        Store::adopt(legacy.to_str().unwrap()).unwrap();
        Store::adopt(owner.to_str().unwrap()).unwrap();
        let source = Store::open(legacy.to_str().unwrap()).unwrap();
        let mut candidate = Store::open(owner.to_str().unwrap()).unwrap();
        let pin = |s: &Store, g: &str, file: &str| {
            json!({"graph":g,"file_id":file,
            "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),
            "generation":7,"policy":"test-v1"})
        };
        let bytes = serde_json::to_vec(&json!({"version":1,"revision":3,
            "legacy_store_id":source.store_id().unwrap(),"max_graphs":8,
            "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,
                "max_queued":1,"max_connections":4},
            "sets":[{"owner":pin(&candidate,MEMBERS[0],"owner"),"graphs":MEMBERS}],
            "legacy":{"participant":pin(&source,crate::schema::ROOT_GRAPH_IRI,"legacy"),
                "graphs":[crate::schema::ROOT_GRAPH_IRI]}}))
        .unwrap();
        let plan = candidate
            .plan_graph_set_prepare(&source, &bytes, MEMBERS[0])
            .unwrap();
        candidate.begin_graph_set_prepare(&plan).unwrap();
        candidate.recover_graph_set_prepare(&bytes, false).unwrap();
        let legacy_id = source.store_id().unwrap();
        let owner_id = candidate.store_id().unwrap();
        drop((source, candidate));
        let catalog = dir.path().join("plan.json");
        std::fs::write(&catalog, &bytes).unwrap();
        let journal = dir.path().join("coordinator.jsonl");
        let legacy_emu = Emulator::start();
        let owner_emu = Emulator::start();
        let legacy_backend = legacy_emu.backend();
        let owner_backend = owner_emu.backend();
        let legacy_journal = dir.path().join("legacy.journal");
        let owner_journal = dir.path().join("owner.journal");
        enroll(&legacy, &legacy_journal, &legacy_backend);
        enroll(&owner, &owner_journal, &owner_backend);
        Self {
            legacy,
            owner,
            catalog,
            journal,
            legacy_inventory: legacy_journal.with_extension("inventory"),
            owner_inventory: owner_journal.with_extension("inventory"),
            dir,
            _legacy_emu: legacy_emu,
            _owner_emu: owner_emu,
            legacy_backend,
            owner_backend,
            bytes,
            legacy_id,
            owner_id,
            members: MEMBERS.map(str::to_owned).to_vec(),
        }
    }
    fn request(&self) -> Admit<'_> {
        Admit {
            legacy: &self.legacy,
            owner: &self.owner,
            catalog: &self.catalog,
            journal: &self.journal,
            legacy_inventory: &self.legacy_inventory,
            owner_inventory: &self.owner_inventory,
            graph: MEMBERS[0],
            members: &self.members,
            execute: true,
        }
    }
    fn run(&self, crash: Option<usize>) -> Result<serde_json::Value> {
        let legacy = VerifySource {
            profile: PROFILE,
            witness: ObjectWitness::attach(self.legacy_id.clone(), &self.legacy_backend),
        };
        let owner = VerifySource {
            profile: PROFILE,
            witness: ObjectWitness::attach(self.owner_id.clone(), &self.owner_backend),
        };
        run(
            &self.request(),
            &self.bytes,
            &EnrolledStartup {
                inventory: &self.legacy_inventory,
                witness: &legacy,
            },
            &EnrolledStartup {
                inventory: &self.owner_inventory,
                witness: &owner,
            },
            crash,
        )
    }
    fn ro(&self) -> Store {
        Store::open_read_only(self.legacy.to_str().unwrap()).unwrap()
    }
}

#[test]
fn complete_set_admits_and_seals_each_member_without_publishing_or_changing_facts() {
    let l = Lab::new();
    let before = l.ro();
    let tx = before.latest_tx_id().unwrap();
    let root = format!("{:?}", before.current_facts().unwrap());
    assert_eq!(before.current_facts().unwrap().len(), 1);
    let seals: Vec<_> = MEMBERS
        .iter()
        .map(|g| digest::current_state_digest(&before, g).unwrap())
        .collect();
    drop(before);
    let result = l.run(None).unwrap();
    assert_eq!(result["authenticated"], true);
    assert_eq!(result["catalog_published"], false);
    assert_eq!(result["records"].as_array().unwrap().len(), 6);
    let after = l.ro();
    assert_eq!(after.latest_tx_id().unwrap(), tx);
    assert_eq!(after.routed_graphs_fenced().unwrap(), MEMBERS);
    assert_eq!(format!("{:?}", after.current_facts().unwrap()), root);
    for (i, g) in MEMBERS.iter().enumerate() {
        assert_eq!(
            result["records"][i * 2 + 1]["legacy_current_digest"],
            seals[i]
        );
        assert_eq!(digest::current_state_digest(&after, g).unwrap(), seals[i]);
    }
    drop(after);
    let bytes = std::fs::read(&l.journal).unwrap();
    assert_eq!(l.run(None).unwrap(), result);
    assert_eq!(std::fs::read(&l.journal).unwrap(), bytes);
    assert_eq!(std::fs::read(&l.catalog).unwrap(), l.bytes);
}

#[test]
fn incomplete_extra_foreign_and_duplicate_members_refuse_without_state_changes() {
    let mut l = Lab::new();
    let before = std::fs::read(&l.legacy).unwrap();
    for members in [
        vec![MEMBERS[0]],
        vec![MEMBERS[0], MEMBERS[1], MEMBERS[2], "urn:extra"],
        vec![MEMBERS[0], MEMBERS[1], "urn:foreign"],
        vec![MEMBERS[0], MEMBERS[1], MEMBERS[2], MEMBERS[2]],
    ] {
        l.members = members.into_iter().map(str::to_owned).collect();
        assert!(matches!(
            l.run(None),
            Err(Error::GraphSetAdmission {
                reason: AdmissionRefusal::MembershipMismatch
            })
        ));
        assert!(!l.journal.exists());
        assert!(l.ro().routed_graphs_fenced().unwrap().is_empty());
        assert_eq!(std::fs::read(&l.legacy).unwrap(), before);
    }
}

#[test]
fn journal_sidecars_refuse_with_noncanonical_database_paths() {
    let l = Lab::new();
    let alias = l
        .dir
        .path()
        .join("..")
        .join(l.dir.path().file_name().unwrap());
    let legacy = alias.join("legacy.db");
    let owner = alias.join("owner.db");
    for name in ["legacy.db-wal", "owner.db-shm", "legacy.db.writer-lease"] {
        let journal = l.dir.path().join(name);
        let mut request = l.request();
        request.legacy = &legacy;
        request.owner = &owner;
        request.journal = &journal;
        assert!(check_journal_path(&request).is_err(), "{name}");
    }
}

#[test]
fn every_record_crash_resumes_to_the_same_seals_without_duplicate_records() {
    for edge in 1..=9 {
        let l = Lab::new();
        assert!(
            l.run(Some(edge))
                .unwrap_err()
                .to_string()
                .contains("injected crash")
        );
        let result = l.run(None).unwrap();
        assert_eq!(result["records"].as_array().unwrap().len(), 6);
        let bytes = std::fs::read(&l.journal).unwrap();
        assert_eq!(l.run(None).unwrap(), result);
        assert_eq!(std::fs::read(&l.journal).unwrap(), bytes);
    }
}

#[test]
fn digest_survives_reopen_and_changes_with_one_literal_and_valid_time_or_source() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("digest.db");
    let mut s = Store::open(db.to_str().unwrap()).unwrap();
    write(&mut s, MEMBERS[0], Value::Str("first".into()));
    let before = digest::current_state_digest(&s, MEMBERS[0]).unwrap();
    let mut facts = s.export_routed_graph(MEMBERS[0]).unwrap();
    facts[0].fact.object = Err(Value::Str("second".into()));
    assert_ne!(
        digest::digest_facts(&s, MEMBERS[0], &facts).unwrap(),
        before
    );
    facts = s.export_routed_graph(MEMBERS[0]).unwrap();
    facts[0].fact.valid_from = "2026-11-02T00:00:00Z".into();
    assert_ne!(
        digest::digest_facts(&s, MEMBERS[0], &facts).unwrap(),
        before
    );
    facts = s.export_routed_graph(MEMBERS[0]).unwrap();
    facts[0].source = None;
    assert_ne!(
        digest::digest_facts(&s, MEMBERS[0], &facts).unwrap(),
        before
    );
    drop(s);
    let s = Store::open(db.to_str().unwrap()).unwrap();
    assert_eq!(
        digest::current_state_digest(&s, MEMBERS[0]).unwrap(),
        before
    );
}

#[test]
fn authentication_and_busy_owner_refuse_before_any_fence_or_coordinator_record() {
    let l = Lab::new();
    let bad_inventory = l.dir.path().join("absent.inventory");
    let src = VerifySource {
        profile: PROFILE,
        witness: ObjectWitness::attach(l.legacy_id.clone(), &l.legacy_backend),
    };
    let config = EnrolledStartup {
        inventory: &bad_inventory,
        witness: &src,
    };
    assert!(run(&l.request(), &l.bytes, &config, &config, None).is_err());
    assert!(!l.journal.exists());
    let lock = crate::store::lock_owner_file(l.owner.to_str().unwrap()).unwrap();
    assert!(l.run(None).is_err());
    assert!(!l.journal.exists());
    assert!(l.ro().routed_graphs_fenced().unwrap().is_empty());
    drop(lock);
    assert!(l.run(None).is_ok());
}

#[test]
fn removed_fence_or_torn_journal_refuses_without_repairing_evidence() {
    let l = Lab::new();
    l.run(None).unwrap();
    let journal = std::fs::read(&l.journal).unwrap();
    let conn = rusqlite::Connection::open(&l.legacy).unwrap();
    conn.execute("DELETE FROM routed_graph_fence WHERE iri=?1", [MEMBERS[0]])
        .unwrap();
    drop(conn);
    assert!(matches!(
        l.run(None),
        Err(Error::GraphSetAdmission {
            reason: AdmissionRefusal::FenceBreach
        })
    ));
    assert_eq!(std::fs::read(&l.journal).unwrap(), journal);

    let l = Lab::new();
    l.run(Some(1)).unwrap_err();
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&l.journal)
        .unwrap()
        .write_all(b"{\"partial\":")
        .unwrap();
    let torn = std::fs::read(&l.journal).unwrap();
    assert!(l.run(None).unwrap_err().to_string().contains("torn record"));
    assert_eq!(std::fs::read(&l.journal).unwrap(), torn);
    assert!(l.ro().routed_graphs_fenced().unwrap().is_empty());
}

/// The seal is the digest taken before the fence, so any commit from outside
/// this handle between the two must refuse. The handle's own fence must not.
#[test]
fn a_foreign_commit_between_digest_and_fence_is_never_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.db");
    let mut s = Store::open(db.to_str().unwrap()).unwrap();
    write(&mut s, MEMBERS[0], Value::Str("first".into()));
    let before = foreign_commits(&s).unwrap();
    let digest = digest::current_state_digest(&s, MEMBERS[0]).unwrap();
    s.fence_routed_graph(MEMBERS[0], 3, 7).unwrap();
    assert_eq!(sealed_digest(&s, before, Some(&digest)).unwrap(), digest);
    assert!(sealed_digest(&s, before, None).is_err());

    // A raw connection takes no writer lease; only the change counter sees it.
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute("INSERT INTO transactions(timestamp) VALUES (?1)", [AT])
        .unwrap();
    assert!(matches!(
        sealed_digest(&s, before, Some(&digest)),
        Err(Error::GraphSetAdmission {
            reason: AdmissionRefusal::FenceBreach
        })
    ));
}

/// A fence without its record must be digested again by the next run: legacy
/// facts that changed before that fence belong to the seal.
#[test]
fn resume_after_an_unrecorded_fence_seals_the_state_it_reads_again() {
    let l = Lab::new();
    // Edge 7: the first member is fenced, its Fenced record is not written.
    l.run(Some(7)).unwrap_err();
    let conn = rusqlite::Connection::open(&l.legacy).unwrap();
    let other: i64 = conn
        .query_row("SELECT id FROM terms WHERE iri=?1", [MEMBERS[1]], |r| {
            r.get(0)
        })
        .unwrap();
    conn.execute("DELETE FROM facts WHERE g=?1", [other])
        .unwrap();
    drop(conn);
    let result = l.run(None).unwrap();
    let after = l.ro();
    for (i, g) in MEMBERS.iter().enumerate() {
        assert_eq!(
            result["records"][i * 2 + 1]["legacy_current_digest"],
            digest::current_state_digest(&after, g).unwrap()
        );
    }
    assert!(after.export_routed_graph(MEMBERS[1]).unwrap().is_empty());
}

#[test]
fn declared_empty_member_enrolls_admits_and_fences() {
    let l = Lab::with_empty(true);
    let result = l.run(None).unwrap();
    assert_eq!(result["authenticated"], true);
    assert_eq!(result["records"].as_array().unwrap().len(), 6);
    assert_eq!(l.ro().routed_graphs_fenced().unwrap(), MEMBERS);
    assert_eq!(l.run(None).unwrap(), result);
}

const CLAIM_OWNER_TRIGGERS: [&str; 3] = [
    "claim_owners.g (insert)",
    "claim_owners.g (update)",
    "claim_owners.g (delete)",
];

#[test]
fn store_fenced_before_claim_owners_existed_completes_its_fence_and_admits() {
    let l = Lab::build(false, true);
    let ro = l.ro();
    assert_eq!(
        ro.routed_fence_triggers_missing().unwrap(),
        CLAIM_OWNER_TRIGGERS
    );
    let refusal = ro.verify_routed_fence().unwrap_err().to_string();
    assert!(refusal.contains("claim_owners.g (insert)"), "{refusal}");
    drop(ro);

    // The dry run's checks report the gap and write nothing.
    let before = std::fs::read(&l.legacy).unwrap();
    let legacy = l.ro();
    let owner = Store::open_read_only(l.owner.to_str().unwrap()).unwrap();
    let catalog = GraphSetCatalog::from_json(&l.bytes).unwrap();
    let mut request = l.request();
    request.execute = false;
    let (_, prepared) = preflight(&legacy, &owner, &catalog, &l.bytes, &request).unwrap();
    assert_eq!(
        legacy.routed_fence_triggers_missing().unwrap(),
        CLAIM_OWNER_TRIGGERS
    );
    check_prepared_members(&legacy, &owner, &catalog, &prepared, &request).unwrap();
    drop((legacy, owner));
    assert_eq!(std::fs::read(&l.legacy).unwrap(), before);

    let result = l.run(None).unwrap();
    assert_eq!(
        result["fence_triggers_installed"],
        json!(CLAIM_OWNER_TRIGGERS)
    );
    assert_eq!(result["records"].as_array().unwrap().len(), 6);
    let after = l.ro();
    after.verify_routed_fence().unwrap();
    assert!(after.routed_fence_triggers_missing().unwrap().is_empty());
    let mut fenced = MEMBERS.to_vec();
    fenced.push(PRIOR);
    fenced.sort_unstable();
    assert_eq!(after.routed_graphs_fenced().unwrap(), fenced);
    let g = after.lookup(MEMBERS[0]).unwrap().unwrap();
    let tx = after.latest_tx_id().unwrap();
    drop(after);
    let conn = rusqlite::Connection::open(&l.legacy).unwrap();
    let insert = conn.execute(
        "INSERT INTO claim_owners(e,a,v,g,tx,valid_from) VALUES (1,1,x'00',?1,?2,?3)",
        rusqlite::params![g, tx, AT],
    );
    assert!(
        insert
            .unwrap_err()
            .to_string()
            .contains(crate::store::routed_fence::MESSAGE)
    );
    drop(conn);

    // Re-running is a no-op: nothing left to install, no new records.
    let again = l.run(None).unwrap();
    assert_eq!(again["fence_triggers_installed"], json!([]));
    assert_eq!(again["records"], result["records"]);
}
