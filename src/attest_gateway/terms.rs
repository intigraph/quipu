//! Public projection of a pinned request. This carries no signing authority.
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantQuery {
    pub request_graph: String,
    pub request_id: String,
    pub request_revision: i64,
    pub manifest_sha256: String,
    pub answer_graph: String,
    pub audience: String,
    pub signer: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantTerms {
    #[serde(flatten)]
    pub query: GrantQuery,
    pub valid_from: u64,
    pub valid_until: u64,
    pub revoked: bool,
}
