use super::super::{
    MemberRole, MiniForkMember,
    local::{self, MaterializeSpec},
    merge::{self, MergeMode, MergeRequest},
    retire,
    tests::{FROM, Home, LEG, home},
};
use super::*;

fn mini(h: &mut Home, name: &str) -> std::path::PathBuf {
    let path = h._dir.path().join(format!("{name}.db"));
    let spec = MaterializeSpec {
        name: name.into(),
        members: vec![MiniForkMember {
            iri: LEG.into(),
            role: MemberRole::Writable,
        }],
        created_at: FROM.into(),
        base_row_budget: 1000,
    };
    drop(local::materialize_on_legacy(&h.catalog, &mut h.legacy, &spec, &path).unwrap());
    path
}

#[test]
fn listing_covers_all_rows_retired_and_materialized_and_refuses_wrong_scope() {
    let mut h = home();
    let a = mini(&mut h, "a");
    mini(&mut h, "b");
    let id = h.legacy.store_id().unwrap();
    let epoch = h.legacy.log_epoch().unwrap();
    retire::retire_on_legacy(
        &mut h.legacy,
        &a,
        &retire::RetireRequest {
            name: "a",
            reason: retire::RetireReason::Abandoned,
            timestamp: FROM,
        },
    )
    .unwrap();
    let rows = list(&h.legacy, &id, &epoch).unwrap();
    assert!(rows.complete && !rows.truncated && rows.lifecycle_complete);
    assert_eq!(rows.total, 2);
    assert_eq!(rows.registrations[0].state, "retired");
    assert_eq!(rows.registrations[1].state, "materialized");
    assert_eq!(rows.registrations[1].entry.base.store_id, id);
    assert!(list(&h.legacy, "another-owner", &epoch).is_err());
    assert!(list(&h.legacy, &id, "another-epoch").is_err());
}

#[test]
fn lease_expiry_and_stale_token_cannot_release_successor() {
    let mut h = home();
    mini(&mut h, "a");
    let id = h.legacy.store_id().unwrap();
    let epoch = h.legacy.log_epoch().unwrap();
    let at = now().unwrap();
    let first = acquire_at(&mut h.legacy, &id, &epoch, "a", "one", 10, at).unwrap();
    assert!(acquire_at(&mut h.legacy, &id, &epoch, "a", "two", 10, at + 9).is_err());
    let next = acquire_at(&mut h.legacy, &id, &epoch, "a", "two", 30, at + 10).unwrap();
    assert_ne!(first.token, next.token);
    assert!(hold(&mut h.legacy, &id, &epoch, "a", &first.token).is_err());
    hold(&mut h.legacy, &id, &epoch, "a", &next.token).unwrap();
    assert!(check(&h.legacy, "a").is_ok());
    assert!(acquire(&mut h.legacy, "wrong-owner", &epoch, "a", "one", 30).is_err());
}

#[test]
fn expired_lease_allows_merge_and_listing_keeps_last_receipt() {
    let mut h = home();
    let path = mini(&mut h, "a");
    let id = h.legacy.store_id().unwrap();
    let epoch = h.legacy.log_epoch().unwrap();
    acquire_at(
        &mut h.legacy,
        &id,
        &epoch,
        "a",
        "expired",
        1,
        now().unwrap() - 2,
    )
    .unwrap();
    merge::merge_on_legacy(
        &h.catalog,
        &mut h.legacy,
        &path,
        &MergeRequest {
            name: "a",
            mode: MergeMode::Atomic,
            decided: None,
            timestamp: FROM,
            actor: None,
        },
    )
    .unwrap();
    let listing = list(&h.legacy, &id, &epoch).unwrap();
    assert_eq!(listing.registrations[0].state, "merged");
    assert!(listing.registrations[0].last_receipt.is_some());
}

#[test]
fn legacy_missing_materialization_evidence_remains_unknown_after_new_registration() {
    let mut h = home();
    mini(&mut h, "a");
    h.legacy
        .conn
        .execute("DELETE FROM mini_materializations WHERE name='a'", [])
        .unwrap();
    h.legacy
        .conn
        .execute("DELETE FROM mini_registration_receipts WHERE name='a'", [])
        .unwrap();
    mini(&mut h, "b");
    let listing = list(
        &h.legacy,
        &h.legacy.store_id().unwrap(),
        &h.legacy.log_epoch().unwrap(),
    )
    .unwrap();
    assert!(listing.complete);
    assert!(!listing.lifecycle_complete);
    assert_eq!(listing.registrations[0].state, "unknown");
    assert_eq!(listing.registrations[1].state, "materialized");
}

#[test]
fn racing_recoverers_have_exactly_one_winner() {
    let mut h = home();
    mini(&mut h, "a");
    let path = h._dir.path().join("legacy.db");
    let id = h.legacy.store_id().unwrap();
    let epoch = h.legacy.log_epoch().unwrap();
    let stores = [
        Store::open(path.to_str().unwrap()).unwrap(),
        Store::open(path.to_str().unwrap()).unwrap(),
    ];
    let barrier = std::sync::Barrier::new(2);
    let wins = std::thread::scope(|scope| {
        let handles: Vec<_> = stores
            .into_iter()
            .enumerate()
            .map(|(i, mut store)| {
                let (id, epoch, barrier) = (&id, &epoch, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    acquire(&mut store, id, epoch, "a", &i.to_string(), 30).is_ok()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| usize::from(h.join().unwrap()))
            .sum::<usize>()
    });
    assert_eq!(wins, 1);
}

#[test]
fn original_owner_merge_refuses_while_fenced_and_retire_releases() {
    let mut h = home();
    let path = mini(&mut h, "a");
    let id = h.legacy.store_id().unwrap();
    let epoch = h.legacy.log_epoch().unwrap();
    acquire(&mut h.legacy, &id, &epoch, "a", "recoverer", 30).unwrap();
    let head = h.legacy.latest_tx_id().unwrap();
    let error = merge::merge_on_legacy(
        &h.catalog,
        &mut h.legacy,
        &path,
        &MergeRequest {
            name: "a",
            mode: MergeMode::Atomic,
            decided: None,
            timestamp: FROM,
            actor: Some("original"),
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("recovery-fenced"), "{error}");
    assert_eq!(h.legacy.latest_tx_id().unwrap(), head);
    assert!(retire::verify_receipts(&h.legacy, "a").unwrap().is_empty());
    retire::retire_on_legacy(
        &mut h.legacy,
        &path,
        &retire::RetireRequest {
            name: "a",
            reason: retire::RetireReason::Abandoned,
            timestamp: FROM,
        },
    )
    .unwrap();
    assert!(check(&h.legacy, "a").is_ok());
}
