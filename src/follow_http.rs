//! The primary over HTTP, for [`crate::follow`].
//!
//! Every request carries `X-Quipu-Client: replica-follower` and follows no
//! redirects. A page read is bounded in time; the stream's read timeout is three
//! heartbeats, so a silent connection is dropped and reopened from
//! the cursor rather than held forever.

use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

use crate::follow::{CLIENT, Feed, PAGE_MAX_BYTES, PageTooLarge, SourceRefused};

/// The stream's heartbeat is 15 s; three missed beats mean the connection is gone.
const STREAM_IDLE: Duration = Duration::from_secs(45);
const PAGE_TIMEOUT: Duration = Duration::from_secs(60);
/// The most of a refusal's body that is read and repeated.
const REASON_MAX_BYTES: u64 = 4096;

/// A primary at `base` (no trailing slash needed).
pub struct Http {
    base: String,
    agent: ureq::Agent,
    stream_agent: ureq::Agent,
}

impl Http {
    /// A feed from the primary at `base`.
    #[must_use]
    pub fn new(base: &str) -> Self {
        let build = |read: Duration| {
            ureq::AgentBuilder::new()
                .redirects(0)
                .timeout_connect(Duration::from_secs(5))
                .timeout_read(read)
                .build()
        };
        Self {
            base: base.trim_end_matches('/').to_string(),
            agent: build(PAGE_TIMEOUT),
            stream_agent: build(STREAM_IDLE),
        }
    }
}

impl Http {
    /// The primary's graphs frozen into packs. The change feed does not carry
    /// them, so a follower does not hold them; the run states how many.
    ///
    /// # Errors
    /// A transport failure or an unreadable response: the count is UNKNOWN.
    pub fn frozen_graphs(&self) -> std::io::Result<Vec<String>> {
        let body = self
            .agent
            .get(&format!("{}/graphs", self.base))
            .set("X-Quipu-Client", CLIENT)
            .call()
            .map_err(|e| transport(&e))?
            .into_string()?;
        let graphs: serde_json::Value =
            serde_json::from_str(&body).map_err(std::io::Error::other)?;
        let list = graphs.get("graphs").unwrap_or(&graphs);
        let list = list
            .as_array()
            .ok_or_else(|| std::io::Error::other("/graphs is not a list"))?;
        Ok(list
            .iter()
            .filter(|g| g["lifecycle"] == "frozen")
            .filter_map(|g| g["iri"].as_str().map(str::to_string))
            .collect())
    }
}

fn transport(error: &ureq::Error) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

/// A feed request's failure. 400 and 409 are the source's answer about this
/// cursor (an unservable retraction, a cursor behind a migration boundary): the
/// same request gets the same answer, so they are [`SourceRefused`] with the
/// source's text. Every other failure stays a transport failure to retry.
fn feed_error(error: ureq::Error) -> std::io::Error {
    match error {
        ureq::Error::Status(status @ (400 | 409), response) => {
            let mut bytes = Vec::new();
            // A body that cannot be read leaves the status as the reason.
            let _ = response
                .into_reader()
                .take(REASON_MAX_BYTES)
                .read_to_end(&mut bytes);
            std::io::Error::other(SourceRefused(reason(status, &bytes)))
        }
        other => transport(&other),
    }
}

fn reason(status: u16, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let stated = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string));
    match stated.as_deref().unwrap_or(text.trim()) {
        "" => format!("HTTP {status}"),
        stated => format!("HTTP {status}: {stated}"),
    }
}

/// The body read up to `cap` bytes; a longer one is [`PageTooLarge`]. ureq's
/// own `into_string` stops at 10 MiB with an error indistinguishable from a
/// transport failure, so a legitimately large page was retried forever.
///
/// The cap is checked on raw bytes BEFORE decoding: a cut at `cap + 1` can split
/// a multi-byte character, and decoding first would turn an oversized page into
/// an `InvalidData` error the bootstrap retries forever.
fn read_capped(reader: impl Read, cap: u64) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    reader.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(std::io::Error::other(PageTooLarge));
    }
    String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

impl Feed for Http {
    fn page(&mut self, since: i64, limit: usize) -> std::io::Result<String> {
        let response = self
            .agent
            .get(&format!("{}/changes", self.base))
            .query("since", &since.to_string())
            .query("limit", &limit.to_string())
            .query("capture", "old_and_new_values")
            .set("X-Quipu-Client", CLIENT)
            .call()
            .map_err(feed_error)?;
        read_capped(response.into_reader(), PAGE_MAX_BYTES)
    }

    fn stream(&mut self, since: i64) -> std::io::Result<Box<dyn BufRead>> {
        let response = self
            .stream_agent
            .get(&format!("{}/changes/stream", self.base))
            .query("since", &since.to_string())
            .set("Accept", "text/event-stream")
            .set("X-Quipu-Client", CLIENT)
            .call()
            .map_err(feed_error)?;
        Ok(Box::new(BufReader::new(response.into_reader())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_past_ureqs_ten_mib_default_is_read_whole() {
        let body = "x".repeat(11 << 20);
        assert_eq!(
            read_capped(body.as_bytes(), PAGE_MAX_BYTES).unwrap().len(),
            11 << 20
        );
    }

    #[test]
    fn a_page_over_the_cap_is_too_large_not_a_transport_failure() {
        let error = read_capped("x".repeat(101).as_bytes(), 100).unwrap_err();
        assert!(matches!(error.get_ref(), Some(e) if e.is::<PageTooLarge>()));
        assert_eq!(
            read_capped("x".repeat(100).as_bytes(), 100).unwrap().len(),
            100
        );
    }

    #[test]
    fn a_refusal_keeps_the_sources_reason_and_other_statuses_stay_transport() {
        let status = |code: u16, body: &str| {
            let response = ureq::Response::new(code, "status", body).unwrap();
            feed_error(ureq::Error::Status(code, response))
        };
        for (code, body, want) in [
            (
                400,
                r#"{"error":"tx 7 is unservable"}"#,
                "HTTP 400: tx 7 is unservable",
            ),
            (409, r#"{"error":"boundary"}"#, "HTTP 409: boundary"),
            (400, "plain text", "HTTP 400: plain text"),
            (400, "", "HTTP 400"),
        ] {
            assert_eq!(crate::follow::refusal(&status(code, body)), Some(want));
        }
        for code in [401, 403, 404, 408, 429, 500, 503] {
            assert!(
                crate::follow::refusal(&status(code, "x")).is_none(),
                "{code}"
            );
        }
    }

    #[test]
    fn an_oversized_unicode_page_is_too_large_even_when_the_cut_splits_a_character() {
        // grant's #843 SAME: valid JSON with multi-byte characters over the
        // cap. Decoding before the size check gave InvalidData, retried
        // forever as a transport failure.
        let body = format!("{{\"v\":\"{}\"}}", "é".repeat(60));
        assert!(body.len() > 100);
        let error = read_capped(body.as_bytes(), 100).unwrap_err();
        assert!(
            matches!(error.get_ref(), Some(e) if e.is::<PageTooLarge>()),
            "{error:?}"
        );
        assert_eq!(
            read_capped(body.as_bytes(), body.len() as u64).unwrap(),
            body
        );
    }
}
