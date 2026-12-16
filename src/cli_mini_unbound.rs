//! Catalog-free proposal lifecycle. Binding is a separate, unsupported protocol.
use super::{Failure, args::Args, config::UnboundConfiguration};
use quipu::store::graph_owner::mini_fork::{
    local::unbound::{self, UnboundMini},
    retire,
};
use serde_json::{Value, json};

/// The provenance graph Seeds derives for `graph` (seeds `vocab::provenance_graph`):
/// `-seeds-provenance` appended when the IRI already has a fragment, else
/// `#seeds-provenance`. A catalog-free entry admits this one derived companion,
/// so a project write and its provenance stay one logical graph.
pub(super) fn provenance_companion(graph: &str) -> String {
    if graph.contains('#') {
        format!("{graph}-seeds-provenance")
    } else {
        format!("{graph}#seeds-provenance")
    }
}

/// Writable members a catalog-free entry admits: exactly `[graph]`, or
/// `[graph, provenance_companion(graph)]` in that order. Never a free list, and
/// never a silent expansion of `[graph]`: callers compare the recorded set.
fn admitted_members(writable: &[String], graph: &str) -> bool {
    match writable {
        [only] => only == graph,
        [first, companion] => first == graph && *companion == provenance_companion(graph),
        _ => false,
    }
}

pub(super) fn execute(a: &Args, c: &UnboundConfiguration, out: &mut Value) -> Result<i32, Failure> {
    if !["register", "materialize", "list", "status", "retire"].contains(&a.verb.as_str())
        || a.verb == "retire" && a.get("--reason") != Some("abandoned")
    {
        return Err(Failure::new(47, "catalog-unbound"));
    }
    if a.verb == "list" {
        out["listing"] =
            json!(unbound::list(&c.mini_directory, &a.owner).map_err(Failure::native)?);
        out["base"] = json!("UNBOUND");
        out["state"]["registry"] = json!("unbound");
        out["outcome"] = json!("OK");
        return Ok(0);
    }
    let path = c.mini_directory.join(&a.file);
    let mini = if ["register", "materialize"].contains(&a.verb.as_str()) {
        let graphs = a.values.get("--writable").ok_or_else(Failure::argv)?;
        if a.values.contains_key("--reference") || !admitted_members(graphs, &c.graph) {
            return Err(Failure::new(64, "invalid-unbound-members"));
        }
        UnboundMini::create(
            &c.mini_directory,
            &a.file,
            &a.owner,
            &a.name,
            graphs,
            a.get("--timestamp").ok_or_else(Failure::argv)?,
        )
        .map_err(Failure::native)?
    } else {
        let mini =
            UnboundMini::open_read_only(&path, &a.owner, &a.name).map_err(Failure::native)?;
        if !admitted_members(&mini.entry().writable, &c.graph) {
            return Err(Failure::new(30, "wrong-owner"));
        }
        mini
    };
    if a.verb == "retire" {
        drop(mini);
        let mini = UnboundMini::open(&path, &a.owner, &a.name).map_err(Failure::native)?;
        mini.abandon()
            .map_err(|_| Failure::new(75, "retire-readback-unknown"))?;
        drop(mini);
        let mini =
            UnboundMini::open_read_only(&path, &a.owner, &a.name).map_err(Failure::native)?;
        return observe(a, &mini, out).map_err(|_| Failure::new(75, "retire-readback-unknown"));
    }
    let observed = observe(a, &mini, out);
    if ["register", "materialize"].contains(&a.verb.as_str()) {
        observed.map_err(|_| Failure::new(75, "creation-readback-unknown"))
    } else {
        observed
    }
}

fn observe(a: &Args, mini: &UnboundMini, out: &mut Value) -> Result<i32, Failure> {
    let entry = mini.entry();
    let fenced = retire::fenced(mini.store())
        .map_err(Failure::native)?
        .is_some();
    let mut descriptor = super::json::empty_descriptor();
    descriptor["outcome"] = json!("OK");
    descriptor["fork_name"] = json!(entry.name);
    descriptor["owner"] = json!(entry.owner);
    descriptor["mini"] = json!({"store_id":entry.store_id,"log_epoch":entry.log_epoch});
    descriptor["base"] = json!("UNBOUND");
    descriptor["state"] = json!(if fenced { "retired" } else { "unbound" });
    descriptor["writable"] = json!(entry.writable);
    descriptor["references"] = json!([]);
    descriptor["mini_head"] = json!(mini.head().map_err(Failure::native)?);
    if ["register", "materialize"].contains(&a.verb.as_str()) {
        *out = descriptor;
    } else {
        out["descriptor"] = descriptor;
        out["base"] = json!("UNBOUND");
        out["mini_head"] = out["descriptor"]["mini_head"].clone();
        out["state"]["registry"] = json!(if fenced { "retired" } else { "unbound" });
        out["state"]["mini_fenced"] = json!(fenced);
        out["outcome"] = json!("OK");
    }
    Ok(0)
}
