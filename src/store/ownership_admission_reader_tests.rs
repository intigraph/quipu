//! A pool reader opened beside a writer holds that writer's admission, and no
//! other handle does. The replication stream is what reads through it.
use super::*;
use crate::asof_share::CutError;
use crate::replicate_source::{Session, StreamRequest};
use crate::signing::SigningIdentity;
use crate::store::ownership::OwnershipState;

fn stream(store: &Store) -> std::result::Result<Session, CutError> {
    let request: StreamRequest = serde_json::from_value(serde_json::json!({
        "graphs": ["ROOT"], "since": 0, "expected_store_id": store.store_id().unwrap(),
    }))
    .unwrap();
    let key = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new());
    let key = ring::signature::Ed25519KeyPair::from_pkcs8(key.unwrap().as_ref()).unwrap();
    let identity = std::sync::Arc::new(SigningIdentity::new(key, "quipu"));
    Session::open(store, &request, "session".into(), identity).map(|(session, _)| session)
}

fn refuses_unadmitted(store: &Store, why: &str) {
    assert!(store.ownership_state().is_err(), "{why}: state");
    match stream(store) {
        Err(CutError::Refused(Error::PolicyDenied(message))) => {
            assert!(message.contains("enrolled startup"), "{why}: {message}");
        }
        Err(other) => panic!("{why}: {other:?}"),
        Ok(_) => panic!("{why}: a stream opened"),
    }
}

#[test]
fn a_pool_reader_streams_under_the_writers_admission_until_it_is_revoked() {
    let f = Fixture::with_setup(|db| {
        write(&mut Store::open(db).unwrap(), "one").unwrap();
    });
    let path = f.db.to_str().unwrap();
    let writer = f.open().unwrap();
    let reader = writer.open_pool_reader(path).unwrap();
    assert_eq!(reader.ownership_state().unwrap(), OwnershipState::Inactive);
    let mut session = stream(&reader).unwrap();
    assert!(!session.poll(&reader, 10, None).unwrap().0.is_empty());

    // The journal withdraws the admission in the middle of the stream.
    let journal = fs::read(&f.journal).unwrap();
    fs::write(&f.journal, b"withdrawn\n").unwrap();
    assert!(session.poll(&reader, 10, None).is_err(), "an open stream");
    refuses_unadmitted(&reader, "revoked reader");
    // One admission: the writer lost it too, and old bytes do not revive it.
    fs::write(&f.journal, journal).unwrap();
    assert!(session.poll(&reader, 10, None).is_err(), "restored journal");
    refuses_unadmitted(&reader, "restored journal");
    assert!(writer.ensure_ownership_writable().is_err(), "the writer");
}

#[test]
fn a_reader_beside_an_unadmitted_handle_gains_nothing() {
    let f = Fixture::new();
    let path = f.db.to_str().unwrap();
    let unadmitted = Store::open_read_only(path).unwrap();
    let reader = unadmitted.open_pool_reader(path).unwrap();
    refuses_unadmitted(&reader, "reader of an unadmitted handle");
}

#[test]
fn an_admitted_writer_opens_no_reader_of_another_file() {
    let (f, other) = (Fixture::new(), Fixture::new());
    let writer = f.open().unwrap();
    let error = writer
        .open_pool_reader(other.db.to_str().unwrap())
        .err()
        .expect("a reader of another file");
    assert!(error.to_string().contains("the same file"), "{error}");
    refuses_unadmitted(
        &Store::open_read_only(other.db.to_str().unwrap()).unwrap(),
        "the other file",
    );
}

#[test]
fn an_unenrolled_store_streams_from_its_pool_reader_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plain.db");
    let path = path.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    write(&mut writer, "one").unwrap();
    let reader = writer.open_pool_reader(path).unwrap();
    assert!(reader.ownership_fence.is_none(), "nothing to share");
    let mut session = stream(&reader).unwrap();
    assert!(!session.poll(&reader, 10, None).unwrap().0.is_empty());
}
