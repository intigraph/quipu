//! Check the sealed copy without holding it in memory.
//!
//! The stop, its status and its reverse need only the sealed [`Status`], but
//! must first re-prove the whole copy against it. This decodes one fact at a
//! time and applies the checks of [`Plan::verify`] to the member digests.
use super::super::bounded_sort::SortedRows;
use super::*;
use serde::de::{DeserializeSeed, Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::fmt;

impl Store {
    /// [`Self::read_prepare`] for a caller that needs only the status: the
    /// same checks, with memory independent of the number of sealed facts.
    pub(in crate::store) fn read_prepare_status(&self) -> Result<Option<Status>> {
        let Some(document) = self.prepare_document()? else {
            return Ok(None);
        };
        let sealed = self.decode_prepare_with(&document, Sealed { store: self })?;
        verify_set(&sealed.status, &sealed.catalog)?;
        if sealed.members.len() != sealed.status.members.len() {
            return Err(refused("invalid sealed set membership"));
        }
        for (member, (count, digest)) in sealed.status.members.iter().zip(&sealed.members) {
            verify_member(member, *count, digest)?;
        }
        self.prepare_pin_unchanged(&sealed.status)?;
        Ok(Some(sealed.status))
    }
}

struct SealedPlan {
    status: Status,
    catalog: Vec<u8>,
    /// Fact count and multiset digest of each member, as actually stored.
    members: Vec<(usize, String)>,
}

#[derive(Clone, Copy)]
struct Sealed<'a> {
    store: &'a Store,
}

impl<'de> DeserializeSeed<'de> for Sealed<'_> {
    type Value = SealedPlan;
    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        input: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        input.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Sealed<'_> {
    type Value = SealedPlan;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a sealed graph-set plan")
    }
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let (mut status, mut catalog, mut members) = (None::<Status>, None, None);
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "status" if status.is_none() => status = Some(map.next_value()?),
                "catalog" if catalog.is_none() => catalog = Some(map.next_value()?),
                "facts" if members.is_none() => {
                    // The writer puts the status first; it names the members.
                    let status = status
                        .as_ref()
                        .ok_or_else(|| A::Error::custom("sealed facts precede their status"))?;
                    members = Some(map.next_value_seed(Members {
                        store: self.store,
                        members: &status.members,
                    })?);
                }
                other => {
                    return Err(A::Error::custom(format!(
                        "unknown or repeated plan field `{other}`"
                    )));
                }
            }
        }
        Ok(SealedPlan {
            status: status.ok_or_else(|| A::Error::missing_field("status"))?,
            catalog: catalog.ok_or_else(|| A::Error::missing_field("catalog"))?,
            members: members.ok_or_else(|| A::Error::missing_field("facts"))?,
        })
    }
}

struct Members<'a> {
    store: &'a Store,
    members: &'a [Member],
}

impl<'de> DeserializeSeed<'de> for Members<'_> {
    type Value = Vec<(usize, String)>;
    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        input: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        input.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Members<'_> {
    type Value = Vec<(usize, String)>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the facts of every sealed member")
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut found = Vec::with_capacity(self.members.len());
        for member in self.members {
            match seq.next_element_seed(Rows {
                store: self.store,
                graph: &member.graph,
            })? {
                Some(read) => found.push(read),
                None => return Ok(found),
            }
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(A::Error::custom("facts of a member outside the sealed set"));
        }
        Ok(found)
    }
}

struct Rows<'a> {
    store: &'a Store,
    graph: &'a str,
}

impl<'de> DeserializeSeed<'de> for Rows<'_> {
    type Value = (usize, String);
    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        input: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        input.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Rows<'_> {
    type Value = (usize, String);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the facts of one sealed member")
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut lines = SortedRows::new(self.store);
        let mut count = 0;
        while let Some(fact) = seq.next_element::<Fact>()? {
            let fact = fact.unseal().map_err(A::Error::custom)?;
            lines
                .push(fact.canonical(self.graph).into_bytes())
                .map_err(A::Error::custom)?;
            count += 1;
        }
        let digest = super::super::routed_reverse::multiset_sha256(lines);
        Ok((count, digest.map_err(A::Error::custom)?))
    }
}
