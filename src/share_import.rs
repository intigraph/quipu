//! Quarantined import and composition for git-native knowledge shares.

use std::collections::{BTreeMap, BTreeSet};

use oxrdf::{NamedNode, NamedOrBlankNode, Term, Triple};
use oxrdfio::{RdfFormat, RdfParser, RdfSerializer};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::share::{ShareManifest, manifest_bytes, sha256};
use crate::share_scrub::ShareDestination;
use crate::store::Store;

pub use crate::share_import_resolve::{PreparedImport, prepare as prepare_import};
pub use crate::share_review::{import_share, import_share_prepared, promote_import};

mod identity;
pub(crate) use identity::{import_id, provenance_source, staging_graph};

const SCHEMA_V1: &str = "https://github.com/scbrown/quipu/share-manifest/v1";
const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";

/// Wire request accepted by `POST /import`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareImportRequest {
    pub manifest: ShareManifest,
    pub export_ntriples: String,
    pub shapes_turtle: String,
    /// The `queries.ttl` member, when the share carries one (aegis-fxpbys.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queries_turtle: Option<String>,
    /// Verified ancillary evidence, retained separately; never loaded as graph or policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignments_turtle: Option<String>,
    /// Verbatim source of the sealed competency contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub competency_toml: Option<String>,
    /// Sealed compiled command descriptions; never executed by import.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands_turtle: Option<String>,
    /// Registry namespace for the share's queries; defaults to one derived from
    /// the producer's store identity (`share_queries::default_namespace`).
    #[serde(default)]
    pub query_namespace: Option<String>,
    /// Replace differing same-namespace queries and close ones this share no
    /// longer carries. Off by default: a collision is reported, never resolved.
    #[serde(default)]
    pub replace_queries: bool,
    pub source: String,
    #[serde(default)]
    pub actor: Option<String>,
    /// Apply exact canonical-name matches as IRI rewrites at import time, as
    /// releases before aegis-i48b9w did unconditionally.
    ///
    /// Defaults to FALSE, and the default is the point: an exact name match is a
    /// PROPOSAL. `#[serde(default)]` means every existing caller keeps
    /// deserialising and silently gets the safe behaviour, so the destructive
    /// path is one a caller now has to ask for by name.
    #[serde(default)]
    pub accept_exact: bool,
    /// External attestation over the v1 manifest identity (aegis-c9c44).
    ///
    /// NOT ON WASM. `session_attestation` is `cfg(not(wasm32))` — signature
    /// verification needs `ring`, which the browser build does not carry. A wasm
    /// consumer therefore has no attestation concept at all, which is honest:
    /// offering the field and never checking it would be worse than not having it.
    #[cfg(not(target_arch = "wasm32"))]
    ///
    /// OPTIONAL, and `#[serde(default)]` so every existing caller keeps
    /// deserialising unchanged. Absence is not silence: it is recorded as
    /// `attestation.tier = "transport"`, which says plainly that the bytes were
    /// checked and the AUTHOR was not.
    #[serde(default)]
    pub attestation: Option<crate::session_attestation::AttestationEnvelope>,
    /// The destination the RECEIVING operator declares (aegis-auw0o7), not
    /// the one the incoming manifest claims. It is read only for
    /// audience-bound transfers, where the receiver must name the exact
    /// binding (`namespace_publication::receive`). An `internal` stamp needs
    /// no declaration: the receiver reads it from the verified manifest
    /// (aegis-zev).
    ///
    /// `#[serde(skip)]`, so it is unreachable from the wire and a remote
    /// caller can never declare an audience on the receiver's behalf.
    #[serde(skip)]
    pub destination: crate::share_scrub::ShareDestination,
}

/// Count split between admitted and quarantined triples.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ImportCounts {
    pub accepted: usize,
    pub quarantined: usize,
}

/// One foreign-to-local resolution decision or review candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportMatch {
    pub foreign: String,
    pub local: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// Why the resolver matched, e.g. `canonical_name:exact`. SSSOM's
    /// `mapping_justification` in all but name: it is what lets a caller
    /// bulk-accept the exact hits without re-deriving why they are exact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_on: Option<String>,
}

