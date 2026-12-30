//! Cursor resume on the event stream over a real disconnect: a consumer that
//! drops its TCP connection and reconnects from the last delivered offset
//! (`Last-Event-ID` or `since`) receives every event exactly once, including
//! the events committed while it was away. ROOT's log, a named graph's log and
//! the `{"feed":"events"}` WebSocket subscription are each checked.
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use quipu::store::{Datum, Store};
use quipu::types::{Op, Value};
use serde_json::{Value as Json, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

use crate::{SharedStore, StoreHandle};

const T: &str = "2026-10-25T00:00:00Z";
const BOARD: &str = "urn:graph:resume-board";

/// One commit of one fact; ROOT when `graph` is `None`.
fn write(shared: &SharedStore, graph: Option<&str>, entity: &str) {
    let mut store = shared.lock();
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: Value::Str(format!("title of {entity}")),
        valid_from: T.into(),
        valid_to: None,
        op: Op::Assert,
    };
    match graph {
        None => {
            store.transact(&[datum], T, None, None).unwrap();
        }
        Some(iri) => {
            let g = match store.registered_graph_id(iri).unwrap() {
                Some(g) => g,
                None => store.graph_create(iri).unwrap(),
            };
            store.transact_to_graph(&[datum], T, None, None, g).unwrap();
        }
    }
}

/// Every event offset in one log, from the store itself.
fn offsets(shared: &SharedStore, graph: Option<&str>) -> Vec<i64> {
    shared
        .read()
        .events_after_in(0, 10_000, None, None, graph)
        .unwrap()
        .iter()
        .map(|row| row.offset)
        .collect()
}

async fn serve() -> (SharedStore, std::net::SocketAddr) {
    let shared: SharedStore = Arc::new(StoreHandle::writer_only(Store::open_in_memory().unwrap()));
    shared.lock().graph_create(BOARD).unwrap();
    let app = super::routes().with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (shared, addr)
}

/// An SSE connection over plain HTTP/1.0, so the body is the raw event
/// stream (no chunk framing) and dropping it is a real TCP disconnect.
struct Sse {
    socket: TcpStream,
    buffer: String,
}

impl Sse {
    async fn open(addr: std::net::SocketAddr, query: &str, last_id: Option<&str>) -> Self {
        let (head, sse) = Self::request(addr, query, last_id).await;
        assert!(head.starts_with("HTTP/1.0 200"), "{head}");
        sse
    }

    async fn request(
        addr: std::net::SocketAddr,
        query: &str,
        last_id: Option<&str>,
    ) -> (String, Self) {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        let resume = last_id.map_or(String::new(), |id| format!("Last-Event-ID: {id}\r\n"));
        let request = format!("GET /events/stream?{query} HTTP/1.0\r\nHost: test\r\n{resume}\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut sse = Self {
            socket,
            buffer: String::new(),
        };
        let head = sse.block().await.expect("response head");
        (head, sse)
    }

    /// The next `\n\n`-terminated block, or `None` at end or after 300 ms.
    async fn block(&mut self) -> Option<String> {
        loop {
            let normalized = self.buffer.replace("\r\n", "\n");
            if let Some(end) = normalized.find("\n\n") {
                let block = normalized[..end].to_string();
                self.buffer = normalized[end + 2..].to_string();
                return Some(block);
            }
            let mut chunk = [0u8; 8192];
            let n = tokio::time::timeout(Duration::from_millis(300), self.socket.read(&mut chunk))
                .await
                .ok()?
                .ok()?;
            if n == 0 {
                return None;
            }
            self.buffer
                .push_str(std::str::from_utf8(&chunk[..n]).unwrap());
        }
    }

    /// The offsets of the next event frames, until none arrives for 300 ms.
    /// Keep-alive comments are skipped; any other frame fails the test.
    async fn ids(&mut self, at_most: usize) -> Vec<i64> {
        let mut ids = Vec::new();
        while ids.len() < at_most {
            let Some(block) = self.block().await else {
                break;
            };
            let mut event = None;
            let mut id = None;
            for line in block.lines() {
                if let Some(v) = line.strip_prefix("event: ") {
                    event = Some(v.to_string());
                } else if let Some(v) = line.strip_prefix("id: ") {
                    id = Some(v.parse::<i64>().unwrap());
                }
            }
            match event.as_deref() {
                None => {}
                Some("quipu.events") => ids.push(id.expect("an event frame carries its offset")),
                Some(other) => panic!("unexpected frame {other}: {block}"),
            }
        }
        ids
    }
}

async fn serve_with_logs() -> (SharedStore, std::net::SocketAddr) {
    let (shared, addr) = serve().await;
    for i in 0..5 {
        write(&shared, None, &format!("urn:root:{i}"));
        if i < 3 {
            write(&shared, Some(BOARD), &format!("urn:board:{i}"));
        }
    }
    (shared, addr)
}

async fn assert_rejected(addr: std::net::SocketAddr, query: &str, id: &str, reason: &str) {
    let (head, mut rejected) = Sse::request(addr, query, Some(id)).await;
    assert!(head.starts_with("HTTP/1.0 400 "), "{head}");
    // Include bytes already read with the headers and require EOF before retrying.
    tokio::time::timeout(
        Duration::from_secs(2),
        rejected.socket.read_to_string(&mut rejected.buffer),
    )
    .await
    .expect("the rejected request must close")
    .unwrap();
    assert_eq!(rejected.buffer, reason);
}

