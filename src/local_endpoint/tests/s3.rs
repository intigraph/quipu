//! Revocation fences, `/episode`, per-row graph IRIs and relay lag.
use std::time::Duration;

use super::*;

fn join() -> Value {
    json!({"query": format!(
        "SELECT ?t ?n FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> WHERE {{ ?s <urn:example:title> ?t ; <urn:example:draftNote> ?n }}"
    )})
}

fn annotate(e: &LocalEndpoint) {
    let note = "ex:item1 ex:draftNote \"local annotation\" . ex:item1 a ex:Note .";
    assert_eq!(e.knot(Some("lead-a"), &knot(A_DRAFT, note)).status, 200);
}

fn episode(graph: &str, name: &str, types: &[&str]) -> Value {
    let nodes: Vec<Value> = types
        .iter()
        .enumerate()
        .map(|(i, t)| {
            json!({"name": format!("{name} node {i}"), "type": t,
                              "description": format!("{name} episode sentinel")})
        })
        .collect();
    json!({"name": name, "graph": graph, "nodes": nodes})
}

/// Move the relay's signed coverage cursor, as the separate applier does.
fn cover(root: &Path, watermark: i64, time: &str) {
    let conn = rusqlite::Connection::open(root.join("relay.db")).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    conn.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         UPDATE replica_coverage SET watermark = {watermark} WHERE id = 1;
         UPDATE replica_coverage_time SET watermark = {watermark}, timestamp = '{time}' WHERE id = 1;
         COMMIT;"
    ))
    .unwrap();
}

#[test]
fn a_revoked_relay_grant_stops_relay_reads_at_the_next_request() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    annotate(&e);
    let catalog = json!({"query": "relay sentinel", "mode": "keyword", "graph": RELAY_GRAPH});
    assert_eq!(e.query(Some("lead-a"), &join(), &[]).status, 200);
    assert_eq!(e.search(Some("lead-a"), &catalog, &[]).status, 200);

    assert!(e.revoke_grant("lead-a", RELAY_GRAPH));
    assert!(
        !e.revoke_grant("lead-a", RELAY_GRAPH),
        "revocation is idempotent"
    );
    let joined = e.query(Some("lead-a"), &join(), &[]);
    assert_eq!(joined.reason(), Some("scope_not_contained"));
    assert_eq!(joined, e.query(Some("lead-a"), &select(UNKNOWN), &[]));
    let searched = e.search(Some("lead-a"), &catalog, &[]);
    assert_eq!(searched.reason(), Some("graph_not_authorized"));
    let unknown = json!({"query": "relay sentinel", "mode": "keyword", "graph": UNKNOWN});
    assert_eq!(searched, e.search(Some("lead-a"), &unknown, &[]));

    // A's draft and B's relay grant are untouched.
    assert_eq!(e.query(Some("lead-a"), &select(A_DRAFT), &[]).status, 200);
    assert_eq!(e.search(Some("lead-b"), &catalog, &[]).status, 200);
}

#[test]
fn a_revoked_mini_binding_stops_reads_and_writes_and_commits_nothing() {
    let f = fixture();
    let a = f.root.join("a.db");
    let e = endpoint(&f.manifest);
    annotate(&e);
    let before = head(&a);

    assert!(e.revoke_binding("lead_a"));
    assert!(!e.revoke_binding("no_such_set"));
    for graph in [A_DRAFT, A_WORK] {
        let write = e.knot(Some("lead-a"), &knot(graph, "ex:n2 a ex:Note ."));
        assert_eq!(write.reason(), Some("graph_not_authorized"));
        assert_eq!(
            write,
            e.knot(Some("lead-a"), &knot(UNKNOWN, "ex:n2 a ex:Note ."))
        );
        let ep = e.episode(
            Some("lead-a"),
            &episode(graph, "revoked", &["urn:example:Note"]),
        );
        assert_eq!(ep.reason(), Some("graph_not_authorized"));
        assert_eq!(
            e.query(Some("lead-a"), &select(graph), &[]).reason(),
            Some("scope_not_contained")
        );
        let search = json!({"query": "annotation", "mode": "keyword", "graph": graph});
        assert_eq!(
            e.search(Some("lead-a"), &search, &[]).reason(),
            Some("graph_not_authorized")
        );
    }
    assert_eq!(head(&a), before, "nothing commits after the fence");

    // The relay, A's standalone set and B keep serving.
    assert_eq!(
        e.query(Some("lead-a"), &select(RELAY_GRAPH), &[]).status,
        200
    );
    let private = e.knot(Some("lead-a"), &knot(A_PRIVATE, "ex:p a ex:Note ."));
    assert_eq!(private.status, 200, "{:?}", private.body);
    let b = e.knot(Some("lead-b"), &knot(B_DRAFT, "ex:b a ex:Note ."));
    assert_eq!(b.status, 200, "{:?}", b.body);
}

