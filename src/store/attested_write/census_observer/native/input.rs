//! One owned native input, shared without cloning its values. Preparation is
//! before SQLite reservation; no mutable handle escapes the private handoff.
use crate::store::Datum;
use std::sync::Arc;

pub(in crate::store::attested_write) enum Input {
    Owned(Vec<Datum>),
    Shared(Arc<Vec<Datum>>),
}

impl AsRef<[Datum]> for Input {
    fn as_ref(&self) -> &[Datum] {
        match self {
            Self::Owned(datums) => datums,
            Self::Shared(datums) => datums,
        }
    }
}

pub(in crate::store::attested_write) struct Prepared {
    holder: Option<Arc<Vec<Datum>>>,
    nonce: String,
    content_hash: String,
    graph: String,
}

impl Prepared {
    pub(in crate::store::attested_write) fn new() -> Self {
        let holder = super::super::current().and_then(|observer| {
            observer.native.scope.as_ref()?;
            Some(Arc::new(Vec::new()))
        });
        // Native nonces and SHA-256 digests each have 32 hex-encoded bytes.
        // These capacities are hints only. Capture still checks actual lengths.
        let armed = holder.is_some();
        Self {
            holder,
            nonce: String::with_capacity(if armed { 64 } else { 0 }),
            content_hash: String::with_capacity(if armed { "sha256:".len() + 64 } else { 0 }),
            // Cover short graph IRIs without retaining the full metadata limit per row.
            graph: String::with_capacity(if armed { 64 } else { 0 }),
        }
    }

    #[cfg(test)]
    pub(super) fn identity_buffers(&self) -> (*const u8, *const u8, *const u8) {
        (
            self.nonce.as_ptr(),
            self.content_hash.as_ptr(),
            self.graph.as_ptr(),
        )
    }

    pub(super) fn identity(&mut self, receipt: &super::Receipt) -> (String, String, String) {
        self.nonce.push_str(&receipt.challenge.nonce);
        self.content_hash.push_str(&receipt.content_hash);
        self.graph.push_str(&receipt.challenge.proposal.graph);
        (
            std::mem::take(&mut self.nonce),
            std::mem::take(&mut self.content_hash),
            std::mem::take(&mut self.graph),
        )
    }

    /// A failed uniqueness check leaves the native input intact. No allocation
    /// occurs here: only the already materialized Vec is moved into its holder.
    pub(super) fn share(&mut self, datums: Vec<Datum>) -> Result<Arc<Vec<Datum>>, Vec<Datum>> {
        let Some(holder) = self.holder.as_mut().and_then(Arc::get_mut) else {
            return Err(datums);
        };
        *holder = datums;
        Ok(self.holder.take().expect("unique prepared holder"))
    }
}

// Reproduce the original deep-copy path only in parity controls, never runtime.
#[cfg(test)]
thread_local! {
    pub(super) static COPY_INPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_or_aliased_holder_returns_the_same_owned_input() {
        let mut empty = Prepared::new();
        assert!(empty.holder.is_none());
        assert_eq!(empty.graph.capacity(), 0);
        assert_eq!(empty.nonce.capacity() + empty.content_hash.capacity(), 0);
        let datums = vec![Datum {
            entity: 1,
            attribute: 2,
            value: crate::types::Value::Str("untouched".into()),
            valid_from: "2026-01-01T00:00:00Z".into(),
            valid_to: None,
            op: crate::types::Op::Assert,
        }];
        let pointer = datums.as_ptr();
        let returned = empty.share(datums).unwrap_err();
        assert_eq!(pointer, returned.as_ptr());
        assert_eq!(
            returned[0].value.to_bytes(),
            crate::types::Value::Str("untouched".into()).to_bytes()
        );
        let holder = Arc::new(Vec::new());
        let alias = Arc::clone(&holder);
        let mut aliased = Prepared {
            holder: Some(holder),
            ..empty
        };
        assert!(aliased.share(Vec::new()).is_err());
        assert!(alias.is_empty());
    }
}
