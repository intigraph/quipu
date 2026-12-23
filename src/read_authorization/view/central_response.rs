//! Central serializers over the authorized attached view.
use super::*;
use crate::mcp::named_query::split::NamedRead;
use crate::w3c::ResultFormat;
use serde_json::Value;

enum ResponseKind<'a> {
    Query,
    Strict,
    Named(&'a NamedRead),
}

impl crate::read_authorization::ComposedReadPermit {
    /// Serialize a caller-authorized owner operation under the query heap and
    /// response-size budgets. The output retains its reservation until sent.
    pub fn owner_json_response(
        &self,
        run: impl FnOnce() -> Result<Value>,
    ) -> Result<crate::read_authorization::ComposedQueryOutput> {
        let lease = self.reserve_query()?;
        let mut output = crate::w3c::bounded_output::Output::new(self.max_response_bytes());
        serde_json::to_writer(&mut output, &run()?)
            .map_err(|e| crate::Error::Store(e.to_string()))?;
        Ok(crate::read_authorization::ComposedQueryOutput::new(
            ("application/json", output.into_bytes()),
            lease,
        ))
    }

    /// Evaluate against one already-authorized, fenced owner snapshot. Unlike
    /// an attached current view, this preserves that file's historical log.
    pub fn owner_query_response(
        &self,
        store: &crate::Store,
        input: &Value,
        format: Option<ResultFormat>,
        annotate: impl FnOnce(Value) -> Value,
    ) -> Result<crate::read_authorization::ComposedQueryOutput> {
        let lease = self.reserve_query()?;
        let standard = if let Some(format) = format {
            let (result, _) = crate::query_result(store, input)?;
            crate::w3c::serialize_bounded(store, &result, format, self.max_response_bytes())?
        } else {
            None
        };
        let response = match standard {
            Some(response) => response,
            None => {
                let json = annotate(match kind {
                    ResponseKind::Named(read) => read.evaluate(store)?,
                    _ => crate::tool_query(store, input)?,
                });
                let mut output = crate::w3c::bounded_output::Output::new(self.max_response_bytes());
                serde_json::to_writer(&mut output, &json)
                    .map_err(|e| crate::Error::Store(e.to_string()))?;
                ("application/json", output.into_bytes())
            }
        };
        Ok(crate::read_authorization::ComposedQueryOutput::new(
            response, lease,
        ))
    }
}

impl ComposedReadView {
    /// Central's existing bespoke/W3C serializers, with a bounded body.
    /// The annotation callback receives JSON only, never a raw store.
    pub fn central_response(
        &self,
        input: &Value,
        format: Option<ResultFormat>,
        now: u64,
        annotate: impl FnOnce(Value) -> Value,
    ) -> Result<(
        crate::read_authorization::ComposedQueryOutput,
        bool,
        Option<String>,
    )> {
        self.central_response_inner(input, format, now, annotate, ResponseKind::Query)
    }

    /// Strict RDF-terms v2 over the same authorized cut and response reservation.
    pub fn central_response_terms_v2(
        &self,
        input: &Value,
        now: u64,
    ) -> Result<(
        crate::read_authorization::ComposedQueryOutput,
        bool,
        Option<String>,
    )> {
        self.central_response_inner(input, None, now, |v| v, ResponseKind::Strict)
    }

    /// Preserve the named-query envelope inside the same response reservation.
    pub fn central_named_response(
        &self,
        read: &NamedRead,
        now: u64,
        annotate: impl FnOnce(Value) -> Value,
    ) -> Result<(
        crate::read_authorization::ComposedQueryOutput,
        bool,
        Option<String>,
    )> {
        let (text, graphs) = read.selection();
        if graphs != &self.view.authorization.graphs {
            return Err(denied());
        }
        self.central_response_inner(
            &serde_json::json!({"query":text}),
            None,
            now,
            annotate,
            ResponseKind::Named(read),
        )
    }

    fn central_response_inner(
        &self,
        input: &Value,
        format: Option<ResultFormat>,
        now: u64,
        annotate: impl FnOnce(Value) -> Value,
        kind: ResponseKind<'_>,
    ) -> Result<(
        crate::read_authorization::ComposedQueryOutput,
        bool,
        Option<String>,
    )> {
        let text = input
            .get("query")
            .and_then(Value::as_str)
            .ok_or_else(denied)?;
        if Instant::now() >= self.deadline || text.len() > 65_536 {
            return Err(denied());
        }
        self.view.require(ReadOperation::Query, now)?;
        if self.view.authorization.digest
            != crate::read_authorization::central::CENTRAL_READER_DIGEST
        {
            return Err(denied());
        }
        self.view.authorization.scoped_query(text)?;
        for key in ["graph", "fork", "include_kinds", "entailment"] {
            if input.get(key).is_some() {
                return Err(crate::Error::InvalidValue(format!(
                    "'{key}' is unsupported on composed reads; use explicit FROM/GRAPH"
                )));
            }
        }
        let lease = self._permit.reserve_query()?;
        let store = &self.view.store;
        let limit = self._permit.max_response_bytes();
        let mut truncated = false;
        let mut inference = None;
        let mut result_size = None;
        let strict = matches!(kind, ResponseKind::Strict);
        let standard = if strict || format.is_some() {
            let (result, cut) = if strict {
                crate::rdf_terms_v2::evaluate(|| crate::query_result(store, input))?
            } else {
                crate::query_result(store, input)?
            };
            result_size = Some(match &result {
                crate::QueryResult::Select { rows, .. } => rows.len(),
                crate::QueryResult::Graph(triples) => triples.len(),
                crate::QueryResult::Ask(_) => 1,
            });
            truncated = cut;
            inference = crate::inference_header(&crate::query_inference(store, input)?);
            crate::read_authorization::phases::enter("serialize");
            if strict {
                Some((
                    crate::rdf_terms_v2::MEDIA_TYPE,
                    crate::rdf_terms_v2::serialize_bounded(store, &result, cut, limit)?,
                ))
            } else {
                crate::w3c::serialize_bounded(store, &result, format.unwrap(), limit)?
            }
        } else {
            None
        };
        let response = match standard {
            Some(response) => response,
            None => {
                let json = annotate(match kind {
                    ResponseKind::Named(read) => read.evaluate(store)?,
                    _ => crate::tool_query(store, input)?,
                });
                crate::read_authorization::phases::enter("serialize");
                result_size = Some(crate::request_usage::json_result_size(&json));
                truncated = json
                    .get("truncated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut output = crate::w3c::bounded_output::Output::new(limit);
                serde_json::to_writer(&mut output, &json)
                    .map_err(|e| crate::Error::Store(e.to_string()))?;
                ("application/json", output.into_bytes())
            }
        };
        if Instant::now() >= self.deadline {
            return Err(denied());
        }
        let mut output = crate::read_authorization::ComposedQueryOutput::new(response, lease);
        output.result_size = result_size;
        Ok((output, truncated, inference))
    }
}
