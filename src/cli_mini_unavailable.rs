//! Native owner APIs are Unix-only; other platforms keep JSON refusal transport.
#[path = "cli_mini_json.rs"]
mod json;

pub fn wants_help(argv: &[String]) -> bool {
    json::wants_help(argv)
}

pub fn run(argv: &[String]) {
    let mut value = json::empty(argv);
    value["outcome"] = serde_json::json!("REFUSED");
    value["error"] = serde_json::json!({"code":"owner-cli-unavailable",
        "message":"native owner commands require a Unix build","writes":"NONE"});
    println!("{value}");
    std::process::exit(64);
}
