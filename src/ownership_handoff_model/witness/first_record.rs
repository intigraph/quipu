//! Does the real witness keep the FIRST record of a key?
//!
//! Ownership rests on one property: of two creates of one key, one wins and
//! the other is refused. A server that ignores `If-None-Match` answers both
//! with success and keeps the last body, so two hosts could each believe that
//! they own a store. No reply to an ordinary create shows this. These checks
//! ask the endpoint itself, with probe keys that are never lineage records.
//!
//! A check can show the fault. It cannot prove that there is none: a server
//! may lose a race only under a load or a partition that no probe produces.
use super::Reply;
use super::objects::{Created, Objects};
use ring::rand::{SecureRandom, SystemRandom};
use std::sync::Barrier;

/// Key that every check of one lineage shares. The first check creates it and
/// a sound witness never lets it change, so a start leaves nothing behind.
const FIXED: &str = "first";
/// Concurrent pairs of creates, each on a new key that stays at the witness.
const ROUNDS: usize = 4;

/// Why the property is not established. No body, endpoint or credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotKept {
    /// The witness broke the rule in front of us.
    Broken(&'static str),
    /// A reply was missing or not understood.
    Unknown(&'static str),
}

impl std::fmt::Display for NotKept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Broken(what) => write!(
                f,
                "witness does not keep the first record: {what}; it must refuse a second create \
                 of a key (If-None-Match: *) with 412"
            ),
            Self::Unknown(what) => write!(
                f,
                "it is UNKNOWN whether the witness keeps the first record: {what}"
            ),
        }
    }
}

const ACCEPTED: NotKept = NotKept::Broken("it accepted a second create of the same key");
const CHANGED: NotKept = NotKept::Broken("the first bytes are no longer there");
const NO_READ: NotKept = NotKept::Unknown(
    "the probe key could not be read; check read (s3:GetObject) and conditional create (s3:PutObject) permissions on <prefix>-probe/",
);
const NO_CREATE: NotKept = NotKept::Unknown(
    "a probe create got no clear answer; check conditional create (s3:PutObject) permission on <prefix>-probe/",
);

/// A body that no other probe has: a loser must be told from the winner.
fn body() -> Result<Vec<u8>, NotKept> {
    let mut nonce = [0u8; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| NotKept::Unknown("no random bytes for a probe"))?;
    Ok(format!(
        "{{\"quipu_witness_probe\":1,\"nonce\":\"{}\"}}",
        hex::encode(nonce)
    )
    .into_bytes())
}

fn read(witness: &impl Objects, key: &str) -> Result<Option<Vec<u8>>, NotKept> {
    match witness.probe_get(key) {
        Reply::Ok(found) => Ok(found.map(|o| o.bytes)),
        _ => Err(NO_READ),
    }
}

/// Try to replace the fixed probe key. Safe at every server start: on a sound
/// witness only the first check of a lineage writes, all later ones are
/// refused by the very rule they test. One missing reply is asked again, so
/// that a single slow answer does not refuse a start; every step may repeat.
pub(crate) fn second_create_is_refused(witness: &impl Objects) -> Result<(), NotKept> {
    match try_second_create(witness) {
        Err(NotKept::Unknown(_)) => try_second_create(witness),
        known => known,
    }
}

fn try_second_create(witness: &impl Objects) -> Result<(), NotKept> {
    let first = match read(witness, FIXED)? {
        Some(bytes) => bytes,
        None => {
            let bytes = body()?;
            match witness.probe_create(FIXED, &bytes) {
                Reply::Ok(Created::New) => bytes,
                // Another process created it between the read and the create.
                Reply::Ok(Created::Exists) => read(witness, FIXED)?.ok_or(CHANGED)?,
                _ => return Err(NO_CREATE),
            }
        }
    };
    match witness.probe_create(FIXED, &body()?) {
        Reply::Ok(Created::Exists) => {}
        Reply::Ok(Created::New) => return Err(ACCEPTED),
        _ => return Err(NO_CREATE),
    }
    if read(witness, FIXED)? != Some(first) {
        return Err(CHANGED);
    }
    Ok(())
}

/// The check before an enrollment: the second create, then a few races. It
/// leaves [`ROUNDS`] small keys, because nothing is ever deleted there.
pub(crate) fn before_enrollment(witness: &(impl Objects + Sync)) -> Result<(), NotKept> {
    second_create_is_refused(witness)?;
    let mut run = [0u8; 8];
    SystemRandom::new()
        .fill(&mut run)
        .map_err(|_| NotKept::Unknown("no random bytes for a probe"))?;
    for round in 0..ROUNDS {
        race(witness, &format!("race/{}/{round}", hex::encode(run)))?;
    }
    Ok(())
}

fn race(witness: &(impl Objects + Sync), key: &str) -> Result<(), NotKept> {
    let bodies = [body()?, body()?];
    let start = Barrier::new(bodies.len());
    let replies: Vec<Reply<Created>> = std::thread::scope(|scope| {
        let runs: Vec<_> = bodies
            .iter()
            .map(|bytes| {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    witness.probe_create(key, bytes)
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().unwrap_or(Reply::Unknown))
            .collect()
    });
    let won: Vec<&Vec<u8>> = bodies
        .iter()
        .zip(&replies)
        .filter(|(_, reply)| **reply == Reply::Ok(Created::New))
        .map(|(bytes, _)| bytes)
        .collect();
    match won.as_slice() {
        // The loser may be refused with 412 or, on some servers, with 409.
        // The stored bytes decide.
        [winner] if read(witness, key)?.as_ref() == Some(*winner) => Ok(()),
        [_] => Err(CHANGED),
        [] => Err(NO_CREATE),
        _ => Err(NotKept::Broken(
            "two concurrent creates of one key both won",
        )),
    }
}
