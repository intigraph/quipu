use super::{BOARD, Duration, connect, next, send, serve, subscribe, write};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscription_names_are_limited_by_utf8_bytes() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let tx = write(&shared, BOARD, "urn:item:1");
    let mut socket = connect(&url).await;
    let timeout = Duration::from_secs(5);

    let limit = "é".repeat(64);
    let over = format!("{limit}x");
    assert_eq!(limit.len(), 128);
    for (name, bytes) in [("", 0), (over.as_str(), 129)] {
        assert_eq!(name.len(), bytes);
        send(&mut socket, subscribe(name, since, BOARD)).await;
        let reply = next(&mut socket, timeout).await.expect("a refusal");
        assert_eq!(reply["event"], "quipu.error", "{bytes} bytes: {reply}");
        assert!(reply.get("last").is_none(), "{reply}");
    }

    send(&mut socket, subscribe(&limit, since, BOARD)).await;
    let frame = next(&mut socket, timeout).await.expect("a change frame");
    assert_eq!(frame["event"], "quipu.changes", "{frame}");
    assert_eq!(frame["id"], tx.to_string());
    assert_eq!(frame["sub"], limit);
}
