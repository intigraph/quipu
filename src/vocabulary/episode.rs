//! Keep one parsed episode vocabulary across reader and writer connections.
//! Every lookup reads the caller's current snapshot, including uncommitted edits.
use super::{BTreeSet, Result, parse_classes};
use std::sync::{Arc, Mutex};

type Rows = Vec<(String, String, String)>;
type Classes = Arc<BTreeSet<String>>;
type Cache = Mutex<Option<(Rows, Classes)>>;

pub(super) fn classes(rows: Rows) -> Result<Classes> {
    static LAST: Cache = Mutex::new(None);
    lookup(&LAST, rows)
}

fn lookup(cache: &Cache, rows: Rows) -> Result<Classes> {
    if let Ok(last) = cache.lock()
        && let Some((previous, classes)) = last.as_ref()
        && previous == &rows
    {
        return Ok(Arc::clone(classes));
    }
    let classes = Arc::new(parse_classes(&rows)?);
    // Bound residency even for long expanded IRIs and many small documents.
    if rows.len() <= 512
        && rows
            .iter()
            .map(|(n, t, at)| n.len() + t.len() + at.len())
            .sum::<usize>()
            <= 1 << 20
        && classes.len() <= 8192
        && classes.iter().map(String::len).sum::<usize>() <= 1 << 20
        && let Ok(mut last) = cache.lock()
    {
        *last = Some((rows, Arc::clone(&classes)));
    }
    Ok(classes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_contents_control_reuse_even_with_identical_names_and_times() {
        let cache = Cache::default();
        let rows = |class: &str| {
            vec![(
                "set".into(),
                format!("<urn:s> <http://www.w3.org/ns/shacl#targetClass> <urn:{class}> ."),
                "now".into(),
            )]
        };
        let first = lookup(&cache, rows("a")).unwrap();
        assert!(Arc::ptr_eq(&first, &lookup(&cache, rows("a")).unwrap()));
        let second = lookup(&cache, rows("b")).unwrap();
        assert!(second.contains("urn:b") && !second.contains("urn:a"));
        let mut malformed = rows("b");
        malformed[0].1.push_str(" <");
        assert!(lookup(&cache, malformed).is_err());
        assert!(lookup(&cache, vec![]).unwrap().is_empty());
        assert_eq!(lookup(&cache, rows("a")).unwrap(), first);
    }
}
