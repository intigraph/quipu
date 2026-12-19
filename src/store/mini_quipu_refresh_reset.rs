//! Restore only locally edited slots to the home cut before replay. A decided
//! merge can leave a rejected value locally that never appeared in the feed.
use super::*;
use crate::{
    store::Datum,
    types::{Op, Value},
};
use serde_json::json;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Reset {
    graph: String,
    entity: String,
    attribute: String,
    base: Vec<serde_json::Value>,
}

pub(super) fn prepare(home: &Store, mini: &MiniQuipu) -> Result<Vec<Reset>> {
    let entry = mini.entry();
    if entry.merged_head.is_none() {
        return Ok(Vec::new());
    }
    let local = mini.store();
    let baseline: i64 = if has_table(local, "mini_refresh_heads")? {
        local
            .conn
            .query_row("SELECT head FROM mini_refresh_heads WHERE id=1", [], |r| {
                r.get(0)
            })?
    } else {
        local.conn.query_row(
            "SELECT coalesce(max(id),0) FROM transactions WHERE source=?1",
            [format!("mini-quipu:{}", entry.name)],
            |r| r.get(0),
        )?
    };
    let slots = local
        .conn
        .prepare("SELECT DISTINCT g,e,a FROM facts WHERE tx>?1 LIMIT 4097")?
        .query_map([baseline], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if slots.len() > 4096 {
        return Err(refused(
            Refusal::RefreshLimit,
            "local edited-slot budget exceeded",
        ));
    }
    let mut resets = Vec::new();
    let mut total_bytes = 0;
    for (g, e, a) in slots {
        let graph = if g == 0 {
            crate::schema::ROOT_GRAPH_IRI.to_owned()
        } else {
            local.resolve(g)?
        };
        if !entry.writable.contains(&graph) {
            return Err(refused(
                Refusal::MembershipMismatch,
                "local edit outside writable members",
            ));
        }
        let entity = local.resolve(e)?;
        let attribute = local.resolve(a)?;
        let mut base = Vec::new();
        if let (Some(he), Some(ha)) = (home.lookup(&entity)?, home.lookup(&attribute)?) {
            let hg = if g == 0 {
                0
            } else {
                home.committed_graph_id(&graph)?
                    .ok_or_else(|| refused(Refusal::ReforkRequired, "member absent"))?
            };
            let mut stmt = home.conn.prepare("SELECT v,valid_from FROM facts WHERE e=?1 AND a=?2 AND g=?3 AND op=1 AND tx<=?4 AND (valid_to IS NULL OR retracted_tx>?4) ORDER BY tx LIMIT 262145")?;
            let rows = stmt
                .query_map(params![he, ha, hg, entry.base.local_tx], |r| {
                    Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.len() > 262144 {
                return Err(refused(
                    Refusal::RefreshLimit,
                    "base slot row budget exceeded",
                ));
            }
            let mut seen = std::collections::HashSet::new();
            for (v, from) in rows {
                let value = Value::from_bytes(&v)?;
                if seen.insert(value.term_key()) {
                    let record = json!({"entity":entity,"attribute":attribute,"value":home.value_json(&value)?,
                        "op":"assert","valid_from":from,"valid_to":null});
                    total_bytes += record.to_string().len();
                    if total_bytes > 64 << 20 {
                        return Err(refused(
                            Refusal::RefreshLimit,
                            "base slot byte budget exceeded",
                        ));
                    }
                    base.push(record);
                }
            }
        }
        resets.push(Reset {
            graph,
            entity,
            attribute,
            base,
        });
    }
    Ok(resets)
}

pub(super) fn apply(store: &mut Store, resets: &[Reset], at: &str) -> Result<()> {
    for reset in resets {
        let e = store.intern(&reset.entity)?;
        let a = store.intern(&reset.attribute)?;
        let g = if reset.graph == crate::schema::ROOT_GRAPH_IRI {
            0
        } else {
            store
                .committed_graph_id(&reset.graph)?
                .ok_or_else(|| refused(Refusal::MembershipMismatch, "reset member absent"))?
        };
        let mut datums = store
            .entity_facts_in_graph(e, g)?
            .into_iter()
            .filter(|f| f.attribute == a)
            .map(|f| Datum {
                entity: e,
                attribute: a,
                value: f.value,
                valid_from: at.into(),
                valid_to: None,
                op: Op::Retract,
            })
            .collect::<Vec<_>>();
        for record in &reset.base {
            datums.push(
                crate::applier::record_to_datum(store, record, at)?.map_err(|_| {
                    refused(Refusal::ReforkRequired, "base slot cannot be reproduced")
                })?,
            );
        }
        if !datums.is_empty() {
            store.transact_graph_batches_tx(&[(g, datums)], at, None, Some("mini-refresh-base"))?;
        }
    }
    Ok(())
}
