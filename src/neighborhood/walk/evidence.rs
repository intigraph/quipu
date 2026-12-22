//! Resolve only the witnesses used by a ranked row in the still-open snapshot.
use super::*;
use crate::mcp::tools::search_confidence::Policy;
use crate::namespace::{RDFS_SUBCLASS_OF, RDFS_SUBPROPERTY_OF};
use crate::owl::schema_closure::Relation;
use serde_json::Map;
use sha2::{Digest, Sha256};

const MAX_REFS: usize = 4096;

enum Failure {
    Missing,
    Limit,
    Store(crate::Error),
}
impl From<crate::Error> for Failure {
    fn from(e: crate::Error) -> Self {
        Self::Store(e)
    }
}
type Proof<T> = std::result::Result<T, Failure>;

struct Evidence<'a, 's> {
    store: &'a Store,
    snapshot: &'a Snapshot<'s>,
    map: Map<String, Value>,
    remaining: usize,
}

impl Evidence<'_, '_> {
    fn add(&mut self, key: String, value: Value) -> Proof<String> {
        crate::time::check_request_deadline()?;
        self.remaining = self.remaining.checked_sub(1).ok_or(Failure::Limit)?;
        self.map.entry(key.clone()).or_insert(value);
        Ok(key)
    }

    fn assertion(&mut self, mut value: Value) -> Proof<String> {
        let tx = value["tx"].as_i64().ok_or(Failure::Missing)?;
        let source = self
            .store
            .get_transaction(tx)?
            .ok_or(Failure::Missing)?
            .source;
        value["source"] = json!(source);
        value.as_object_mut().unwrap().remove("text");
        let key = crate::neighborhood::evidence_key(&value);
        self.add(key, value)
    }

    fn fact(&mut self, f: &crate::Fact) -> Proof<String> {
        let object =
            crate::rdf_terms_v2::cell(self.store, &f.value).map_err(|_| Failure::Missing)?;
        self.assertion(json!({"subject":self.store.resolve(f.entity)?,"predicate":self.store.resolve(f.attribute)?,
            "object":object,"graph":crate::schema::ROOT_GRAPH_IRI,"tx":f.tx,
            "valid_from":f.valid_from,"valid_to":f.valid_to}))
    }

