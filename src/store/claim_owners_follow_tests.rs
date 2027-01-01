//! A follower of a source whose values have several owners.
//!
//! Every way a follower can be fed is driven beside the source: `/changes`
//! pages and the signed stream, each kept up step by step and each started
//! late from transaction 0, a child of a relay, and an as-of share taken
//! mid-run plus its tail. After every step each must show the statements the
//! source shows, now and at every earlier valid time, and the source must
//! still serve every earlier transaction exactly as it did before.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ring::signature::Ed25519KeyPair;
use serde_json::{Value as Json, json};

use crate::applier::{Applier, Outcome, Stop};
use crate::episode::{Episode, ingest_episode};
use crate::replicate_source::{Session, StreamRequest};
use crate::signing::SigningIdentity;
use crate::store::changes::Capture;
use crate::store::{Datum, Store};
use crate::types::{Op, Value};

const GRAPH: &str = "urn:graph:owned";
const SHARED: &str = "share and tail";

fn at(step: usize) -> String {
    format!("2026-12-01T00:{:02}:{:02}Z", step / 60, step % 60)
}

fn identity() -> Arc<SigningIdentity> {
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    Arc::new(SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    ))
}

/// Every claim a store holds, as its valid time and resolved text.
struct Claims(Vec<(String, Option<String>, String)>);

impl Claims {
    fn of(store: &Store) -> Self {
        type Row = (i64, i64, Vec<u8>, i64, String, Option<String>);
        let mut stmt = store
            .conn
            .prepare("SELECT e, a, v, g, valid_from, valid_to FROM facts WHERE op = 1")
            .unwrap();
        let rows: Vec<Row> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let claim = |(e, a, v, g, from, to): Row| {
            let value = match Value::from_bytes(&v).unwrap() {
                Value::Ref(id) => store.resolve(id).unwrap(),
                other => format!("{other:?}"),
            };
            let graph = if g == 0 {
                "ROOT".into()
            } else {
                store.resolve(g).unwrap()
            };
            let (e, a) = (store.resolve(e).unwrap(), store.resolve(a).unwrap());
            (from, to, format!("{graph} {e} {a} {value}"))
        };
        Self(rows.into_iter().map(claim).collect())
    }

    /// Statements valid now (`None`) or at a time.
    fn at(&self, valid: Option<&str>) -> BTreeSet<&str> {
        self.0
            .iter()
            .filter(|(from, to, _)| match (valid, to) {
                (None, to) => to.is_none(),
                (Some(at), to) => from.as_str() <= at && to.as_deref().is_none_or(|to| to > at),
            })
            .map(|(_, _, text)| text.as_str())
            .collect()
    }
}

fn visible(store: &Store, valid_at: Option<&str>) -> BTreeSet<String> {
    let claims = Claims::of(store);
    claims.at(valid_at).into_iter().map(Into::into).collect()
}

fn accepted(outcome: &Outcome) {
    assert!(
        matches!(
            outcome,
            Outcome::Applied { .. }
                | Outcome::Idle
                | Outcome::Duplicate
                | Outcome::SessionOpened { .. }
                | Outcome::CoverageAdvanced { .. }
                | Outcome::Bootstrapped { .. }
        ),
        "{outcome:?}"
    );
}

/// A follower fed by `/changes` pages of `max_txs` transactions.
struct Pages(Store, Applier);

impl Pages {
    fn new() -> Self {
        let store = Store::open_in_memory().unwrap();
        let applier = Applier::open(&store).unwrap();
        Self(store, applier)
    }

    fn catch_up(&mut self, source: &Store, max_txs: usize) {
        let mut since = self.1.progress().map_or(0, |p| p.source_tx);
        loop {
            let page = source
                .changes_after(since, max_txs, Capture::OldAndNewValues, None)
                .unwrap();
            if page.next_tx == since {
                break;
            }
            since = page.next_tx;
            let data = page.to_json().to_string();
            accepted(
                &self
                    .1
                    .apply_frame(&mut self.0, "quipu.changes", &data, 1)
                    .unwrap(),
            );
        }
    }
}

/// A follower fed by the signed replication stream.
struct Stream(Store, Applier, Session);

