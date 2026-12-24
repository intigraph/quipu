//! Explicit offline split of one label catch-up; no network, scratch store only.
use super::*;
use crate::{
    store::Datum,
    types::{Op, Value},
};
use std::time::Instant;

fn label_write(store: &mut Store, iris: &[String], label: &str) {
    let attribute = store.intern(&format!("{}label", namespace::RDFS)).unwrap();
    let datums: Vec<Datum> = iris
        .iter()
        .map(|iri| Datum {
            entity: store.intern(iri).unwrap(),
            attribute,
            value: Value::Str(label.into()),
            valid_from: "2026-01-01".into(),
            valid_to: None,
            op: Op::Assert,
        })
        .collect();
    store
        .transact(&datums, "2026-01-01", None, Some("catch-up-split"))
        .unwrap();
}

/// `labels` current label rows, loaded in bulk past the per-row triggers.
fn fill(store: &Store, labels: usize) {
    let label = store.intern(&format!("{}label", namespace::RDFS)).unwrap();
    let triggers: Vec<String> = store
        .conn
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND tbl_name='facts'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    for name in triggers {
        store
            .conn
            .execute_batch(&format!("DROP TRIGGER \"{name}\""))
            .unwrap();
    }
    let first: i64 = store
        .conn
        .query_row("SELECT MAX(id)+1 FROM terms", [], |r| r.get(0))
        .unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    store
        .conn
        .execute(
            "INSERT INTO transactions(id,timestamp) VALUES(1000,'2026-01-01')",
            [],
        )
        .unwrap();
    {
        let mut term = store
            .conn
            .prepare("INSERT INTO terms(id,iri) VALUES(?1,?2)")
            .unwrap();
        let mut fact = store
            .conn
            .prepare(
                "INSERT INTO facts(e,a,v,tx,valid_from,op) VALUES(?1,?2,?3,1000,'2026-01-01',1)",
            )
            .unwrap();
        for i in 0..labels {
            let e = first + i64::try_from(i).unwrap();
            term.execute(rusqlite::params![e, format!("urn:bulk:{i}")])
                .unwrap();
            let words = ["deploy", "review", "session", "commit", "directive"];
            let text = format!("{} {i} {}", words[i % 5], "x".repeat(i * 7 % 60));
            fact.execute(rusqlite::params![e, label, Value::Str(text).to_bytes()])
                .unwrap();
        }
    }
    store.conn.execute_batch("COMMIT").unwrap();
}

#[test]
#[ignore = "explicit catch-up phase split on a large scratch store"]
fn catch_up_phase_split() {
    let labels: usize = std::env::var("QUIPU_SPLIT_LABELS").map_or(400_000, |v| v.parse().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("split.db");
    let start = Instant::now();
    let mut writer = Store::open(path.to_str().unwrap()).unwrap();
    label_write(&mut writer, &["urn:old".into()], "old");
    fill(&writer, labels);
    println!("filled {labels} in {:?}", start.elapsed());
    let reader = Store::open_read_only(path.to_str().unwrap()).unwrap();
    let start = Instant::now();
    let mut index = Arc::new(LabelIndex::scan(&reader).unwrap());
    println!("full scan {:?}", start.elapsed());
    let ids = reader
        .lookup_all(&format!("{}label", namespace::RDFS))
        .unwrap();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    for (kind, count) in [
        ("new", 1),
        ("bulk", 1),
        ("bulk", 2),
        ("new", 2),
        ("bulk", 20),
        ("bulk", 500),
        ("new", 500),
    ] {
        let iris: Vec<String> = (0..count)
            .map(|i| format!("urn:{kind}:{}", i * 37))
            .collect();
        let from = reader.latest_tx_id().unwrap();
        label_write(&mut writer, &iris, &format!("Label {from}"));
        let t = Instant::now();
        let to = reader.latest_tx_id().unwrap();
        reader.log_epoch().unwrap();
        reader.store_id().unwrap();
        let generation = ms(t);
        let t = Instant::now();
        let affected = changed_entities(&reader, &ids, from).unwrap().unwrap();
        let delta = ms(t);
        let t = Instant::now();
        let patch = read_patch(&reader, affected, &ids).unwrap();
        let read = ms(t);
        let t = Instant::now();
        let mut next = index.clone();
        Arc::make_mut(&mut next);
        let copy = ms(t);
        let t = Instant::now();
        patch.apply(&mut next);
        let apply = ms(t);
        let t = Instant::now();
        let whole = catch_up(&reader, &index, from, to).unwrap().unwrap();
        let total = ms(t);
        let t = Instant::now();
        assert_eq!(next.entries.len(), whole.entries.len());
        drop(whole);
        index = next;
        let release = ms(t);
        let t = Instant::now();
        index.candidates("deploy the review session", 0.85).unwrap();
        println!(
            "{kind} x{count}: generation {generation:.2} delta {delta:.2} patch_read {read:.2} \
             copy {copy:.2} apply {apply:.2} release {release:.2} catch_up {total:.2} \
             candidates {:.2} ms",
            ms(t)
        );
    }
}
