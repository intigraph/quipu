//! Read the class and slot together, then recheck both under the writer reservation.
use super::{Store, conditional::SetExpectation, ops::retraction_datums};
use crate::{
    Datum, Error, Fact, Op, Result, Value,
    crew_credentials::{Datatype, PredicateGrant},
};

fn denied() -> Error {
    Error::PolicyDenied("predicate access denied".into())
}

pub(super) struct Guard {
    grant: PredicateGrant,
    expected: Option<i64>,
}

impl Guard {
    pub(super) fn verify(&self, store: &Store, entity: i64, attribute: i64) -> Result<()> {
        self.grant.check_class_graph(store)?;
        let head = self.grant.head(store, entity, Some(attribute))?;
        if head.map(|f| f.tx) != self.expected {
            return Err(Error::ConditionalWriteConflict);
        }
        Ok(())
    }
}

impl PredicateGrant {
    fn literal(&self, lexical: &str) -> Result<Value> {
        match self.datatype {
            Datatype::String => Ok(Value::Str(lexical.into())),
            Datatype::DateTime if lexical.parse::<oxsdatatypes::DateTime>().is_ok() => {
                Ok(Value::Typed {
                    lexical: lexical.into(),
                    datatype: "http://www.w3.org/2001/XMLSchema#dateTime".into(),
                })
            }
            Datatype::DateTime => Err(Error::InvalidValue("expected xsd:dateTime".into())),
        }
    }

    fn check_class_graph(&self, store: &Store) -> Result<()> {
        if let Some(graph) = &self.class_graph {
            crate::moved_graphs::WriteGraphs::default().check_named(store, graph)?;
        }
        Ok(())
    }

    fn head(&self, store: &Store, entity: i64, attribute: Option<i64>) -> Result<Option<Fact>> {
        let ty = store
            .lookup(crate::namespace::RDF_TYPE)?
            .ok_or_else(denied)?;
        let class_graph = match &self.class_graph {
            None => crate::schema::ROOT_GRAPH,
            Some(iri) => store.lookup(iri)?.ok_or_else(denied)?,
        };
        // One snapshot for eligibility and the ROOT slot, including on recheck.
        let mut stmt = store.conn.prepare(
            "SELECT e,a,v,tx,valid_from,valid_to,op FROM facts
             WHERE g=?4 AND e=?1 AND a=?2 AND op=1 AND valid_to IS NULL
             UNION ALL
             SELECT e,a,v,tx,valid_from,valid_to,op FROM facts
             WHERE g=0 AND e=?1 AND a=?3 AND op=1 AND valid_to IS NULL",
        )?;
        let facts = Store::collect_facts(
            &mut stmt,
            rusqlite::params![entity, ty, attribute, class_graph],
        )?;
        let mut allowed = false;
        for f in &facts {
            if f.attribute == ty
                && let Value::Ref(id) = f.value
                && self.subject_classes.contains(&store.resolve(id)?)
            {
                allowed = true;
                break;
            }
        }
        if !allowed {
            return Err(denied());
        }
        let mut values = facts.into_iter().filter(|f| Some(f.attribute) == attribute);
        let head = values.next();
        if values.next().is_some() {
            return Err(Error::ConditionalWriteConflict);
        }
        if let Some(f) = &head {
            let (Value::Str(lexical) | Value::Typed { lexical, .. }) = &f.value else {
                return Err(denied());
            };
            if self.literal(lexical).map_err(|_| denied())? != f.value {
                return Err(denied());
            }
        }
        Ok(head)
    }

    fn slot(&self, store: &Store, subject: &str, predicate: &str) -> Result<(i64, Option<Fact>)> {
        if self.predicate != predicate || oxrdf::NamedNode::new(subject).is_err() {
            return Err(denied());
        }
        // A missing predicate must belong to the same snapshot as eligibility,
        // even for a no-op CAS that returns before taking a writer reservation.
        let _snapshot = if store.conn.is_autocommit() {
            Some(store.conn.unchecked_transaction()?)
        } else {
            None
        };
        // A subject added only in the owner may have no local id.
        self.check_class_graph(store)?;
        let entity = store.lookup(subject)?.ok_or_else(denied)?;
        Ok((entity, self.head(store, entity, store.lookup(predicate)?)?))
    }

    /// Read the singleton literal and its assertion transaction in ROOT.
    pub fn current(
        &self,
        store: &Store,
        subject: &str,
        predicate: &str,
    ) -> Result<Option<(String, i64)>> {
        let (_, head) = self.slot(store, subject, predicate)?;
        Ok(head.map(|f| {
            (
                f.value.as_lexical().expect("validated literal").to_owned(),
                f.tx,
            )
        }))
    }

    /// Match an assertion transaction (or absence) and return the resulting head.
    pub fn compare_and_set(
        &self,
        store: &mut Store,
        subject: &str,
        predicate: &str,
        expected: Option<i64>,
        value: Option<&str>,
        actor: &str,
    ) -> Result<Option<i64>> {
        let (entity, head) = self.slot(store, subject, predicate)?;
        if head.as_ref().map(|f| f.tx) != expected {
            return Err(Error::ConditionalWriteConflict);
        }
        let new = value.map(|s| self.literal(s)).transpose()?;
        if head.as_ref().map(|f| &f.value) == new.as_ref() {
            return Ok(expected);
        }
        let attribute = store.intern(predicate)?;
        let slot = SetExpectation {
            entity,
            attribute,
            values: head.iter().map(|f| f.value.to_bytes()).collect(),
            cas: Some(Guard {
                grant: self.clone(),
                expected,
            }),
        };
        let now = crate::time::now_iso();
        let mut datums = retraction_datums(head.as_slice());
        if let Some(value) = new {
            datums.push(Datum {
                entity,
                attribute,
                value,
                valid_from: now.clone(),
                valid_to: None,
                op: Op::Assert,
            });
        }
        let tx = store.transact_to_graph_scoped_checked(
            &datums,
            &now,
            Some(actor),
            Some("predicate-cas"),
            0,
            None,
            &[],
            Some(&slot),
        )?;
        Ok(value.map(|_| tx))
    }
}

#[cfg(test)]
mod tests;
