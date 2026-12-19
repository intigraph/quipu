use std::io::{Read as _, Write as _};
use std::sync::mpsc;

use super::*;

const KEY: &[u8] = b"0123456789abcdef0123456789abcdef";

fn store_with_event(url: &str) -> SharedStore {
    let mut store = quipu::Store::open_in_memory().unwrap();
    store
        .subscription_create("c1", None, None, "realtime", url, 50, 30, "t")
        .unwrap();
    // A passed deadline: the sweep appends one `entity.lapsed` event.
    let datum = quipu::store::Datum {
        entity: store.intern("http://example.org/pr/1").unwrap(),
        attribute: store.intern(quipu::store::lapse::EXPIRES_AT).unwrap(),
        value: quipu::Value::Str("2020-01-01T00:00:00Z".into()),
        valid_from: "2019-12-30T00:00:00Z".into(),
        valid_to: None,
        op: quipu::Op::Assert,
    };
    store
        .transact(&[datum], "2019-12-30T00:00:00Z", None, None)
        .unwrap();
    store.emit_lapses("2026-12-19T00:00:00Z", 10).unwrap();
    Arc::new(crate::StoreHandle::writer_only(store))
}

/// REGRESSION: a receiver that hangs does not hold the writer lock. While
/// the POST is pending, another write takes the lock and completes; the
/// delivery is recorded only after the receiver answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hanging_receiver_does_not_hold_the_writer() {
    let store = store_with_event("http://unused/hook");
    let pending = {
        let s = store.lock();
        s.events_after(0, 100, None, None).unwrap().len()
    };
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    let entered_tx = std::sync::Mutex::new(entered_tx);
    let poster: Poster = Arc::new(move |_d| {
        entered_tx.lock().unwrap().send(()).unwrap();
        release_rx.lock().unwrap().recv().unwrap();
        Ok(())
    });
    let tick_store = store.clone();
    let policy = RetryPolicy::default();
    let delivery = tokio::spawn(async move { tick(&tick_store, &poster, &policy).await });

    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap())
        .await
        .unwrap();
    // The poster is now blocked inside the "POST". A write must not wait.
    let writer_store = store.clone();
    let write = tokio::task::spawn_blocking(move || {
        writer_store
            .lock()
            .subscription_create("c2", None, None, "realtime", "http://other", 50, 30, "t")
            .unwrap();
    });
    tokio::time::timeout(Duration::from_secs(5), write)
        .await
        .expect("a write completed while the POST was pending")
        .unwrap();
    assert_eq!(
        store.lock().consumer_committed("sub:c1").unwrap(),
        0,
        "nothing is acknowledged before the receiver answers"
    );

    release_tx.send(()).unwrap();
    let out = tokio::time::timeout(Duration::from_secs(5), delivery)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(out.as_slice(), [(c, Delivery::Delivered { n, .. })] if c == "c1" && *n == pending),
        "{out:?}"
    );
    let latest = store.lock().latest_event_offset().unwrap();
    assert_eq!(store.lock().consumer_committed("sub:c1").unwrap(), latest);
}

/// A minimal HTTP/1.1 receiver: captures one request, answers `status`.
fn one_shot_receiver(status: u16) -> (String, std::thread::JoinHandle<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            let n = sock.read(&mut chunk).unwrap();
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some(head_end) = text.find("\r\n\r\n") {
                let len = text[..head_end]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if buf.len() >= head_end + 4 + len || n == 0 {
                    break;
                }
            }
        }
        let reply =
            format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        sock.write_all(reply.as_bytes()).unwrap();
        String::from_utf8(buf).unwrap()
    });
    (url, handle)
}

fn header<'a>(request: &'a str, name: &str) -> &'a str {
    let lower = name.to_ascii_lowercase();
    request
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k.to_ascii_lowercase() == lower).then(|| v.trim())
        })
        .unwrap_or_else(|| panic!("missing {name} in {request}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_real_transport_signs_id_timestamp_and_body() {
    let (url, receiver) = one_shot_receiver(200);
    let store = store_with_event(&url);
    let key = Arc::new(SigningKey::from_bytes(KEY).unwrap());
    let poster_key = key.clone();
    let poster: Poster = Arc::new(move |d| http_post(d, Some(&poster_key), Duration::from_secs(5)));
    let out = tick(&store, &poster, &RetryPolicy::default()).await;
    assert!(matches!(out[0].1, Delivery::Delivered { .. }), "{out:?}");
    let request = receiver.join().unwrap();
    let id = header(&request, push_signing::DELIVERY_ID_HEADER);
    let ts: i64 = header(&request, push_signing::TIMESTAMP_HEADER)
        .parse()
        .unwrap();
    let sig = header(&request, push_signing::SIGNATURE_HEADER);
    let body = &request[request.find("\r\n\r\n").unwrap() + 4..];
    assert!(
        key.verify(id, ts, body, sig),
        "signature over the bytes sent"
    );
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(parsed["delivery_id"], id);
    assert!(
        !request.contains(std::str::from_utf8(KEY).unwrap()),
        "key never sent"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_2xx_answer_schedules_a_retry() {
    let (url, receiver) = one_shot_receiver(503);
    let store = store_with_event(&url);
    let poster: Poster = Arc::new(|d| http_post(d, None, Duration::from_secs(5)));
    let out = tick(&store, &poster, &RetryPolicy::default()).await;
    assert!(matches!(out[0].1, Delivery::Failed { .. }), "{out:?}");
    let request = receiver.join().unwrap();
    assert!(!request.to_ascii_lowercase().contains("x-quipu-signature"));
    assert_eq!(store.lock().consumer_committed("sub:c1").unwrap(), 0);
}

/// A receiver that accepts and never answers is cut off by the per-attempt
/// timeout and the attempt is recorded as a failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_receiver_times_out() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let hold = std::thread::spawn(move || {
        let (sock, _) = listener.accept().unwrap();
        std::thread::sleep(Duration::from_secs(3));
        drop(sock);
    });
    let store = store_with_event(&url);
    let poster: Poster = Arc::new(|d| http_post(d, None, Duration::from_millis(300)));
    let out = tokio::time::timeout(
        Duration::from_secs(2),
        tick(&store, &poster, &RetryPolicy::default()),
    )
    .await
    .expect("the per-attempt timeout bounds the send");
    assert!(matches!(out[0].1, Delivery::Failed { .. }), "{out:?}");
    hold.join().unwrap();
}

#[test]
fn an_unreadable_key_file_refuses_to_start_the_worker() {
    let events = quipu::config::EventsConfig {
        push_signing_key_file: Some("/nonexistent/push.key".into()),
        ..Default::default()
    };
    // No runtime is needed: the worker refuses before spawning anything.
    spawn(&store_with_event("http://unused"), &events);
}

#[test]
fn jitter_is_a_unit_fraction() {
    for _ in 0..100 {
        let j = jitter();
        assert!((0.0..1.0).contains(&j), "{j}");
    }
}
