//! HTTP body size metadata. Never collect a body or count headers and trailers.
use axum::body::{Body, Bytes, HttpBody};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use http_body::Frame;
use serde_json::{Value, json};
use std::pin::Pin;
use std::task::{Context, Poll};

fn content_length(headers: &HeaderMap) -> Option<u64> {
    let mut lengths = headers.get_all(header::CONTENT_LENGTH).iter();
    let value = lengths.next()?.to_str().ok()?;
    if lengths.next().is_some() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn client_header(headers: &HeaderMap) -> Option<&str> {
    headers.get("x-quipu-client")?.to_str().ok()
}

pub(super) fn start(headers: &HeaderMap, log: String) -> String {
    let Ok(mut record @ Value::Object(_)) = serde_json::from_str(&log) else {
        return log;
    };
    record["server_process_id"] = json!(std::process::id());
    let length = content_length(headers);
    record["content_length"] = length.into();
    record["content_length_class"] = length.map(quipu::request_usage::bytes_class).into();
    record["client_header_present"] =
        quipu::request_usage::client_header_present(client_header(headers)).into();
    record.to_string()
}

pub(super) fn measure(response: Response, id: u64) -> (Response, Option<u64>) {
    if let Some(bytes) = response.body().size_hint().exact() {
        return (response, Some(bytes));
    }
    // A long-lived feed must not hold open the request timer or admission slot.
    let response = response.map(|body| {
        Body::new(Counted {
            body,
            id,
            bytes: 0,
            emit: Some(|event| eprintln!("{event}")),
        })
    });
    (response, None)
}

struct Counted<F: FnOnce(Value)> {
    body: Body,
    id: u64,
    bytes: u64,
    emit: Option<F>,
}

impl<F: FnOnce(Value)> Counted<F> {
    fn finish(&mut self, outcome: &str) {
        if let Some(emit) = self.emit.take() {
            emit(json!({
                "event": "response_body_end",
                "server_process_id": std::process::id(),
                "request_id": self.id,
                "response_bytes": self.bytes,
                "body_outcome": outcome,
            }));
        }
    }
}

impl<F: FnOnce(Value) + Unpin> HttpBody for Counted<F> {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let frame = std::task::ready!(Pin::new(&mut self.body).poll_frame(cx));
        match &frame {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    self.bytes = self.bytes.saturating_add(data.len() as u64);
                }
                if self.body.is_end_stream() {
                    self.finish("complete");
                }
            }
            Some(Err(_)) => self.finish("error"),
            None => self.finish("complete"),
        }
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn size_hint(&self) -> http_body::SizeHint {
        self.body.size_hint()
    }
}

impl<F: FnOnce(Value)> Drop for Counted<F> {
    fn drop(&mut self) {
        self.finish("dropped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, stream};

    #[test]
    fn start_accepts_only_one_numeric_length() {
        let mut headers = HeaderMap::new();
        let logged = |h: &HeaderMap| {
            serde_json::from_str::<Value>(&start(h, r#"{"request_id":7}"#.into())).unwrap()
        };
        assert_eq!(logged(&headers).get("content_length"), Some(&Value::Null));
        for bad in ["+5", "private", "18446744073709551616", "1,2"] {
            headers.insert(header::CONTENT_LENGTH, bad.parse().unwrap());
            let row = logged(&headers);
            assert_eq!(row["content_length"], Value::Null);
            assert!(!row.to_string().contains(bad));
        }
        headers.insert(header::CONTENT_LENGTH, "0".parse().unwrap());
        assert_eq!(logged(&headers)["content_length"], 0);
        headers.insert(header::CONTENT_LENGTH, "1234".parse().unwrap());
        assert_eq!(logged(&headers)["content_length"], 1234);
        headers.append(header::CONTENT_LENGTH, "12".parse().unwrap());
        assert_eq!(logged(&headers)["content_length"], Value::Null);
    }

    #[test]
    fn start_classifies_the_length_and_counts_untagged_callers() {
        let mut headers = HeaderMap::new();
        let logged = |h: &HeaderMap| {
            serde_json::from_str::<Value>(&start(h, r#"{"request_id":7}"#.into())).unwrap()
        };
        let row = logged(&headers);
        assert_eq!(row["content_length_class"], Value::Null);
        assert_eq!(row["client_header_present"], false);
        headers.insert(header::USER_AGENT, "curl/8.0".parse().unwrap());
        assert_eq!(logged(&headers)["client_header_present"], false);
        headers.insert("x-quipu-client", " ".parse().unwrap());
        assert_eq!(logged(&headers)["client_header_present"], false);
        headers.insert("x-quipu-client", "seeds".parse().unwrap());
        headers.insert(header::CONTENT_LENGTH, "9000".parse().unwrap());
        let row = logged(&headers);
        assert_eq!(row["client_header_present"], true);
        assert_eq!(row["content_length"], 9000);
        assert_eq!(row["content_length_class"], "8-64K");
    }

    #[tokio::test]
    async fn body_size_uses_bytes_and_preserves_status_and_payload() {
        for payload in ["", "private π"] {
            let response = Response::builder()
                .status(403)
                .body(Body::from(payload))
                .unwrap();
            let (response, bytes) = measure(response, 42);
            assert_eq!(bytes, Some(payload.len() as u64));
            assert_eq!(response.status(), 403);
            assert_eq!(
                axum::body::to_bytes(response.into_body(), 100)
                    .await
                    .unwrap(),
                payload
            );
        }
    }

    #[tokio::test]
    async fn stream_counts_data_once_and_marks_partial_transfers() {
        for outcome in ["complete", "error", "dropped"] {
            let mut frames = vec![Ok("private"), Ok(" π")];
            if outcome == "error" {
                frames.push(Err(std::io::Error::other("private failure")));
            }
            let body = Body::from_stream(stream::iter(frames));
            assert_eq!(body.size_hint().exact(), None);
            let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = events.clone();
            {
                let mut stream = Body::new(Counted {
                    id: 42,
                    body,
                    bytes: 0,
                    emit: Some(move |row| sink.lock().unwrap().push(row)),
                })
                .into_data_stream();
                assert_eq!(stream.next().await.unwrap().unwrap(), "private");
                if outcome != "dropped" {
                    assert_eq!(stream.next().await.unwrap().unwrap(), " π");
                    if outcome == "error" {
                        assert!(stream.next().await.unwrap().is_err());
                    } else {
                        assert!(stream.next().await.is_none());
                    }
                }
            }
            assert_eq!(
                *events.lock().unwrap(),
                [json!({
                    "event":"response_body_end", "body_outcome":outcome,
                    "request_id":42, "server_process_id":std::process::id(),
                    "response_bytes": if outcome=="dropped" {7} else {10},
                })]
            );
        }
    }
}