/// Entity-resolution report for an imported graph.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportResolution {
    pub exact_merges: Vec<ImportMatch>,
    pub candidates: Vec<ImportMatch>,
    pub unmatched: Vec<String>,
    /// Name candidates found when the share was resolved off the writer, then
    /// dropped under the writer because their label was asserted or retracted
    /// in between (aegis-oa5). Always present, so an empty list means the
    /// re-check ran and dropped nothing.
    #[serde(default)]
    pub revalidation_dropped: Vec<ImportMatch>,
}

/// Local SHACL result and vocabulary findings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportValidation {
    /// SHACL `sh:conforms`: false on a result of ANY severity, warnings included.
    pub conforms: bool,
    /// True for a Violation under local reject policy. THIS, not `conforms`,
    /// is the `shacl_nonconforming` promotion blocker: warnings are reported in
    /// `report` and do not quarantine a share (aegis-1mv0to). Explicit local
    /// emit results remain in the strict report and are additionally advisory.
    #[serde(default)]
    pub blocking: bool,
    pub report: serde_json::Value,
    pub off_vocabulary: Vec<String>,
}

/// Whether the staged graph may be promoted to ROOT.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromotionStatus {
    pub eligible: bool,
    pub blockers: Vec<String>,
}

/// Completed import decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareImportResult {
    #[serde(default)]
    pub embedding: crate::import_embedding::ImportEmbeddingStatus,
    pub outcome: String,
    pub import_id: String,
    pub share_id: String,
    pub graph_hash: String,
    pub staging_graph: String,
    pub triples: ImportCounts,
    pub resolution: ImportResolution,
    pub validation: ImportValidation,
    pub promotion: PromotionStatus,
    /// What happened to the share's stored queries; absent when it carries none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queries: Option<crate::share_queries::QueryImport>,
    /// WHO produced this share, or an explicit statement that we do not know.
    /// Absent on wasm, where there is no verifier to answer with.
    #[cfg(not(target_arch = "wasm32"))]
    pub attestation: crate::share_attestation::AttestationStatus,
    /// The destination stamp read from the VERIFIED manifest (aegis-zev).
    /// `internal` means the producer skipped the outward scrub; absent means
    /// the share carried no stamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<ShareDestination>,
}

/// Request for the separate ROOT-promotion operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromoteImportRequest {
    pub share_id: String,
    #[serde(default)]
    pub actor: Option<String>,
    /// Promote into this named graph instead of ROOT, replacing ONLY the staged
    /// share's subjects there; the target's other subjects are untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_graph: Option<String>,
    /// With `target_graph`: retract exactly those subjects' facts from this
    /// source graph in the same transaction (a move, never a whole-graph replace).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retire_from: Option<String>,
    /// With `target_graph`: report what the move would assert, replace and retire,
    /// and write nothing. `replaced` above zero means the move would retract target
    /// facts of the moved subjects that the share does not carry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
}

/// Result of explicitly promoting a staged graph into ROOT.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromoteImportResult {
    pub outcome: String,
    pub share_id: String,
    pub staging_graph: String,
    pub tx_id: i64,
    pub triples: usize,
    /// Snapshot facts withheld because ROOT has a local retraction for them.
    pub suppressed_retractions: usize,
    /// The stored queries the import held, installed now (aegis-9ofqqs);
    /// absent when the share carried none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queries: Option<crate::share_queries::QueryImport>,
    /// The named graph promoted into, when not ROOT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_graph: Option<String>,
    /// Facts retracted from `retire_from` for the moved subjects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired: Option<usize>,
    /// Target facts of the moved subjects that the staged facts superseded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<usize>,
    /// A dry run's caution, e.g. target facts the move would retract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

