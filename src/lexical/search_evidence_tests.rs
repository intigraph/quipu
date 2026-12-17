//! Parity: winner-only evidence equals main's eager inline evidence.
use super::{Winner, in_snapshot, render};
use crate::lexical::{LexicalMatch, match_expression};
use crate::vector::VectorMatch;
use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

const AT: &str = "2026-01-01T00:00:00Z";
const LATER: &str = "2026-02-01T00:00:00Z";
const ENTITY_MATCHES: &str = super::super::ENTITY_MATCHES;

// Main's stream rewrite and tie order, verbatim, for the eager oracle below.
fn main_stream_sql(sql: &str) -> String {
    sql.replace(
        "ORDER BY bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.e, f.rowid",
        "ORDER BY lexical_fts.rank",
    )
    .replace(
        "WHERE lexical_fts MATCH ?1 AND",
        "WHERE lexical_fts MATCH ?1 AND rank MATCH 'bm25(16.0,1.0,1.0,8.0,8.0,1.0)' AND",
    )
    .replace(
        "\n            FROM lexical_fts JOIN facts",
        ", f.rowid\n            FROM lexical_fts JOIN facts",
    )
}

fn main_sort(hits: &mut [(i64, LexicalMatch)]) {
    hits.sort_by(|a, b| {
        b.1.matched
            .score
            .total_cmp(&a.1.matched.score)
            .then_with(|| a.1.matched.entity_id.cmp(&b.1.matched.entity_id))
            .then_with(|| a.0.cmp(&b.0))
    });
}

