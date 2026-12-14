//! Immutable repair and deletion hints shared across readers and writers.
//! Never retain focus nodes, store facts or admission results.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

use crate::{Error, Result};
use oxrdf::Term;

#[derive(Default)]
pub(crate) struct Paths {
    pub(super) objects: BTreeSet<String>,
    pub(super) required: BTreeSet<String>,
    valued: BTreeSet<String>,
}

impl Paths {
    pub(crate) fn deletion_sensitive(&self, predicate: &str) -> bool {
        self.required.contains(predicate) || self.valued.contains(predicate)
    }

    fn parse(input: &str) -> Result<Self> {
        let parser = oxttl::TurtleParser::new()
            .with_base_iri("http://example.org/")
            .map_err(|e| Error::InvalidValue(format!("shapes base IRI: {e}")))?;
        let mut objects = BTreeSet::new();
        let mut paths = BTreeMap::new();
        let mut required = BTreeSet::new();
        let mut valued = BTreeSet::new();
        // Join property shapes by subject within this parse, including anonymous
        // shapes whose path may follow the constraint in the document.
        for triple in parser.for_reader(input.as_bytes()) {
            let triple =
                triple.map_err(|e| Error::InvalidValue(format!("shapes parse error: {e}")))?;
            match (triple.predicate.as_str(), triple.object) {
                ("http://www.w3.org/ns/shacl#path", Term::NamedNode(path)) => {
                    paths.insert(triple.subject.to_string(), path.into_string());
                }
                ("http://www.w3.org/ns/shacl#minCount", Term::Literal(n))
                    if n.value().parse::<i64>().is_ok_and(|n| n >= 1) =>
                {
                    required.insert(triple.subject.to_string());
                }
                ("http://www.w3.org/ns/shacl#hasValue", _) => {
                    valued.insert(triple.subject.to_string());
                }
                ("http://www.w3.org/ns/shacl#targetObjectsOf", Term::NamedNode(p)) => {
                    objects.insert(p.into_string());
                }
                _ => {}
            }
        }
        let resolve = |subjects: BTreeSet<String>| {
            subjects
                .into_iter()
                .filter_map(|s| paths.get(&s).cloned())
                .collect()
        };
        Ok(Self {
            objects,
            required: resolve(required),
            valued: resolve(valued),
        })
    }
}

type Cache = Mutex<BTreeMap<String, Arc<Paths>>>;
const MAX_BYTES: usize = 1024 * 1024;

pub(crate) fn get(input: &str) -> Result<Arc<Paths>> {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    get_in(CACHE.get_or_init(Cache::default), input)
}

fn get_in(cache: &Cache, input: &str) -> Result<Arc<Paths>> {
    if input.len() > MAX_BYTES {
        return Paths::parse(input).map(Arc::new);
    }
    if let Ok(entries) = cache.lock()
        && let Some(hit) = entries.get(input)
    {
        return Ok(Arc::clone(hit));
    }
    // Parse outside the lock. Prefix expansion may make the result much
    // larger than its source, so also bound the retained IRIs.
    let paths = Arc::new(Paths::parse(input)?);
    let bytes: usize = paths
        .objects
        .iter()
        .chain(&paths.required)
        .chain(&paths.valued)
        .map(String::len)
        .sum();
    if bytes <= MAX_BYTES
        && let Ok(mut entries) = cache.lock()
    {
        if entries.len() >= 16 {
            entries.clear();
        }
        entries.insert(input.to_owned(), Arc::clone(&paths));
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuse_only_exact_documents_and_keep_floors_distinct() {
        let cache = Cache::default();
        let input = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
            <S> sh:targetObjectsOf <edge> ;
                sh:property [ sh:minCount 1 ; sh:path <floor> ],
                            [ sh:path <fixed> ; sh:hasValue 0 ],
                            [ sh:path <optional> ; sh:minCount 0 ] ."#;
        let paths = get_in(&cache, input).unwrap();
        assert!(Arc::ptr_eq(&paths, &get_in(&cache, input).unwrap()));
        assert!(paths.objects.contains("http://example.org/edge"));
        assert_eq!(paths.required.len(), 1);
        assert!(paths.required.contains("http://example.org/floor"));
        assert!(paths.deletion_sensitive("http://example.org/floor"));
        assert!(paths.deletion_sensitive("http://example.org/fixed"));
        assert!(!paths.deletion_sensitive("http://example.org/optional"));
        let changed = get_in(&cache, &input.replace("minCount 1", "minCount 0")).unwrap();
        assert!(changed.required.is_empty());
        assert!(get_in(&cache, &format!("{input} [")).is_err());
        assert_eq!(cache.lock().unwrap().len(), 2);
    }
}
