//! SHACL write-time validation via rudof.
//!
//! Loads SHACL shapes from Turtle and validates proposed RDF data against them
//! before allowing it into the fact log. Returns structured feedback on failures
//! so agents can fix and retry.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};

use rudof_rdf::rdf_core::RDFFormat;
use rudof_rdf::rdf_core::term::Object;
use shacl_engine::ir::IRSchema;
use shacl_engine::validator::store::ShaclDataManager;

#[path = "shacl_policy_cache.rs"]
mod policy_cache;

#[path = "shacl_targets.rs"]
mod targets;

#[path = "shacl_report_rdf.rs"]
mod report_rdf;

#[path = "shacl_focus_reach.rs"]
pub(crate) mod focus_reach;
#[path = "shacl_write_paths.rs"]
pub(crate) mod write_paths;
pub use write_paths::refuse_unverifiable_write_paths;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::resolution::EntityCandidate;

fn report_term(term: &Object) -> String {
    match term {
        Object::Literal(literal) => literal.lexical_form(),
        _ => term.to_string(),
    }
}

fn report_message(messages: &shacl_engine::types::MessageMap) -> Option<String> {
    // Feedback carries one string: prefer an untagged message, otherwise the
    // first normalized language tag, independent of HashMap iteration order.
    messages
        .iter()
        .min_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, message)| message.clone())
}

fn report_severity(severity: &shacl_engine::types::Severity) -> String {
    match severity {
        shacl_engine::types::Severity::Generic(iri) => iri.to_string(),
        other => other.to_string(),
    }
}

/// Structured feedback from SHACL validation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationFeedback {
    /// Whether the data conforms to the shapes, in the sense of SHACL's
    /// `sh:conforms`: true only when there are NO results of ANY severity, so a
    /// lone `sh:Warning` makes it false. The W3C suite pins this. For "does
    /// anything block", ask [`ValidationFeedback::blocks`] instead.
    /// (`shacl_context`'s store-context repair reports `violations == 0` here.)
    pub conforms: bool,
    /// Number of violations found.
    pub violations: usize,
    /// Number of warnings found.
    pub warnings: usize,
    /// Individual violation/warning details.
    pub results: Vec<ValidationIssue>,
    /// Entity resolution candidates — present when resolution is enabled and
    /// near-duplicate entities were detected during write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_candidates: Option<Vec<EntityCandidate>>,
}

impl ValidationFeedback {
    /// Whether any result has `sh:Violation` severity. Narrower than
    /// `!conforms`: `sh:Warning` and `sh:Info` results are reported but do not
    /// block. Share import and compose gate on this (aegis-1mv0to), so a shape
    /// can declare itself advisory with `sh:severity sh:Warning`.
    #[must_use]
    pub fn blocks(&self) -> bool {
        self.violations > 0
    }
}

/// A single validation issue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationIssue {
    /// Severity: "violation", "warning", or "info".
    pub severity: String,
    /// The focus node that failed validation.
    pub focus_node: String,
    /// The SHACL component that triggered the issue.
    pub component: String,
    /// The property path involved (if any).
    pub path: Option<String>,
    /// The offending value (if any).
    pub value: Option<String>,
    /// The source shape (if any).
    pub source_shape: Option<String>,
    /// Human-readable message.
    pub message: Option<String>,
}

/// A SHACL validator that holds loaded shapes and validates data against them.
///
/// The parsed shapes graph is retained (behind a `Mutex`, because rudof needs
/// `&mut` to validate) and REUSED across `validate` calls. Previously this type
/// kept only the shapes *string*: `from_turtle` parsed the shapes and
/// threw the parse away, then every `validate` re-parsed them. With the real
/// aegis shape sets (86 KB) that was ~19 ms of parsing done twice on every
/// single write, and it dominated validation cost — see `examples/shacl_cost.rs`.
pub struct Validator {
    shapes_turtle: String,
    /// Compiled shapes schema, reused across validation calls.
    schema: Mutex<IRSchema>,
    write_plan: OnceLock<Arc<write_paths::CardinalityPlan>>,
    repair_paths: OnceLock<RepairPaths>,
}