    // Row IDs are local cursors only. Re-read the actual directed assertion
    // under the same graph, operation and validity predicates before export.
    fn read(&self, condition: &str, args: impl rusqlite::Params) -> Proof<crate::Fact> {
        let sql=format!("SELECT e,a,v,tx,valid_from,valid_to,op FROM facts WHERE g=0 AND op=1
            AND ((?1 IS NULL AND valid_to IS NULL) OR
            (valid_from<=?1 AND (valid_to IS NULL OR valid_to>?1))) AND {condition} ORDER BY tx LIMIT 1");
        let mut stmt = self
            .store
            .conn
            .prepare_cached(&sql)
            .map_err(crate::Error::from)?;
        Store::collect_facts(&mut stmt, args)?
            .pop()
            .ok_or(Failure::Missing)
    }

    fn axioms(&mut self, state: State<'_>) -> Proof<Vec<String>> {
        let (_, path) = self.snapshot.closure.proof(state).ok_or(Failure::Missing)?;
        path.into_iter().map(|a|{
            let predicate=match a.relation {
                Relation::Subclass=>RDFS_SUBCLASS_OF,
                Relation::Subproperty=>RDFS_SUBPROPERTY_OF,
                Relation::Inverse=>"http://www.w3.org/2002/07/owl#inverseOf",
            };
            let value=json!({"subject":a.subject,"predicate":predicate,"object":a.object,
                "ontology":a.source.name,"version":a.source.version,"turtle_digest":a.source.turtle_digest});
            self.add(crate::neighborhood::evidence_key(&value),value)
        }).collect()
    }

    fn eligibility(&mut self, walk: &Walk, mut node: Id, ex: &mut Value) -> Proof<()> {
        let at = self.snapshot.valid_at;
        ex["hops"] = json!(walk.distance[&node]);
        if let Some(id) = walk.types.get(&node) {
            let f = self.read("rowid=?2 AND e=?3", params![at, id, node])?;
            let Ref(class) = f.value else {
                return Err(Failure::Missing);
            };
            let iri = self.store.resolve(class)?;
            ex["type_proof"] =
                json!({"fact":self.fact(&f)?,"axioms":self.axioms(State::Class(&iri))?});
        }
        let mut path = Vec::new();
        while let Some(&(from, step)) = walk.parent.get(&node) {
            let (s, o, direction) = match step.direction {
                Direction::In => (node, from, "in"),
                Direction::Out => (from, node, "out"),
            };
            let f = self.read(
                "e=?2 AND a=?3 AND v=?4",
                params![at, s, step.predicate, Ref(o).to_bytes()],
            )?;
            let iri = self.store.resolve(step.predicate)?;
            let axioms = if iri == OWL_SAME_AS {
                vec![]
            } else {
                self.axioms(State::Predicate(&iri, step.direction))?
            };
            path.push(json!({"fact":self.fact(&f)?,"direction":direction,"axioms":axioms}));
            node = from;
        }
        path.reverse();
        let (rank, (_, id)) = walk
            .seed_hits
            .iter()
            .enumerate()
            .find(|(_, seed)| seed.0 == node)
            .ok_or(Failure::Missing)?;
        let label = self.read("rowid=?2 AND e=?3", params![at, id, node])?;
        ex["seed"] = json!(self.store.resolve(node)?);
        ex["seed_rank"] = json!(rank + 1);
        ex["seed_fact"] = json!(self.fact(&label)?);
        ex["path"] = json!(path);
        Ok(())
    }

    fn row(&mut self, walk: &Walk, row: &mut Value) -> Proof<()> {
        let entity = row["entity"].as_str().ok_or(Failure::Missing)?;
        let node = self
            .store
            .lookup(entity)?
            .filter(|id| walk.eligible.contains(id))
            .ok_or(Failure::Missing)?;
        let mut ex = row["explain"].take();
        self.eligibility(walk, node, &mut ex)?;
        let mut support = BTreeSet::new();
        if ex["keyword_rank"].is_number() {
            let source = &ex["keyword_source"];
            if source["subject"] != row["entity"]
                || source["graph"] != crate::schema::ROOT_GRAPH_IRI
                || source["object"]["type"] != "literal"
                || source["object"]["value"] != source["text"]
            {
                return Err(Failure::Missing);
            }
            let key = self.assertion(source.clone())?;
            ex["keyword_source"]["support"] = json!([key]);
            support.insert(key);
        }
        if ex["semantic_rank"].is_number() {
            let mut facts = Vec::new();
            let text = crate::embedding::root_text_with_support(
                self.store,
                node,
                self.snapshot.valid_at,
                &mut |f| {
                    if facts.len() <= self.remaining {
                        facts.push(f.clone());
                    }
                },
            )?;
            if facts.is_empty() || ex["semantic_source"]["text"] != text {
                return Err(Failure::Missing);
            }
            let keys = facts
                .iter()
                .map(|f| self.fact(f))
                .collect::<Proof<BTreeSet<_>>>()?;
            ex["semantic_source"]["support"] = json!(keys);
            support.extend(keys);
        }
        if support.is_empty() {
            return Err(Failure::Missing);
        }
        row["support"] = json!(support);
        if self.snapshot.plan.request.explain {
            row["explain"] = ex;
        }
        Ok(())
    }
}

pub(super) fn admit(
    store: &Store,
    snapshot: &Snapshot<'_>,
    walk: &Walk,
    mut rows: Vec<Value>,
    out: &mut Value,
) -> Result<()> {
    let request = &snapshot.plan.request;
    let mut evidence = Evidence {
        store,
        snapshot,
        map: Map::new(),
        remaining: MAX_REFS,
    };
    let mut missing = 0;
    for row in &mut rows {
        match evidence.row(walk, row) {
            Ok(()) => {}
            Err(Failure::Store(e)) => return Err(e),
            Err(Failure::Missing) => {
                missing += 1;
                row["reason"] = json!("lineage_unavailable");
            }
            Err(Failure::Limit) => {
                out["neighborhood"]["status"] = json!("partial");
                out["neighborhood"]["truncated"] = json!(true);
                out["neighborhood"]["reasons"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("evidence_limit"));
                break;
            }
        }
    }
    for row in &mut rows {
        if !request.explain || row["explain"].is_null() {
            row.as_object_mut().unwrap().remove("explain");
        }
    }
    out["neighborhood"]["unsupported_count"] = json!(missing);
    out["neighborhood"]["evidence_count"] = json!(evidence.map.len());
    if request.explain {
        let mut digest = Sha256::new();
        for f in &snapshot.plan.vector {
            digest.update(f.to_le_bytes());
        }
        out["replay"] = json!({"query_vector_sha256":format!("{:x}",digest.finalize()),
            "model":snapshot.plan.recipe,"snapshot_tx":snapshot.snapshot_tx,"request":request});
        out["evidence"] = Value::Object(evidence.map);
    }
    out["results"] = Value::Array(rows);
    let input = json!({"query":request.query});
    Policy::parse(&input)?.annotate(&input, out)?;
    let status = &out["neighborhood"]["status"];
    let reason = if status != "ok" {
        Some(status.clone())
    } else if out["results"][0]["reason"] == "lineage_unavailable" {
        Some(json!("lineage_unavailable"))
    } else {
        None
    };
    if let Some(reason) = reason {
        out["insufficient_context"] = json!(true);
        out["context_results"] = json!([]);
        out["context"]["outcome"] = json!("NO CONTEXT");
        out["context"]["reason"] = reason;
    }
    let accepted = out["context_results"].as_array_mut().unwrap();
    accepted.retain(|row| row["support"].is_array());
    out["context"]["admitted_count"] = json!(accepted.len());
    Ok(())
}