impl Stream {
    fn new(source: &Store, id: &Arc<SigningIdentity>, graph: &str) -> Self {
        let store = Store::open_in_memory().unwrap();
        let applier = Applier::open(&store).unwrap();
        let lineage = source.store_id().unwrap();
        Self::resume((store, applier), source, id, graph, (lineage, 0, false))
    }

    /// A follower of `relay`, which follows a source itself.
    fn child(relay: &Self, id: &Arc<SigningIdentity>, graph: &str) -> Self {
        let store = Store::open_in_memory().unwrap();
        let applier = Applier::open(&store).unwrap();
        let lineage = relay.1.progress().unwrap().source.store_id.clone();
        Self::resume((store, applier), &relay.0, id, graph, (lineage, 0, true))
    }

    fn resume(
        (mut store, mut applier): (Store, Applier),
        source: &Store,
        id: &Arc<SigningIdentity>,
        graph: &str,
        (expected_store_id, since, relay): (String, i64, bool),
    ) -> Self {
        let request = StreamRequest {
            graphs: vec![graph.into()],
            context_graphs: vec![],
            since,
            expected_store_id,
        };
        let opened = if relay {
            let held = [graph.to_string()];
            Session::open_relay(source, &request, (&held, &[]), "s".into(), id.clone())
        } else {
            Session::open(source, &request, "s".into(), id.clone())
        };
        let (session, open) = opened.unwrap();
        applier.trust_stream(&id.public_key_hex(), session.scope());
        accepted(
            &applier
                .apply_frame(&mut store, open.event, &open.data, 1)
                .unwrap(),
        );
        Self(store, applier, session)
    }

    fn catch_up(&mut self, source: &Store, max_txs: usize) {
        loop {
            let (frames, _) = self.2.poll(source, max_txs, None).unwrap();
            if frames.is_empty() {
                break;
            }
            for f in frames {
                accepted(
                    &self
                        .1
                        .apply_frame(&mut self.0, f.event, &f.data, 1)
                        .unwrap(),
                );
            }
        }
    }
}

/// An empty follower bootstrapped from an as-of share of `source` now.
fn from_share(source: &Store, graph: &str, dir: &std::path::Path) -> (Store, Applier) {
    let request = crate::asof_share::Request {
        graphs: vec![graph.into()],
        context_graphs: vec![],
        tx: None,
        expected_store_id: source.store_id().unwrap(),
        destination: Default::default(),
    };
    let limits = crate::asof_share::Limits {
        disk_floor_bytes: 0,
        ..Default::default()
    };
    let spool = dir.join(format!("spool-{}", source.latest_tx_id().unwrap()));
    std::fs::create_dir_all(&spool).unwrap();
    let cut = crate::asof_share::cut(source, &request, &spool, &limits).expect("cut");
    let line = std::fs::read_to_string(&cut.spool).unwrap();
    let records = line.lines().next().map_or(json!([]), |l| {
        serde_json::from_str::<serde_json::Value>(l).unwrap()["records"].clone()
    });
    let mut store = Store::open_in_memory().unwrap();
    let mut applier = Applier::open(&store).unwrap();
    let frame = json!({"manifest": cut.manifest, "records": records}).to_string();
    accepted(
        &applier
            .apply_frame(&mut store, "quipu.asof", &frame, 1)
            .unwrap(),
    );
    (store, applier)
}

/// The source and every kind of follower of it.
struct Fleet {
    dir: tempfile::TempDir,
    source: Store,
    graph: String,
    id: Arc<SigningIdentity>,
    pages: Pages,
    stream: Stream,
    shared: Option<Stream>,
    child: Option<Stream>,
    /// Every transaction's records, as first served.
    served: BTreeMap<i64, Vec<Json>>,
    /// Valid start of the next commit's claims, if not its commit time.
    from: Option<String>,
    /// Compare new starts from 0 after every so many steps.
    late_every: usize,
    step: usize,
}

