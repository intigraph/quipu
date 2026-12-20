//! Deep-freeze IO: the full-history export, the canonical history form, and
//! the frozen-pack registry read that re-attaches archives on open.
//!
//! Split from [`super::freeze`] for the file-size ratchet; one feature, two
//! files. The lifecycle logic (freeze/thaw decisions, guards, registry
//! mutation) lives there — everything here is mechanical copying and hashing.

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::collections::HashMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::types::Value;

use super::Store;
use super::attach::Attachment;

/// The attachments a store's frozen-pack registry implies, for `init`.
///
/// Runs BEFORE migrations, so the table is probed via `sqlite_master`; a
/// store that never froze anything has no table and contributes nothing.
///
/// # Errors
/// A registered pack file that no longer exists is a HARD refusal naming the
/// path and the remedy — an archive graph silently absent from composition is
/// the silent-zero-rows failure this stack refuses everywhere.
pub(crate) fn frozen_attachments(conn: &Connection) -> Result<Vec<Attachment>> {
    let has_table: bool = conn
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='frozen_packs'")?
        .exists([])?;
    if !has_table {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT alias, path, graph_iri FROM frozen_packs WHERE thawed_at IS NULL ORDER BY id",
    )?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (alias, path, graph_iri) in rows {
        if !Path::new(&path).exists() {
            return Err(Error::Store(format!(
                "frozen graph '{graph_iri}' is registered but its archive pack \
                 {path:?} is missing. Refusing to open with the archive silently \
                 absent — restore the file, or mark the freeze thawed in \
                 `frozen_packs` if the graph was re-imported by hand."
            )));
        }
        out.push(Attachment::read_only(&alias, &path));
    }
    Ok(out)
}

/// The canonical text of one graph's FULL history, for hashing.
///
/// One line per fact row: entity and attribute as IRIs, the value as
/// `ref:<iri>` or hex bytes, the writing transaction's timestamp/actor/source,
/// the bitemporal window, the op, and the retracting transaction's timestamp.
/// Lines are sorted, so the form is independent of rowid order AND of term
/// ids — which is what lets the pre-delete main store and the respaced pack
/// hash identically.
pub(crate) fn history_canonical(conn: &Connection, g: i64) -> Result<String> {
    Ok(history_scan(conn, g)?.canonical)
}

/// One pass over a graph's full history: its canonical text, plus what the
/// archive copy needs to copy exactly those rows without searching again.
pub(crate) struct HistoryScan {
    /// The graph scanned.
    pub g: i64,
    /// [`history_canonical`]'s text.
    pub canonical: String,
    /// Every fact rowid of the graph, ascending.
    pub rowids: Vec<i64>,
    /// Every transaction those rows were written or retracted in, ascending.
    pub txs: Vec<i64>,
}

