//! A fault of the source's own store is not an answer about the request: the
//! change feed reports it as 5xx, and a real follower over HTTP waits for it to
//! pass. A refusal that lasts keeps its 400 and ends the follower.
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::response::IntoResponse as _;
use quipu::follow::{Follower, Halt, Pace};
use quipu::store::{Datum, Store};
use quipu::types::{Op, Value};

use crate::SharedStore;
use crate::base::{AppError, blocking};

const T: &str = "2026-01-01T00:00:00Z";
const PACE: Pace = Pace {
    page_txs: 10,
    page_gap_ms: 0,
};

fn write(shared: &SharedStore, entity: &str, op: Op) {
    let mut store = shared.lock();
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: Value::Str("title".into()),
        valid_from: T.into(),
        valid_to: None,
        op,
    };
    store.transact(&[datum], T, None, None).unwrap();
}

struct Source {
    dir: tempfile::TempDir,
    shared: SharedStore,
    url: String,
}

async fn serve() -> Source {
    let (dir, handle) = crate::tests::pooled_handle(2);
    let shared: SharedStore = Arc::new(handle);
    write(&shared, "urn:e:1", Op::Assert);
    let app = axum::Router::new()
        .route("/changes", axum::routing::get(super::changes_get))
        .merge(crate::feed_stream::routes())
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Source { dir, shared, url }
}

impl Source {
    fn sql(&self, sql: &str) {
        let conn = rusqlite::Connection::open(self.dir.path().join("pool.db")).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        conn.execute_batch(sql).unwrap();
    }

    /// Break every feed read with a real SQLite error, or mend it.
    fn broken(&self, broken: bool) {
        let (from, to) = if broken {
            ("facts", "facts_away")
        } else {
            ("facts_away", "facts")
        };
        self.sql(&format!(
            "PRAGMA legacy_alter_table=ON; ALTER TABLE {from} RENAME TO {to};"
        ));
    }

    fn status(&self) -> (u16, String) {
        match ureq::get(&format!("{}/changes?since=0", self.url)).call() {
            Ok(response) => (response.status(), response.into_string().unwrap()),
            Err(ureq::Error::Status(code, response)) => (code, response.into_string().unwrap()),
            Err(error) => panic!("{error}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follower_recovers_from_a_sqlite_fault_of_four_seconds() {
    let source = serve().await;
    tokio::task::spawn_blocking(move || {
        let feed = || quipu::follow_http::Http::new(&source.url);
        let mut replica = Store::open_in_memory().unwrap();
        let mut follower = Follower::open(&mut replica, feed()).unwrap();
        follower.bootstrap(PACE, &mut |_| {}).unwrap();
        write(&source.shared, "urn:e:2", Op::Assert);
        write(&source.shared, "urn:e:3", Op::Assert);

        source.broken(true);
        let until = Instant::now() + Duration::from_secs(4);
        let (status, body) = source.status();
        assert_eq!(status, 500, "{body}");
        assert!(body.contains("sqlite error"), "{body}");
        let mut faults = 0;
        while Instant::now() < until {
            for halt in [
                follower.bootstrap(PACE, &mut |_| {}).unwrap_err(),
                follower.tail_once(Some(1)).unwrap_err(),
            ] {
                let Halt::Transport(error) = &halt else {
                    panic!("a passing fault ended the follower: {halt:?}");
                };
                assert!(error.to_string().contains("sqlite error"), "{error}");
                faults += 1;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        assert!(faults >= 4);
        assert_eq!(follower.cursor(), 1);

        source.broken(false);
        assert!(matches!(
            follower.tail_once(Some(1)),
            Ok(()) | Err(Halt::Budget)
        ));
        follower.bootstrap(PACE, &mut |_| {}).unwrap();
        assert_eq!(follower.cursor(), 3);

        // Control: a refusal that lasts is still 400, and still ends the run.
        write(&source.shared, "urn:e:2", Op::Retract);
        source.sql("UPDATE facts SET retracted_tx = NULL WHERE op = 1");
        let (status, body) = source.status();
        assert_eq!(status, 400, "{body}");
        for halt in [
            follower.bootstrap(PACE, &mut |_| {}).unwrap_err(),
            follower.tail_once(None).unwrap_err(),
        ] {
            assert!(
                matches!(&halt, Halt::Refused(why) if why.contains("no unambiguous valid-time close")),
                "{halt:?}"
            );
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn only_a_fault_of_the_request_is_answered_as_one() {
    let sqlite = |code: i32| {
        quipu::Error::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        ))
    };
    for (error, want) in [
        (sqlite(rusqlite::ffi::SQLITE_BUSY), 503),
        (sqlite(rusqlite::ffi::SQLITE_LOCKED), 503),
        (sqlite(rusqlite::ffi::SQLITE_ERROR), 500),
        (sqlite(rusqlite::ffi::SQLITE_IOERR), 500),
        (sqlite(rusqlite::ffi::SQLITE_CORRUPT), 500),
        (sqlite(rusqlite::ffi::SQLITE_FULL), 500),
        (
            quipu::Error::Sqlite(rusqlite::Error::QueryReturnedNoRows),
            500,
        ),
        (sqlite(rusqlite::ffi::SQLITE_CONSTRAINT), 400),
        (sqlite(rusqlite::ffi::SQLITE_TOOBIG), 400),
        (quipu::Error::InvalidValue("bad".into()), 400),
        (quipu::Error::PolicyDenied("no".into()), 403),
    ] {
        let text = error.to_string();
        assert_eq!(
            AppError::from(error).into_response().status(),
            want,
            "{text}"
        );
    }
    let died = blocking(|| -> Result<(), AppError> { panic!("handler bug") }).await;
    assert_eq!(died.unwrap_err().into_response().status(), 500);
}