impl Fleet {
    fn new(graph: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::open(dir.path().join("source.db").to_str().unwrap()).unwrap();
        source.set_base_ns(crate::namespace::DEFAULT_BASE_NS.to_string());
        // Only the file's lifetime matters here, not a power cut.
        source
            .conn
            .pragma_update(None, "synchronous", "OFF")
            .unwrap();
        if graph != "ROOT" {
            source.graph_create(graph).unwrap();
        }
        let id = identity();
        let stream = Stream::new(&source, &id, graph);
        Self {
            dir,
            graph: graph.into(),
            pages: Pages::new(),
            stream,
            shared: None,
            child: None,
            served: BTreeMap::new(),
            from: None,
            late_every: 1,
            source,
            id,
            step: 0,
        }
    }

    fn g(&self) -> i64 {
        if self.graph == "ROOT" {
            0
        } else {
            self.source.lookup(&self.graph).unwrap().unwrap()
        }
    }

    fn check(&mut self, what: &str) {
        self.pages.catch_up(&self.source, 2);
        self.stream.catch_up(&self.source, 2);
        let late = (self.step + 1).is_multiple_of(self.late_every).then(|| {
            let mut late_pages = Pages::new();
            late_pages.catch_up(&self.source, 3);
            let mut late_stream = Stream::new(&self.source, &self.id, &self.graph);
            late_stream.catch_up(&self.source, 100);
            (late_pages.0, late_stream.0)
        });
        if let Some(shared) = &mut self.shared {
            shared.catch_up(&self.source, 1);
        }
        assert_eq!(
            self.stream.1.coverage(),
            Some(self.source.latest_tx_id().unwrap())
        );
        // A relay has nothing to offer a child before its first transaction.
        if self.child.is_none() && self.stream.1.progress().is_some() {
            self.child = Some(Stream::child(&self.stream, &self.id, &self.graph));
        }
        if let Some(child) = &mut self.child {
            child.catch_up(&self.stream.0, 2);
        }
        self.check_log();
        let mut followers = vec![("pages", &self.pages.0), ("stream", &self.stream.0)];
        if let Some((pages, stream)) = &late {
            followers.extend([("pages from 0", pages), ("stream from 0", stream)]);
        }
        followers.extend(self.child.iter().map(|c| ("child of a relay", &c.0)));
        followers.extend(self.shared.iter().map(|s| (SHARED, &s.0)));
        let source = Claims::of(&self.source);
        let scope = format!("{} ", self.graph);
        for (name, store) in followers {
            let follower = Claims::of(store);
            for valid in std::iter::once(None).chain((0..=self.step).map(|s| Some(at(s)))) {
                let valid = valid.as_deref();
                // A share holds the state at its cut, not the history before it.
                if name == SHARED && valid.is_some() {
                    break;
                }
                let [want, got] = [&source, &follower].map(|claims| {
                    let mut now = claims.at(valid);
                    now.retain(|s| s.starts_with(&scope));
                    now
                });
                assert_eq!(
                    got, want,
                    "{name}, step {} ({what}), valid at {valid:?}",
                    self.step
                );
            }
        }
        self.step += 1;
    }

    /// The log is append-only as served: no earlier transaction gains, loses
    /// or changes a record, so redelivering all of it is a duplicate. Each
    /// transaction has records, within the size counted before they are built.
    fn check_log(&mut self) {
        let page = self
            .source
            .changes_after(0, 10_000, Capture::OldAndNewValues, None)
            .unwrap();
        let mut now: BTreeMap<i64, Vec<Json>> = BTreeMap::new();
        for record in &page.records {
            let tx = record["tx"].as_i64().unwrap();
            now.entry(tx).or_default().push(record.clone());
        }
        for (tx, records) in &self.served {
            assert_eq!(now.get(tx), Some(records), "tx {tx} was served otherwise");
        }
        for (graph, tx, records) in now.iter().flat_map(|(tx, records)| {
            let graphs: BTreeSet<&str> = records
                .iter()
                .map(|r| r["graph"].as_str().unwrap())
                .collect();
            graphs.into_iter().map(move |g| (g, *tx, records))
        }) {
            let g = match graph {
                "ROOT" => 0,
                iri => self.source.lookup(iri).unwrap().unwrap(),
            };
            let bound = self.source.tx_encoded_bound(tx, &[g], u64::MAX).unwrap();
            let size: usize = records
                .iter()
                .filter(|r| r["graph"] == graph)
                .map(|r| r.to_string().len())
                .sum();
            assert!(bound >= size as u64, "tx {tx}: bound {bound} < {size}");
        }
        self.served = now;
        let again = self
            .pages
            .1
            .apply_frame(
                &mut self.pages.0,
                "quipu.changes",
                &page.to_json().to_string(),
                1,
            )
            .unwrap();
        let want = if page.records.is_empty() {
            Outcome::Idle
        } else {
            Outcome::Duplicate
        };
        assert_eq!(again, want);
    }