pub(crate) struct RepairPaths {
    pub(crate) object_targets: std::collections::BTreeSet<String>,
    pub(crate) required: std::collections::BTreeSet<String>,
}

impl Validator {
    // Parse only when a payload actually needs repair. A racing initializer
    // sees the same immutable Turtle. Failed parses never populate the cell.
    pub(crate) fn repair_paths(&self) -> Result<&RepairPaths> {
        if let Some(paths) = self.repair_paths.get() {
            return Ok(paths);
        }
        let paths = RepairPaths {
            object_targets: crate::shacl_context::object_target_predicates(&self.shapes_turtle)?,
            required: crate::shacl_context::required_paths(&self.shapes_turtle)?,
        };
        Ok(self.repair_paths.get_or_init(|| paths))
    }

    /// Create a new validator from SHACL shapes in Turtle format.
    pub fn from_turtle(shapes: &str) -> Result<Self> {
        // Every validation, per-request shapes included, is built here, so this
        // is where a recursive shape graph is refused before it can recurse
        // (aegis-ahu0: a stack overflow aborts the process).
        crate::shacl_cycles::refuse_cyclic_shapes(shapes)?;
        // A constraint this validator would not evaluate is refused, never
        // loaded and ignored (aegis-rk4; per-request shapes too, aegis-d19).
        crate::shacl_unsupported::refuse_unsupported_shapes(shapes)?;
        let mut reader = std::io::BufReader::new(shapes.as_bytes());
        let schema = ShaclDataManager::load(
            &mut reader,
            "shapes",
            &RDFFormat::Turtle,
            Some("http://quipu.local/shapes"),
        )
        .map_err(|e| Error::InvalidValue(format!("SHACL parse error: {e}")))?;
        Ok(Self {
            shapes_turtle: shapes.to_string(),
            schema: Mutex::new(schema),
            write_plan: OnceLock::new(),
            repair_paths: OnceLock::new(),
        })
    }

    /// The shapes this validator was built from.
    #[must_use]
    pub fn shapes_turtle(&self) -> &str {
        &self.shapes_turtle
    }

    /// Load shapes from a reader.
    pub fn from_reader(mut reader: impl Read) -> Result<Self> {
        let mut shapes = String::new();
        reader
            .read_to_string(&mut shapes)
            .map_err(|e| Error::InvalidValue(format!("read error: {e}")))?;
        Self::from_turtle(&shapes)
    }

    /// Validate RDF data (as Turtle bytes) against the loaded shapes.
    ///
    /// Returns structured feedback. If `conforms` is true, the data is valid.
    pub fn validate(&self, data: &[u8]) -> Result<ValidationFeedback> {
        // Reuse the already-parsed shapes graph. `read_data` below is called
        // with merge=None (=false), which replaces the RDF data outright, so a
        // reused instance carries no data from a previous validation.
        let schema = self
            .schema
            .lock()
            .map_err(|e| Error::InvalidValue(format!("shapes lock poisoned: {e}")))?;

        let report = report_rdf::execute(&schema, data)?;

        let mut issues = Vec::new();
        for result in report.results() {
            let focus_node = report_term(result.focus_node());
            let component = report_term(result.constraint_component());
            let value = result.value().map(report_term).or_else(|| {
                component
                    .ends_with("#HasValueConstraintComponent")
                    .then(|| focus_node.clone())
            });
            issues.push(ValidationIssue {
                severity: report_severity(result.severity()),
                focus_node,
                component,
                path: result.path().map(|p| format!("{p}")),
                value,
                source_shape: result.source().map(report_term),
                // Resolve against the same compiled schema: this preserves
                // anonymous property-shape identity and never borrows a
                // message from an unrelated (or parent) shape.
                message: result
                    .source()
                    .and_then(|source| schema.get_shape(source))
                    .and_then(|shape| shape.message())
                    .and_then(report_message)
                    .or_else(|| report_message(result.message())),
            });
        }

        Ok(ValidationFeedback {
            conforms: report.conforms(),
            violations: report.get_count_of(&shacl_engine::types::Severity::Violation),
            warnings: report.get_count_of(&shacl_engine::types::Severity::Warning),
            results: issues,
            resolution_candidates: None,
        })
    }

