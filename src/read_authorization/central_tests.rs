use super::*;
use crate::read_authorization::{OwnerReadPolicy, ReadIdentity};

fn who(class: &str, principal: &str, credential: Option<&str>) -> Identity {
    Identity {
        principal: principal.into(),
        credential_id: credential.map(Into::into),
        auth_class: class.into(),
        attestation: Default::default(),
    }
}

fn graphs() -> BTreeSet<String> {
    ["urn:quipu:graph:root", "urn:seeds:project"]
        .into_iter()
        .map(Into::into)
        .collect()
}

#[test]
fn only_full_central_readers_carry_authority() {
    for class in ["named_bearer", "legacy_shared_bearer"] {
        let read = AuthorizedRead::for_central_reader(
            &who(class, "urn:crew:a", Some("a")),
            graphs(),
            10,
            40,
        )
        .unwrap_or_else(|_| panic!("{class} carries"));
        assert_eq!(read.graphs, graphs(), "exactly the planned graphs");
        assert_eq!(read.operation, ReadOperation::Query);
        assert_eq!(read.expiry, 40, "the request deadline");
    }
    for class in ["scoped_named_bearer", "attested", "anonymous", ""] {
        assert!(
            AuthorizedRead::for_central_reader(&who(class, "urn:x", Some("x")), graphs(), 10, 40)
                .is_err(),
            "{class} must not carry"
        );
    }
    let crew = who("named_bearer", "urn:crew:a", Some("a"));
    assert!(
        AuthorizedRead::for_central_reader(&who("named_bearer", "", Some("a")), graphs(), 10, 40)
            .is_err()
    );
    assert!(AuthorizedRead::for_central_reader(&crew, BTreeSet::new(), 10, 40).is_err());
    assert!(AuthorizedRead::for_central_reader(&crew, graphs(), 40, 40).is_err());
}

#[test]
fn recheck_requires_the_same_current_central_reader() {
    let crew = who("named_bearer", "urn:crew:a", Some("a"));
    let read = AuthorizedRead::for_central_reader(&crew, graphs(), 10, 40).unwrap();
    assert!(read.recheck_central(Some(&crew), 20).is_ok());
    assert!(read.recheck_central(None, 20).is_err(), "identity gone");
    assert!(
        read.recheck_central(Some(&who("named_bearer", "urn:crew:b", Some("b"))), 20)
            .is_err()
    );
    assert!(
        read.recheck_central(
            Some(&who("named_bearer", "urn:crew:a", Some("rotated"))),
            20
        )
        .is_err()
    );
    assert!(
        read.recheck_central(
            Some(&who("scoped_named_bearer", "urn:crew:a", Some("a"))),
            20
        )
        .is_err()
    );
    assert!(
        read.recheck_central(Some(&crew), 40).is_err(),
        "deadline passed"
    );
    assert!(
        read.recheck_central(Some(&crew), 9).is_err(),
        "clock went backwards"
    );
    let shared = who("legacy_shared_bearer", "urn:shared", None);
    let read = AuthorizedRead::for_central_reader(&shared, graphs(), 10, 40).unwrap();
    assert!(read.recheck_central(Some(&shared), 20).is_ok());
}

#[test]
fn central_and_policy_authority_never_substitute_for_each_other() {
    assert!(
        !CENTRAL_READER_DIGEST.chars().all(|c| c.is_ascii_hexdigit()),
        "the sentinel can never equal a SHA-256 hex policy digest"
    );
    let policy = OwnerReadPolicy::open(":memory:", "urn:principal:owner")
        .unwrap()
        .snapshot()
        .unwrap();
    assert_ne!(policy.digest, CENTRAL_READER_DIGEST);
    let crew = who("named_bearer", "urn:crew:a", Some("a"));
    let central = AuthorizedRead::for_central_reader(&crew, graphs(), 10, 40).unwrap();
    let identity = ReadIdentity::from_verified_request(&crew, 20).unwrap();
    assert!(
        central.recheck(&policy, &identity, 20).is_err(),
        "central never passes a policy recheck"
    );
    let policy_read = AuthorizedRead {
        store_wide_shapes: Default::default(),
        digest: policy.digest.clone(),
        ..AuthorizedRead::for_central_reader(&crew, graphs(), 10, 40).unwrap()
    };
    assert!(
        policy_read.recheck_central(Some(&crew), 20).is_err(),
        "policy never passes a central recheck"
    );
}
