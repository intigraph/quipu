//! Sender authentication for outbound push deliveries.
//!
//! Each request carries `X-Quipu-Delivery-Id`, `X-Quipu-Timestamp` (Unix
//! seconds of the attempt) and `X-Quipu-Signature: sha256=<hex>`, the
//! HMAC-SHA256 of `<delivery id>\n<timestamp>\n<body>` under a shared key.
//! A receiver recomputes the MAC over the exact bytes it received, compares
//! in constant time and rejects a timestamp outside its replay window.
//!
//! The key is read from a file named in `[quipu.events] push_signing_key_file`.
//! Its bytes are never logged: [`SigningKey`]'s `Debug` prints only a length.

use std::path::Path;

use crate::error::{Error, Result};

/// Header carrying the stable delivery id (identical on every retry).
pub const DELIVERY_ID_HEADER: &str = "X-Quipu-Delivery-Id";
/// Header carrying the attempt's Unix timestamp in seconds.
pub const TIMESTAMP_HEADER: &str = "X-Quipu-Timestamp";
/// Header carrying `sha256=<hex HMAC>`.
pub const SIGNATURE_HEADER: &str = "X-Quipu-Signature";

/// Shorter keys are refused: HMAC-SHA256 wants at least 32 bytes of key.
pub const MIN_KEY_BYTES: usize = 32;

/// A loaded signing key. Deliberately not `Clone`-to-string or printable.
pub struct SigningKey(ring::hmac::Key);

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SigningKey(<redacted>)")
    }
}

impl SigningKey {
    /// Build a key from raw bytes, refusing one shorter than [`MIN_KEY_BYTES`].
    ///
    /// # Errors
    /// [`Error::InvalidValue`] for a short key; the message names the length
    /// only, never the bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < MIN_KEY_BYTES {
            return Err(Error::InvalidValue(format!(
                "push signing key is {} bytes; at least {MIN_KEY_BYTES} are required",
                bytes.len()
            )));
        }
        Ok(Self(ring::hmac::Key::new(ring::hmac::HMAC_SHA256, bytes)))
    }

    /// Read the key from `path`. Trailing ASCII whitespace (a final newline
    /// from an editor or `echo`) is not part of the key.
    ///
    /// # Errors
    /// The file cannot be read, or the key is too short. Errors name the path,
    /// never the contents.
    pub fn from_file(path: &Path) -> Result<Self> {
        let raw = std::fs::read(path).map_err(|e| {
            Error::InvalidValue(format!(
                "cannot read push signing key file {}: {e}",
                path.display()
            ))
        })?;
        let end = raw
            .iter()
            .rposition(|b| !b.is_ascii_whitespace())
            .map_or(0, |i| i + 1);
        Self::from_bytes(&raw[..end])
    }

    /// The `X-Quipu-Signature` header value for one attempt.
    #[must_use]
    pub fn sign(&self, delivery_id: &str, timestamp: i64, body: &str) -> String {
        let message = signed_message(delivery_id, timestamp, body);
        let tag = ring::hmac::sign(&self.0, &message);
        format!("sha256={}", hex::encode(tag.as_ref()))
    }

    /// Verify a header value produced by [`Self::sign`], in constant time.
    #[must_use]
    pub fn verify(&self, delivery_id: &str, timestamp: i64, body: &str, header: &str) -> bool {
        let Some(tag) = header
            .strip_prefix("sha256=")
            .and_then(|h| hex::decode(h).ok())
        else {
            return false;
        };
        let message = signed_message(delivery_id, timestamp, body);
        ring::hmac::verify(&self.0, &message, &tag).is_ok()
    }
}

fn signed_message(delivery_id: &str, timestamp: i64, body: &str) -> Vec<u8> {
    format!("{delivery_id}\n{timestamp}\n{body}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &[u8] = b"0123456789abcdef0123456789abcdef";

    #[test]
    fn signature_covers_id_timestamp_and_body() {
        let key = SigningKey::from_bytes(KEY).unwrap();
        let sig = key.sign("d-1-0-4", 1_800_000_000, "{\"events\":[]}");
        assert!(sig.starts_with("sha256="));
        assert!(key.verify("d-1-0-4", 1_800_000_000, "{\"events\":[]}", &sig));
        assert!(!key.verify("d-1-0-5", 1_800_000_000, "{\"events\":[]}", &sig));
        assert!(!key.verify("d-1-0-4", 1_800_000_001, "{\"events\":[]}", &sig));
        assert!(!key.verify("d-1-0-4", 1_800_000_000, "{\"events\":[1]}", &sig));
        let other = SigningKey::from_bytes(b"fedcba9876543210fedcba9876543210").unwrap();
        assert!(!other.verify("d-1-0-4", 1_800_000_000, "{\"events\":[]}", &sig));
    }

    /// Interoperability: the tag is plain RFC 2104 HMAC-SHA256 over the
    /// documented message, so any receiver library reproduces it.
    #[test]
    fn matches_reference_hmac() {
        let key = SigningKey::from_bytes(KEY).unwrap();
        // RFC 2104 with SHA-256, written out independently of `ring`.
        let expected = {
            use sha2::{Digest as _, Sha256};
            let mut block = [0_u8; 64];
            block[..KEY.len()].copy_from_slice(KEY);
            let pad = |b: u8| block.map(|k| k ^ b);
            let inner = Sha256::new()
                .chain_update(pad(0x36))
                .chain_update(b"id\n7\nbody")
                .finalize();
            Sha256::new()
                .chain_update(pad(0x5c))
                .chain_update(inner)
                .finalize()
        };
        assert_eq!(
            key.sign("id", 7, "body"),
            format!("sha256={}", hex::encode(expected))
        );
    }

    #[test]
    fn short_keys_are_refused_and_debug_never_prints_the_key() {
        let err = SigningKey::from_bytes(b"short").unwrap_err().to_string();
        assert!(err.contains("5 bytes"), "{err}");
        assert!(!err.contains("short"), "the key bytes leaked: {err}");
        let key = SigningKey::from_bytes(KEY).unwrap();
        assert_eq!(format!("{key:?}"), "SigningKey(<redacted>)");
    }

    #[test]
    fn file_key_ignores_a_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("push.key");
        std::fs::write(&path, [KEY, b"\n"].concat()).unwrap();
        let from_file = SigningKey::from_file(&path).unwrap();
        let direct = SigningKey::from_bytes(KEY).unwrap();
        assert_eq!(from_file.sign("a", 1, "b"), direct.sign("a", 1, "b"));
        let missing = SigningKey::from_file(&dir.path().join("absent")).unwrap_err();
        assert!(missing.to_string().contains("absent"));
    }
}