    /// Validate proposed Turtle data and return Ok(()) if valid, or Err with
    /// the first violation message if not.
    pub fn validate_or_reject(&self, data: &[u8]) -> Result<()> {
        let feedback = self.validate(data)?;
        if feedback.conforms {
            Ok(())
        } else {
            let msg = feedback.results.first().map_or_else(
                || "SHACL validation failed".to_string(),
                |r| {
                    format!(
                        "SHACL violation on {}: {} (component: {}{})",
                        r.focus_node,
                        r.message.as_deref().unwrap_or("constraint violated"),
                        r.component,
                        r.path
                            .as_ref()
                            .map_or_else(Default::default, |p| format!(", path: {p}"))
                    )
                },
            );
            Err(Error::InvalidValue(format!(
                "{msg}. Hint: propose a schema change via quipu_propose_schema_change"
            )))
        }
    }
}

/// Process-wide cache of parsed shape graphs, keyed by a hash of the shapes
/// Turtle. The stored shapes change rarely (a `/shapes` load) while writes are
/// continuous, so without this every write re-parses the same 86 KB of shapes.
///
/// Bounded: the key space is "distinct shape sets in use", normally 1. The cap
/// exists so a caller passing per-request inline shapes (`/knot` accepts them)
/// cannot grow this without limit.
type ValidatorCache = Mutex<HashMap<u64, Arc<Validator>>>;

const VALIDATOR_CACHE_CAP: usize = 16;

fn validator_cache() -> &'static ValidatorCache {
    static CACHE: OnceLock<ValidatorCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shapes_key(shapes_turtle: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    shapes_turtle.hash(&mut hasher);
    hasher.finish()
}

/// Get a validator for these shapes, parsing them only on a cache miss.
///
/// On a hash collision between two *different* shape sets the cached validator
/// would be wrong, so the stored shapes are compared before reuse.
pub fn cached_validator(shapes_turtle: &str) -> Result<Arc<Validator>> {
    cached_validator_in(validator_cache(), shapes_turtle)
}

/// The lookup behind `cached_validator`, with the cache as a parameter so
/// tests can exercise the caching contract against a private cache instead of
/// the process-global one (which parallel tests evict from at will).
fn cached_validator_in(cache: &ValidatorCache, shapes_turtle: &str) -> Result<Arc<Validator>> {
    let key = shapes_key(shapes_turtle);
    {
        let cache = cache
            .lock()
            .map_err(|e| Error::InvalidValue(format!("validator cache poisoned: {e}")))?;
        if let Some(v) = cache.get(&key)
            && v.shapes_turtle() == shapes_turtle
        {
            return Ok(Arc::clone(v));
        }
    }

    // Parse outside the lock: it is the expensive step, and holding the cache
    // lock across it would serialise every concurrent write behind one parse.
    let validator = Arc::new(Validator::from_turtle(shapes_turtle)?);

    let mut cache = cache
        .lock()
        .map_err(|e| Error::InvalidValue(format!("validator cache poisoned: {e}")))?;
    if cache.len() >= VALIDATOR_CACHE_CAP {
        cache.clear();
    }
    cache.insert(key, Arc::clone(&validator));
    Ok(validator)
}

/// Convenience: validate proposed data against shapes, both as Turtle strings.
///
/// Returns structured feedback for agent consumption. The parsed shapes graph
/// is cached across calls — see `cached_validator`.
pub fn validate_shapes(shapes_turtle: &str, data_turtle: &str) -> Result<ValidationFeedback> {
    let validator = cached_validator(shapes_turtle)?;
    validator.validate(data_turtle.as_bytes())
}

#[cfg(test)]
#[path = "shacl_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "shacl_artifact_tests.rs"]
mod artifact_tests;