    fn share(&mut self) {
        let replica = from_share(&self.source, &self.graph, self.dir.path());
        let cursor = (
            self.source.store_id().unwrap(),
            self.source.latest_tx_id().unwrap(),
            false,
        );
        self.shared = Some(Stream::resume(
            replica,
            &self.source,
            &self.id,
            &self.graph,
            cursor,
        ));
    }

    /// Commit `ops` on `urn:item`'s tags as `source`, retracting only claims of
    /// `scope`, and closing at `close` instead of the commit time when given.
    fn commit(
        &mut self,
        source: &str,
        scope: Option<&str>,
        close: Option<&str>,
        ops: &[(Op, &str)],
    ) {
        self.try_commit(source, scope, close, ops).unwrap();
    }

    fn try_commit(
        &mut self,
        source: &str,
        scope: Option<&str>,
        close: Option<&str>,
        ops: &[(Op, &str)],
    ) -> crate::Result<i64> {
        let when = at(self.step);
        let from = self.from.take().unwrap_or_else(|| when.clone());
        let datums: Vec<Datum> = ops
            .iter()
            .map(|(op, value)| Datum {
                entity: self.source.intern("urn:item").unwrap(),
                attribute: self.source.intern("urn:p:tag").unwrap(),
                value: Value::Str((*value).into()),
                valid_from: from.clone(),
                valid_to: close.filter(|_| *op == Op::Retract).map(Into::into),
                op: *op,
            })
            .collect();
        let g = self.g();
        self.source
            .transact_to_graph_scoped(&datums, &when, None, Some(source), g, scope)
    }
}

fn deliver(fleet: &mut Fleet, name: &str, description: &str, snapshot: bool) {
    let mut episode = json!({
        "name": name, "episode_body": name, "source": "github:test",
        "replace_snapshot": snapshot,
        "nodes": [{"name": "example.repo", "type": "Thing", "description": description}]
    });
    if fleet.graph != "ROOT" {
        episode["graph"] = json!(fleet.graph);
    }
    let episode: Episode = serde_json::from_value(episode).unwrap();
    let ns = fleet.source.base_ns().to_string();
    let when = at(fleet.step);
    ingest_episode(&mut fleet.source, &episode, &when, &ns).unwrap();
    fleet.check(name);
}

fn retract(fleet: &mut Fleet, name: &str) {
    let when = at(fleet.step);
    fleet.source.retract_episode(name, &when, None).unwrap();
    fleet.check(&format!("retract {name}"));
}

/// The reported case: d1 is retracted while d2 still holds the node.
#[test]
fn a_follower_keeps_a_node_whose_second_owner_takes_over() {
    for graph in ["ROOT", GRAPH] {
        let mut fleet = Fleet::new(graph);
        deliver(&mut fleet, "d1", "v1", false);
        deliver(&mut fleet, "d2", "v1", false);
        let held = visible(&fleet.source, None);
        retract(&mut fleet, "d1");
        assert!(held.iter().any(|s| s.contains("comment")), "{held:?}");
        assert!(
            visible(&fleet.stream.0, None)
                .iter()
                .any(|s| s.contains("comment"))
        );
        // The last owner's retraction still ends the value everywhere.
        retract(&mut fleet, "d2");
        assert!(
            !visible(&fleet.stream.0, None)
                .iter()
                .any(|s| s.contains("comment"))
        );
    }
}

/// The same loss without a co-owner taking over: producers other than episodes
/// each hold a row of their own, so nothing is promoted.
#[test]
fn a_follower_keeps_a_value_whose_other_producer_still_holds_it() {
    let mut fleet = Fleet::new(GRAPH);
    for producer in ["producer:s", "producer:t"] {
        fleet.commit(producer, None, None, &[(Op::Assert, "v")]);
        fleet.check(producer);
    }
    fleet.commit("repair", Some("producer:s"), None, &[(Op::Retract, "v")]);
    fleet.check("one leaves");
    assert_eq!(visible(&fleet.stream.0, None).len(), 1);
    fleet.commit("repair", Some("producer:t"), None, &[(Op::Retract, "v")]);
    fleet.check("the last leaves");
    assert!(visible(&fleet.stream.0, None).is_empty());
}

