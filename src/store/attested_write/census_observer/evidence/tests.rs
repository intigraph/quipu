use super::*;

pub(super) fn binding() -> Binding {
    Binding {
        scope: Scope {
            store: "fixture-store".into(),
            epoch: "fixture-epoch".into(),
            graph: "urn:fixture:graph".into(),
            principal: "fixture-principal".into(),
            route: "fixture-route".into(),
            enrollment: 3,
            source_revision: [1; 32],
        },
        profile: Profile {
            digest: [2; 32],
            generation: 5,
            applicability: [3; 32],
        },
        reservation: [4; 32],
        head: [5; 32],
    }
}

pub(super) fn slot(binding: &Binding) -> Slot {
    Slot {
        graph: binding.scope.graph.clone(),
        entity: "urn:fixture:entity".into(),
        predicate: "urn:fixture:predicate".into(),
        class: "urn:fixture:class".into(),
        ontology: "urn:fixture:ontology".into(),
        profile: binding.profile.clone(),
        bound: Bound::Known(None),
        base: b"old".to_vec(),
        preimage: b"current".to_vec(),
        delta: b"incoming".to_vec(),
    }
}

#[test]
fn captured_values_are_owned_and_completion_is_consuming() {
    let b = binding();
    let mut slots = vec![slot(&b)];
    let prepared = Prepared::bind(Some(&b), &b, &slots).unwrap();
    slots[0].base[0] = b'X';
    slots[0].preimage.clear();
    slots[0].delta.clear();
    let complete = prepared.finish(Completion::NativeRelease(8));
    assert_eq!(complete.slots[0].base, b"old");
    assert_eq!(complete.slots[0].preimage, b"current");
    assert_eq!(complete.slots[0].delta, b"incoming");
    assert_eq!(complete.completion, Completion::NativeRelease(8));
    assert_eq!(complete.binding, b);
}

#[test]
fn every_identity_component_is_bound_to_actual_reservation() {
    let b = binding();
    let mut wrong = Vec::new();
    let mut v = b.clone();
    v.scope.store.push('x');
    wrong.push(v);
    let mut v = b.clone();
    v.scope.epoch.push('x');
    wrong.push(v);
    let mut v = b.clone();
    v.scope.graph.push('x');
    wrong.push(v);
    let mut v = b.clone();
    v.scope.principal.push('x');
    wrong.push(v);
    let mut v = b.clone();
    v.scope.route.push('x');
    wrong.push(v);
    let mut v = b.clone();
    v.scope.enrollment += 1;
    wrong.push(v);
    let mut v = b.clone();
    v.scope.source_revision[0] += 1;
    wrong.push(v);
    let mut v = b.clone();
    v.reservation[0] += 1;
    wrong.push(v);
    let mut v = b.clone();
    v.head[0] += 1;
    wrong.push(v);
    let mut v = b.clone();
    v.profile.generation += 1;
    wrong.push(v);
    for other in wrong {
        assert_eq!(
            Prepared::bind(Some(&b), &other, &[slot(&b)]).unwrap_err(),
            Refusal::BindingMismatch
        );
    }
}

#[test]
fn missing_base_and_empty_identity_never_classify() {
    let b = binding();
    assert_eq!(
        Prepared::bind(None, &b, &[slot(&b)]).unwrap_err(),
        Refusal::MissingBase
    );
    for index in 0..5 {
        let mut b = b.clone();
        match index {
            0 => b.scope.store.clear(),
            1 => b.scope.graph.clear(),
            2 => b.scope.epoch.clear(),
            3 => b.scope.principal.clear(),
            _ => b.scope.route.clear(),
        }
        assert_eq!(
            Prepared::bind(Some(&b), &b, &[slot(&b)]).unwrap_err(),
            Refusal::MissingIdentity
        );
    }
}

#[test]
fn reload_and_changed_applicability_with_same_shape_bytes_refuse() {
    let b = binding();
    for changed_applicability in [false, true] {
        let mut s = slot(&b);
        if changed_applicability {
            s.profile.applicability[0] += 1;
        } else {
            s.profile.generation += 1;
        }
        assert_eq!(
            Prepared::bind(Some(&b), &b, &[s]).unwrap_err(),
            Refusal::ProfileMismatch
        );
    }
}

#[test]
fn unknown_bound_is_not_known_unbounded_and_missing_mapping_refuses() {
    let b = binding();
    let mut s = slot(&b);
    assert!(Prepared::bind(Some(&b), &b, &[s.clone()]).is_ok());
    s.bound = Bound::Unknown;
    assert_eq!(
        Prepared::bind(Some(&b), &b, &[s]).unwrap_err(),
        Refusal::UnknownBound
    );
    for field in 0..5 {
        let mut s = slot(&b);
        match field {
            0 => s.graph.push('x'),
            1 => s.entity.clear(),
            2 => s.predicate.clear(),
            3 => s.class.clear(),
            _ => s.ontology.clear(),
        }
        assert_eq!(
            Prepared::bind(Some(&b), &b, &[s]).unwrap_err(),
            Refusal::MissingMapping
        );
    }
}

#[test]
fn separate_budgets_reject_whole_batch_and_duplicate_slots() {
    let b = binding();
    let mut s = slot(&b);
    s.base = vec![0; MAX_OWNED_BYTES - s.preimage.len() - s.delta.len()];
    assert!(Prepared::bind(Some(&b), &b, &[s.clone()]).is_ok());
    s.delta.push(0);
    assert_eq!(
        Prepared::bind(Some(&b), &b, &[s]).unwrap_err(),
        Refusal::Budget
    );
    let mut s = slot(&b);
    s.ontology = "x".repeat(MAX_METADATA_BYTES);
    assert_eq!(
        Prepared::bind(Some(&b), &b, &[s]).unwrap_err(),
        Refusal::Budget
    );
    assert_eq!(
        Prepared::bind(Some(&b), &b, &vec![slot(&b); MAX_SLOTS + 1]).unwrap_err(),
        Refusal::Budget
    );
    assert_eq!(
        Prepared::bind(Some(&b), &b, &[slot(&b), slot(&b)]).unwrap_err(),
        Refusal::DuplicateSlot
    );
}

#[test]
fn nonpositive_release_is_unknown_other_native_outcomes_stay_distinct() {
    let b = binding();
    for (given, expected) in [
        (Completion::NativeRelease(0), Completion::Unknown),
        (Completion::NativeRelease(-1), Completion::Unknown),
        (Completion::Unknown, Completion::Unknown),
        (Completion::RolledBack, Completion::RolledBack),
        (Completion::NoData, Completion::NoData),
    ] {
        assert_eq!(
            Prepared::bind(Some(&b), &b, &[slot(&b)])
                .unwrap()
                .finish(given)
                .completion,
            expected
        );
    }
}
