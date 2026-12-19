//! The VS Code `mcp.json` template is copied verbatim into user workspaces, so
//! its shape is a published contract: one local stdio Quipu server, a store
//! under the workspace's `.quipu/`, and nothing secret or host-specific.
use std::path::Path;

fn template() -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/vscode/mcp.json");
    let text = std::fs::read_to_string(&path).unwrap();
    // Strict JSON (no JSONC comments) so it also parses outside VS Code.
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn template_registers_one_local_stdio_quipu_server() {
    let value = template();
    let root = value.as_object().unwrap();
    assert_eq!(root.keys().collect::<Vec<_>>(), ["servers"], "{value}");
    let servers = root["servers"].as_object().unwrap();
    assert_eq!(servers.keys().collect::<Vec<_>>(), ["quipu"], "{value}");
    let server = &servers["quipu"];
    assert_eq!(server["type"], "stdio");
    assert_eq!(server["command"], "quipu");
    assert_eq!(
        server["args"],
        serde_json::json!(["mcp", "--db", "${workspaceFolder}/.quipu/quipu.db"])
    );
    // Any other key (env, url, headers, inputs) would need a review of its own.
    assert_eq!(server.as_object().unwrap().len(), 3, "{server}");
}

#[test]
fn agent_setup_guide_includes_the_template_file() {
    let guide = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/book/src/getting-started/agent-setup.md"),
    )
    .unwrap();
    assert!(
        guide.contains("{{#include ../../../../examples/vscode/mcp.json}}"),
        "the guide must render the checked-in template, not a copy that can drift"
    );
}