#[tokio::test]
async fn padded_last_event_id_resumes_at_the_delivered_offset() {
    let (shared, addr) = serve_with_logs().await;
    for graph in [None, Some(BOARD)] {
        let scope = graph.map_or(String::new(), |g| format!("graph={g}"));
        let log = offsets(&shared, graph);
        assert!(log.len() >= 3);
        let mut first = Sse::open(addr, &scope, None).await;
        let delivered = first.ids(1).await;
        drop(first);
        assert_eq!(delivered, log[..1]);
        let last = delivered[0];
        assert!(last > 0);

        let padded = format!("000{last}");
        let malformed = format!("00x{last}");
        let since = format!("since={last}&{scope}");
        for query in [&scope, &since] {
            let mut resumed = Sse::open(addr, query, Some(&padded)).await;
            assert_eq!(resumed.ids(log.len()).await, log[1..]);
            assert_rejected(
                addr,
                query,
                &malformed,
                "Last-Event-ID must be a nonnegative decimal offset",
            )
            .await;
        }
    }
}

async fn retry_with_matching_markers(graph: Option<&str>) {
    let (shared, addr) = serve_with_logs().await;
    let log = offsets(&shared, graph);
    assert!(log.len() >= 3, "fixture: {log:?}");
    let scope = graph.map_or(String::new(), |g| format!("&graph={g}"));
    let query = format!("since={}{scope}", log[0]);
    assert_rejected(
        addr,
        &query,
        &log[1].to_string(),
        "since and Last-Event-ID disagree",
    )
    .await;

    let mut resumed = Sse::open(addr, &query, Some(&log[0].to_string())).await;
    assert_eq!(resumed.ids(log.len()).await, log[1..]);
}

#[tokio::test]
async fn root_stream_rejects_conflicting_markers_then_resumes() {
    retry_with_matching_markers(None).await;
}

#[tokio::test]
async fn named_stream_rejects_conflicting_markers_then_resumes() {
    retry_with_matching_markers(Some(BOARD)).await;
}

/// Read from `since` (by query or by `Last-Event-ID`), drop the connection
/// after `first` frames, commit `more` while disconnected, then resume from
/// the last delivered offset. The deliveries are exactly the log, once each.
async fn resume_over_a_disconnect(graph: Option<&str>, by_header: bool) {
    let (shared, addr) = serve().await;
    for i in 0..4 {
        write(&shared, graph, &format!("urn:item:before:{i}"));
    }
    let scope = graph.map_or(String::new(), |g| format!("&graph={g}"));
    let mut sse = Sse::open(addr, &format!("since=0{scope}"), None).await;
    let mut got = sse.ids(2).await;
    assert_eq!(got.len(), 2, "two frames before the disconnect");
    drop(sse);
    for i in 0..3 {
        write(&shared, graph, &format!("urn:item:away:{i}"));
    }
    let last = *got.last().unwrap();
    let mut sse = if by_header {
        Sse::open(addr, scope.trim_start_matches('&'), Some(&last.to_string())).await
    } else {
        Sse::open(addr, &format!("since={last}{scope}"), None).await
    };
    got.extend(sse.ids(usize::MAX).await);
    let want = offsets(&shared, graph);
    assert!(want.len() >= 7, "fixture: {want:?}");
    assert_eq!(got, want, "a resumed stream loses or repeats nothing");
    // Resumed at the head, it waits for and delivers only the next commit.
    write(&shared, graph, "urn:item:after");
    let next = sse.ids(usize::MAX).await;
    assert_eq!(next, offsets(&shared, graph)[want.len()..].to_vec());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn root_event_stream_resumes_from_last_event_id_without_loss_or_duplicates() {
    resume_over_a_disconnect(None, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn root_event_stream_resumes_from_since_without_loss_or_duplicates() {
    resume_over_a_disconnect(None, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn named_graph_event_stream_resumes_without_loss_or_duplicates() {
    resume_over_a_disconnect(Some(BOARD), true).await;
    resume_over_a_disconnect(Some(BOARD), false).await;
}

/// The WebSocket's event subscription resumes the same way: re-subscribe with
/// `since` = the last delivered offset.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn websocket_event_subscription_resumes_without_loss_or_duplicates() {
    let (shared, addr) = serve().await;
    for i in 0..3 {
        write(&shared, None, &format!("urn:item:before:{i}"));
    }
    let url = format!("ws://{addr}/feed/ws");
    let subscribe = |since: i64| {
        Message::Text(
            json!({"op": "subscribe", "sub": "log", "feed": "events", "since": since})
                .to_string()
                .into(),
        )
    };
    async fn ids(
        socket: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<TcpStream>,
        >,
        at_most: usize,
    ) -> Vec<i64> {
        let mut ids = Vec::new();
        while ids.len() < at_most {
            let Ok(Some(Ok(Message::Text(text)))) =
                tokio::time::timeout(Duration::from_millis(300), socket.next()).await
            else {
                break;
            };
            let frame: Json = serde_json::from_str(text.as_str()).unwrap();
            match frame["event"].as_str() {
                Some("quipu.heartbeat") => {}
                Some("quipu.events") => ids.push(frame["id"].as_str().unwrap().parse().unwrap()),
                _ => panic!("unexpected frame {frame}"),
            }
        }
        ids
    }
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    socket.send(subscribe(0)).await.unwrap();
    let mut got = ids(&mut socket, 1).await;
    assert_eq!(got.len(), 1);
    drop(socket);
    for i in 0..2 {
        write(&shared, None, &format!("urn:item:away:{i}"));
    }
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    socket.send(subscribe(got[0])).await.unwrap();
    got.extend(ids(&mut socket, usize::MAX).await);
    assert_eq!(got, offsets(&shared, None));
}