#[test]
fn a_revocation_during_a_write_commits_nothing() {
    let f = fixture();
    let a = f.root.join("a.db");
    let e = endpoint(&f.manifest);
    let before = head(&a);
    let response =
        e.knot_after_admission(Some("lead-a"), &knot(A_DRAFT, "ex:m a ex:Note ."), || {
            assert!(e.revoke_grant("lead-a", A_DRAFT));
        });
    assert_eq!(response.reason(), Some("graph_not_authorized"));
    drop(e);
    assert_eq!(head(&a), before);
}

#[test]
fn a_revocation_during_a_read_releases_no_rows() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    annotate(&e);
    let response = e.query_with_hooks(
        Some("lead-a"),
        &join(),
        &[],
        || {},
        || {
            assert!(e.revoke_grant("lead-a", RELAY_GRAPH));
        },
    );
    assert_eq!(response.reason(), Some("scope_not_contained"));
    assert!(response.body.get("rows").is_none());
}

#[test]
fn episodes_use_write_admission_standalone_commits_and_bound_governed_goes_home() {
    let f = fixture();
    let a = f.root.join("a.db");
    let e = endpoint(&f.manifest);
    let directive = "urn:example:Directive";

    let local = e.episode(Some("lead-a"), &episode(A_PRIVATE, "private", &[directive]));
    assert_eq!(local.status, 200, "{:?}", local.body);
    assert_ne!(local.reason(), Some("home_required"));

    let before = head(&a);
    let home = e.episode(
        Some("lead-a"),
        &episode(A_DRAFT, "governed", &["urn:example:Note", directive]),
    );
    assert_eq!((home.status, home.reason()), (403, Some("home_required")));
    assert_eq!(home.body["target"], "main");
    assert_eq!(home.body["classes"], json!([directive]));
    let other = e.episode(
        Some("lead-a"),
        &episode(A_DRAFT, "other", &["urn:example:Other"]),
    );
    assert_eq!(other.reason(), Some("action_not_allowed"));
    assert_eq!(head(&a), before, "refusals precede mutation");

    for (principal, input, reason) in [
        (
            None,
            episode(A_DRAFT, "x", &["urn:example:Note"]),
            "local_identity_required",
        ),
        (
            Some("lead-a"),
            json!({"name": "x", "nodes": []}),
            "graph_required",
        ),
        (
            Some("lead-a"),
            episode(RELAY_GRAPH, "x", &["urn:example:Note"]),
            "read_only_graph",
        ),
        (
            Some("lead-a"),
            episode(B_DRAFT, "x", &["urn:example:Note"]),
            "graph_not_authorized",
        ),
    ] {
        assert_eq!(
            e.episode(principal, &input).reason(),
            Some(reason),
            "{input}"
        );
    }

    let note = e.episode(
        Some("lead-a"),
        &episode(A_DRAFT, "draft", &["urn:example:Note"]),
    );
    assert_eq!(note.status, 200, "{:?}", note.body);
    let search = json!({"query": "draft episode sentinel", "mode": "keyword", "graph": A_DRAFT});
    let hits = e.search(Some("lead-a"), &search, &[]);
    assert_eq!(hits.status, 200, "{:?}", hits.body);
    assert!(hits.body["count"].as_u64().unwrap() >= 1, "{}", hits.body);
}