/// Read graph `g`'s rows in rowid order: the rowids come from the covering
/// `(g, …)` index, and the rows are then fetched by rowid, so the table is
/// read front to back instead of in entity order.
pub(crate) fn history_scan(conn: &Connection, g: i64) -> Result<HistoryScan> {
    let mut rowids: Vec<i64> = conn
        .prepare("SELECT rowid FROM facts WHERE g = ?1")?
        .query_map(params![g], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    rowids.sort_unstable();

    // Memoized: a graph's history names few distinct terms many times over.
    let mut resolve_stmt = conn.prepare("SELECT iri FROM terms WHERE id = ?1")?;
    let mut seen: HashMap<i64, std::rc::Rc<str>> = HashMap::new();
    let mut resolve = |id: i64| -> Result<std::rc::Rc<str>> {
        if let Some(iri) = seen.get(&id) {
            return Ok(iri.clone());
        }
        let iri: String = resolve_stmt
            .query_row(params![id], |r| r.get(0))
            .map_err(|_| Error::UnknownTerm(id))?;
        let iri: std::rc::Rc<str> = iri.into();
        seen.insert(id, iri.clone());
        Ok(iri)
    };

    let mut stmt = conn.prepare(
        "SELECT f.e, f.a, f.v, tx.timestamp, tx.actor, tx.source, \
                f.valid_from, f.valid_to, f.op, rtx.timestamp, f.tx, f.retracted_tx \
         FROM facts f \
         JOIN transactions tx ON tx.id = f.tx \
         LEFT JOIN transactions rtx ON rtx.id = f.retracted_tx \
         WHERE f.rowid = ?1 AND f.g = ?2",
    )?;
    let mut txs = std::collections::BTreeSet::new();
    let mut lines = Vec::with_capacity(rowids.len());
    for &rowid in &rowids {
        let mut rows = stmt.query(params![rowid, g])?;
        let Some(r) = rows.next()? else {
            return Err(Error::Store(format!(
                "graph history changed while it was being read: fact row {rowid} left the graph"
            )));
        };
        let v: Vec<u8> = r.get(2)?;
        let value = match Value::from_bytes(&v)? {
            Value::Ref(id) => format!("ref:{}", resolve(id)?),
            other => format!("val:{}", hex::encode(other.to_bytes())),
        };
        let tx_ts: String = r.get(3)?;
        let actor: Option<String> = r.get(4)?;
        let source: Option<String> = r.get(5)?;
        let from: String = r.get(6)?;
        let to: Option<String> = r.get(7)?;
        let op: i64 = r.get(8)?;
        let retracted_ts: Option<String> = r.get(9)?;
        txs.insert(r.get::<_, i64>(10)?);
        if let Some(rtx) = r.get::<_, Option<i64>>(11)? {
            txs.insert(rtx);
        }
        lines.push(format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            resolve(r.get(0)?)?,
            resolve(r.get(1)?)?,
            value,
            tx_ts,
            actor.as_deref().unwrap_or("-"),
            source.as_deref().unwrap_or("-"),
            from,
            to.as_deref().unwrap_or("-"),
            op,
            retracted_ts.as_deref().unwrap_or("-"),
        ));
    }
    lines.sort_unstable();
    // `## history v2\n` + lines joined by `\n` + a trailing `\n`, built once.
    const HEADER: &str = "## history v2\n";
    let len = HEADER.len() + lines.iter().map(|l| l.len() + 1).sum::<usize>() + 1;
    let mut out = String::with_capacity(len);
    out.push_str(HEADER);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    out.push('\n');
    Ok(HistoryScan {
        g,
        canonical: out,
        rowids,
        txs: txs.into_iter().collect(),
    })
}

/// Export one graph's full history — every row, retracted included, with its
/// transactions — into a fresh store at `build_path`, and stamp a
/// `pack_format: "2"` manifest carrying `content_hash`.
///
/// The current-facts `pack()` is NOT sufficient for freezing (it re-asserts
/// live facts under one new transaction, discarding history), which is why
/// this exists. Terms and `Ref` payloads are re-interned by IRI through the
/// destination's own dictionary — correct by construction, the `pack_into`
/// discipline.
///
/// Entity embeddings travel too (quipu-0v4); see [`export_vectors`] for what
/// is carried and what the archive says when it cannot carry them.
pub(crate) fn export_graph_history(
    store: &Store,
    graph_iri: &str,
    scan: &HistoryScan,
    build_path: &str,
    space: i64,
    content_hash: &str,
    timestamp: &str,
) -> Result<(usize, usize, VectorCarry)> {
    // Built in its final term space, so sealing it into the pack moves no ids.
    let out = create_build(build_path, space)?;
    let out_g = out.graph_create(graph_iri)?;

    // Transactions referenced by this graph's rows, writing AND retracting,
    // copied with their identity fields so the pack replays honestly, then
    // every fact row — batched, see `freeze_copy`.
    drop(out);
    let (fact_count, tx_count) = super::freeze_copy::copy_history(store, build_path, scan, out_g)?;
    let out = Store::open(build_path)?;

    let carry = export_vectors(store, &out, out_g)?;

    // The pack's own registry row carries the ARCHIVE label: kind=archive and
    // durability=backed describe what the pack IS, while freshness and policy
    // travel from the source graph. Trust is deliberately dropped — a trust
    // rank is anchored to a chain in the ORIGIN store's meta-graph and does
    // not survive relocation; the consumer's own floors decide.
    let l = store.label_of_id(scan.g)?;
    let mut out = out;
    let label = super::labels::GraphLabel {
        freshness: l.freshness.value,
        durability: Some(crate::lattice::Durability::Backed),
        trust: None,
        policy: l.policy.value.clone(),
        kind: Some(crate::lattice_kind::DataKind::parse(
            crate::lattice_kind::KIND_ARCHIVE,
        )?),
    };
    out.set_graph_label(graph_iri, &label, timestamp, None)?;

    out.conn.execute_batch(crate::pack::MANIFEST_SQL)?;
    out.conn.execute(
        "INSERT OR REPLACE INTO pack_manifest \
         (id, pack_format, name, version, term_space, content_hash, created_at, \
          source_graph, producer, counts) \
         VALUES (1, '2', ?1, '0.1.0', ?7, ?2, ?3, ?4, ?5, ?6)",
        params![
            crate::pack::local_name(graph_iri),
            content_hash,
            timestamp,
            graph_iri,
            serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "tool": "quipu graph freeze",
            })
            .to_string(),
            serde_json::json!({
                "facts": fact_count,
                "transactions": tx_count,
                "history": true,
                "vectors": carry.carried,
                // Present ONLY when embeddings could not be carried, and it
                // says why. A consumer reading `vectors: 0` beside a null
                // here knows the graph had none; beside a reason it knows the
                // archive is not vector-complete and must not conclude the
                // entities were never embedded.
                "vectors_omitted": carry.omitted,
            })
            .to_string(),
            space,
        ],
    )?;
    Ok((fact_count, tx_count, carry))
}

