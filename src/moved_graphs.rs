//! Graphs that moved to their own file, as the central store's searches see them.
//!
//! After a move the central file keeps a frozen copy of each graph. A search
//! that reads the copy answers "nothing found" for everything written since.
//! The server therefore lists the moved graphs in
//! [`SearchConfig::moved_graphs`](crate::config::SearchConfig). Search leaves
//! them out, names them in `search_scope`, and refuses a request that asks for
//! one. Reads that hand out one named graph refuse it as well. An empty list is
//! normal for stores without graph sets. Deep-freeze archives are tracked
//! separately because they still answer queries and vector searches.
use rusqlite::params;
use serde_json::{Value as JsonValue, json};

use crate::{Error, Result, Store, Value};

const NAMED: &str = "this endpoint does not read a moved graph";
const QUERY: &str = "/query reads a moved graph only with central_reads on and in a plain query";
const COMPLETE: &str = "require_complete cannot be met";
const VARIABLE: &str = "GRAPH ?g would omit a moved graph; name its graphs with FROM NAMED";
const EMPTY: &str = "every graph in the search scope has moved";
const UNNAMED: &str = "this call cannot report a moved graph it did not reach";

fn names(store: &Store) -> &[String] {
    &store.search_config().moved_graphs
}

fn refusal(graph: &str, reason: &'static str) -> Error {
    Error::GraphMoved {
        graph: graph.to_owned(),
        reason: reason.into(),
    }
}

/// Refuse a request that names `graph` when that graph has moved.
pub(crate) fn refuse_named(store: &Store, graph: &str) -> Result<()> {
    check_named(names(store), graph)
}

/// One live write evaluation. A handle may predate publication or have no
/// server configuration. Never reuse this snapshot across reservations.
#[derive(Default)]
pub(crate) struct WriteGraphs {
    moved: std::cell::OnceCell<std::result::Result<Vec<String>, String>>,
}

impl WriteGraphs {
    fn load(&self, store: &Store) -> Result<&[String]> {
        self.moved
            .get_or_init(|| {
                let mut moved = store
                    .routed_graphs_fenced()
                    .map_err(|err| format!("cannot read routed graph fence: {err}"))?;
                moved.extend_from_slice(names(store));
                Ok(moved)
            })
            .as_deref()
            .map_err(|reason| Error::PolicyDenied(reason.clone()))
    }

    pub(crate) fn check_named(&self, store: &Store, graph: &str) -> Result<()> {
        check_named(self.load(store)?, graph)
    }

    pub(crate) fn check_query(&self, store: &Store, text: &str) -> Result<()> {
        check_query(store, self.load(store)?, text)
    }
}

fn check_named(moved: &[String], graph: &str) -> Result<()> {
    if moved.iter().any(|name| name == graph) {
        return Err(refusal(graph, NAMED));
    }
    Ok(())
}

/// Every graph this file may hold only as a frozen copy, sorted. Reads the
/// live fence too, as [`WriteGraphs`] does, so a handle that no server told
/// about the move still sees it.
pub(crate) fn all(store: &Store) -> Result<Vec<String>> {
    let mut moved = WriteGraphs::default().load(store)?.to_vec();
    moved.sort();
    moved.dedup();
    Ok(moved)
}

/// Refuse to retract an episode that still has facts in moved graphs. `held`
/// names each of those graphs with its number of facts.
pub(crate) fn refuse_episode(
    episode: &str,
    held: &std::collections::BTreeMap<String, usize>,
) -> Result<()> {
    let Some(first) = held.keys().next() else {
        return Ok(());
    };
    let list: Vec<String> = held
        .iter()
        .map(|(graph, count)| format!("<{graph}>: {count}"))
        .collect();
    Err(Error::GraphMoved {
        graph: first.clone(),
        reason: format!(
            "nothing was retracted, because episode {episode:?} still has facts in moved graphs \
             ({}); remove them there with /update, then repeat",
            list.join(", ")
        ),
    })
}

