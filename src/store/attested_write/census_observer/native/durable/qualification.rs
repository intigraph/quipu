//! Separate source/sink phase receipts for the disposable qualification only.
use super::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Refuse to measure from a debug build: its writer cost is not the code under
/// test, so any receipt it produced could not resolve the admitted threshold.
/// Called first, before any output file or fixture exists.
pub(in crate::store::attested_write::census_observer::native) fn require_release_build(
    debug: bool,
) {
    assert!(
        !debug,
        "qualification harness refuses a debug build; rerun with --release"
    );
}

/// Private sink directory, 0700 whatever the process umask. `tempdir_in`
/// leaves the mode to the umask, and `Ledger::open` requires a private parent.
pub(in crate::store::attested_write::census_observer::native) fn private_sink_dir(
    parent: &Path,
) -> PathBuf {
    let dir = tempfile::tempdir_in(parent).unwrap().keep();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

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
    assert_eq!(totals.quarantined, 0);
    writeln!(
        out,
        "{}",
        complete_record(
            &totals,
            std::fs::metadata(path).unwrap().len(),
            std::fs::metadata(sink_path).unwrap().len(),
        )
    )
    .unwrap();
}

/// The closing record, with the gap ledger read from the sink's own totals so
/// an empty ledger is stated explicitly rather than implied by absence.
fn complete_record(totals: &Totals, source_bytes: u64, sink_bytes: u64) -> serde_json::Value {
    serde_json::json!({"kind":"reader_sink_complete","receipts":totals.receipts,
    "tier":"capture-observed","classified":0,"enrollment_complete":false,
    "ambiguous":totals.ambiguous,"quarantined":totals.quarantined,
    "source_database_bytes":source_bytes,"sink_database_bytes":sink_bytes})
}

#[cfg(unix)]
struct Umask(rustix::fs::Mode);
#[cfg(unix)]
impl Drop for Umask {
    fn drop(&mut self) {
        rustix::process::umask(self.0);
    }
}

#[cfg(unix)]
#[test]
fn sink_directory_is_private_under_a_permissive_umask() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let binding = || Binding {
        store_id: "fixture-store".into(),
        log_epoch: "fixture-epoch".into(),
        generation: 1,
        source_revision: "0123456789012345678901234567890123456789".into(),
    };
    // Hold the permissive umask only while the directories are created.
    let (plain, sink) = {
        let _restore = Umask(rustix::process::umask(rustix::fs::Mode::from_raw_mode(
            0o002,
        )));
        (
            tempfile::tempdir_in(root.path()).unwrap().keep(),
            private_sink_dir(root.path()),
        )
    };
    // The defect: an umask-derived directory is refused by the private check.
    assert!(Ledger::open(&plain.join("phase-sink.db"), binding()).is_err());
    let mode = std::fs::metadata(&sink).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    Ledger::open(&sink.join("phase-sink.db"), binding()).unwrap();
}

#[test]
fn release_gate_refuses_only_a_debug_build() {
    require_release_build(false);
    let refused = std::panic::catch_unwind(|| require_release_build(true));
    assert!(refused.is_err());
}

#[test]
fn complete_record_states_an_empty_gap_ledger() {
    let root = tempfile::tempdir().unwrap();
    let sink = private_sink_dir(root.path());
    let binding = Binding {
        store_id: "fixture-store".into(),
        log_epoch: "fixture-epoch".into(),
        generation: 1,
        source_revision: "0123456789012345678901234567890123456789".into(),
    };
    let ledger = Ledger::open(&sink.join("phase-sink.db"), binding).unwrap();
    let record = complete_record(&ledger.totals().unwrap(), 7, 9);
    assert_eq!(record["kind"], "reader_sink_complete");
    assert_eq!(record["ambiguous"], serde_json::json!(0));
    assert_eq!(record["quarantined"], serde_json::json!(0));
    let gaps = Totals {
        ambiguous: 2,
        quarantined: 3,
        ..Totals::default()
    };
    let record = complete_record(&gaps, 7, 9);
    assert_eq!(record["ambiguous"], serde_json::json!(2));
    assert_eq!(record["quarantined"], serde_json::json!(3));
}
