//! Immutable plan reuse must never reuse a data verdict or another schema.
use super::*;

fn shapes(max: usize) -> String {
    format!(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
      @prefix ex: <https://example.org/> .\n\
      ex:S a sh:NodeShape ; sh:targetClass ex:C ;\n\
      sh:property [ sh:path ex:p ; sh:maxCount {max} ] ."
    )
}

#[test]
fn repeated_plan_is_shared_but_changed_data_and_shapes_are_judged_fresh() {
    let one = Validator::from_turtle(&shapes(1)).unwrap();
    let original = one.cardinality_plan().unwrap();
    let invalid =
        b"<https://example.org/s> a <https://example.org/C> ; <https://example.org/p> 1, 2 .";
    let valid = b"<https://example.org/s> a <https://example.org/C> ; <https://example.org/p> 1 .";
    assert!(one.validate(invalid).unwrap().blocks());
    assert!(!one.validate(valid).unwrap().blocks());
    assert!(Arc::ptr_eq(&original, &one.cardinality_plan().unwrap()));
    let two = Validator::from_turtle(&shapes(2)).unwrap();
    assert!(!two.validate(invalid).unwrap().blocks());
    assert!(!Arc::ptr_eq(&original, &two.cardinality_plan().unwrap()));
}

#[test]
fn concurrent_cold_requests_publish_one_plan() {
    let validator = Arc::new(Validator::from_turtle(&shapes(1)).unwrap());
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let validator = Arc::clone(&validator);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                validator.cardinality_plan().unwrap()
            })
        })
        .collect();
    let plans: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert!(plans.windows(2).all(|pair| Arc::ptr_eq(&pair[0], &pair[1])));
}

#[test]
fn cached_plan_does_not_hide_a_poisoned_schema() {
    let validator = Validator::from_turtle(&shapes(1)).unwrap();
    validator.cardinality_plan().unwrap();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = validator.schema.lock().unwrap();
        panic!("poison the compiled schema");
    }));
    assert!(validator.cardinality_plan().is_err());
}
