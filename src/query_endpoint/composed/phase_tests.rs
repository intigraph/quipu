use super::*;
use std::{fmt::Write, sync::Mutex};

const JOIN: &str =
    "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } GRAPH <urn:items> { ?s ?p ?o } }";

async fn observed(f: &Fx, query: &str) -> (StatusCode, JsonValue, Vec<u8>) {
    let input = json!({"query":query});
    let serving = f.state.central_reads.get().unwrap().clone();
    let graphs = plan(&serving, &input).unwrap().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer test-reader".parse().unwrap());
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink = records.clone();
    let observation = crate::query_usage::Observation::with_sink(
        &input,
        None,
        false,
        false,
        Box::new(move |r| sink.lock().unwrap().push(r)),
    );
    let response = answer_observed(serving, headers, input, graphs, observation, None)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap()
        .to_vec();
    let mut records = records.lock().unwrap();
    assert_eq!(records.len(), 2);
    let end = records.pop().unwrap();
    assert_eq!(end["event"], "query_observation_end");
    if end["composed_total_ns"].is_number() {
        let phases = end["composed_phases_ns"].as_object().unwrap();
        assert_eq!(
            phases.values().map(|v| v.as_u64().unwrap()).sum::<u64>(),
            end["composed_total_ns"].as_u64().unwrap()
        );
        assert!(end["peak_alloc_bytes"].as_u64().unwrap() > 0);
    }
    (status, end, body)
}

fn fixture(revoke: bool, query_bytes: u64) -> Fx {
    fx_with_profile(
        revoke,
        false,
        None,
        1 << 20,
        Duration::from_secs(10),
        false,
        Some(query_bytes),
    )
}

#[tokio::test]
async fn exclusive_phases_cover_success_and_refusal() {
    for revoke in [false, true] {
        let (status, end, _) = observed(&fixture(revoke, 32 << 20), JOIN).await;
        assert_eq!(
            status,
            if revoke {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::OK
            }
        );
        for key in [
            "pre_worker",
            "capture",
            "authorize",
            "open_view",
            "prepare_query",
            "sparql",
            "sparql_right_scan",
            "sparql_subjects",
            "sparql_left_scan",
            "sparql_join",
            "results",
            "serialize",
            "recheck",
            "release",
            "response",
        ] {
            assert!(end["composed_phases_ns"][key].is_number(), "{key} {end}");
        }
    }
    let (status, end, _) = observed(&fx(false), JOIN).await;
    assert_eq!(status, StatusCode::OK);
    assert!(end.get("composed_phases_ns").is_none());
}

/// Bounded synthetic load, one owner, disjoint members, no listening socket.
#[tokio::test]
#[ignore = "requires explicit capacity for five million on-disk facts"]
async fn routed_scale_profile() {
    assert_eq!(std::env::var("QUIPU_RUN_ROUTED_SCALE").as_deref(), Ok("1"));
    let query_bytes = 5 << 30;
    let f = fixture(false, query_bytes);
    let owner = f.router.owner(GRAPH).unwrap();
    for (member, count) in [(GRAPH, 4_900_000), (ITEMS, 100_000)] {
        let members = BTreeSet::from([member.to_string()]);
        for start in (0..count).step_by(10_000) {
            if start % 500_000 == 0 {
                eprintln!("loading {member}: {start}/{count}");
            }
            let mut data = String::new();
            for i in start..start + 10_000 {
                writeln!(data, "<{member}:{}> <urn:p> <urn:o:{}> .", i / 10, i % 10).unwrap();
            }
            owner
                .update(&members, |store| {
                    let id = store.committed_graph_id(member)?.unwrap();
                    let (_, inserted) = quipu::rdf::ingest_rdf_to_graph(
                        store,
                        data.as_bytes(),
                        oxrdfio::RdfFormat::NTriples,
                        None,
                        "2026-01-01T00:00:00Z",
                        None,
                        None,
                        id,
                    )?;
                    assert_eq!(inserted, 10_000);
                    Ok(())
                })
                .unwrap();
        }
    }
    for query in ["SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } }", JOIN] {
        let (status, end, body) = observed(&f, query).await;
        eprintln!(
            "status={status} total_ns={} peak_bytes={} phases_ns={}",
            end["composed_total_ns"], end["peak_alloc_bytes"], end["composed_phases_ns"]
        );
        assert!(end["composed_total_ns"].is_number());
        assert!(end["peak_alloc_bytes"].as_u64().unwrap() <= query_bytes);
        assert_eq!(status, StatusCode::OK);
        assert!(end["composed_total_ns"].as_u64().unwrap() < 10_000_000_000);
        let answer: JsonValue = serde_json::from_slice(&body).unwrap();
        let single = query != JOIN;
        assert_eq!(answer["truncated"], single);
        assert_eq!(answer["count"], if single { 10_000 } else { 0 });
    }
}