/// A close dated before the next owner's claim leaves a time at which nobody
/// held the value. A follower that only kept its row would claim that time too.
#[test]
fn a_backdated_close_leaves_the_same_gap_on_every_follower() {
    for second in ["episode:b", "producer:s"] {
        let mut fleet = Fleet::new(GRAPH);
        fleet.commit("episode:a", None, None, &[(Op::Assert, "v")]);
        fleet.check("a");
        fleet.commit("other", None, None, &[(Op::Assert, "w")]);
        fleet.check("unrelated");
        fleet.commit(second, None, None, &[(Op::Assert, "v")]);
        fleet.check(second);
        let close = at(1);
        fleet.commit(
            "repair",
            Some("episode:a"),
            Some(&close),
            &[(Op::Retract, "v")],
        );
        fleet.check("backdated");
        assert!(visible(&fleet.source, Some(&at(0))).len() == 1);
        assert!(
            !visible(&fleet.source, Some(&close))
                .iter()
                .any(|s| s.ends_with("Str(\"v\")"))
        );
    }
}

/// Each takeover states the claim that held the value then, although the next
/// one brings in a claim that starts earlier under a transaction before it.
#[test]
fn a_later_takeover_does_not_change_an_earlier_one() {
    let mut fleet = Fleet::new(GRAPH);
    fleet.commit("episode:a", None, None, &[(Op::Assert, "v")]);
    fleet.step = 8;
    for (owner, from) in [("episode:b", 5), ("episode:c", 3)] {
        fleet.from = Some(at(from));
        fleet.commit(owner, None, None, &[(Op::Assert, "v")]);
        fleet.check(owner);
    }
    for owner in ["episode:a", "episode:b", "episode:c"] {
        assert_eq!(visible(&fleet.source, None).len(), 1, "before {owner}");
        fleet.commit("repair", Some(owner), None, &[(Op::Retract, "v")]);
        fleet.check(owner);
    }
    assert!(visible(&fleet.source, None).is_empty());
}

/// One transaction may claim a value and end another source's claim on it, in
/// either order.
#[test]
fn a_value_handed_over_within_one_transaction_stays() {
    let (assert, retract) = ((Op::Assert, "v"), (Op::Retract, "v"));
    for owner in ["episode:b", "producer:s"] {
        for ops in [[assert, retract], [retract, assert]] {
            let mut fleet = Fleet::new(GRAPH);
            fleet.commit("episode:a", None, None, &[assert]);
            fleet.check("a");
            fleet.commit(owner, Some("episode:a"), None, &ops);
            fleet.check(owner);
            let what = format!("{owner} {ops:?}");
            assert_eq!(visible(&fleet.source, None).len(), 1, "{what}");
            fleet.commit("repair", Some(owner), None, &[retract]);
            fleet.check("gone");
            assert!(visible(&fleet.source, None).is_empty(), "{what}");
        }
    }
}

/// A transaction may end another source's claim on a value and make its own,
/// while a third owner keeps the value current. When that owner leaves later,
/// the new claim takes over, and the retraction served before must stay.
#[test]
fn a_handover_under_a_third_owner_keeps_its_served_retraction() {
    let (assert, retract) = ((Op::Assert, "v"), (Op::Retract, "v"));
    for owner in ["episode:b", "producer:t"] {
        for ops in [[assert, retract], [retract, assert]] {
            let mut fleet = Fleet::new(GRAPH);
            for first in ["episode:a", "producer:s"] {
                fleet.commit(first, None, None, &[assert]);
                fleet.check(first);
            }
            fleet.commit(owner, Some("producer:s"), None, &ops);
            fleet.check(owner);
            let what = format!("{owner} {ops:?}");
            for leaves in ["episode:a", owner] {
                assert_eq!(visible(&fleet.source, None).len(), 1, "{what}");
                fleet.commit("repair", Some(leaves), None, &[retract]);
                fleet.check(leaves);
            }
            assert!(visible(&fleet.source, None).is_empty(), "{what}");
        }
    }
}