/// The result of routing a combined shapes document by `quipu:onViolation`.
///
/// Event-based P3 (design §5/§7): a shape annotated `quipu:onViolation
/// "emit"` observes violations as `shacl.violation` events WITHOUT gating the
/// write; every other shape (unannotated, or annotated `"reject"`) keeps the
/// hard-gate semantics. DEFAULT REJECT is decided (design §9.3) — a shape opts
/// INTO emit, never out of reject by omission.
#[derive(Debug, Clone)]
pub struct ShapesSplit {
    /// Shapes that gate the transaction (hard reject on violation).
    pub reject: String,
    /// Shapes whose violations become events; empty when nothing is annotated.
    pub emit: String,
    /// Whether any emit-annotated shape was found (spares a validator run).
    pub has_emit: bool,
}

/// Split a Turtle shapes document into reject-mode and emit-mode documents by
/// the `quipu:onViolation` annotation on each top-level shape block.
///
/// Two steps with different jobs:
/// - BOUNDARIES are textual: a block is a top-level statement of the house
///   style `<subject> a sh:NodeShape ; … .`, ending with `.` at bracket depth 0
///   at end-of-line. The lexer knows literals, IRIs and comments, so a `#`,
///   bracket or `.` inside a string is data.
/// - MEMBERSHIP is parsed RDF (aegis-g51c C7): the block, with the prefixes
///   declared before it, is parsed as Turtle, and it routes to emit only if
///   every top-level subject (one that is not an object inside the block)
///   carries exactly the policy `quipu:onViolation "emit"`. Text never decides,
///   so the annotation quoted inside a `sh:message`, written in a comment, or
///   set on a nested property shape cannot move a rejecting shape.
///
/// Everything uncertain fails closed to REJECT: a block that does not parse,
/// a conflicting or non-string policy, and unterminated trailing content.
/// Prefix lines are replicated into both documents so each stands alone.
pub fn split_shapes_by_policy(shapes_turtle: &str) -> ShapesSplit {
    policy_cache::split(shapes_turtle)
}

fn split_shapes_uncached(shapes_turtle: &str) -> ShapesSplit {
    let mut prefixes = String::new();
    let mut reject = String::new();
    let mut emit = String::new();
    let mut has_emit = false;
    let mut current = String::new();
    let mut lexer = TurtleLexer::default();

    for line in shapes_turtle.lines() {
        let trimmed = line.trim();
        if !lexer.in_literal()
            && (trimmed.starts_with("@prefix") || trimmed.to_lowercase().starts_with("prefix "))
        {
            // Keep rebindings in source order. Hoisting a later set's prefix
            // changes the target classes and paths of earlier shapes.
            for doc in [&mut prefixes, &mut reject, &mut emit] {
                doc.push_str(line);
                doc.push('\n');
            }
            continue;
        }
        // Comments and blank lines between blocks belong to no block.
        if current.is_empty()
            && !lexer.in_literal()
            && (trimmed.is_empty() || trimmed.starts_with('#'))
        {
            continue;
        }
        current.push_str(line);
        current.push('\n');
        let code = lexer.scan_line(line);
        if lexer.depth == 0 && !lexer.in_literal() && code.trim_end().ends_with('.') {
            let destination = if block_is_emit(&prefixes, &current) {
                has_emit = true;
                &mut emit
            } else {
                &mut reject
            };
            destination.push_str(&current);
            destination.push('\n');
            current.clear();
        }
    }
    // Unterminated trailing content (unbalanced brackets, an open literal, a
    // missing final '.') ALWAYS rejects, whatever annotation it contains: the
    // splitter could not tell where its shapes begin and end (aegis-g51c).
    if !current.trim().is_empty() {
        reject.push_str(&current);
        reject.push('\n');
    }
    ShapesSplit {
        reject,
        emit,
        has_emit,
    }
}

/// The policy predicate, under both IRIs the admission path accepts.
const ON_VIOLATION_IRIS: [&str; 2] = [
    "http://quipu.dev/ontology/onViolation",
    "http://quipu.dev/ns#onViolation",
];

