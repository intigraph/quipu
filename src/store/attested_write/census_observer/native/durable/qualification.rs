//! Separate source/sink phase receipts for the disposable qualification only.
use super::*;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

fn io() -> serde_json::Value {
    let text = std::fs::read_to_string("/proc/self/io").unwrap();
    let values: serde_json::Map<_, _> = text
        .lines()
        .map(|line| {
            let (key, value) = line.split_once(':').unwrap();
            (
                key.into(),
                serde_json::json!(value.trim().parse::<u64>().unwrap()),
            )
        })
        .collect();
    serde_json::json!(values)
}

pub(in crate::store::attested_write::census_observer::native) fn measure(
    out: &mut std::fs::File,
    path: &Path,
    captures: &[Capture],
    revision: &str,
    root: &Path,
) {
    let store = Store::open(path.to_str().unwrap()).unwrap();
    let binding = Binding {
        store_id: store.store_id().unwrap(),
        log_epoch: store.log_epoch().unwrap(),
        generation: 1,
        source_revision: revision.into(),
    };
    let sink_path = root.join("phase-sink.db");
    let mut ledger = Ledger::open(&sink_path, binding.clone()).unwrap();
    assert_eq!(captures.len(), 1064);
    for (page, chunk) in captures.chunks(64).enumerate() {
        let refs: Vec<_> = chunk.iter().collect();
        let position = ledger.position().unwrap();
        let before = io();
        let start = Instant::now();
        let read = source::read(&store, &binding, position, &refs).unwrap();
        let read_ns = start.elapsed().as_nanos();
        let between = io();
        assert!(
            store.conn.is_autocommit(),
            "source read must end before sink"
        );
        let start = Instant::now();
        let outcome = ledger.commit(&read).unwrap();
        let sink_ns = start.elapsed().as_nanos();
        let after = io();
        assert_eq!(outcome, Outcome::Committed(chunk.len()));
        writeln!(
            out,
            "{}",
            serde_json::json!({"kind":"reader_sink_io","page":page,
            "receipts":chunk.len(),"source_ns":read_ns,"sink_ns":sink_ns,
            "source_before":before,"source_after":between,"sink_after":after,
            "source_autocommit_before_sink":true})
        )
        .unwrap();
    }
    let totals = ledger.totals().unwrap();
    assert_eq!(totals.receipts, 1064);
    assert_eq!(totals.unclassified, 1064);
    assert_eq!(totals.ambiguous, 0);
    writeln!(
        out,
        "{}",
        serde_json::json!({"kind":"reader_sink_complete","receipts":1064,
        "tier":"capture-observed","classified":0,"enrollment_complete":false,
        "source_database_bytes":std::fs::metadata(path).unwrap().len(),
        "sink_database_bytes":std::fs::metadata(sink_path).unwrap().len()})
    )
    .unwrap();
}
