use super::*;

pub(super) fn second_request(
    store: &mut Store,
    grant: &Grant,
    proposals: &[Proposal],
) -> (Grant, Vec<Proposal>) {
    let replace = |s: String| s.replace("requests/proof", "requests/second");
    let mut second: Grant =
        serde_json::from_str(&replace(serde_json::to_string(grant).unwrap())).unwrap();
    second.id = "second-request".into();
    second.proposal_sha256 = second.pattern.as_ref().unwrap().digest().unwrap();
    let proposals: Vec<Proposal> =
        serde_json::from_str(&replace(serde_json::to_string(proposals).unwrap())).unwrap();
    let pin = &second.pattern.as_ref().unwrap().request;
    for e in [&pin.head, &pin.manifest] {
        let value = match e.o.as_ref().unwrap() {
            TypedValue::Int(i) => Value::Int(*i),
            TypedValue::Str(s) => Value::Str(s.clone()),
            TypedValue::Iri(_) => unreachable!(),
        };
        set(store, &e.graph, &e.s, &e.p, None, value);
    }
    (second, proposals)
}

#[test]
fn gateway_requests_consume_independently_and_replay_refuses() {
    let auth = Authenticator::es256();
    let (mut store, first, proposals) = pattern_fixture(&auth);
    let (second, other) = second_request(&mut store, &first, &proposals);
    store
        .attest_gateway_grant_apply(&second, Some(&other[1]))
        .unwrap();
    let mut duplicate = first.clone();
    duplicate.id = "duplicate-request".into();
    assert!(
        store
            .attest_gateway_grant_apply(&duplicate, Some(&proposals[0]))
            .is_err()
    );
    let a = with_identity(Some(identity()), || store.attest_challenge(&proposals[0])).unwrap();
    let b = with_identity(Some(identity()), || store.attest_challenge(&other[1])).unwrap();
    for (count, c) in [(1, &a), (2, &b)] {
        with_identity(Some(identity()), || {
            store.attest_commit(&c.nonce, &sign(&auth, c, count).as_assertion())
        })
        .unwrap();
        assert!(store.attest_verify_receipt(&c.nonce).unwrap());
        assert!(with_identity(Some(identity()), || store.attest_challenge(&c.proposal)).is_err());
        assert!(
            with_identity(Some(identity()), || store
                .attest_commit(&c.nonce, &sign(&auth, c, count).as_assertion()))
            .is_err()
        );
    }
}

#[test]
fn gateway_request_revocation_leaves_other_request_usable() {
    let auth = Authenticator::es256();
    let (mut store, mut first, proposals) = pattern_fixture(&auth);
    let (second, other) = second_request(&mut store, &first, &proposals);
    store
        .attest_gateway_grant_apply(&second, Some(&other[1]))
        .unwrap();
    first.revision += 1;
    first.revoked = true;
    store.attest_gateway_grant_apply(&first, None).unwrap();
    assert!(with_identity(Some(identity()), || store.attest_challenge(&proposals[0])).is_err());
    let c = with_identity(Some(identity()), || store.attest_challenge(&other[1])).unwrap();
    with_identity(Some(identity()), || {
        store.attest_commit(&c.nonce, &sign(&auth, &c, 1).as_assertion())
    })
    .unwrap();
}

#[test]
fn gateway_lifetime_cap_is_enforced_at_apply_challenge_and_commit() {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let p = proposal("cap-proof");
    let mut g = grant(&store, &p);
    g.valid_until = g.valid_from + 900;
    store.attest_gateway_grant_apply(&g, Some(&p)).unwrap();
    g.revision += 1;
    g.valid_until = g.valid_from + 901;
    assert!(store.attest_gateway_grant_apply(&g, Some(&p)).is_err());
    for cap in [0, 604801, u64::MAX] {
        assert!(store.set_attest_gateway_max_lifetime_secs(cap).is_err());
    }
    store.set_attest_gateway_max_lifetime_secs(604800).unwrap();
    store.attest_gateway_grant_apply(&g, Some(&p)).unwrap();
    store.set_attest_gateway_max_lifetime_secs(900).unwrap();
    assert!(with_identity(Some(identity()), || store.attest_challenge(&p)).is_err());
    store.set_attest_gateway_max_lifetime_secs(901).unwrap();
    let c = with_identity(Some(identity()), || store.attest_challenge(&p)).unwrap();
    store.set_attest_gateway_max_lifetime_secs(900).unwrap();
    assert!(
        with_identity(Some(identity()), || store
            .attest_commit(&c.nonce, &sign(&auth, &c, 1).as_assertion()))
        .is_err()
    );
    assert!(store.attest_receipt(&c.nonce).unwrap().is_none());
}