/// Whether one block, parsed with the prefixes in force at its position, is
/// entirely emit: every top-level subject, every declared `sh:NodeShape` and
/// every targeted shape has the single policy `"emit"`. A shape another block
/// member references (`sh:node`) is an object, not a root; without the last two
/// it rode along with its emit referrer and stopped rejecting (ian, #726).
fn block_is_emit(prefixes: &str, block: &str) -> bool {
    use oxrdf::Term;
    let document = format!("{prefixes}{block}");
    let Ok(triples) = oxttl::TurtleParser::new()
        .for_reader(document.as_bytes())
        .collect::<std::result::Result<Vec<_>, _>>()
    else {
        return false;
    };
    let objects: std::collections::HashSet<Term> =
        triples.iter().map(|t| t.object.clone()).collect();
    const SH: &str = "http://www.w3.org/ns/shacl#";
    let declared_shape = |t: &oxrdf::Triple| {
        let predicate = t.predicate.as_str();
        (predicate == oxrdf::vocab::rdf::TYPE.as_str()
            && matches!(&t.object, Term::NamedNode(n) if n.as_str() == format!("{SH}NodeShape")))
            || predicate
                .strip_prefix(SH)
                .is_some_and(|local| local.starts_with("target"))
    };
    let roots: std::collections::BTreeSet<String> = triples
        .iter()
        .filter(|t| !objects.contains(&Term::from(t.subject.clone())) || declared_shape(t))
        .map(|t| t.subject.to_string())
        .collect();
    if roots.is_empty() {
        return false;
    }
    let mut policies: HashMap<String, Vec<Option<&str>>> = HashMap::new();
    for t in &triples {
        if !ON_VIOLATION_IRIS.contains(&t.predicate.as_str()) {
            continue;
        }
        let value = match &t.object {
            // A plain string only: "emit"@en or a typed value is not the policy.
            Term::Literal(l)
                if l.language().is_none() && l.datatype() == oxrdf::vocab::xsd::STRING =>
            {
                Some(l.value())
            }
            _ => None,
        };
        policies
            .entry(t.subject.to_string())
            .or_default()
            .push(value);
    }
    roots.iter().all(|root| {
        policies
            .get(root)
            .is_some_and(|values| values.iter().all(|v| *v == Some("emit")))
    })
}

/// Just enough Turtle lexing to find statement boundaries: string literals
/// (short and long, single and double quoted, with escapes), IRIs and comments.
/// A `#`, bracket or `.` inside a literal or IRI is data, not syntax. Before
/// aegis-g51c the splitter cut every line at its first `#`, so a `sh:pattern`
/// containing `#` (camayoc-core) lost its closing brackets and the rest of the
/// combined document collapsed into one block that routed as a whole.
#[derive(Default)]
struct TurtleLexer {
    depth: i32,
    /// Open literal: (quote char, long form).
    literal: Option<(char, bool)>,
}

impl TurtleLexer {
    fn in_literal(&self) -> bool {
        self.literal.is_some()
    }

