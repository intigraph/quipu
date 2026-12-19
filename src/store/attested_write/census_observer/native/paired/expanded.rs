//! One explicitly admitted disposable run. No runtime wiring.
use super::*;
use crate::store::attested_write::Challenge;
use std::path::{Path, PathBuf};

mod fixture;
mod writer;

pub(super) fn emit(out: &mut std::fs::File, row: &serde_json::Value) {
    writeln!(out, "{row}").unwrap();
}

pub(super) fn io() -> serde_json::Value {
    let text = std::fs::read_to_string("/proc/self/io").unwrap();
    let values: serde_json::Map<_, _> = text
        .lines()
        .map(|line| {
            let (key, value) = line.split_once(':').unwrap();
            (key.into(), json!(value.trim().parse::<u64>().unwrap()))
        })
        .collect();
    json!(values)
}

pub(super) struct Material {
    dir: PathBuf,
    path: PathBuf,
    auth: Authenticator,
    captures: Vec<Capture>,
}

fn allocation(out: &mut std::fs::File, material: &Material, root: &Path) {
    let mut store = Store::open(material.path.to_str().unwrap()).unwrap();
    store.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
    let observer = Arc::new(Observer::prepare_native_capture(&store, 1).unwrap());
    let first = material.captures.first().unwrap();
    let (receipt, _) = store.attest_receipt(&first.nonce).unwrap().unwrap();
    let datums = first.incoming();
    let start_marker = root.join("alloc-start");
    let stop_marker = root.join("alloc-stop");
    let mut sequence = 0;
    for on in [false, true] {
        let _armed = on.then(|| Armed::new(observer.clone()));
        for sample in 0..1000 {
            let owned = datums.to_vec();
            let original = owned.as_ptr();
            let mut prepared = Prepared::new();
            // External Linux/glibc profiler arms only this test thread at the
            // marker open. Marker I/O is outside the isolated copy timer.
            std::fs::File::create(&start_marker).unwrap();
            let start = Instant::now();
            let (input, pending) = capture(&receipt, owned, &mut prepared);
            let ns = start.elapsed().as_nanos();
            std::fs::File::create(&stop_marker).unwrap();
            assert_eq!(pending.is_some(), on);
            assert_eq!(input.as_ref().as_ptr(), original);
            if let Some(pending) = &pending {
                assert_eq!(pending.0.incoming().as_ptr(), original);
            }
            emit(
                out,
                &json!({"kind":"allocation_copy", "on":on,"sample":sample,
                "allocation_sequence":sequence,"copy_ns":ns,
                "native_datums":datums.len(),"pending":pending.is_some()}),
            );
            drop(pending);
            sequence += 1;
        }
    }
}

#[test]
#[ignore = "one resource-admitted expanded run only"]
fn expanded_qualification_run() {
    super::super::durable::qualification::require_release_build(cfg!(debug_assertions));
    let root = PathBuf::from(std::env::var("QUIPU_EXPANDED_ROOT").unwrap());
    let source = std::env::var("QUIPU_PAIRED_SOURCE").unwrap();
    assert_eq!(source.len(), 40);
    assert_eq!(
        std::env::var("QUIPU_ALLOC_ROOT").unwrap(),
        root.to_str().unwrap()
    );
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(root.join("expanded.jsonl")).unwrap();
    let start = Instant::now();
    emit(
        &mut out,
        &json!({"kind":"method", "source":source,"warmup_discarded":64,
        "samples_per_arm":1000,"variance_repetitions":3,"interleave_block":100,
        "reservation":"acquisition UPDATE start to outer RELEASE profile; includes wait/trace",
        "allocation":"external glibc malloc/calloc/realloc/aligned allocation requested traffic; isolated capture window",
        "io":"process /proc/self/io snapshots by sequential source/sink phase; rchar includes sampler; warm cache permitted",
        "limits":"one run <=300s, <=2GiB RSS/disk, launch floors12GiB/8GiB; no activation"}),
    );
    // Missing receipts come first so a final negative variance verdict does
    // not discard them. No production or remote source is opened.
    let mut captured = Material::new(&root);
    writer::run(&mut out, &mut captured, "max-captured-writer", 0);
    captured.release_off(&out, 1064);
    allocation(&mut out, &captured, &root);
    let sink = super::super::durable::qualification::private_sink_dir(&captured.dir);
    super::super::durable::qualification::measure(
        &mut out,
        &captured.path,
        &captured.captures,
        &source,
        &sink,
    );
    out.sync_all().unwrap();
    std::fs::remove_dir_all(sink).unwrap();
    captured.captures.clear();
    let pass = writer::run(&mut out, &mut captured, "index-write", 0);
    emit(
        &mut out,
        &json!({"kind":"index_cost_disposition","numerical_pass":pass}),
    );
    captured.release(&out);
    for mode in ["max-admitted-writer", "sqlite-contention"] {
        let mut fixture = Material::new(&root);
        writer::run(&mut out, &mut fixture, mode, 0);
        fixture.release(&out);
    }
    let mut verdicts = Vec::new();
    for repetition in 0..3 {
        let mut fixture = Material::new(&root);
        verdicts.push(writer::run(
            &mut out,
            &mut fixture,
            "success-variance",
            repetition,
        ));
        fixture.release(&out);
    }
    emit(
        &mut out,
        &json!({"kind":"complete", "elapsed_seconds":start.elapsed().as_secs_f64(),
        "success_repetitions":verdicts,"worst_repetition_pass":verdicts.iter().all(|v| *v),
        "activation":"NO GO; operator and remaining evidence gates are separate"}),
    );
    out.sync_all().unwrap();
    assert!(
        verdicts.iter().all(|v| *v),
        "worst repetition exceeds admitted numerical ceiling"
    );
}

/// A debug build must stop at the gate, before reading its environment or
/// creating any output, so it can never produce a measurement.
#[cfg(debug_assertions)]
#[test]
fn debug_build_refuses_before_measuring() {
    for run in [expanded_qualification_run, super::paired_writer_measurement] {
        let payload = std::panic::catch_unwind(run).unwrap_err();
        let message = payload
            .downcast_ref::<&str>()
            .map(ToString::to_string)
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap();
        assert!(message.contains("refuses a debug build"), "{message}");
    }
}
