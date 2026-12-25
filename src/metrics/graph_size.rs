//! Size gauges of the root graph, from counts the caller supplies.
use std::fmt::Write as _;

pub(super) fn render(out: &mut String, entities: u64, facts: u64, predicates: u64) {
    out.push_str(
        "# HELP quipu_graph_entities Distinct live subjects in the root graph.\n\
         # TYPE quipu_graph_entities gauge\n",
    );
    let _ = writeln!(out, "quipu_graph_entities {entities}");
    out.push_str(
        "# HELP quipu_graph_facts Compatibility alias for quipu_root_live_assertion_rows; physical live ROOT rows, including repeated assertions, not distinct triples.\n\
         # TYPE quipu_graph_facts gauge\n",
    );
    let _ = writeln!(out, "quipu_graph_facts {facts}");
    out.push_str(
        "# HELP quipu_root_live_assertion_rows Physical ROOT assertion rows with op=1 and valid_to NULL; repeated assertions count separately, closed/retracted rows and named graphs excluded.\n\
         # TYPE quipu_root_live_assertion_rows gauge\n",
    );
    let _ = writeln!(out, "quipu_root_live_assertion_rows {facts}");
    out.push_str(
        "# HELP quipu_graph_predicates Distinct live predicates in the root graph.\n\
         # TYPE quipu_graph_predicates gauge\n",
    );
    let _ = writeln!(out, "quipu_graph_predicates {predicates}");
}
