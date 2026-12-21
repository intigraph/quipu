use super::*;
use std::{fmt::Write, sync::Mutex};

const JOIN: &str =
    "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } GRAPH <urn:items> { ?s ?p ?o } }";

async fn observed(f: &Fx, query: &str) -> (StatusCode, JsonValue) {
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
    let response = answer_observed(serving, headers, input, graphs, observation)
        .await
        .unwrap_or_else(IntoResponse::into_response);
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
    (response.status(), end)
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
        let (status, end) = observed(&fixture(revoke, 32 << 20), JOIN).await;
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
            "results",
            "serialize",
            "recheck",
            "release",
            "response",
        ] {
            assert!(end["composed_phases_ns"][key].is_number(), "{key} {end}");
        }
    }
    let (status, end) = observed(&fx(false), JOIN).await;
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
        let (status, end) = observed(&f, query).await;
        eprintln!(
            "status={status} total_ns={} peak_bytes={} phases_ns={}",
            end["composed_total_ns"], end["peak_alloc_bytes"], end["composed_phases_ns"]
        );
        assert!(end["composed_total_ns"].is_number());
        assert!(end["peak_alloc_bytes"].as_u64().unwrap() <= query_bytes);
        assert!(matches!(
            status,
            StatusCode::OK | StatusCode::REQUEST_TIMEOUT
        ));
    }
}