#[cfg(not(target_arch = "wasm32"))]
fn create_build(build_path: &str, space: i64) -> Result<Store> {
    Store::create_in_space(build_path, space)
}

#[cfg(target_arch = "wasm32")]
fn create_build(_build_path: &str, _space: i64) -> Result<Store> {
    unreachable!("ensure_deep_freeze_supported refuses wasm32 before archive construction")
}

/// Seal the scratch build file in place (see `respace::seal_in_place`) and
/// move it to `final_path`. The build file is this freeze's own scratch, so
/// it is sealed where it lies rather than copied: a `VACUUM INTO` of a
/// multi-gigabyte pack would write every page again. Before the rename the
/// file is made self-contained — its WAL checkpointed to empty — and the pack
/// is then adopted at its final path, as the copying seal adopted it there.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn seal_build(build_path: &str, final_path: &str, space: i64) -> Result<()> {
    super::respace::seal_in_place(Path::new(build_path), space)?;
    let conn = Connection::open(build_path)?;
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    drop(conn);
    let pending = ["-wal", "-journal"].iter().any(|suffix| {
        std::fs::metadata(format!("{build_path}{suffix}")).is_ok_and(|m| m.len() > 0)
    });
    if busy != 0 || pending {
        return Err(Error::Store(format!(
            "freeze: the archive build file {build_path:?} still has journal frames \
             after its seal checkpoint; refusing to move it"
        )));
    }
    std::fs::rename(build_path, final_path)
        .map_err(|e| Error::Store(format!("freeze: moving {build_path:?} into place: {e}")))?;
    Store::bind_snapshot(final_path)?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn seal_build(_build_path: &str, _final_path: &str, _space: i64) -> Result<()> {
    unreachable!("ensure_deep_freeze_supported refuses wasm32 before archive construction")
}

