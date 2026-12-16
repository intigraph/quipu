//! Read current RDF values for admission without decoding every source claim.
use crate::{Result, Store, Value};
use rusqlite::{OptionalExtension, params};

/// Match the term identity used by `Store::collect_visible_facts` after
/// collapsing identical encodings. A literal can have several encodings.
#[cfg(feature = "shacl")]
pub(crate) fn visible(
    store: &Store,
    entity: i64,
    graph: i64,
    attributes: Option<&[i64]>,
) -> Result<Vec<(i64, Value)>> {
    let mut values = values(store, entity, graph, attributes)?;
    let mut seen = std::collections::HashSet::new();
    values.retain(|(a, value)| seen.insert((*a, value.term_key())));
    Ok(values)
}

/// Context consumers use only predicates and values. A page can end inside
/// a run of identical claims: resume strictly after its last encoded value.
/// Keep distinct encodings for episode label comparisons.
pub(crate) fn values(
    store: &Store,
    entity: i64,
    graph: i64,
    attributes: Option<&[i64]>,
) -> Result<Vec<(i64, Value)>> {
    let mut result = Vec::new();

    // Seek one predicate at a time. A row-value comparison on (a,v)
    // can still visit every equal index key before advancing.
    const PAGE: usize = 64;
    let sql = |after: &str| {
        format!(
            "SELECT v FROM facts WHERE g=?1 AND e=?2 AND a=?3 AND op=1 \
             AND valid_to IS NULL{after} ORDER BY v LIMIT {PAGE}"
        )
    };
    let mut first = store.conn.prepare_cached(&sql(""))?;
    let mut next = store.conn.prepare_cached(&sql(" AND v>?4"))?;
    let mut read = |a: i64| -> Result<()> {
        let mut cursor: Option<Vec<u8>> = None;
        loop {
            let mut rows = match &cursor {
                Some(v) => next.query(params![graph, entity, a, v])?,
                None => first.query(params![graph, entity, a])?,
            };
            let mut count = 0;
            while let Some(row) = rows.next()? {
                crate::promotion_control::check()?;
                let bytes: Vec<u8> = row.get(0)?;
                if cursor.as_ref() != Some(&bytes) {
                    result.push((a, Value::from_bytes(&bytes)?));
                    cursor = Some(bytes);
                }
                count += 1;
            }
            if count < PAGE {
                return Ok(());
            }
        }
    };
    if let Some(attributes) = attributes {
        for &attribute in attributes {
            read(attribute)?;
        }
    } else {
        let mut attr = store.conn.prepare_cached(
            "SELECT a FROM facts WHERE g=?1 AND e=?2 AND a>?3 AND op=1 \
             AND valid_to IS NULL ORDER BY a LIMIT 1",
        )?;
        let Some(mut previous) = store.conn.query_row(
            "SELECT MIN(a) FROM facts WHERE g=?1 AND e=?2 AND op=1 AND valid_to IS NULL",
            params![graph, entity],
            |row| row.get::<_, Option<i64>>(0),
        )?
        else {
            return Ok(result);
        };
        read(previous)?;
        while let Some(a) = attr
            .query_row(params![graph, entity, previous], |r| r.get(0))
            .optional()?
        {
            read(a)?;
            previous = a;
        }
    }
    Ok(result)
}