#[test]
fn every_row_and_hit_names_its_graphs() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    annotate(&e);
    let single = e.query(Some("lead-a"), &select(RELAY_GRAPH), &[]);
    assert_eq!(single.status, 200, "{:?}", single.body);
    assert_eq!(single.body["graph_provenance"], "exact");
    assert_eq!(single.body["row_graphs"], json!([[RELAY_GRAPH]]));

    let joined = e.query(Some("lead-a"), &join(), &[]);
    assert_eq!(joined.body["count"], 1, "{}", joined.body);
    assert_eq!(joined.body["graph_provenance"], "exact");
    assert_eq!(joined.body["row_graphs"], json!([[A_DRAFT, RELAY_GRAPH]]));
    assert_eq!(joined.body["graphs"], json!([A_DRAFT, RELAY_GRAPH]));

    let ask = json!({"query": format!("ASK FROM <{A_DRAFT}> WHERE {{ ?s ?p ?o }}")});
    assert_eq!(
        e.query(Some("lead-a"), &ask, &[]).body["graphs"],
        json!([A_DRAFT])
    );

    for (graph, text) in [
        (RELAY_GRAPH, "relay sentinel"),
        (A_DRAFT, "local annotation"),
    ] {
        let input = json!({"query": text, "mode": "keyword", "graph": graph});
        let hits = e.search(Some("lead-a"), &input, &[]);
        let results = hits.body["results"].as_array().unwrap();
        assert!(!results.is_empty(), "{}", hits.body);
        assert!(results.iter().all(|h| h["graph"] == graph), "{}", hits.body);
    }
}

#[test]
fn relay_advance_after_vocabulary_refresh_refuses_then_joins() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    let principal = Some("lead-a");
    let note = r#"ex:later a ex:Note ; ex:draftNote "pending" ."#;
    assert_eq!(e.knot(principal, &knot(A_DRAFT, note)).status, 200);
    let response = e.query_with_hooks(
        principal,
        &join(),
        &["42"],
        || {
            let mut relay = Store::open(f.root.join("relay.db").to_str().unwrap()).unwrap();
            super::super::open::keyword_only(&mut relay);
            crate::tool_knot(
                &mut relay,
                &knot(RELAY_GRAPH, r#"ex:later ex:title "arrived" ."#),
            )
            .unwrap();
            cover(&f.root, 42, &crate::time::now_iso());
        },
        || {},
    );
    assert_eq!(response.status, 503, "{}", response.body);
    assert_eq!(response.reason(), Some("graph_unavailable"));
    assert!(
        response
            .body
            .to_string()
            .contains("composition vocabulary is stale")
    );
    let fresh = e.query(principal, &join(), &["42"]);
    assert_eq!(fresh.status, 200, "{}", fresh.body);
    assert_eq!(fresh.header("x-quipu-replica-source-tx"), Some("42"));
    assert_eq!(fresh.body["count"], 1, "{}", fresh.body);
    assert_eq!(fresh.body["row_graphs"], json!([[A_DRAFT, RELAY_GRAPH]]));
}

#[test]
fn relay_lag_p95_is_measured_under_load_and_reflects_staleness() {
    let f = fixture();
    cover(&f.root, 41, &crate::time::now_iso());
    let e = endpoint(&f.manifest);
    annotate(&e);
    std::thread::scope(|scope| {
        let (observed, observations) = std::sync::mpsc::channel();
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let (advance, updates) = std::sync::mpsc::channel::<i64>();
                let observed = observed.clone();
                let endpoint = &e;
                scope.spawn(move || {
                    for watermark in updates {
                        let r = endpoint.query(Some("lead-a"), &join(), &[]);
                        assert_eq!(r.status, 200, "{:?}", r.body);
                        assert_eq!(
                            r.header("x-quipu-replica-source-tx"),
                            Some(watermark.to_string().as_str())
                        );
                        observed.send(watermark).unwrap();
                    }
                });
                advance
            })
            .collect();
        drop(observed);
        for watermark in 42..102 {
            cover(&f.root, watermark, &crate::time::now_iso());
            for reader in &readers {
                reader.send(watermark).unwrap();
            }
            for _ in &readers {
                assert_eq!(
                    observations.recv_timeout(Duration::from_secs(10)),
                    Ok(watermark)
                );
            }
        }
    });
    let metric = e.relay_lag();
    assert!(metric.samples == 60, "{metric:?}");
    let p95 = metric.p95_ms.unwrap();
    assert!(p95 < 5_000, "relay lag p95 {p95} ms");
    assert!(
        e.metrics_text()
            .contains(&format!("quipu_local_relay_lag_p95_ms {p95}\n"))
    );

    // A watermark that took a long time to arrive dominates the window.
    for watermark in 200..300 {
        cover(&f.root, watermark, "2020-01-01T00:00:00Z");
        let input = json!({"query": "relay sentinel", "mode": "keyword", "graph": RELAY_GRAPH});
        assert_eq!(e.search(Some("lead-a"), &input, &[]).status, 200);
    }
    assert!(e.relay_lag().p95_ms.unwrap() > 5_000);
}