/// An older version could record a co-owner in a transaction that also holds a
/// retraction of the value. Promoting it would replace that served record, so
/// the write is refused by name and changes nothing. Once the co-owner has left
/// or has claimed the value again, the first owner can leave.
#[test]
fn a_takeover_that_would_replace_a_served_record_is_refused() {
    let (assert, retract) = ((Op::Assert, "v"), (Op::Retract, "v"));
    for again in [false, true] {
        let mut fleet = Fleet::new(GRAPH);
        for owner in ["episode:a", "producer:s"] {
            fleet.commit(owner, None, None, &[assert]);
            fleet.check(owner);
        }
        fleet.commit("episode:b", Some("producer:s"), None, &[retract]);
        let tx = fleet.source.latest_tx_id().unwrap();
        fleet
            .source
            .conn
            .execute(
                "INSERT INTO claim_owners(e,a,v,g,tx,valid_from) \
                 SELECT e,a,v,g,tx,valid_from FROM facts WHERE tx=?1 AND op=0",
                [tx],
            )
            .unwrap();
        fleet.check("as an older version left it");
        let refused = fleet.try_commit("repair", Some("episode:a"), None, &[retract]);
        let refused = refused.unwrap_err().to_string();
        assert!(
            refused.contains("claim takeover refused") && refused.contains(&format!("tx {tx}")),
            "{refused}"
        );
        assert_eq!(fleet.source.latest_tx_id().unwrap(), tx);
        fleet.check("refused");
        fleet.commit("repair", Some("episode:b"), None, &[retract]);
        fleet.check("b");
        if again {
            fleet.commit("episode:b", None, None, &[assert]);
            fleet.check("b again");
        }
        fleet.commit("repair", Some("episode:a"), None, &[retract]);
        fleet.check("a");
        assert_eq!(visible(&fleet.source, None).len(), usize::from(again));
    }
}

/// Before the takeover was recorded, promotion deleted the co-owner's row, so
/// such a store cannot tell a promoted row. Its log must still replay right.
#[test]
fn a_log_written_by_an_older_version_replays_right() {
    let mut fleet = Fleet::new(GRAPH);
    for owner in ["episode:a", "episode:b", "producer:s", "episode:c"] {
        fleet.commit(owner, None, None, &[(Op::Assert, "v")]);
        fleet.step += 1;
    }
    for owner in ["episode:a", "producer:s", "episode:b"] {
        fleet.commit("repair", Some(owner), None, &[(Op::Retract, "v")]);
        fleet.step += 1;
    }
    let forgotten = fleet
        .source
        .conn
        .execute(
            "DELETE FROM claim_owners WHERE retracted_tx IS NOT NULL AND valid_to IS NULL",
            [],
        )
        .unwrap();
    assert_eq!(forgotten, 2, "b and c each took over");
    fleet.check("replayed");
    assert_eq!(visible(&fleet.stream.0, None).len(), 1);
}

/// A follower that applied the bare retraction of an older source has lost the
/// value. If that transaction is ever redelivered it stops, naming it; a new
/// start from the source is right.
#[test]
fn a_follower_that_lost_the_value_stops_on_redelivery_and_a_new_one_is_right() {
    let mut fleet = Fleet::new(GRAPH);
    fleet.commit("episode:a", None, None, &[(Op::Assert, "v")]);
    fleet.commit("episode:b", None, None, &[(Op::Assert, "v")]);
    fleet.commit("repair", Some("episode:a"), None, &[(Op::Retract, "v")]);
    let retraction = fleet.source.latest_tx_id().unwrap();
    let page = fleet
        .source
        .changes_after(0, 100, Capture::OldAndNewValues, None)
        .unwrap()
        .to_json();
    let mut old = page.clone();
    old["records"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r.get("carried").is_none());
    assert_ne!(old, page, "the retraction carries the remaining claim");
    let mut wrong = Pages::new();
    let mut feed = |page: &Json| {
        wrong
            .1
            .apply_frame(&mut wrong.0, "quipu.changes", &page.to_string(), 1)
            .unwrap()
    };
    accepted(&feed(&old));
    let stopped = feed(&page);
    assert!(
        matches!(
            &stopped,
            Outcome::Stopped { reason: Stop::DigestMismatch { source_tx, .. } }
                if *source_tx == retraction
        ),
        "{stopped:?}"
    );
    assert!(visible(&wrong.0, None).is_empty(), "the loss itself");
    fleet.check("a new start");
}