/// Main's `keyword_search_inner` (eager evidence on every streamed row),
/// copied verbatim apart from `self` -> `s` and dropping the rank bound.
#[allow(clippy::too_many_lines)]
fn main_reference(
    s: &Store,
    query: (&str, Option<&[String]>),
    limit: usize,
    valid_at: Option<&str>,
    allowed: Option<&HashSet<String>>,
    graphs: &[i64],
) -> Result<Vec<LexicalMatch>> {
    if !s.search_config().keyword {
        return Err(Error::InvalidValue(
            "keyword search is disabled ([quipu.search] keyword = false)".into(),
        ));
    }
    // Cheap state check: never count the index on a search request.
    let state: Option<bool> = if s.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='lexical_progress')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        s.conn
            .query_row(
                "SELECT complete FROM lexical_progress WHERE id=1",
                [],
                |r| r.get(0),
            )
            .optional()?
    } else {
        None
    };
    if state != Some(true) {
        return Err(Error::InvalidValue(
            "keyword index is not ready; run bounded lexical backfill batches".into(),
        ));
    }
    if graphs.iter().any(|g| *g != 0) && !s.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('lexical_progress') WHERE name='scope_version')", [], |r| r.get::<_, bool>(0))? {
            return Err(Error::InvalidValue("named-graph keyword index needs an explicit bounded backfill upgrade".into()));
        }
    let expr = match_expression(query.0)?;
    let mut predicates = Vec::new();
    let expr = if let Some(fields) = query.1 {
        let mut columns = vec!["attributes"];
        for field in fields {
            match field.as_str() {
                "title" => {
                    columns.push("label");
                    predicates.extend([
                        "http://www.w3.org/2000/01/rdf-schema#label",
                        "http://www.w3.org/2004/02/skos/core#prefLabel",
                        "http://schema.org/name",
                        "https://schema.org/name",
                        "http://purl.org/dc/terms/title",
                        "http://purl.org/dc/elements/1.1/title",
                    ]);
                }
                "description" => {
                    columns.push("description");
                    predicates.extend([
                        "http://www.w3.org/2000/01/rdf-schema#comment",
                        "http://www.w3.org/2004/02/skos/core#definition",
                        "http://schema.org/description",
                        "https://schema.org/description",
                        "http://purl.org/dc/terms/description",
                        "http://purl.org/dc/elements/1.1/description",
                    ]);
                }
                _ => return Err(Error::InvalidValue("unknown keyword field".into())),
            }
        }
        format!("{{{}}} : ({expr})", columns.join(" "))
    } else {
        expr
    };
    let max = s.search_config().keyword_rank_max_documents;
    let (expr, _bound) = crate::lexical::rank_bound::select(&s.conn, expr, max)?;
    let Some(expr) = expr else {
        return Ok(Vec::new());
    };
    let sql = "SELECT f.e, CASE WHEN lexical_fts.rowid<0 THEN description ELSE coalesce(nullif(label,''),nullif(alt_label,''),nullif(description,''),nullif(attributes,''),nullif(type_names,''),iri_tokens) END, -bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.valid_from, f.valid_to, language, datatype, type_iri, f.g, CASE WHEN highlight(lexical_fts,0,char(30),char(31)) != label THEN 'label,' ELSE '' END || CASE WHEN highlight(lexical_fts,1,char(30),char(31)) != alt_label THEN 'alt_label,' ELSE '' END || CASE WHEN highlight(lexical_fts,2,char(30),char(31)) != description THEN 'description,' ELSE '' END || CASE WHEN highlight(lexical_fts,3,char(30),char(31)) != attributes THEN 'attributes,' ELSE '' END || CASE WHEN highlight(lexical_fts,4,char(30),char(31)) != type_names THEN 'type_names,' ELSE '' END || CASE WHEN highlight(lexical_fts,5,char(30),char(31)) != iri_tokens THEN 'iri_tokens,' ELSE '' END, snippet(lexical_fts,-1,char(30),char(31),'…',32)
            FROM lexical_fts JOIN facts f ON f.rowid=abs(lexical_fts.rowid)
            WHERE lexical_fts MATCH ?1 AND (?2 IS NULL OR lexical_fts.rowid>0) AND f.g IN (SELECT value FROM json_each(?3)) AND f.op=1
            AND ((?2 IS NULL AND f.valid_to IS NULL) OR (?2 IS NOT NULL AND f.valid_from<=?2 AND (f.valid_to IS NULL OR f.valid_to>?2)))
            ORDER BY bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.e, f.rowid";
    // Prefer the canonical entity document when it covers the query.
    // Assertion rows remain the fallback for full bodies beyond the suffix
    // bound, and for historical and language/datatype-specific evidence.
    let sql = if query.1.is_some() {
        sql.replace(
                "WHERE lexical_fts MATCH ?1 AND",
                "WHERE lexical_fts MATCH ?1 AND lexical_fts.rowid>0 AND f.a IN (SELECT id FROM terms WHERE iri IN (SELECT value FROM json_each(?4))) AND",
            )
    } else if valid_at.is_none() && s.entity_lexical_ready()? {
        // Negative FTS rowids already identify the representative fact.
        // Drive from MATCH and probe that fact's rowid; joining the mapping
        // by -fact_id otherwise restarts FTS once per mapped document.
        format!("WITH entity_matches AS MATERIALIZED ({ENTITY_MATCHES}) {}",
                sql.replace("WHERE lexical_fts MATCH ?1 AND", "WHERE lexical_fts MATCH ?1 AND (lexical_fts.rowid<0 OR language IS NOT NULL OR datatype IS NOT NULL OR NOT EXISTS(SELECT 1 FROM entity_matches em WHERE em.entity_id=f.e AND em.graph_id=f.g)) AND"))
    } else {
        sql.to_owned()
    };
    // Let FTS5 supply score order so snippets and stored text are evaluated
    // only as the consumer advances, rather than for every matching row in
    // SQLite's general-purpose sorter. Resolve cutoff ties below.
    let sql = main_stream_sql(&sql);
    let mut out: Vec<(i64, LexicalMatch)> = Vec::new();
    let mut stmt = s.conn.prepare(&sql)?;
    let graph_json =
        serde_json::to_string(graphs).map_err(|e| Error::InvalidValue(e.to_string()))?;
    let predicate_json =
        serde_json::to_string(&predicates).map_err(|e| Error::InvalidValue(e.to_string()))?;
    let mut rows = if query.1.is_some() {
        stmt.query(params![expr, valid_at, graph_json, predicate_json])?
    } else {
        stmt.query(params![expr, valid_at, graph_json])?
    };
    while let Some(r) = rows.next()? {
        let entity_id: i64 = r.get(0)?;
        let score: f64 = r.get(2)?;
        if out.len() >= limit.max(1) && score < out.last().unwrap().1.matched.score {
            break;
        }
        if let Some(scope) = allowed
            && !scope.contains(&s.resolve(entity_id)?)
        {
            continue;
        }
        let fact_id: i64 = r.get(11)?;
        if let Some(position) = out
            .iter()
            .position(|(_, hit)| hit.matched.entity_id == entity_id)
        {
            let previous = &out[position];
            if score < previous.1.matched.score || fact_id >= previous.0 {
                continue;
            }
            out.remove(position);
        }
        if out.len() >= limit.max(1)
            && score == out.last().unwrap().1.matched.score
            && entity_id > out.last().unwrap().1.matched.entity_id
        {
            continue;
        }
        out.push((
            fact_id,
            LexicalMatch {
                snippet: r.get(10)?,
                matched_fields: r
                    .get::<_, String>(9)?
                    .split(',')
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
                    .collect(),
                matched: VectorMatch {
                    entity_id,
                    text: r.get(1)?,
                    score,
                    valid_from: r.get(3)?,
                    valid_to: r.get(4)?,
                },
                language: r.get(5)?,
                datatype: r.get(6)?,
                type_iri: r.get(7)?,
                graph_id: r.get(8)?,
            },
        ));
        main_sort(&mut out);
        out.truncate(limit.max(1));
    }
    Ok(out.into_iter().map(|(_, hit)| hit).collect())
}