#[test]
fn cached_mini_refuses_search_and_both_writes_after_epoch_change() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    annotate(&e);
    let principal = Some("lead-a");
    let search = json!({"query":"annotation","graph":A_DRAFT,"mode":"keyword"});
    assert_eq!(e.search(principal, &search, &[]).status, 200);
    let path = f.root.join("a.db");
    let old = identity(&path);
    Store::open(path.to_str().unwrap())
        .unwrap()
        .mint_log_epoch("reset")
        .unwrap();
    let new = identity(&path);
    assert_eq!(old.0, new.0);
    assert_ne!(old.1, new.1);
    let before = head(&path);
    let result = e.search(principal, &search, &[]);
    assert_eq!(result.reason(), Some("graph_unavailable"));
    assert!(!result.body.to_string().contains("annotation"));
    for response in [
        e.knot(principal, &knot(A_DRAFT, "ex:later a ex:Note .")),
        e.episode(principal, &episode(A_DRAFT, "later", &["urn:example:Note"])),
    ] {
        assert_eq!(
            response.reason(),
            Some("policy_denied"),
            "{:?}",
            response.body
        );
        assert!(response.body.to_string().contains("identity or epoch"));
    }
    assert_eq!(head(&path), before);
}

#[cfg(unix)]
#[test]
fn cached_mini_refuses_swapped_directory_with_live_wal() {
    let mut f = fixture();
    let live = f.root.join("live");
    let retired = f.root.join("retired");
    std::fs::create_dir(&live).unwrap();
    let path = live.join("a.db");
    std::fs::rename(f.root.join("a.db"), &path).unwrap();
    f.manifest["sets"][1]["path"] = json!(path);
    let e = endpoint(&f.manifest);
    annotate(&e);
    let principal = Some("lead-a");
    let search = json!({"query":"annotation","graph":A_DRAFT,"mode":"keyword"});
    assert!(
        e.search(principal, &search, &[])
            .body
            .to_string()
            .contains("annotation")
    );
    assert!(live.join("a.db-wal").exists());
    let before = head(&path);
    std::fs::rename(&live, &retired).unwrap();
    std::fs::create_dir(&live).unwrap();
    create(&live, "a.db", 2, &[A_WORK, A_DRAFT], false);
    let old = retired.join("a.db");
    assert_ne!(identity(&old).0, identity(&path).0);
    let replacement = head(&path);
    let result = e.search(principal, &search, &[]);
    assert_eq!(result.reason(), Some("graph_unavailable"));
    assert!(!result.body.to_string().contains("annotation"));
    for response in [
        e.knot(principal, &knot(A_DRAFT, "ex:later a ex:Note .")),
        e.episode(principal, &episode(A_DRAFT, "later", &["urn:example:Note"])),
    ] {
        assert_eq!(
            response.reason(),
            Some("policy_denied"),
            "{:?}",
            response.body
        );
    }
    assert_eq!(head(&old), before);
    assert_eq!(head(&path), replacement);
}

#[test]
fn minimum_requires_the_pinned_upstream_history() {
    let mut f = fixture();
    let e = endpoint(&f.manifest);
    annotate(&e);
    let search = json!({"query":"relay sentinel","graph":RELAY_GRAPH,"mode":"keyword"});
    let read = || {
        [
            e.query(Some("lead-a"), &join(), &["41"]),
            e.search(Some("lead-a"), &search, &["41"]),
        ]
    };
    for r in read() {
        assert_eq!(r.status, 200, "{:?}", r.body);
        assert_eq!(r.header("x-quipu-replica-source-tx"), Some("41"));
    }
    let conn = rusqlite::Connection::open(f.root.join("relay.db")).unwrap();
    for sql in [
        "UPDATE replica_coverage SET log_epoch='e2'",
        "DELETE FROM replica_coverage",
    ] {
        assert_eq!(conn.execute(sql, []).unwrap(), 1);
        for r in read() {
            assert_eq!(
                (r.status, r.reason()),
                (409, Some("min_source_tx_not_covered"))
            );
            assert_eq!(r.body["source_tx"], "unknown");
        }
    }
    f.manifest["sets"][0]
        .as_object_mut()
        .unwrap()
        .remove("upstream_log_epoch");
    assert!(refusal(&f.manifest).contains("upstream log epoch"));
}