/// Refuse an operation whose answer has no room to name a graph it did not
/// reach.
pub(crate) fn refuse_unnamed(store: &Store) -> Result<()> {
    match all(store)?.first() {
        Some(graph) => Err(refusal(graph, UNNAMED)),
        None => Ok(()),
    }
}

/// An optional graph selector, refused when it names a moved graph.
pub(crate) fn unmoved<'a>(store: &Store, graph: Option<&'a str>) -> Result<Option<&'a str>> {
    if let Some(graph) = graph {
        refuse_named(store, graph)?;
    }
    Ok(graph)
}

/// Refuse to hand out a frozen copy as the present state of `graphs`. A read
/// pinned to an earlier transaction is still answered from this file's history.
pub(crate) fn refuse_head(store: &Store, tx: Option<i64>, graphs: &[String]) -> Result<()> {
    if tx.is_some() {
        return Ok(());
    }
    graphs
        .iter()
        .try_for_each(|graph| refuse_named(store, graph))
}

/// [`refuse_named`], also looking through a registered dataset's members.
fn refuse_named_or_dataset(store: &Store, moved: &[String], name: &str) -> Result<()> {
    check_named(moved, name)?;
    if store.is_dataset(name)? {
        for member in store.dataset_members(name)? {
            check_named(moved, &member.graph_iri)?;
        }
    }
    Ok(())
}

/// Refuse a query text that this store would answer from a frozen copy.
pub(crate) fn refuse_query(store: &Store, text: &str) -> Result<()> {
    check_query(store, names(store), text)
}

fn check_query(store: &Store, moved: &[String], text: &str) -> Result<()> {
    let Some(first) = moved.first() else {
        return Ok(());
    };
    // A text that does not parse is the evaluator's error to report.
    let Ok(query) = crate::sparql_structure::parse_query(crate::sparql::sparql_parser(), text)?
    else {
        return Ok(());
    };
    let selected = crate::sparql::dataset_plan::selection(&query);
    if selected.unbounded {
        return Err(refusal(first, VARIABLE));
    }
    selected
        .graphs
        .iter()
        .try_for_each(|name| refuse_named_or_dataset(store, moved, name))
}

