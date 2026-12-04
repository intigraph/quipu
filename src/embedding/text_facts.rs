//! Read the text-bearing slice without visiting a subject's reference fanout.
use crate::{Fact, Result, Store};
use rusqlite::{OptionalExtension, params};

pub(super) fn load(store: &Store, entity: i64, graph: Option<i64>) -> Result<Vec<Fact>> {
    let rdf_type = store.lookup(crate::namespace::RDF_TYPE)?;
    let locations = ["runs_on", "hosted_on"]
        .map(|name| store.lookup(&format!("{}{name}", store.base_ns())))
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    let mut facts = Vec::new();
    let mut attribute = i64::MIN;
    // DISTINCT a would still visit every provenance row. Seek past each
    // predicate in the (e,a,v,tx) primary key instead. This is independent of
    // the number of reference values, and needs no new index or migration.
    let mut next = store
        .conn
        .prepare_cached("SELECT a FROM facts WHERE e=?1 AND a>?2 ORDER BY a LIMIT 1")?;
    while let Some(a) = next
        .query_row(params![entity, attribute], |r| r.get(0))
        .optional()?
    {
        attribute = a;
        let scope = if graph.is_some() { "g=?3" } else { "g!=0" };
        // Value's stable tagged-blob encoding: strings/numbers/bools are
        // [01,05), language/typed literals [06,08). Types and location predicates also need refs.
        // Bytes, triples and ordinary reference edges never contribute text.
        // Split the disjoint ranges into separate indexed seeks. An OR over
        // v can otherwise degrade to scanning every value of this predicate.
        let ranges: &[(&[u8], &[u8])] = if Some(a) == rdf_type {
            &[(&[0], &[1])]
        } else if locations.contains(&Some(a)) {
            &[(&[0], &[5]), (&[6], &[8])]
        } else {
            &[(&[1], &[5]), (&[6], &[8])]
        };
        let sql = format!(
            "SELECT e,a,v,tx,valid_from,valid_to,op FROM facts \
            WHERE e=?1 AND a=?2 AND v>=?4 AND v<?5 AND {scope} \
            AND op=1 AND valid_to IS NULL ORDER BY v,tx"
        );
        let mut stmt = store.conn.prepare_cached(&sql)?;
        for (low, high) in ranges {
            facts.extend(Store::collect_visible_facts(
                &mut stmt,
                params![entity, a, graph.unwrap_or(0), low, high],
            )?);
        }
    }
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn text_matches_full_history_and_reference_growth_does_not_grow_work() {
        let mut store = Store::open_in_memory_test_ns().unwrap();
        let g = store.graph_create("https://example.org/g").unwrap();
        crate::tool_knot(
            &mut store,
            &serde_json::json!({"graph":"https://example.org/g",
            "turtle":r#"<https://example.org/e> a <https://example.org/Thing> ;
              <http://www.w3.org/2000/01/rdf-schema#label> "Example" ;
              <http://www.w3.org/2000/01/rdf-schema#comment> "Description" ;
              <https://example.org/p> "word", "mot"@fr, 42, true ."#}),
        )
        .unwrap();
        let e = store.lookup("https://example.org/e").unwrap().unwrap();
        let p = store
            .intern("http://www.w3.org/ns/prov#wasGeneratedBy")
            .unwrap();
        let tx = store.latest_tx_id().unwrap();
        let mut steps = Vec::new();
        for size in [100, 10_000] {
            store.conn.execute_batch("BEGIN").unwrap();
            for i in (if size == 100 { 0 } else { 100 })..size {
                let id = store
                    .intern(&format!("https://example.org/activity-{i}"))
                    .unwrap();
                store.conn.execute("INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,'2026-12-01',1)",
                    params![e,p,Value::Ref(id).to_bytes(),g,tx]).unwrap();
            }
            store.conn.execute_batch("COMMIT").unwrap();
            let count = Arc::new(AtomicUsize::new(0));
            let observed = count.clone();
            store
                .conn
                .progress_handler(
                    1,
                    Some(move || {
                        observed.fetch_add(1, Ordering::Relaxed);
                        false
                    }),
                )
                .unwrap();
            let selected = load(&store, e, Some(g)).unwrap();
            store
                .conn
                .progress_handler(0, None::<fn() -> bool>)
                .unwrap();
            steps.push(count.load(Ordering::Relaxed));
            let full = store.entity_facts_in_graph(e, g).unwrap();
            assert_eq!(
                super::super::text_from_facts(&store, &selected, Some(g)).unwrap(),
                super::super::text_from_facts(&store, &full, Some(g)).unwrap()
            );
            assert_eq!(selected.len(), 7);
        }
        assert!(steps[1] < steps[0] * 2, "SQL steps: {steps:?}");
    }
}