/// Remove the scratch build file and every sidecar opening it left, whether
/// or not the export and seal succeeded.
pub(crate) fn remove_build(build_path: &str) {
    for suffix in [
        "",
        "-wal",
        "-shm",
        "-journal",
        ".writer-lease",
        ".ownership.json",
    ] {
        let p = format!("{build_path}{suffix}");
        if Path::new(&p).exists() {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// What a freeze did about entity embeddings.
#[derive(Debug, Clone, Default)]
pub struct VectorCarry {
    /// Embedding rows written into the archive pack.
    pub carried: usize,
    /// Why none were carried, when that was not simply "there were none".
    pub omitted: Option<String>,
}

/// Copy embeddings for the archived graph's subjects into the pack, re-keyed
/// by IRI — the same join `pack --with-vectors` uses, since `vectors.entity_id`
/// is a local term id that does not travel.
///
/// Two deliberate differences from `pack --with-vectors`:
///
/// - **Closed embeddings travel too.** A freeze is the FULL-history export;
///   restricting to `valid_to IS NULL` would relocate the history of the facts
///   and only the present of the embeddings.
/// - **Scope is the graph's own subjects**, not every IRI the pack happens to
///   intern. Predicate and `Ref`-target terms travel so the facts can be read;
///   carrying their embeddings would put entities the archive is not *about*
///   into it.
///
/// A store whose vector backend is delegated or `LanceDB` cannot be
/// enumerated, so nothing can be re-keyed. That does not refuse the freeze —
/// relocating history is not a vector operation and blocking it would be a
/// non-sequitur — but it is recorded in [`VectorCarry::omitted`], stamped into
/// the manifest and printed by the CLI, so no archive ever *silently* claims
/// to be complete when it is not.
fn export_vectors(store: &Store, out: &Store, out_g: i64) -> Result<VectorCarry> {
    if !store.has_sqlite_vector_backend() {
        return Ok(VectorCarry {
            carried: 0,
            omitted: Some(
                "the store's vector backend is delegated or LanceDB, which cannot be \
                 enumerated, so embeddings could not be re-keyed by IRI into the archive. \
                 Re-embed from the pack's text, or migrate to the built-in SQLite backend \
                 before freezing."
                    .into(),
            ),
        });
    }
    let mut stmt = out
        .conn
        .prepare("SELECT DISTINCT e FROM facts WHERE g = ?1")?;
    let subjects: std::collections::HashMap<String, i64> = stmt
        .query_map(params![out_g], |r| r.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .map(|id| Ok((out.resolve(id)?, id)))
        .collect::<Result<_>>()?;
    let source_ids: std::collections::HashMap<i64, i64> = subjects
        .iter()
        .filter_map(|(iri, local)| match store.lookup(iri) {
            Ok(Some(src_id)) => Some(Ok((src_id, *local))),
            Ok(None) => None,
            Err(e) => Some(Err(e)),
        })
        .collect::<Result<_>>()?;
    let carried = super::import::copy_vectors(&store.conn, &out.conn, |src_id| {
        source_ids.get(&src_id).copied()
    })?;
    Ok(VectorCarry {
        carried,
        omitted: None,
    })
}

/// Verify a frozen pack: recompute the canonical history from the PACK's own
/// rows and compare against `expected_hash`. Opened read-only — verification
/// must not be able to repair what it is checking.
pub(crate) fn verify_history_pack(path: &str, graph_iri: &str, expected_hash: &str) -> Result<()> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    let g: Option<i64> = conn
        .query_row(
            "SELECT id FROM terms WHERE iri = ?1",
            params![graph_iri],
            |r| r.get(0),
        )
        .optional()?;
    let Some(g) = g else {
        return Err(Error::Store(format!(
            "pack {path:?} does not intern graph '{graph_iri}'"
        )));
    };
    let canonical = history_canonical(&conn, g)?;
    let actual = crate::pack::content_hash(&canonical);
    if actual != expected_hash {
        return Err(Error::Store(format!(
            "frozen pack {path:?} fails verification: content hash {actual} != \
             expected {expected_hash}. The pack file is left in place for \
             inspection; nothing was deleted."
        )));
    }
    Ok(())
}

/// Import one graph's full history back from a frozen pack into the local
/// store, under the same IRI — the thaw copy. Graph-FILTERED, unlike
/// `import::import_graph`: the pack also holds its own meta-graph label
/// facts, which must not be imported as data.
///
/// Returns `(facts, vectors)` — embeddings the archive carried are restored
/// alongside the history (quipu-0v4). The restore is idempotent: the thawing
/// store normally still holds the same rows, because a freeze deletes facts
/// and never touched `vectors`.
///
/// # Errors
/// Refuses when the pack carries embeddings but this store's vector backend is
/// delegated or `LanceDB`: writing rows into `main.vectors` there would put
/// them where nothing reads them, which is worse than saying so. Run
/// `quipu migrate-vectors` back to the built-in backend, or thaw into a store
/// that uses it.
pub(crate) fn import_graph_history(
    store: &Store,
    pack_path: &str,
    graph_iri: &str,
) -> Result<(usize, usize)> {
    let src = Connection::open_with_flags(
        pack_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    let src_g: i64 = src
        .query_row(
            "SELECT id FROM terms WHERE iri = ?1",
            params![graph_iri],
            |r| r.get(0),
        )
        .map_err(|_| Error::Store(format!("pack {pack_path:?} does not intern '{graph_iri}'")))?;
    let local_g = store.intern(graph_iri)?;

    let mut stmt = src.prepare(
        "SELECT id, timestamp, actor, source FROM transactions WHERE id IN \
           (SELECT tx FROM facts WHERE g = ?1 \
            UNION SELECT retracted_tx FROM facts WHERE g = ?1 AND retracted_tx IS NOT NULL) \
         ORDER BY id",
    )?;
    let txs: Vec<(i64, String, Option<String>, Option<String>)> = stmt
        .query_map(params![src_g], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let mut tx_map = HashMap::with_capacity(txs.len());
    for (old, ts, actor, source) in txs {
        store.conn.execute(
            "INSERT INTO transactions (timestamp, actor, source) VALUES (?1, ?2, ?3)",
            params![ts, actor, source],
        )?;
        tx_map.insert(old, store.conn.last_insert_rowid());
    }

    let mut resolve_stmt = src.prepare("SELECT iri FROM terms WHERE id = ?1")?;
    let mut src_resolve = |id: i64| -> Result<String> {
        resolve_stmt
            .query_row(params![id], |r| r.get(0))
            .map_err(|_| Error::UnknownTerm(id))
    };

    let mut stmt = src.prepare(
        "SELECT e, a, v, tx, valid_from, valid_to, op, retracted_tx \
         FROM facts WHERE g = ?1 ORDER BY rowid",
    )?;
    type FactRow = (
        i64,
        i64,
        Vec<u8>,
        i64,
        String,
        Option<String>,
        i64,
        Option<i64>,
    );
    let rows: Vec<FactRow> = stmt
        .query_map(params![src_g], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let mut facts = 0usize;
    for (e, a, v, tx, from, to, op, retracted) in rows {
        let e = store.intern(&src_resolve(e)?)?;
        let a = store.intern(&src_resolve(a)?)?;
        let v = match Value::from_bytes(&v)? {
            Value::Ref(id) => Value::Ref(store.intern(&src_resolve(id)?)?).to_bytes(),
            other => other.to_bytes(),
        };
        let tx = *tx_map
            .get(&tx)
            .ok_or_else(|| Error::Store(format!("thaw: unmapped transaction {tx}")))?;
        let retracted = match retracted {
            Some(old) => Some(*tx_map.get(&old).ok_or_else(|| {
                Error::Store(format!("thaw: unmapped retracting transaction {old}"))
            })?),
            None => None,
        };
        store.conn.execute(
            "INSERT INTO main.facts (e,a,v,g,tx,valid_from,valid_to,op,retracted_tx) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![e, a, v, local_g, tx, from, to, op, retracted],
        )?;
        facts += 1;
    }

    let vectors = restore_vectors(store, &src)?;
    Ok((facts, vectors))
}

/// Restore an archive's embeddings into `main.vectors`, re-keyed by IRI.
///
/// Skips a row whose entity IRI is not interned locally — after the history
/// import above that should not happen for the graph's own subjects, and a
/// vector pointing at an IRI this store does not know is dangling either way.
fn restore_vectors(store: &Store, src: &Connection) -> Result<usize> {
    let pending: i64 = src
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='vectors'")?
        .exists([])?
        .then(|| src.query_row("SELECT COUNT(*) FROM vectors", [], |r| r.get(0)))
        .transpose()?
        .unwrap_or(0);
    if pending == 0 {
        return Ok(0);
    }
    if !store.has_sqlite_vector_backend() {
        return Err(Error::Store(format!(
            "thaw refuses: the archive carries {pending} entity embedding(s) but this \
             store's vector backend is delegated or LanceDB. Restoring them into \
             `main.vectors` would write them where nothing reads them, and dropping \
             them would lose the archive's semantic index silently. Run \
             `quipu migrate-vectors` back to the built-in SQLite backend, or thaw into \
             a store that uses it."
        )));
    }
    let mut resolve = src.prepare("SELECT iri FROM terms WHERE id = ?1")?;
    let mut lookup_err = None;
    let copied = super::import::copy_vectors(src, &store.conn, |src_id| {
        let iri: String = resolve.query_row(params![src_id], |r| r.get(0)).ok()?;
        match store.lookup(&iri) {
            Ok(local) => local,
            Err(e) => {
                lookup_err = Some(e);
                None
            }
        }
    })?;
    match lookup_err {
        Some(e) => Err(e),
        None => Ok(copied),
    }
}