/// Refuse a [`crate::tool_query`] request that would read a frozen copy.
pub(crate) fn refuse_query_request(store: &Store, request: &JsonValue) -> Result<()> {
    let moved = names(store);
    if moved.is_empty() {
        return Ok(());
    }
    if let Some(name) = request["graph"].as_str() {
        refuse_named_or_dataset(store, moved, name)?;
    }
    let kinds: Vec<String> = request["include_kinds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|kind| kind.as_str().map(Into::into))
        .collect();
    for graph in store.graphs_of_kinds(&kinds)? {
        refuse_named(store, &store.graph_display_name(graph))?;
    }
    refuse_query(store, request["query"].as_str().unwrap_or_default())
}

/// Refuse a `/query` request that would read a frozen copy as the present
/// state. A read pinned with `tx` still answers from this file's history.
fn refuse_query_head(store: &Store, request: &JsonValue) -> Result<()> {
    if names(store).is_empty() || request["tx"].is_i64() {
        return Ok(());
    }
    refuse_query_request(store, request).map_err(|error| match error {
        Error::GraphMoved { graph, .. } => refusal(&graph, QUERY),
        other => other,
    })
}

/// Say in a registry row that its graph is only a frozen copy here. Adds
/// nothing to the row of a graph that did not move.
pub(crate) fn mark_row(store: &Store, row: &mut JsonValue) {
    if names(store).iter().any(|moved| row["iri"] == **moved) {
        row["moved"] = json!(true);
    }
}

/// Refuse a composed overlay when it, or the parent it reads, has moved.
pub(crate) fn refuse_overlay(store: &Store, overlay: i64) -> Result<()> {
    if names(store).is_empty() {
        return Ok(());
    }
    refuse_named(store, &store.graph_display_name(overlay))?;
    let parent = store.overlay_parent(overlay)?;
    refuse_named(store, &store.graph_display_name(parent))
}

/// Refuse `require_complete` on an endpoint that ranges over every graph.
pub(crate) fn refuse_require_complete(store: &Store, input: &JsonValue) -> Result<()> {
    match names(store).first() {
        Some(graph) if input["require_complete"] == true => Err(refusal(graph, COMPLETE)),
        _ => Ok(()),
    }
}

/// Say that `moved` was not searched. Adds nothing when nothing moved.
pub(crate) fn note_left_out(response: &mut JsonValue, moved: &[String]) {
    if moved.is_empty() {
        return;
    }
    response["complete"] = json!(false);
    response["search_scope"]["complete"] = json!(false);
    response["search_scope"]["moved_graphs"] = json!(moved);
}

/// [`note_left_out`] for an endpoint that ranges over every graph.
pub(crate) fn note_all(store: &Store, response: &mut JsonValue) {
    note_left_out(response, names(store));
}

/// The frozen copies in this file, for one request.
pub(crate) struct Frozen {
    ids: Vec<i64>,
    list: String,
}

impl Frozen {
    /// `None` when no graph has moved.
    pub(crate) fn of(store: &Store) -> Result<Option<Self>> {
        if names(store).is_empty() {
            return Ok(None);
        }
        let mut ids = Vec::new();
        for graph in names(store) {
            ids.extend(store.lookup_all(graph)?);
        }
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        Ok(Some(Self { ids, list }))
    }

    pub(crate) fn contains(&self, graph: i64) -> bool {
        self.ids.contains(&graph)
    }

    /// Whether everything this store can still say about `entity` is in a
    /// frozen copy. An entity with a visible fact in any other graph stays, as
    /// does one that never had a fact in a moved graph.
    pub(crate) fn holds_only(&self, store: &Store, entity: i64, at: Option<&str>) -> Result<bool> {
        let (facts, moved) = (store.facts_source(), &self.list);
        let visible = if at.is_some() {
            "valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2)"
        } else {
            "valid_to IS NULL AND ?2 IS NULL"
        };
        let mut stmt = store.conn.prepare_cached(&format!(
            "SELECT EXISTS(SELECT 1 FROM {facts} WHERE e=?1 AND g IN ({moved}) AND op=1) \
             AND NOT EXISTS(SELECT 1 FROM {facts} \
                            WHERE e=?1 AND g NOT IN ({moved}) AND op=1 AND {visible})"
        ))?;
        Ok(stmt.query_row(params![entity, at], |row| row.get(0))?)
    }

    /// Whether `entity` still has the lowercased label `lower` in a graph that
    /// did not move.
    pub(crate) fn has_other_label(&self, store: &Store, entity: i64, lower: &str) -> Result<bool> {
        let labels = store.lookup_all(&format!("{}label", crate::namespace::RDFS))?;
        let mut stmt = store.conn.prepare_cached(&format!(
            "SELECT v FROM {} WHERE e=?1 AND g NOT IN ({}) AND op=1 AND valid_to IS NULL \
             AND a IN (SELECT value FROM json_each(?2))",
            store.facts_source(),
            self.list,
        ))?;
        let mut rows = stmt.query(params![entity, json!(labels).to_string()])?;
        while let Some(row) = rows.next()? {
            if let Ok(Value::Str(label)) = Value::from_bytes(&row.get::<_, Vec<u8>>(0)?)
                && label.to_lowercase() == lower
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Active archive packs retain the original graph registration but have
/// their own term space. Older read-only snapshots may predate this table.
fn archives(store: &Store, graph: Option<&str>) -> Result<Vec<String>> {
    if !store
        .conn
        .prepare_cached(
            "SELECT 1 FROM main.sqlite_master WHERE type='table' AND name='frozen_packs'",
        )?
        .exists([])?
    {
        return Ok(Vec::new());
    }
    let mut stmt = store.conn.prepare_cached(
        "SELECT graph_iri FROM main.frozen_packs WHERE thawed_at IS NULL
         AND (?1 IS NULL OR graph_iri=?1) ORDER BY graph_iri",
    )?;
    Ok(stmt
        .query_map([graph], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn archived(graph: &str) -> Error {
    Error::InvalidValue(format!(
        "graph {graph} is frozen in an archive pack; run quipu graph thaw {graph} before retrying"
    ))
}

/// Local row scans cannot distinguish a relocated graph from an empty one.
pub(crate) fn refuse_archived(store: &Store, graph: &str) -> Result<()> {
    if !archives(store, Some(graph))?.is_empty() {
        return Err(archived(graph));
    }
    Ok(())
}

/// Graphs unavailable to the selected search backend.
#[derive(Default)]
pub(crate) struct LeftOut {
    pub moved: Vec<String>,
    pub frozen: Vec<String>,
}

impl LeftOut {
    /// Take the moved graphs out of `ids`. `selected` says whether an omitted
    /// scope would have searched a named graph; explicit names were refused
    /// before this.
    pub(crate) fn take(
        store: &Store,
        input: &JsonValue,
        ids: &mut Vec<i64>,
        selected: impl Fn(&str) -> bool,
    ) -> Result<Self> {
        if let Some(frozen) = Frozen::of(store)? {
            ids.retain(|id| !frozen.contains(*id));
        }
        let config = store.search_config();
        let mut moved = Vec::new();
        for graph in names(store).iter().filter(|graph| selected(graph)) {
            if config.graph_exclusion(graph).is_none() {
                moved.push(graph.clone());
            }
        }
        if let Some(graph) = moved.first() {
            if input["require_complete"] == true {
                return Err(refusal(graph, COMPLETE));
            }
            if ids.is_empty() {
                return Err(refusal(graph, EMPTY));
            }
        }
        // Archive packs have no lexical index. Remove both the retained
        // registration and the attached id before scheduling shard readers.
        let mut frozen = Vec::new();
        if ids.iter().any(|id| *id != 0) {
            for graph in archives(store, None)? {
                if names(store).contains(&graph) || config.graph_exclusion(&graph).is_some() {
                    continue;
                }
                let mode = crate::mcp::tools::search_fusion::resolved_mode(store, input)?;
                if mode == "semantic"
                    || (mode == "hybrid" && input["alpha"].as_f64().unwrap_or(config.alpha) == 1.0)
                {
                    return Ok(Self { moved, frozen });
                }
                let graph_ids = store.lookup_all(&graph)?;
                let before = ids.len();
                ids.retain(|id| !graph_ids.contains(id));
                if before == ids.len() {
                    continue;
                }
                if !selected(&graph) || input["require_complete"] == true || ids.is_empty() {
                    return Err(archived(&graph));
                }
                frozen.push(graph);
            }
        }
        Ok(Self { moved, frozen })
    }
}

impl Store {
    /// List the graphs this store holds only as a frozen copy, because their
    /// own file now owns them. Its searches leave them out and say so. The
    /// server sets this from the graph-set catalog at startup; an empty list
    /// is the ordinary store.
    pub fn set_moved_graphs(&mut self, graphs: Vec<String>) {
        self.search_config_mut().moved_graphs = graphs.into();
    }

    /// Refuse a read that names `graph` when this store holds only its frozen
    /// copy. For handlers that read a graph without a guarded library call.
    ///
    /// # Errors
    /// [`Error::GraphMoved`] when the graph has moved.
    pub fn refuse_moved_graph(&self, graph: &str) -> Result<()> {
        refuse_named(self, graph)
    }

    /// Refuse a `/query` request that this store would answer from a frozen
    /// copy: by query text, `graph`, `include_kinds` or a dataset member.
    ///
    /// # Errors
    /// [`Error::GraphMoved`] naming the first moved graph.
    pub fn refuse_moved_query(&self, request: &JsonValue) -> Result<()> {
        refuse_query_head(self, request)
    }
}
