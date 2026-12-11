//! Bounded reuse of immutable reject/emit policy parsing, never data verdicts.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use super::ShapesSplit;

type Cache = Mutex<HashMap<u64, (String, Arc<ShapesSplit>)>>;
// Larger documents still use the original parser; only cache residency is
// bounded. Each entry owns its input and the two output documents.
const MAX_INPUT: usize = 1024 * 1024;

pub(super) fn split(input: &str) -> ShapesSplit {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    split_in(
        CACHE.get_or_init(|| Mutex::new(HashMap::new())),
        super::shapes_key(input),
        input,
    )
}

fn split_in(cache: &Cache, key: u64, input: &str) -> ShapesSplit {
    if input.len() > MAX_INPUT {
        return super::split_shapes_uncached(input);
    }
    let hit = match cache.lock() {
        Ok(cache) => cache
            .get(&key)
            .and_then(|(text, split)| (text == input).then(|| Arc::clone(split))),
        // The optimization must not introduce an admission failure mode.
        Err(poisoned) => {
            drop(poisoned.into_inner());
            return super::split_shapes_uncached(input);
        }
    };
    if let Some(hit) = hit {
        return (*hit).clone();
    }
    // Parsing and output cloning do not hold the shared cache mutex.
    let split = Arc::new(super::split_shapes_uncached(input));
    if let Ok(mut cache) = cache.lock() {
        if cache.len() >= super::VALIDATOR_CACHE_CAP {
            cache.clear();
        }
        cache.insert(key, (input.to_owned(), Arc::clone(&split)));
    }
    (*split).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(policy: &str) -> String {
        format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
          @prefix ex: <https://example.org/> .\n\
          @prefix q: <http://quipu.dev/ontology/> .\n\
          ex:S a sh:NodeShape ; sh:targetClass ex:C ; q:onViolation \"{policy}\" .\n"
        )
    }

    fn same(left: &ShapesSplit, right: &ShapesSplit) {
        assert_eq!(left.reject, right.reject);
        assert_eq!(left.emit, right.emit);
        assert_eq!(left.has_emit, right.has_emit);
    }

    #[test]
    fn collision_and_policy_edit_never_reuse_another_documents_membership() {
        let cache = Mutex::new(HashMap::new());
        let emit = shape("emit");
        let reject = shape("reject");
        assert!(split_in(&cache, 7, &emit).has_emit);
        // Deliberately collide, then return to the first document.
        assert!(!split_in(&cache, 7, &reject).has_emit);
        assert!(split_in(&cache, 7, &emit).has_emit);
        for text in [&emit, &reject, "unterminated [ q:onViolation \"emit\""] {
            same(
                &split_in(&cache, 7, text),
                &super::super::split_shapes_uncached(text),
            );
        }
    }

    #[test]
    fn repeated_document_reuses_the_parsed_artifact_and_eviction_preserves_output() {
        let cache = Mutex::new(HashMap::new());
        let text = shape("emit");
        split_in(&cache, 0, &text);
        let original = Arc::clone(&cache.lock().unwrap()[&0].1);
        split_in(&cache, 0, &text);
        assert!(Arc::ptr_eq(&original, &cache.lock().unwrap()[&0].1));
        for key in 1..=super::super::VALIDATOR_CACHE_CAP as u64 {
            split_in(&cache, key, &format!("{text}# {key}"));
        }
        assert!(cache.lock().unwrap().len() <= super::super::VALIDATOR_CACHE_CAP);
        same(&split_in(&cache, 0, &text), original.as_ref());
    }

    #[test]
    fn oversized_input_and_poisoned_cache_keep_the_original_parser() {
        let cache = Mutex::new(HashMap::new());
        let text = format!("# {}\n{}", "x".repeat(MAX_INPUT), shape("emit"));
        same(
            &split_in(&cache, 0, &text),
            &super::super::split_shapes_uncached(&text),
        );
        assert!(cache.lock().unwrap().is_empty());
        let _ = std::panic::catch_unwind(|| {
            let _guard = cache.lock().unwrap();
            panic!("poison the optional cache");
        });
        let text = shape("reject");
        same(
            &split_in(&cache, 0, &text),
            &super::super::split_shapes_uncached(&text),
        );
    }
}