#[test]
fn gateway_pattern_cannot_outlive_manifest() {
    let auth = Authenticator::es256();
    let (mut store, mut grant, proposals) = pattern_fixture(&auth);
    let expires = grant.valid_until - 1;
    let pattern = grant.pattern.as_mut().unwrap();
    let Some(TypedValue::Str(raw)) = &mut pattern.request.manifest.o else {
        unreachable!()
    };
    *raw = raw.replace("2000000000", &expires.to_string());
    grant.proposal_sha256 = pattern.digest().unwrap();
    grant.revision += 1;
    assert!(
        store
            .attest_gateway_grant_apply(&grant, Some(&proposals[0]))
            .is_err()
    );
    assert!(grant.validate().is_err());
    grant.valid_until = expires;
    grant.validate().unwrap();
}

#[test]
fn gateway_request_index_migrates_without_rewriting_retained_rows() {
    let auth = Authenticator::es256();
    let (store, grant, _) = pattern_fixture(&auth);
    let before: String = store
        .conn
        .query_row("SELECT payload FROM attest_gateway_grants", [], |r| {
            r.get(0)
        })
        .unwrap();
    store
        .conn
        .execute_batch("DROP INDEX attest_gateway_request")
        .unwrap();
    Store::migrate_attested_write(&store.conn).unwrap();
    Store::migrate_attested_write(&store.conn).unwrap();
    assert_eq!(
        before,
        store
            .conn
            .query_row::<String, _, _>("SELECT payload FROM attest_gateway_grants", [], |r| r
                .get(0))
            .unwrap()
    );
    assert_eq!(
        store.attest_gateway_grant_status(&grant.id).unwrap(),
        Some(grant)
    );
    let plan: String = store.conn.query_row("EXPLAIN QUERY PLAN SELECT payload FROM attest_gateway_grants WHERE principal=?1 AND credential_id=?2 AND COALESCE(json_extract(payload,'$.pattern.request.head.s'),'')=?3 AND COALESCE(json_extract(payload,'$.pattern.request.head.o.value'),0)=?4 AND revoked=0 AND valid_until>?5 AND id<>?6 LIMIT 2", params!["p","c","r",1,0,""], |r| r.get(3)).unwrap();
    assert!(plan.contains("attest_gateway_request"), "{plan}");
    assert!(!plan.contains("SCAN"), "{plan}");
}

#[test]
fn gateway_exact_grants_remain_exclusive_with_patterns() {
    let auth = Authenticator::es256();
    let (mut store, pattern, proposals) = pattern_fixture(&auth);
    let mut exact = pattern.clone();
    exact.id = "exact-proposal".into();
    exact.pattern = None;
    exact.proposal_sha256 = proposal_digest(&proposals[0]).unwrap();
    assert!(
        store
            .attest_gateway_grant_apply(&exact, Some(&proposals[0]))
            .is_err()
    );
    let mut revoked = pattern.clone();
    revoked.revoked = true;
    revoked.revision += 1;
    store.attest_gateway_grant_apply(&revoked, None).unwrap();
    store
        .attest_gateway_grant_apply(&exact, Some(&proposals[0]))
        .unwrap();
    let mut next = pattern.clone();
    next.id = "new-pattern".into();
    assert!(
        store
            .attest_gateway_grant_apply(&next, Some(&proposals[0]))
            .is_err()
    );
    let mut duplicate = exact.clone();
    duplicate.id = "duplicate-exact".into();
    assert!(
        store
            .attest_gateway_grant_apply(&duplicate, Some(&proposals[0]))
            .is_err()
    );
}

#[test]
fn gateway_duplicate_request_rows_refuse_at_use() {
    let auth = Authenticator::es256();
    let (mut store, mut grant, proposals) = pattern_fixture(&auth);
    grant.id = "unexpected-duplicate".into();
    let payload = serde_json::to_string(&grant).unwrap();
    store.conn.execute("INSERT INTO attest_gateway_grants SELECT ?1,revision,principal,credential_id,proposal_sha256,valid_from,valid_until,revoked,?2 FROM attest_gateway_grants", params![grant.id,payload]).unwrap();
    assert!(with_identity(Some(identity()), || store.attest_challenge(&proposals[0])).is_err());
    let nonces: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(nonces, 0);
}
