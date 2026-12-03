//! Owner-bound local lifecycle adapter; all lifecycle semantics stay native.
use serde_json::{Value, json};

#[path = "cli_mini_args.rs"]
mod args;
#[path = "cli_mini_config.rs"]
mod config;
#[path = "cli_mini_json.rs"]
mod json;
#[path = "cli_mini_native.rs"]
mod native;
#[path = "cli_mini_wire.rs"]
mod wire;

#[derive(Debug)]
struct Failure {
    exit: i32,
    code: &'static str,
    detail: &'static str,
    unknown: bool,
}

impl Failure {
    fn new(exit: i32, code: &'static str) -> Self {
        Self {
            exit,
            code,
            detail: code,
            unknown: exit == 75,
        }
    }
    fn argv() -> Self {
        Self::new(64, "invalid-argv")
    }
    fn configuration() -> Self {
        Self::new(64, "invalid-owner-configuration")
    }
    fn native(error: quipu::Error) -> Self {
        Self::from(error)
    }
    fn error(&self) -> Value {
        json!({"code": self.code, "detail": self.detail, "message": "mini command did not complete",
               "writes": if self.unknown { "UNKNOWN" } else { "NONE" }})
    }
}

impl From<quipu::Error> for Failure {
    fn from(error: quipu::Error) -> Self {
        wire::classify(&error)
    }
}

fn execute(argv: &[String]) -> (Value, i32) {
    let parsed = args::Args::parse(argv);
    let mut output = json::empty(argv);
    let result = parsed.and_then(|a| {
        if a.get("--decisions").is_some() {
            return Err(Failure::new(65, "unsupported-decisions"));
        }
        if a.verb == "plan" {
            return Err(Failure::new(65, "unsupported-plan"));
        }
        let configuration = config::Configuration::load(&a.owner)?;
        native::execute(&a, &configuration, &mut output)
    });
    match result {
        Ok(exit) => (output, exit),
        Err(failure) => {
            output["outcome"] = json!(if failure.unknown {
                "UNKNOWN"
            } else {
                "REFUSED"
            });
            output["error"] = failure.error();
            (output, failure.exit)
        }
    }
}

pub fn wants_help(argv: &[String]) -> bool {
    json::wants_help(argv)
}

pub fn run(argv: &[String]) {
    let (output, exit) = execute(argv);
    // One JSON object even for parser/config/native failures. Never print raw
    // diagnostics: an I/O error can contain a privileged configuration path.
    println!("{output}");
    if exit != 0 {
        std::process::exit(exit);
    }
}

#[cfg(test)]
#[path = "cli_mini_tests.rs"]
mod tests;
