//! Preserve the engine report before the user-facing feedback projection.
use super::*;
use rudof_rdf::rdf_impl::{OxigraphInMemory, ReaderMode};
use shacl_engine::validator::{
    ShaclValidationMode, processor::ShaclProcessor, report::ValidationReport,
};

pub(super) fn execute(schema: &IRSchema, data: &[u8]) -> Result<ValidationReport> {
    let mut data_reader = std::io::BufReader::new(data);
    let data = OxigraphInMemory::from_reader(
        &mut data_reader,
        "data",
        &RDFFormat::Turtle,
        Some("http://quipu.local/data"),
        &ReaderMode::Lax,
    )
    .map_err(|e| Error::InvalidValue(format!("data load error: {e}")))?;

    let mut validator = super::targets::SubclassValidation(data);
    let report = ShaclProcessor::validate(
        &mut validator,
        schema,
        &ShaclValidationMode::Native,
        &shacl_engine::validator::ShaclConfig::default(),
    )
    .map_err(|e| Error::InvalidValue(format!("SHACL validation error: {e}")))?;

    Ok(report)
}

#[cfg(feature = "dev-tools")]
impl Validator {
    /// Complete RDF validation report from the same processor as `validate`.
    ///
    /// Blank nodes keep the labels the engine read. Labelled blanks in the
    /// input (`_:x`) keep their label; anonymous ones (`[]`, collections,
    /// reifiers) carry a fresh random id per parse, so they are not stable
    /// across runs and cannot be joined to a separate parse of the same input.
    pub fn validate_report_turtle(&self, data: &[u8]) -> Result<String> {
        use rudof_rdf::rdf_core::{BlankNodeMode, BuildRDF};
        let schema = self
            .schema
            .lock()
            .map_err(|e| Error::InvalidValue(format!("shapes lock poisoned: {e}")))?;
        let report = execute(&schema, data)?;
        let mut graph = OxigraphInMemory::new();
        report
            .to_rdf(&mut graph)
            .map_err(|e| Error::InvalidValue(format!("report RDF: {e}")))?;
        let mut bytes = Vec::new();
        // Preserve, not the default Simplify: the report must name a blank
        // focus node, value or source shape by the label the engine read, so
        // a conformance comparison can join it to the data and shapes graphs.
        BuildRDF::serialize_with_blank_node_mode(
            &graph,
            &RDFFormat::Turtle,
            BlankNodeMode::Preserve,
            &mut bytes,
        )
        .map_err(|e| Error::InvalidValue(format!("report serialization: {e}")))?;
        String::from_utf8(bytes).map_err(|e| Error::InvalidValue(e.to_string()))
    }
}
