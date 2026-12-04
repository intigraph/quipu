//! Cold-file process acceptance, including exact-key recovery without the mini.
use super::*;
use quipu::store::graph_owner::mini_fork::merge::decisions::DecisionFile;

#[test]
fn cold_preview_decisions_and_receipt_round_trip_without_writes_on_refusal() {
    let f = Fixture::with_shapes(
        "urn:work",
        Some(
            "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:one> a sh:NodeShape ; sh:targetSubjectsOf <urn:value> ; sh:property [ sh:path <urn:value> ; sh:maxCount 1 ] .",
        ),
    );
    let path = f.root.path().join("home.db");
    f.create("register");
    let entry = {
        let home = Store::open_cold_read_only(&path).unwrap();
        mini_fork_entry(&home, "seat").unwrap().unwrap()
    };
    for (mini_side, value) in [(true, "theirs"), (false, "ours")] {
        let datums = |store: &Store| -> Vec<Datum> {
            let e = store.lookup("urn:seed").unwrap().unwrap();
            let a = store.lookup("urn:value").unwrap().unwrap();
            vec![
                Datum {
                    entity: e,
                    attribute: a,
                    value: TermValue::Str("base".into()),
                    valid_from: TIME.into(),
                    valid_to: None,
                    op: Op::Retract,
                },
                Datum {
                    entity: e,
                    attribute: a,
                    value: TermValue::Str(value.into()),
                    valid_from: TIME.into(),
                    valid_to: None,
                    op: Op::Assert,
                },
            ]
        };
        if mini_side {
            let mut mini = MiniQuipu::open(&f.root.path().join("minis/seat.db"), &entry).unwrap();
            let d = datums(mini.store());
            mini.transact(&f.graph, &d, TIME, None).unwrap();
        } else {
            let (code, result) = f.call_named(
                &["materialize", "--writable", &f.graph, "--timestamp", TIME],
                "home-edit",
            );
            assert_eq!(code, 0, "{result}");
            let home = Store::open_cold_read_only(&path).unwrap();
            let second = mini_fork_entry(&home, "home-edit").unwrap().unwrap();
            drop(home);
            let mut mini =
                MiniQuipu::open(&f.root.path().join("minis/home-edit.db"), &second).unwrap();
            let d = datums(mini.store());
            mini.transact(&f.graph, &d, TIME, None).unwrap();
            drop(mini);
            let (code, result) = f.call_named(&["merge", "--timestamp", TIME], "home-edit");
            assert_eq!(code, 0, "{result}");
        }
    }
    let before = f.snapshot();
    let (code, plan) = f.call(&["plan", "--timestamp", TIME]);
    assert_eq!(code, 0, "{plan}");
    assert_eq!(before, f.snapshot(), "preview wrote to home or mini");
    assert_eq!(plan["plan"]["conflicts"][0]["graph"], f.graph);
    let incoming = plan["plan"]["incoming"].as_str().unwrap();
    let decisions = f.root.path().join("choices.json");
    let mut file = json!({"version":1,"plan_digest":plan["plan"]["plan_digest"],"reviewer":"fixture-reviewer","decisions":[{"graph":f.graph,"subject":"urn:seed","predicate":"urn:value","choice":"theirs"}]});
    let valid = file.clone();
    file["plan_digest"] = json!(format!("sha256:{}", "0".repeat(64)));
    private_json(&decisions, &file);
    f.refuses(
        &[
            "merge",
            "--timestamp",
            TIME,
            "--decisions",
            decisions.to_str().unwrap(),
        ],
        37,
    );
    file = valid.clone();
    file["decisions"][0]["subject"] = json!("urn:nonconflict");
    private_json(&decisions, &file);
    f.refuses(
        &[
            "merge",
            "--timestamp",
            TIME,
            "--decisions",
            decisions.to_str().unwrap(),
        ],
        37,
    );
    private_json(&decisions, &valid);
    // Parsing through the public type proves the CLI and native wire agree.
    serde_json::from_value::<DecisionFile>(valid)
        .unwrap()
        .digest()
        .unwrap();
    let (code, merged) = f.call(&[
        "merge",
        "--timestamp",
        TIME,
        "--decisions",
        decisions.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{merged}");
    let before = f.snapshot();
    let (code, again) = f.call(&[
        "merge",
        "--timestamp",
        TIME,
        "--decisions",
        decisions.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{again}");
    assert_eq!(again["outcome"], "ALREADY_APPLIED");
    assert_eq!(before, f.snapshot());
    fs::remove_file(f.root.path().join("minis/seat.db")).unwrap();
    let before = f.snapshot();
    let (code, receipt) = f.call(&[
        "receipt",
        "--incoming",
        incoming,
        "--decisions",
        decisions.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{receipt}");
    assert_eq!(receipt["receipt"], merged["receipt"]);
    assert_eq!(before, f.snapshot());
}
