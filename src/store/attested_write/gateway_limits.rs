//! What the limit of open challenges does to a signer, and how long a question
//! stays signable. Synthetic keys and scratch stores only.
use super::reopen::{ask, commit, count, expire, receipts};
use super::*;

const BOUND: usize = 16;
const DAY: u64 = 24 * 60 * 60;

/// Seconds the refusal of a full set asks to wait.
fn wait(refusal: Result<Challenge>) -> i64 {
    let text = refusal.unwrap_err().to_string();
    let (_, rest) = text
        .split_once("too many open challenges for this grant; retry in ")
        .unwrap_or_else(|| panic!("{text}"));
    rest.split_once(" seconds").unwrap().0.parse().unwrap()
}

/// Somebody who reaches the gateway can keep every place taken and so delay the
/// signer. That is all: they cannot sign, change or use up the question, and it
/// is signable again when the challenges end.
#[test]
fn gateway_full_limit_delays_the_signer_and_forges_nothing() {
    let auth = Authenticator::es256();
    let stranger = Authenticator::es256();
    let (mut store, _, proposals) = pattern_fixture(&auth);
    let mut signatures = 0;
    let mut taken = Vec::new();
    for round in 0..3 {
        taken = (0..BOUND)
            .map(|_| ask(&mut store, &proposals[1]).unwrap())
            .collect::<Vec<_>>();
        let time = now().unwrap();
        assert!(taken.iter().all(|c| c.expires_at <= time + CHALLENGE_SECS));
        // The signer is refused clearly, and asking again does not extend it.
        for _ in 0..3 {
            let seconds = wait(ask(&mut store, &proposals[0]));
            assert!((1..=CHALLENGE_SECS).contains(&seconds), "{seconds}");
        }
        assert_eq!(
            count(&store, "SELECT COUNT(*) FROM attest_gateway_uses"),
            BOUND as i64
        );
        // Open challenges give the stranger nothing to sign with.
        for challenge in &taken {
            signatures += 1;
            assert!(commit(&mut store, &stranger, challenge, signatures).is_err());
        }
        assert_eq!(receipts(&store), 0);
        // Their life time passes; before the last round they are asked for again.
        if round < 2 {
            for challenge in &taken {
                expire(&store, challenge);
            }
        }
    }
    for challenge in &taken {
        expire(&store, challenge);
    }
    let mine = ask(&mut store, &proposals[0]).unwrap();
    // Taking the other places again does not touch the challenge on the screen.
    let again: Vec<_> = (1..BOUND)
        .map(|_| ask(&mut store, &proposals[1]).unwrap())
        .collect();
    wait(ask(&mut store, &proposals[1]));
    // A signature for one challenge does not count for another.
    let signed = sign(&auth, &mine, 1);
    assert!(
        with_identity(Some(identity()), || store
            .attest_commit(&again[0].nonce, &signed.as_assertion()))
        .is_err()
    );
    let receipt = commit(&mut store, &auth, &mine, 1).unwrap();
    assert_eq!(receipt.challenge.proposal, proposals[0]);
    assert!(store.attest_verify_receipt(&mine.nonce).unwrap());
    let landed = store.latest_tx_id().unwrap();
    // It counts once, also against challenges that are still open.
    assert!(commit(&mut store, &auth, &mine, 2).is_err());
    for challenge in &again {
        refused(commit(&mut store, &auth, challenge, 2), "already signed");
    }
    refused(ask(&mut store, &proposals[1]), "already signed");
    assert_eq!(store.latest_tx_id().unwrap(), landed);
    assert_eq!(receipts(&store), 1);
}

#[test]
fn gateway_question_is_signable_again_days_later() {
    let auth = Authenticator::es256();
    let (mut store, mut grant, proposals) = pattern_fixture(&auth);
    store.set_attest_gateway_max_lifetime_secs(7 * DAY).unwrap();
    // Day 5.9 of a question that is open for six days.
    grant.revision += 1;
    grant.valid_from = crate::time::epoch_secs() - 59 * DAY / 10;
    grant.valid_until = grant.valid_from + 6 * DAY;
    store
        .attest_gateway_grant_apply(&grant, Some(&proposals[0]))
        .unwrap();
    let dismissed = ask(&mut store, &proposals[0]).unwrap();
    expire(&store, &dismissed);
    refused(
        commit(&mut store, &auth, &dismissed, 1),
        "expired challenge",
    );
    let retry = ask(&mut store, &proposals[0]).unwrap();
    commit(&mut store, &auth, &retry, 1).unwrap();
    refused(ask(&mut store, &proposals[0]), "already signed");
    assert_eq!(receipts(&store), 1);
}

#[test]
fn gateway_raised_cap_does_not_bring_back_a_withdrawn_question() {
    let auth = Authenticator::es256();
    let (mut store, mut grant, proposals) = pattern_fixture(&auth);
    let open = ask(&mut store, &proposals[0]).unwrap();
    grant.revision += 1;
    grant.revoked = true;
    store.attest_gateway_grant_apply(&grant, None).unwrap();
    store.set_attest_gateway_max_lifetime_secs(7 * DAY).unwrap();
    assert!(ask(&mut store, &proposals[0]).is_err());
    assert!(commit(&mut store, &auth, &open, 1).is_err());
    // The longer life time needs a higher revision, like any other change.
    grant.revoked = false;
    grant.valid_until = grant.valid_from + 6 * DAY;
    assert!(
        store
            .attest_gateway_grant_apply(&grant, Some(&proposals[0]))
            .is_err()
    );
    assert!(ask(&mut store, &proposals[0]).is_err());
    grant.revision += 1;
    store
        .attest_gateway_grant_apply(&grant, Some(&proposals[0]))
        .unwrap();
    assert!(commit(&mut store, &auth, &open, 1).is_err());
    let fresh = ask(&mut store, &proposals[0]).unwrap();
    commit(&mut store, &auth, &fresh, 1).unwrap();
    assert_eq!(receipts(&store), 1);
}