pub(crate) fn verify_share(request: &ShareImportRequest) -> Result<()> {
    crate::share_fluent::validate(&request.manifest.fluent_proofs)?;
    crate::fluent::pending_config::storage::validate_requests(
        &request.manifest.observable_configs,
    )?;
    if request.manifest.schema != SCHEMA_V1 {
        return Err(Error::InvalidValue(format!(
            "unsupported share manifest schema: {}",
            request.manifest.schema
        )));
    }
    if request.manifest.files.graph != "export.nt"
        || request.manifest.files.shapes != "shapes.ttl"
        || request
            .manifest
            .files
            .turtle_view
            .as_deref()
            .is_some_and(|p| p != "export.ttl")
    {
        return Err(Error::InvalidValue(
            "share manifest contains unsupported payload paths".into(),
        ));
    }
    let graph_hash = if request.manifest.canonicalization.as_deref() == Some("RDFC-1.0") {
        let canonical = crate::share::canonicalize_ntriples(request.export_ntriples.as_bytes())?;
        if canonical != request.export_ntriples.as_bytes() {
            return Err(Error::InvalidValue(
                "share graph is not RDFC-1.0 canonical N-Triples".into(),
            ));
        }
        sha256(&canonical)
    } else {
        sha256(request.export_ntriples.as_bytes())
    };
    if request.manifest.graph_hash != graph_hash {
        return Err(Error::InvalidValue(format!(
            "share graph hash mismatch: manifest={} actual={graph_hash}",
            request.manifest.graph_hash
        )));
    }
    let shapes_hash = sha256(request.shapes_turtle.as_bytes());
    if request.manifest.shapes_hash != shapes_hash {
        return Err(Error::InvalidValue(format!(
            "share shapes hash mismatch: manifest={} actual={shapes_hash}",
            request.manifest.shapes_hash
        )));
    }
    crate::share_queries::verify_member(&request.manifest, request.queries_turtle.as_deref())?;
    crate::competency::carriage::verify_request(request)?;
    crate::share_alignments::verify_member(
        &request.manifest,
        request.alignments_turtle.as_deref(),
    )?;
    // A hand-edited manifest must not carry what the producer would have refused.
    crate::share::validate_pointers(&request.manifest.pointers)?;
    let expected = sha256(&manifest_bytes(&request.manifest, false)?);
    if request.manifest.share_id != expected {
        return Err(Error::InvalidValue(format!(
            "share id mismatch: manifest={} actual={expected}",
            request.manifest.share_id
        )));
    }
    Ok(())
}

pub(crate) fn parse_triples(input: &str) -> Result<Vec<Triple>> {
    RdfParser::from_format(RdfFormat::NTriples)
        .for_reader(input.as_bytes())
        .map(|quad| {
            quad.map(Triple::from)
                .map_err(|e| Error::InvalidValue(format!("share export.nt parse: {e}")))
        })
        .collect()
}

pub(crate) fn labels(triples: &[Triple]) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    for triple in triples {
        if triple.predicate.as_str() != RDFS_LABEL {
            continue;
        }
        let NamedOrBlankNode::NamedNode(subject) = &triple.subject else {
            continue;
        };
        let Term::Literal(label) = &triple.object else {
            continue;
        };
        labels
            .entry(subject.as_str().to_string())
            .or_insert_with(|| label.value().to_string());
    }
    labels
}

/// Apply `accept_exact` rewrites: each foreign IRI becomes its local match.
fn rewrite(triples: &mut [Triple], replacements: &BTreeMap<String, String>) -> Result<()> {
    for triple in triples {
        if let NamedOrBlankNode::NamedNode(subject) = &triple.subject
            && let Some(local) = replacements.get(subject.as_str())
        {
            triple.subject = NamedOrBlankNode::NamedNode(
                NamedNode::new(local)
                    .map_err(|e| Error::InvalidValue(format!("resolved subject IRI: {e}")))?,
            );
        }
        if let Term::NamedNode(object) = &triple.object
            && let Some(local) = replacements.get(object.as_str())
        {
            triple.object = Term::NamedNode(
                NamedNode::new(local)
                    .map_err(|e| Error::InvalidValue(format!("resolved object IRI: {e}")))?,
            );
        }
    }
    Ok(())
}

fn serialize(triples: &[Triple]) -> Result<String> {
    let mut lines = BTreeSet::new();
    for triple in triples {
        let mut writer = RdfSerializer::from_format(RdfFormat::NTriples).for_writer(Vec::new());
        writer
            .serialize_triple(triple)
            .map_err(|e| Error::InvalidValue(format!("resolved RDF serialize: {e}")))?;
        let bytes = writer
            .finish()
            .map_err(|e| Error::InvalidValue(format!("resolved RDF finish: {e}")))?;
        lines.insert(
            String::from_utf8(bytes)
                .map_err(|e| Error::InvalidValue(format!("resolved RDF UTF-8: {e}")))?,
        );
    }
    Ok(lines.into_iter().collect())
}