fn fixture() -> (Store, i64) {
    let mut s = Store::open_in_memory_test_ns().unwrap();
    s.set_base_ns("https://example.org/");
    s.search_config_mut().keyword = true;
    s.embedding_config_mut().auto_embed = false;
    s.initialize_lexical_index().unwrap();
    s.backfill_lexical_batch(1).unwrap();
    let mut ttl = String::from(
        "@prefix ex: <https://example.org/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    for i in 0..60 {
        // Varied term frequency and length give distinct scores; i % 4 and
        // i % 5 repeat, so equal-score runs remain for tie resolution.
        ttl.push_str(&format!(
            "ex:doc{i} rdfs:label \"{} {}\" ; rdfs:label \"aiguille needle\"@fr ; rdfs:comment \"{}{}\" ; ex:code \"needle{}\"^^ex:kind .\n",
            "needle ".repeat(1 + i % 3),
            "filler ".repeat(i % 4),
            "needle haystack context ".repeat(1 + i % 5),
            "padding words ".repeat(i % 7),
            i % 2,
        ));
    }
    crate::rdf::ingest_rdf(
        &mut s,
        ttl.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
    )
    .unwrap();
    let graph = s.graph_create("urn:memory:evidence").unwrap();
    let named = "@prefix ex: <https://example.org/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\nex:doc3 rdfs:label \"needle named\" .\nex:other rdfs:label \"needle\" .\n";
    crate::rdf::ingest_rdf_chunked(
        &mut s,
        named.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        LATER,
        None,
        None,
        graph,
        1000,
    )
    .unwrap();
    while !s.backfill_lexical_batch(64).unwrap().complete {}
    (s, graph)
}

