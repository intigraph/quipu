//! A search with `fields` shares one ranking scan and answers exactly as
//! graphs that each rank alone.
use super::*;
use crate::lexical::shared::gate::{self, Point};
use crate::lexical::shared::{Batches, counts};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::sync::atomic::{AtomicUsize, Ordering};

const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const COMMENT: &str = "http://www.w3.org/2000/01/rdf-schema#comment";
const GRAPHS: usize = 6;

fn graph(i: usize) -> String {
    format!("urn:graph:{i}")
}

/// ROOT and named graphs whose titles, descriptions and other attributes
/// match in different places, with score ties and graphs without a match.
fn store(graphs: usize) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("fields.db").to_str().unwrap()).unwrap();
    store.initialize_lexical_index().unwrap();
    store.search_config_mut().shard_timeout_ms = 30_000;
    let mut subjects = Vec::new();
    for g in 0..graphs {
        let id = if g == 0 {
            0
        } else {
            store.graph_create(&graph(g)).unwrap()
        };
        let word = if g % 4 == 3 { "unrelated" } else { "needle" };
        let mut data = String::new();
        // Descending subjects make fact order disagree with entity order.
        for n in (0..4).rev() {
            let own = format!("urn:entity:{g}:{n}");
            data += &format!(
                "<{own}> <{LABEL}> \"{word} title\"@en, \"{word} titre\"@fr .
                 <{own}> <{COMMENT}> \"a long {word} account number {n} {word}\" .
                 <{own}> <urn:note> \"{word}\" .
                 <urn:shared:{n}> <{LABEL}> \"{word}\" ; <{COMMENT}> \"plain text {g}\" .
                 <urn:plain:{g}:{n}> <{LABEL}> \"plain\" ; <{COMMENT}> \"{word}\" .\n"
            );
            subjects.extend([own, format!("urn:shared:{n}"), format!("urn:plain:{g}:{n}")]);
        }
        crate::rdf::ingest_rdf_to_graph(
            &mut store,
            data.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            AT,
            None,
            None,
            id,
        )
        .unwrap();
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    // Canonical entity documents must stay out of a field selection.
    for iri in subjects {
        let id = store.lookup(&iri).unwrap().unwrap();
        store.refresh_entity_lexical(id, false).unwrap();
    }
    (dir, store)
}

/// The answer without its timings, and `[independent, shared]` scans. With
/// `alone`, a commit inside every version check keeps each graph from sharing.
fn answer(
    store: &Store,
    extra: &Value,
    alone: bool,
) -> (std::result::Result<Value, String>, [usize; 2]) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = store.conn.path().unwrap().to_owned();
    let mut input = json!({"mode":"keyword","query":"needle","all_graphs":true,
        "verbose":true,"explain":true});
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    let writer = Store::open(&path).unwrap();
    let gate = gate::install(&path, move |point| {
        if alone && matches!(point, Point::BeforePin(_)) {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            writer.intern(&format!("urn:commit:{n}")).unwrap();
        }
    });
    counts::reset(&path);
    let response = crate::tool_search(store, &input).map_err(|error| error.to_string());
    let scans = counts::finish(&path);
    let [eligible, attached] = gate.counts();
    assert!(eligible > 1);
    assert_eq!(attached, if alone { 0 } else { eligible });
    let response = response.map(|mut response| {
        assert_eq!(response["search_scope"]["partial"], false, "{response}");
        for shard in response["search_scope"]["shards"].as_array_mut().unwrap() {
            shard.as_object_mut().unwrap().remove("timings");
        }
        let results = response["results"].take();
        let flags = [
            "complete",
            "truncated",
            "count",
            "keyword_bound",
            "require_complete",
        ]
        .map(|key| response[key].clone());
        json!({"results":results, "flags":flags})
    });
    (response, scans)
}

#[test]
fn field_searches_share_one_scan_and_keep_every_answer() {
    let (_dir, mut store) = store(GRAPHS);
    let selections = [
        json!(["title"]),
        json!(["label"]),
        json!(["description"]),
        json!(["title", "description"]),
        json!(["description", "label"]),
        json!(["title", "label"]),
    ];
    let (mut complete, mut refused, mut titles_only) = (0, 0, 0);
    // No exclusion, then two excluded graphs, then a ranking ceiling.
    for (excluded, ceiling) in [(0, 20_000), (2, 20_000), (0, 110), (0, 1)] {
        store.search_config_mut().exclude_graphs = (1..=excluded).map(graph).collect();
        store.search_config_mut().keyword_rank_max_documents = ceiling;
        for fields in &selections {
            for (limit, strict) in [(1, false), (3, false), (3, true), (50, true)] {
                let extra = json!({"fields":fields,"limit":limit,"require_complete":strict});
                let case = format!("{extra} excluded={excluded} ceiling={ceiling}");
                let (want, before) = answer(&store, &extra, true);
                let (got, after) = answer(&store, &extra, false);
                assert_eq!(got, want, "{case}");
                if before == [0, 0] {
                    // Too many documents even for the title tier: no scan.
                    assert_eq!((after, ceiling), ([0, 0], 1), "{case}: {want:?}");
                } else {
                    assert_eq!(before, [GRAPHS - excluded, 0], "{case}");
                    assert_eq!(after, [0, 1], "{case}");
                }
                match got {
                    Ok(response) => {
                        complete += usize::from(response["flags"][0] == true);
                        let rows = response["results"].as_array().unwrap().len();
                        let tier = &response["flags"][3]["ranked_fields"];
                        titles_only += usize::from(tier == "title" && rows > 0);
                        assert!(rows > 0 || !tier.is_null(), "{case}");
                    }
                    Err(_) => refused += 1,
                }
            }
        }
    }
    assert!(complete > 0 && refused > 0 && titles_only > 0);
}