    /// Scan one line, updating bracket depth and literal state; return the
    /// line with any comment removed and every literal's CONTENT masked. Only
    /// statement boundaries are read from it; routing is decided by parsing.
    fn scan_line(&mut self, line: &str) -> String {
        let chars: Vec<char> = line.chars().collect();
        let mut code = String::with_capacity(line.len());
        // Content of an open SHORT literal on this line (it cannot span lines).
        let mut short = String::new();
        let mask = |text: &str| -> String { "_".repeat(text.chars().count()) };
        let mut i = 0;
        while i < chars.len() {
            let ch = chars[i];
            if let Some((quote, long)) = self.literal {
                if ch == '\\' {
                    let escaped = if chars.get(i + 1).is_some() {
                        "__"
                    } else {
                        "_"
                    };
                    if long {
                        code.push_str(escaped);
                    } else {
                        short.push_str(escaped);
                    }
                    i += 2;
                    continue;
                }
                if ch == quote && !long {
                    code.push_str(&mask(&std::mem::take(&mut short)));
                    code.push(quote);
                    self.literal = None;
                    i += 1;
                    continue;
                }
                if ch == quote
                    && chars.get(i + 1) == Some(&quote)
                    && chars.get(i + 2) == Some(&quote)
                {
                    code.extend([quote; 3]);
                    i += 3;
                    self.literal = None;
                    continue;
                }
                if long {
                    code.push('_');
                } else {
                    short.push(ch);
                }
                i += 1;
                continue;
            }
            match ch {
                '#' => break,
                '"' | '\'' => {
                    let long = chars.get(i + 1) == Some(&ch) && chars.get(i + 2) == Some(&ch);
                    if long {
                        code.push(ch);
                        code.push(ch);
                        code.push(ch);
                        i += 3;
                    } else {
                        code.push(ch);
                        i += 1;
                    }
                    self.literal = Some((ch, long));
                    continue;
                }
                '<' => {
                    // An IRI reference: copy through '>' verbatim.
                    let close = chars[i..].iter().position(|&c| c == '>');
                    let stop = close.map_or(chars.len(), |p| i + p + 1);
                    code.extend(&chars[i..stop]);
                    i = stop;
                    continue;
                }
                '[' | '(' => self.depth += 1,
                ']' | ')' => self.depth -= 1,
                _ => {}
            }
            code.push(ch);
            i += 1;
        }
        // A short literal cannot span lines; leaving one open would swallow the
        // rest of the document, so it stays open and the tail fails closed.
        code.push_str(&mask(&short));
        code
    }
}

#[cfg(all(test, feature = "shacl"))]
#[path = "shacl_split_tests.rs"]
mod shacl_split_tests;

#[cfg(test)]
mod split_tests {
    use super::*;

    const SHAPES: &str = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix aegis: <http://aegis.gastown.local/ontology/> .
@prefix quipu: <http://quipu.dev/ontology/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

aegis:HardShape a sh:NodeShape ;
    sh:targetClass aegis:Thing ;
    sh:property [ sh:path rdfs:label ; sh:minCount 1 ] .

aegis:SoftShape a sh:NodeShape ;
    quipu:onViolation "emit" ;
    sh:targetClass aegis:Widget ;
    sh:property [ sh:path aegis:size ; sh:minCount 1 ] .
"#;

    #[test]
    fn routes_emit_annotated_block_and_keeps_default_reject() {
        let split = split_shapes_by_policy(SHAPES);
        assert!(split.has_emit);
        assert!(split.reject.contains("HardShape"));
        assert!(!split.reject.contains("SoftShape"));
        assert!(split.emit.contains("SoftShape"));
        assert!(!split.emit.contains("HardShape"));
        // Both documents carry the prefixes and PARSE as shapes.
        for doc in [&split.reject, &split.emit] {
            assert!(doc.contains("@prefix sh:"));
            validate_shapes(doc, "@prefix ex: <http://example.org/> .\n").unwrap();
        }
    }

    #[test]
    fn explicit_reject_annotation_stays_reject() {
        let shapes = SHAPES.replace("\"emit\"", "\"reject\"");
        let split = split_shapes_by_policy(&shapes);
        assert!(!split.has_emit);
        assert!(split.reject.contains("SoftShape"));
    }

    #[test]
    fn unannotated_document_is_pure_reject_and_byte_stable_semantics() {
        let shapes = SHAPES
            .lines()
            .filter(|l| !l.contains("quipu:onViolation"))
            .collect::<Vec<_>>()
            .join("\n");
        let split = split_shapes_by_policy(&shapes);
        assert!(!split.has_emit);
        assert!(split.reject.contains("HardShape") && split.reject.contains("SoftShape"));
        assert!(split.emit.trim_end().ends_with('.') || !split.emit.contains("Shape"));
    }
}

#[cfg(test)]
#[path = "code_entity_tests.rs"]
mod code_entity_tests;

#[cfg(test)]
#[path = "governance_tests.rs"]
mod governance_tests;

#[cfg(test)]
#[path = "shacl_message_tests.rs"]
mod message_tests;