#[test]
fn winner_evidence_matches_main_eager_evidence() {
    let (s, graph) = fixture();
    let allowed: HashSet<String> = (0..60)
        .step_by(3)
        .map(|i| format!("https://example.org/doc{i}"))
        .collect();
    let title = ["title".to_owned()];
    let description = ["description".to_owned()];
    let (mut compared, mut nonempty) = (0, 0);
    let mut scores = HashSet::new();
    let mut tied = 0;
    for query in [
        "needle",
        "haystack",
        "aiguille",
        "needle context",
        "named",
        "filler",
    ] {
        for fields in [None, Some(&title[..]), Some(&description[..])] {
            for limit in [1, 3, 10, 50] {
                for at in [None, Some(AT), Some(LATER)] {
                    for scope in [None, Some(&allowed)] {
                        for graphs in [&[0][..], &[graph][..], &[0, graph][..]] {
                            let main =
                                main_reference(&s, (query, fields), limit, at, scope, graphs);
                            let ours =
                                s.keyword_search_inner((query, fields), limit, at, scope, graphs);
                            if let (Ok(a), Ok((b, _))) = (&main, &ours) {
                                let bits = |h: &[LexicalMatch]| -> Vec<u64> {
                                    h.iter().map(|h| h.matched.score.to_bits()).collect()
                                };
                                assert_eq!(bits(a), bits(b), "exact f64 scores");
                            }
                            let (main, ours) =
                                (format!("{main:?}"), format!("{:?}", ours.map(|o| o.0)));
                            assert_eq!(
                                main, ours,
                                "{query} {fields:?} {limit} {at:?} {scope:?} {graphs:?}"
                            );
                            compared += 1;
                            if let Ok(hits) =
                                s.keyword_search_inner((query, fields), limit, at, scope, graphs)
                            {
                                nonempty += usize::from(!hits.0.is_empty());
                                let mut seen = HashSet::new();
                                for hit in &hits.0 {
                                    scores.insert(hit.matched.score.to_bits());
                                    tied += usize::from(!seen.insert(hit.matched.score.to_bits()));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // Positive controls: diverse scores, real ties, and evidence to compare.
    assert_eq!(compared, 6 * 3 * 4 * 3 * 2 * 3);
    assert!(nonempty > 500, "only {nonempty} non-empty comparisons");
    assert!(scores.len() > 20, "only {} distinct scores", scores.len());
    assert!(tied > 100, "only {tied} tied winners");
    assert!(
        s.conn.is_autocommit(),
        "snapshot savepoint must be released"
    );
}

#[test]
fn ranking_projection_renders_no_evidence() {
    for evidence in ["highlight(", "snippet(", "description", "label", "language"] {
        assert!(!super::RANK_COLUMNS.contains(evidence), "{evidence}");
    }
}

#[test]
fn reader_transaction_is_reused_and_autocommit_snapshot_always_released() {
    let (s, _) = fixture();
    let fail: Result<()> = in_snapshot(&s.conn, || {
        assert!(!s.conn.is_autocommit(), "autocommit read must be pinned");
        Err(Error::InvalidValue("boom".into()))
    });
    assert!(fail.is_err());
    assert!(
        s.conn.is_autocommit(),
        "failed read must not leak a transaction"
    );
    s.conn.execute_batch("BEGIN").unwrap();
    let hits = s
        .keyword_search_inner(("needle", None), 5, None, None, &[0])
        .unwrap();
    assert_eq!(hits.0.len(), 5);
    assert!(
        !s.conn.is_autocommit(),
        "a reader's own transaction stays open"
    );
    s.conn.execute_batch("COMMIT").unwrap();
}

#[test]
fn vanished_or_changed_winner_is_an_error_not_a_fallback() {
    let (s, _) = fixture();
    let expr = match_expression("needle").unwrap();
    let (rowid, entity, fact): (i64, i64, i64) = s
        .conn
        .query_row(
            "SELECT lexical_fts.rowid, f.e, f.rowid FROM lexical_fts JOIN facts f ON f.rowid=abs(lexical_fts.rowid) WHERE lexical_fts MATCH ?1 LIMIT 1",
            [&expr],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let winner = Winner {
        entity_id: entity,
        score: 1.0,
        fact_id: fact,
        fts_rowid: rowid,
    };
    let hit = render(&s.conn, &expr, &[winner]).unwrap();
    assert_eq!(hit[0].matched.entity_id, entity);
    assert!(
        hit[0].snippet.contains('\u{1e}'),
        "snippet must mark the match"
    );
    let missing = Winner {
        fts_rowid: i64::MAX,
        ..winner
    };
    assert!(render(&s.conn, &expr, &[missing]).is_err());
    let moved = Winner {
        fact_id: fact + 1,
        ..winner
    };
    assert!(render(&s.conn, &expr, &[moved]).is_err());
}

#[test]
fn huge_limit_matches_main_without_preallocating() {
    let (s, graph) = fixture();
    for limit in [usize::MAX, usize::MAX - 1, usize::MAX / 2] {
        for graphs in [&[0][..], &[0, graph][..]] {
            let main = main_reference(&s, ("needle", None), limit, None, None, graphs);
            let ours = s.keyword_search_inner(("needle", None), limit, None, None, graphs);
            assert_eq!(
                format!("{main:?}"),
                format!("{:?}", ours.map(|o| o.0)),
                "{limit}"
            );
        }
    }
}

#[test]
fn timed_out_search_releases_its_snapshot() {
    let (s, _) = fixture();
    let _deadline = crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(0)));
    std::thread::sleep(std::time::Duration::from_millis(2));
    let out = s.keyword_search_request(("needle haystack context", None), 50, None, None, &[0]);
    assert!(
        matches!(out, Err(Error::QueryTimeout { .. })),
        "positive control: the expired deadline must interrupt, got {out:?}"
    );
    assert!(
        s.conn.is_autocommit(),
        "timeout must not leak the read snapshot"
    );
}