/// A freeze first turns co-owners into rows under their old transactions. If it
/// then fails, the graph stays live and its log must read as before.
#[test]
fn a_failed_freeze_leaves_the_served_log_and_the_owners_as_they_were() {
    let mut fleet = Fleet::new(GRAPH);
    for owner in ["episode:a", "episode:b", "episode:c", "episode:d"] {
        fleet.commit(owner, None, None, &[(Op::Assert, "v")]);
        fleet.check(owner);
    }
    fleet.commit("repair", Some("episode:b"), None, &[(Op::Retract, "v")]);
    fleet.check("a co-owner leaves");
    let missing = fleet.dir.path().join("no/such/folder");
    let refused =
        fleet
            .source
            .freeze_graph(GRAPH, missing.to_str().unwrap(), &at(fleet.step), None);
    assert!(refused.is_err());
    fleet.check("failed freeze");
    for owner in ["episode:a", "episode:c", "episode:d"] {
        assert_eq!(visible(&fleet.source, None).len(), 1, "before {owner}");
        fleet.commit("repair", Some(owner), None, &[(Op::Retract, "v")]);
        fleet.check(owner);
    }
    assert!(visible(&fleet.stream.0, None).is_empty());
}

/// Owners of both layouts assert and retract the same few values in a random
/// order, some handing a value over within one transaction. The source must
/// show exactly the values some owner still holds, and every follower what the
/// source shows.
#[test]
fn a_mixed_run_of_several_owners_leaves_source_and_followers_equal() {
    mixed_runs((1..=3).chain(100..=119));
}

#[test]
fn more_mixed_runs_of_several_owners_leave_source_and_followers_equal() {
    mixed_runs(120..=139);
}

fn mixed_runs(seeds: impl Iterator<Item = u64>) {
    let seeds: Vec<u64> = seeds.collect();
    std::thread::scope(|scope| {
        for part in seeds.chunks(seeds.len().div_ceil(2)) {
            scope.spawn(move || part.iter().for_each(|seed| mixed_run(*seed)));
        }
    });
}

fn mixed_run(seed: u64) {
    const OWNERS: [&str; 6] = [
        "episode:a",
        "episode:b",
        "producer:s",
        "episode:c",
        "producer:t",
        "episode:d",
    ];
    const VALUES: [&str; 3] = ["v0", "v1", "v2"];
    const STEPS: usize = 30;
    let mut fleet = Fleet::new(GRAPH);
    fleet.late_every = STEPS;
    let mut owned: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut state = seed;
    let mut next = |n: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap() % n
    };
    for step in 0..STEPS {
        let (owner, other) = (OWNERS[next(6)], OWNERS[next(6)]);
        let kind = next(20);
        let mut ops = Vec::new();
        for value in VALUES {
            if next(2) == 0 {
                continue;
            }
            let holders = owned.entry(value).or_default();
            match kind {
                0 => holders.clear(),
                1..=8 => {
                    holders.remove(other);
                }
                9..=11 => {
                    holders.remove(other);
                    holders.insert(owner);
                }
                _ => {
                    holders.insert(owner);
                }
            }
            if kind <= 11 {
                ops.push((Op::Retract, value));
            }
            if kind >= 9 {
                ops.push((Op::Assert, value));
            }
        }
        let what = format!("seed {seed}, step {step}: {owner} {other} {kind} {ops:?}");
        fleet.commit(owner, (kind != 0).then_some(other), None, &ops);
        let want: BTreeSet<String> = owned
            .iter()
            .filter(|(_, holders)| !holders.is_empty())
            .map(|(v, _)| format!("{GRAPH} urn:item urn:p:tag {:?}", Value::Str((*v).into())))
            .collect();
        assert_eq!(visible(&fleet.source, None), want, "source, {what}");
        if step == 15 {
            fleet.share();
        }
        fleet.check(&what);
    }
}