#[test]
fn field_scans_do_not_grow_with_the_number_of_graphs() {
    for graphs in [2, 5, 17] {
        let (_dir, store) = store(graphs);
        let extra = json!({"fields":["title","description"]});
        assert_eq!(answer(&store, &extra, true).1, [graphs, 0]);
        assert_eq!(answer(&store, &extra, false).1, [0, 1], "{graphs} graphs");
    }
}

/// Read one graph's titles from a reader attached to `batches`.
fn read(reader: &Store, fields: Option<&[&str]>, id: i64) -> Result<String> {
    let fields = fields.map(|f| f.iter().map(|f| (*f).to_string()).collect::<Vec<_>>());
    reader
        .keyword_search_request(("needle", fields.as_deref()), 5, None, None, &[id])
        .map(|(hits, _)| {
            assert!(!hits.is_empty());
            format!("{hits:?}")
        })
}

#[test]
fn different_selections_never_share_a_ranking() {
    let (_dir, store) = store(2);
    let path = store.conn.path().unwrap();
    let id = store.lookup(&graph(1)).unwrap().unwrap();
    let selections: [Option<&[&str]>; 4] = [
        Some(&["title"]),
        Some(&["description"]),
        Some(&["title", "description"]),
        None,
    ];
    for first in selections {
        let batches = Batches::start(path, &[0, id]).unwrap();
        let reader = Store::open_read_only(path).unwrap();
        let version = batches.version().unwrap();
        let _snapshot = reader.conn.unchecked_transaction().unwrap();
        reader.latest_tx_id().unwrap();
        let _attached = batches.attach(&reader, version).unwrap();
        counts::reset(path);
        read(&reader, first, 0).unwrap();
        assert_eq!(counts::finish(path), [0, 1]);
        for other in selections {
            let want = read(&store, other, id).unwrap();
            counts::reset(path);
            if other == first {
                continue;
            }
            assert_eq!(read(&reader, other, id).unwrap(), want);
            assert_eq!(counts::finish(path), [1, 0], "{first:?} then {other:?}");
        }
        counts::reset(path);
        assert_eq!(
            read(&reader, first, id).unwrap(),
            read(&store, first, id).unwrap()
        );
        // The second graph reuses the scan; only the control ran its own.
        assert_eq!(counts::finish(path), [1, 0]);
    }
}

#[test]
fn a_failed_or_late_shared_field_scan_falls_back_or_ends_with_the_deadline() {
    let (_dir, store) = store(2);
    let path = store.conn.path().unwrap();
    let id = store.lookup(&graph(1)).unwrap().unwrap();
    let want = read(&store, Some(&["title"]), id).unwrap();
    for late in [false, true] {
        let batches = Batches::start(path, &[0, id]).unwrap();
        let reader = Store::open_read_only(path).unwrap();
        let version = batches.version().unwrap();
        let _snapshot = reader.conn.unchecked_transaction().unwrap();
        reader.latest_tx_id().unwrap();
        let _attached = batches.attach(&reader, version).unwrap();
        // Only the shared scan calls this function, so only it is refused.
        reader
            .conn
            .authorizer(Some(move |ctx: AuthContext<'_>| match ctx.action {
                AuthAction::Function {
                    function_name: "rank_active",
                } => {
                    if late {
                        while crate::time::check_request_deadline().is_ok() {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    Authorization::Deny
                }
                _ => Authorization::Allow,
            }))
            .unwrap();
        let ms = if late { 500 } else { 30_000 };
        let _deadline =
            crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(ms)));
        counts::reset(path);
        let got = read(&reader, Some(&["title"]), id);
        let scans = counts::finish(path);
        if late {
            assert!(matches!(got, Err(Error::QueryTimeout { .. })), "{got:?}");
            assert_eq!(scans, [0, 0], "no scan starts after the deadline");
        } else {
            assert_eq!(got.unwrap(), want);
            assert_eq!(scans, [1, 0]);
        }
    }
}
