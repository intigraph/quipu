//! Content of one stored grant, read only after its ID and revision are
//! trusted from the place outside that content.
use std::borrow::Cow;

use rusqlite::types::ValueRef;
use serde::de::DeserializeOwned;

/// Everything the content of a stored grant can turn out to be.
#[derive(Debug)]
pub(crate) enum StoredGrant<G> {
    Valid(G),
    /// Blocked: a readable record that fails validation.
    Invalid(G),
    /// Blocked: no record can be read, for whatever reason.
    Unreadable,
}

impl<G: DeserializeOwned> StoredGrant<G> {
    /// The only way from a raw stored value to a grant. It returns no `Result`,
    /// so no defect of one value can end the scan that reads the others: every
    /// failure of `text`, the parser or `validate` is a blocked grant.
    pub(crate) fn read(
        raw: ValueRef<'_>,
        text: impl FnOnce(ValueRef<'_>) -> Option<Cow<'_, str>>,
        validate: impl FnOnce(&G) -> crate::Result<()>,
    ) -> Self {
        let parsed = text(raw)
            // Serde would also accept a list of field values in order.
            .filter(|json| json.trim_start().starts_with('{'))
            .and_then(|json| serde_json::from_str::<G>(&json).ok());
        match parsed {
            Some(grant) if validate(&grant).is_ok() => Self::Valid(grant),
            Some(grant) => Self::Invalid(grant),
            None => Self::Unreadable,
        }
    }

    /// The readable record, valid or not. The caller must refuse everything
    /// if it contradicts the trusted ID, revision or issuer.
    pub(crate) fn record(&self) -> Option<&G> {
        match self {
            Self::Valid(grant) | Self::Invalid(grant) => Some(grant),
            Self::Unreadable => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_storage_class_without_a_record_is_unreadable() {
        for raw in [
            ValueRef::Null,
            ValueRef::Integer(7),
            ValueRef::Real(1.5),
            ValueRef::Blob(b"{}"),
            ValueRef::Text(b"\xff\x00"),
            ValueRef::Text(b""),
            ValueRef::Text(b"[]"),
        ] {
            let read = StoredGrant::<serde_json::Value>::read(
                raw,
                |raw| raw.as_str().ok().map(Cow::Borrowed),
                |_| Ok(()),
            );
            assert!(matches!(read, StoredGrant::Unreadable), "{raw:?}");
        }
    }
}
