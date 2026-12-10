//! Budget boundaries and exact graph selection through the real CLI.
use super::*;

fn configure(f: &Fixture, budget: usize) {
    let path = f.root.path().join("owners.json");
    let mut owners: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    owners["owners"]["local"]["base_row_budget"] = json!(budget);
    private_json(&path, &owners);
}

#[test]
fn register_budget_boundaries_config_override_and_graph_selection() {
    for verb in ["register", "materialize"] {
        // Each selected member has one row. ROOT is deliberately excluded.
        let f = Fixture::new("urn:work");
        let conn = Connection::open(f.root.path().join("home.db")).unwrap();
        conn.execute(
            "INSERT INTO facts (e,a,v,g,tx,valid_from,valid_to,op)
            SELECT e,a,?1,0,tx,valid_from,valid_to,op FROM facts WHERE op=1",
            [TermValue::Str("home-only".into()).to_bytes()],
        )
        .unwrap();
        drop(conn);
        configure(&f, 0);
        let args = [verb, "--writable", "urn:work", "--timestamp", TIME];
        let refused = f.refuses(&args, 64);
        assert_eq!(refused["error"]["detail"], "base row budget exceeded");
        // Equality and one row of headroom both admit.
        for (budget, name) in [("1", "exact"), ("2", "headroom")] {
            let (exit, result) = f.call_named(
                &[
                    verb,
                    "--writable",
                    "urn:work",
                    "--timestamp",
                    TIME,
                    "--base-row-budget",
                    budget,
                ],
                name,
            );
            assert_eq!(exit, 0, "{result}");
            let home = Store::open_cold_read_only(&f.root.path().join("home.db")).unwrap();
            let entry = mini_fork_entry(&home, name).unwrap().unwrap();
            assert_eq!(entry.base_row_budget, budget.parse::<usize>().unwrap());
            assert_eq!(entry.writable, ["urn:work"]);
            drop(home);
            let mini =
                MiniQuipu::open_read_only(&f.root.path().join(format!("minis/{name}.db")), &entry)
                    .unwrap();
            assert_eq!(mini.store().current_fact_count(0).unwrap(), 0);
            let g = mini
                .store()
                .committed_graph_id("urn:work")
                .unwrap()
                .unwrap();
            assert_eq!(mini.store().current_fact_count(g).unwrap(), 1);
        }
    }
}

#[test]
fn register_uses_configured_budget_and_explicit_multiple_members() {
    let f = Fixture::new("urn:work");
    configure(&f, 1);
    let (exit, result) = f.call(&[
        "register",
        "--writable",
        "urn:work",
        "--writable",
        quipu::schema::ROOT_GRAPH_IRI,
        "--timestamp",
        TIME,
    ]);
    assert_eq!(exit, 0, "{result}");
    let home = Store::open_cold_read_only(&f.root.path().join("home.db")).unwrap();
    let entry = mini_fork_entry(&home, "seat").unwrap().unwrap();
    assert_eq!(entry.base_row_budget, 1);
    assert_eq!(entry.writable.len(), 2);
}

#[test]
fn invalid_budget_is_refused_before_owner_or_store_access() {
    let f = Fixture::new("urn:work");
    for budget in ["-1", "+1", "1.5", "unbounded", "184467440737095516160"] {
        f.refuses(
            &[
                "register",
                "--writable",
                "urn:work",
                "--timestamp",
                TIME,
                "--base-row-budget",
                budget,
            ],
            64,
        );
    }
}

#[test]
fn configured_budget_above_old_limit_survives_materialization_and_merge() {
    let f = Fixture::with_count("urn:work", None, 10_001);
    let args = ["register", "--writable", "urn:work", "--timestamp", TIME];
    let refused = f.refuses(&args, 64);
    assert_eq!(refused["error"]["detail"], "base row budget exceeded");
    configure(&f, 10_003);
    f.create("register");
    f.write();
    let (exit, result) = f.call(&["merge", "--timestamp", TIME]);
    assert_eq!(exit, 0, "{result}");
    let home = Store::open_cold_read_only(&f.root.path().join("home.db")).unwrap();
    let entry = mini_fork_entry(&home, "seat").unwrap().unwrap();
    assert_eq!(entry.base_row_budget, 10_003);
    assert!(entry.merged_head.is_some());
}

#[test]
fn a_read_through_reference_is_not_budgeted_and_config_is_used() {
    // The reference member has a row; the writable ROOT has none. The mini
    // copies no reference rows, so a zero budget still admits the fork.
    let f = Fixture::new("urn:work");
    configure(&f, 0);
    let args = [
        "register",
        "--writable",
        quipu::schema::ROOT_GRAPH_IRI,
        "--reference",
        "urn:work",
        "--timestamp",
        TIME,
    ];
    let (exit, result) = f.call(&args);
    assert_eq!(exit, 0, "{result}");
    let home = Store::open_cold_read_only(&f.root.path().join("home.db")).unwrap();
    let entry = mini_fork_entry(&home, "seat").unwrap().unwrap();
    assert_eq!(entry.references[0].iri, "urn:work");
    assert_eq!(entry.base_row_budget, 0);
    drop(home);
    let mini = MiniQuipu::open_read_only(&f.root.path().join("minis/seat.db"), &entry).unwrap();
    let g = mini
        .store()
        .committed_graph_id("urn:work")
        .unwrap()
        .unwrap();
    assert_eq!(mini.store().current_fact_count(g).unwrap(), 0);
}
