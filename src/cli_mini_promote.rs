//! Submit an immutable, externally signed head. No local signing secret or
//! server URL is accepted from argv, and a retry never reopens a moving mini.
use super::config::{Configuration, OwnerConfiguration};
use super::{Failure, args::Args, config::protected};
use quipu::client_changeset::{
    SignedChangeSet,
    master::promotion::{Action, Outcome, reconcile},
    mini::frozen_head,
};
use quipu::store::graph_owner::mini_fork::retire::promotion::Confirmed;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    owner: String,
    signer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Remote {
    pub mini_directory: PathBuf,
    pub graph: String,
    pub home: String,
    pub token_file: PathBuf,
    pub public_key: String,
}

fn endpoint(origin: &str) -> Result<url::Url, Failure> {
    let mut url = url::Url::parse(origin).map_err(|_| Failure::configuration())?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Failure::configuration());
    }
    url.set_path("/mini/promote");
    Ok(url)
}

pub(super) fn execute(a: &Args, c: &Remote, out: &mut Value) -> Result<i32, Failure> {
    if a.verb != "promote" {
        return Err(Failure::configuration());
    }
    let proposal = load(a, c, out)?;
    let send = transport(c)?;
    let result = reconcile(&proposal, |action| send(&proposal, action))
        .map_err(|_| Failure::new(75, "promotion-unconfirmed"))?;
    render(&result, out)
}

fn load(a: &Args, c: &Remote, out: &mut Value) -> Result<SignedChangeSet, Failure> {
    if !c.token_file.is_absolute() {
        return Err(Failure::configuration());
    }

    let path = c.mini_directory.join(format!("{}.promotion.json", a.file));
    let proposal: SignedChangeSet = serde_json::from_slice(&protected(&path, 2 << 20)?)
        .map_err(|_| Failure::configuration())?;
    let invalid = || Failure::new(64, "invalid-frozen-proposal");
    proposal.verify(&c.public_key).map_err(|_| invalid())?;
    let head = frozen_head(&proposal).map_err(|_| invalid())?;
    if head.name != a.name
        || proposal.envelope.graph != c.graph
        || c.graph == "ROOT"
        || c.graph == quipu::schema::ROOT_GRAPH_IRI
    {
        return Err(invalid());
    }
    out["mini_head"] = json!(head);
    out["merge_id"] = json!(proposal.envelope.operation_id);
    Ok(proposal)
}

fn transport(
    c: &Remote,
) -> Result<impl Fn(&SignedChangeSet, Action) -> quipu::Result<Outcome>, Failure> {
    let url = endpoint(&c.home)?;
    let token =
        String::from_utf8(protected(&c.token_file, 8192)?).map_err(|_| Failure::configuration())?;
    let token = token.trim().to_owned();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Failure::configuration());
    }
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(60))
        .build();
    Ok(move |proposal: &SignedChangeSet, action: Action| {
        let unknown = |_| quipu::Error::Store("promotion transport unknown".into());
        let response = agent
            .post(url.as_str())
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .send_string(&json!({"action": action, "proposal": proposal}).to_string())
            .map_err(unknown)?;
        if response.status() != 200 {
            return Err(quipu::Error::Store("unexpected home response".into()));
        }
        serde_json::from_reader(response.into_reader().take(4 << 20))
            .map_err(|_| quipu::Error::Store("invalid home response".into()))
    })
}

pub(super) fn confirm(a: &Args, c: &Configuration) -> Result<Confirmed, Failure> {
    let binding = c.promotion.as_ref().ok_or_else(Failure::configuration)?;
    let OwnerConfiguration::Remote(remote) = OwnerConfiguration::load(&binding.owner)? else {
        return Err(Failure::configuration());
    };
    if remote.graph != c.graph
        || remote.mini_directory != c.mini_directory
        || !super::args::component(&binding.owner)
    {
        return Err(Failure::configuration());
    }
    let path = c.mini_directory.join(format!("{}.receipt.json", a.file));
    let retained: Value = serde_json::from_slice(&protected(&path, 4 << 20)?)
        .map_err(|_| Failure::configuration())?;
    let mut expected = super::json::empty(&[
        "promote".into(),
        "--owner".into(),
        binding.owner.clone(),
        "--name".into(),
        a.name.clone(),
    ]);
    let proposal = load(a, &remote, &mut expected)?;
    let send = transport(&remote)?;
    let confirmed = Confirmed::lookup(
        proposal,
        &binding.signer,
        &remote.public_key,
        &c.graph,
        |p| send(p, Action::Lookup),
    )
    .map_err(|_| Failure::new(75, "promotion-unconfirmed"))?;
    render(confirmed.outcome(), &mut expected)?;
    if retained != expected {
        return Err(Failure::new(64, "promotion-receipt-mismatch"));
    }
    Ok(confirmed)
}

fn render(result: &Outcome, out: &mut Value) -> Result<i32, Failure> {
    match result {
        Outcome::Accepted {
            receipt,
            inserted,
            deleted,
        } => {
            out["outcome"] = json!("ACCEPTED");
            out["receipt"] = json!(receipt);
            out["readback"] = json!({"inserted": inserted, "deleted": deleted});
            Ok(0)
        }
        Outcome::Conflict { rows } => {
            out["outcome"] = json!("CONFLICT");
            out["holds"] = json!(rows);
            Ok(35)
        }
        Outcome::Absent => Err(Failure::new(75, "promotion-unconfirmed")),
    }
}

#[test]
fn promotion_requires_a_pinned_https_origin() {
    assert_eq!(
        endpoint("https://home.example").unwrap().as_str(),
        "https://home.example/mini/promote"
    );
    for invalid in [
        "http://home.example",
        "https://user@home.example",
        "https://home.example/path",
        "https://home.example/?token=secret",
    ] {
        assert!(endpoint(invalid).is_err());
    }
}