#[tokio::test]
async fn graph_subject_join_preserves_order_aliases_and_bags() {
    let f = fx(false);
    let data = "<urn:comment> <urn:text> \"Lab comment\" .
<urn:comment> <urn:extra> <urn:x> .
<urn:s> <urn:p> \"answer\" .";
    f.router
        .owner(ITEMS)
        .unwrap()
        .update(&BTreeSet::from([ITEMS.to_string()]), |store| {
            write_data(store, ITEMS, data);
            Ok(())
        })
        .unwrap();
    write_data(&mut f.legacy.writer.lock(), ITEMS, data);
    // The right subject now also has a different ID in the primary dictionary.
    write_data(
        &mut f.state.writer.lock(),
        quipu::schema::ROOT_GRAPH_IRI,
        "<urn:root> <urn:mentions> <urn:comment> .",
    );
    for (query, count) in [
        (JOIN, 2),
        (
            "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } GRAPH <urn:items> { ?s ?q ?v } }",
            13,
        ),
        (
            "SELECT ?s ?p ?q WHERE { GRAPH <urn:app> { ?s ?p ?o } GRAPH <urn:items> { ?s ?q ?v } } ORDER BY ?p ?q",
            13,
        ),
        (
            "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } GRAPH <urn:items> { ?s <urn:extra> ?v } }",
            6,
        ),
    ] {
        let input = json!({"query":query});
        let expected = request(f.legacy.clone(), input.clone(), "", Some("named_bearer")).await;
        assert_eq!(expected.0, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&expected.1).unwrap()["count"],
            count
        );
        let actual = request(f.state.clone(), input, "", Some("named_bearer")).await;
        assert_eq!(actual, expected, "{query}");
    }
}

#[tokio::test]
async fn subject_prefix_matches_grouped_at_response_boundary() {
    let f = fx(false);
    write_data(
        &mut f.state.writer.lock(),
        quipu::schema::ROOT_GRAPH_IRI,
        "<urn:hidden> <urn:p> <urn:comment> .",
    );
    let owner = f.router.owner(GRAPH).unwrap();
    let members = BTreeSet::from([GRAPH.to_string()]);
    // Seven initial triples, including six for the aliased comment.
    let mut data = format!("{FACT}\n");
    for i in 0..9992 {
        writeln!(data, "<urn:x{}> <urn:p> <urn:o{}> .", i / 3, i % 3).unwrap();
    }
    for count in 9999..=10001 {
        owner
            .update(&members, |store| {
                write_data(store, GRAPH, &data);
                Ok(())
            })
            .unwrap();
        data = format!("<urn:last> <urn:p> <urn:o{count}> .");
        let (status, _, body) =
            observed(&f, "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } }").await;
        assert_eq!(status, StatusCode::OK);
        // BOUND is true for every triple but prevents cap pushdown.
        let (status, _, grouped) = observed(
            &f,
            "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } FILTER(BOUND(?s)) }",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer: JsonValue = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            answer,
            serde_json::from_slice::<JsonValue>(&grouped).unwrap()
        );
        assert_eq!(answer["count"], count.min(10000));
        assert_eq!(answer["truncated"], count > 10000);
        let rows = answer["rows"].as_array().unwrap();
        assert_eq!(rows.iter().filter(|r| r["s"] == "urn:comment").count(), 6);
        assert!(
            !rows
                .iter()
                .any(|r| r["s"] == "urn:hidden" || r["s"] == "urn:item")
        );
    }
}

#[tokio::test]
async fn grouped_right_keeps_late_matches_and_order_across_response_cap() {
    let f = fx(false);
    let owner = f.router.owner(GRAPH).unwrap();
    let members = BTreeSet::from([GRAPH.to_string(), ITEMS.to_string()]);
    let query = "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } GRAPH <urn:items> { ?s ?q ?v } }";
    let oracle = query.replace("?s ?q ?v", "?s ?q ?v FILTER(BOUND(?s))");
    let mut data = String::new();
    for i in 0..9999 {
        writeln!(data, "<urn:matched:{i}> <urn:p> <urn:o> .").unwrap();
    }
    for count in 9999..=10001 {
        owner
            .update(&members, |store| {
                if count == 9999 {
                    // The last match lies beyond a response-sized right prefix.
                    write_data(store, ITEMS, "<urn:skip> <urn:p> <urn:o> .");
                }
                for graph in [GRAPH, ITEMS] {
                    write_data(store, graph, &data);
                }
                Ok(())
            })
            .unwrap();
        let (status, _, actual) = observed(&f, query).await;
        let (grouped_status, _, grouped) = observed(&f, &oracle).await;
        assert_eq!((status, grouped_status), (StatusCode::OK, StatusCode::OK));
        let answer: JsonValue = serde_json::from_slice(&actual).unwrap();
        assert_eq!(
            answer,
            serde_json::from_slice::<JsonValue>(&grouped).unwrap()
        );
        assert_eq!(answer["count"], count.min(10000));
        assert_eq!(answer["truncated"], count > 10000);
        data = format!("<urn:matched:{count}> <urn:p> <urn:o> .");
    }
}