fn validate_local(store: &Store, data: &str) -> Result<ImportValidation> {
    let sanctioned =
        crate::vocabulary::with_shacl_meta_classes(crate::vocabulary::sanctioned(store)?);
    let off_vocabulary = crate::vocabulary::ungoverned_types_in_turtle(data, &sanctioned);
    #[cfg(feature = "shacl")]
    let (conforms, blocking, report) = match store.get_combined_shapes()? {
        Some(shapes) => {
            let feedback =
                crate::shacl_admission::validate(&shapes, data, true, |policy, data| {
                    crate::shacl_context::validate_with_store_context(store, policy, data)
                })?;
            (
                feedback.full.conforms,
                feedback.blocking,
                feedback.report()?,
            )
        }
        None => (
            true,
            false,
            serde_json::json!({"conforms": true, "reason": "no local shapes loaded"}),
        ),
    };
    #[cfg(not(feature = "shacl"))]
    let (conforms, blocking, report) = (
        true,
        false,
        serde_json::json!({"conforms": true, "reason": "SHACL feature not compiled"}),
    );
    Ok(ImportValidation {
        conforms,
        blocking,
        report,
        off_vocabulary,
    })
}

/// Verify, resolve, validate, and stage one share without touching ROOT.
///
/// `prepared` is a resolution computed on a read connection
/// ([`crate::share_import_resolve::prepare`]); it is revalidated here. Without
/// it, resolution runs here, in one pass over the label set.
pub(crate) fn import_inner(
    store: &mut Store,
    request: &ShareImportRequest,
    timestamp: &str,
    authenticated_actor: Option<&str>,
    prepared: Option<crate::share_import_resolve::PreparedImport>,
) -> Result<ShareImportResult> {
    let mut observation = crate::metrics::attestation::ImportObservation::new();
    // MANIFEST IDENTITY FIRST, THEN AUTHORSHIP, and the order is the scope's
    // (aegis-c9c44). `verify_share` recomputes the payload hashes and refuses a
    // mismatch; attesting bytes that do not hash to what the manifest claims would
    // be signing the wrong thing.
    verify_share(request)?;
    if let Some(profile) = &request.manifest.required_profile {
        profile.require_present(store)?;
    }
    crate::namespace_publication::receive(store, request)?;
    crate::import_embedding::verify_recipe(store, request.manifest.embedding.as_ref())?;
    // THEN THE DESTINATION STAMP THE SHARE CARRIES, still before anything is
    // staged (aegis-auw0o7, aegis-zev). The stamp is read here, after
    // `verify_share`: it is inside the hash, so it means nothing until the
    // bytes are known to hash to the id they claim, and from then on it cannot
    // have been forged or stripped in transit.
    //
    // The RECEIVER reads it; the operator no longer repeats it. Skipping the
    // outward scrub is the producer's decision (`quipu share --destination
    // internal`), and asking the importer to say it again added a refusal
    // without adding a check. The protection that matters is on the way back
    // out: every outward share runs the outward scrub over its whole payload
    // (`share_scrub::enforce_destination`, default `Outward`), so internal
    // identifiers that arrived here are refused there. The stamp is recorded
    // on the result and on the staged review record, so the import stays
    // visibly internal.
    //
    // A store that must never hold unscrubbed internal data says so once, in
    // config: `[quipu.import] refuse_internal = true`.
    let stamped_internal = request
        .manifest
        .destination
        .as_ref()
        .is_some_and(ShareDestination::is_internal);
    if stamped_internal && store.import_policy_config().refuse_internal {
        return Err(Error::PolicyDenied(format!(
            "import refused share {}: its verified manifest is stamped destination=internal \
             (unscrubbed identifiers) and this store sets [quipu.import] refuse_internal = true",
            request.manifest.share_id
        )));
    }
    // THEN who produced it, BEFORE anything is staged. A tampered, replayed, or
    // unbound envelope must fail here rather than after the graph exists — the
    // whole point of a pre-staging check is that a refusal leaves nothing behind.
    #[cfg(not(target_arch = "wasm32"))]
    let attestation = crate::share_attestation::verify_attestation(store, request, timestamp)?;
    #[cfg(not(target_arch = "wasm32"))]
    observation.tier(&attestation.tier);
    #[cfg(target_arch = "wasm32")]
    observation.tier("transport");
    // Queries are parsed and vetted before anything is staged; none is run.
    let projected = crate::competency::carriage::verified_projection(request)?;
    let queries = crate::share_queries::prepare(
        store,
        projected.as_deref().or(request.queries_turtle.as_deref()),
        &request.manifest.store_id,
        request.query_namespace.as_deref(),
        request.replace_queries,
    )?;
    // The writer is held from here to the commit, so each step checks the
    // request deadline: past it the import rolls back with an explicit error
    // and the writer is released (aegis-oa5). A client that disconnects does
    // not stop the work; the deadline does.
    crate::time::check_request_deadline()?;
    let prepared = prepared.filter(|p| p.is_for(request));
    let current = match &prepared {
        Some(p) => crate::share_import_resolve::revalidate(store, p)?,
        None => None,
    };
    let (mut triples, labels) = match (prepared, current) {
        (Some(p), Some(labels)) => (p.triples, labels),
        _ => {
            let triples = parse_triples(&request.export_ntriples)?;
            let labels = crate::share_import_resolve::resolve(store, &labels(&triples))?;
            (triples, labels)
        }
    };
    let (resolution, replacements) =
        crate::share_import_resolve::finish(labels, request.accept_exact);
    rewrite(&mut triples, &replacements)?;
    let resolved = serialize(&triples)?;
    #[cfg(test)]
    test_hooks::at(test_hooks::Boundary::Resolved);
    crate::time::check_request_deadline()?;
    let validation = validate_local(store, &resolved)?;
    crate::time::check_request_deadline()?;
    let blockers = {
        let mut values = Vec::new();
        if validation.blocking {
            values.push("shacl_nonconforming".to_string());
        }
        if !validation.off_vocabulary.is_empty() {
            values.push("off_vocabulary".to_string());
        }
        if queries
            .as_ref()
            .is_some_and(crate::share_queries::Pending::off_vocabulary)
        {
            values.push("query_off_vocabulary".to_string());
        }
        values
    };
    let quarantined = !blockers.is_empty();
    let graph_iri = staging_graph(&request.manifest.share_id, quarantined)?;
    let existing = store
        .lookup(&graph_iri)?
        .is_some_and(|g| store.graph_class(g).ok().flatten().as_deref() == Some("committed"));
    let count = triples.len();
    let outcome = if existing {
        "unchanged"
    } else {
        crate::time::check_request_deadline()?;
        let graph = store.graph_create(&graph_iri)?;
        crate::rdf::ingest_assigned_rdf(
            store,
            resolved.as_bytes(),
            RdfFormat::NTriples,
            None,
            timestamp,
            authenticated_actor,
            Some(&provenance_source(
                &format!("share-import:{}", request.source),
                &request.manifest.share_id,
                request.actor.as_deref(),
            )),
            graph,
        )?;
        if quarantined { "quarantined" } else { "staged" }
    };
    let queries = crate::share_queries::settle(
        store,
        &request.manifest.share_id,
        queries,
        quarantined,
        timestamp,
    )?;
    crate::share_alignments::retain(
        store,
        &request.manifest.share_id,
        request.alignments_turtle.as_deref(),
    )?;
    crate::share_fluent::retain(store, &request.manifest)?;
    crate::competency::carriage::retain(store, request)?;
    observation.outcome(outcome);
    Ok(ShareImportResult {
        embedding: crate::import_embedding::ImportEmbeddingStatus::default(),
        outcome: outcome.into(),
        import_id: import_id(&request.manifest.share_id)?,
        share_id: request.manifest.share_id.clone(),
        graph_hash: request.manifest.graph_hash.clone(),
        staging_graph: graph_iri,
        triples: if quarantined {
            ImportCounts {
                accepted: 0,
                quarantined: count,
            }
        } else {
            ImportCounts {
                accepted: count,
                quarantined: 0,
            }
        },
        resolution,
        validation,
        promotion: PromotionStatus {
            eligible: !quarantined,
            blockers,
        },
        queries,
        #[cfg(not(target_arch = "wasm32"))]
        attestation,
        destination: request.manifest.destination.clone(),
    })
}

pub(crate) use crate::share_promotion::promote_inner;

/// Test-only seams at the import's phase boundaries (aegis-oa5).
#[cfg(test)]
#[path = "share_import_test_hooks.rs"]
pub(crate) mod test_hooks;

#[cfg(test)]
include!("share_import_tests.rs");

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "share_import_attestation_tests.rs"]
mod share_import_attestation_tests;
