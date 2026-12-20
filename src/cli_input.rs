//! Pure argument admission, before any configuration, credentials or store.
mod about;
mod catalogue;
use catalogue::{SPECS, Spec, TRANSIENT_NOTE, feature_gate, is_group, is_transient};

/// Whether this binary was built with `feature`. Only the pilot gate exists.
fn built(feature: &str) -> bool {
    feature == catalogue::PILOT_FEATURE && cfg!(all(unix, feature = "ownership-witness-s3"))
}

pub(crate) enum Action {
    Run,
    Help(String),
}

fn words(list: &str, value: &str) -> bool {
    list.split_whitespace().any(|item| item == value)
}

fn family(spec: &Spec, command: &str) -> bool {
    spec.path.split_whitespace().next() == Some(command)
}

fn matches_path(spec: &Spec, positionals: &[&str]) -> bool {
    let path: Vec<_> = spec.path.split_whitespace().collect();
    positionals.starts_with(&path)
}

/// Only syntax is inspected here. In particular, selecting help never loads
/// config, stats a database, reads an input file or starts the MCP companion.
pub(crate) fn check(args: &[String]) -> Result<Action, String> {
    let Some(first) = args.get(1).map(String::as_str) else {
        return Ok(Action::Help(String::new()));
    };
    if matches!(first, "-h" | "--help") {
        if args[2..]
            .iter()
            .any(|a| !matches!(a.as_str(), "-h" | "--help"))
        {
            return Err("unexpected argument after top-level help; use help <command>".into());
        }
        return Ok(Action::Help(String::new()));
    }
    let help_command = first == "help";
    let start = if help_command { 2 } else { 1 };
    let Some(command) = args.get(start).map(String::as_str) else {
        return Ok(Action::Help(String::new()));
    };
    let command = match command {
        "--version" | "-V" => "version",
        other => other,
    };
    if help_command && matches!(command, "help" | "-h" | "--help") && args.len() == 3 {
        return Ok(Action::Help(String::new()));
    }
    if !SPECS.iter().any(|spec| family(spec, command)) {
        return Err(format!("unknown command: {command}"));
    }
    let mut positionals = vec![command];
    let mut options = Vec::new();
    let mut help = help_command;
    let mut i = start + 1;
    while i < args.len() {
        let arg = args[i].as_str();
        if matches!(arg, "--help" | "-h") {
            help = true;
        } else if let Some(flag) = arg.strip_prefix("--") {
            // The MCP companion also accepts --db=PATH. Other legacy parsers
            // use exact flag tokens and must not silently accept equals syntax.
            if command == "mcp" && flag.starts_with("db=") {
                options.push("db");
            } else if flag == "db"
                || SPECS
                    .iter()
                    .any(|s| family(s, command) && words(s.values, flag))
            {
                options.push(flag);
                i += 1;
                if args.get(i).is_none() {
                    return Err(format!("--{flag} requires a value"));
                }
            } else if SPECS
                .iter()
                .any(|s| family(s, command) && words(s.switches, flag))
            {
                options.push(flag);
                // This is the sole optional-value flag in the local CLI.
                if command == "share"
                    && flag == "project"
                    && args.get(i + 1).is_some_and(|s| !s.starts_with('-'))
                {
                    i += 1;
                }
            } else {
                return Err(format!("unknown option for {command}: {arg}"));
            }
        } else if arg == "help"
            && SPECS.iter().any(|s| {
                s.path == positionals.join(" ") && (s.max == 0 || is_group(s) || s.path == "fork")
            })
        {
            help = true;
        } else {
            // Unknown `--name` options are refused above. A single-dash token is
            // an operand: the handlers accept `knot -data.ttl`, and admission must
            // never be stricter than the handler it fronts.
            positionals.push(arg);
        }
        i += 1;
    }
    // A family may be catalogued by its leaves only; an unmatched path is a
    // refusal, never a panic.
    let Some(spec) = SPECS
        .iter()
        .filter(|s| matches_path(s, &positionals))
        .max_by_key(|s| s.path.split_whitespace().count())
    else {
        return Err(format!("{command} requires a supported subcommand"));
    };
    let path_len = spec.path.split_whitespace().count();
    let operands = &positionals[path_len..];
    for flag in options {
        if flag == "db" && is_transient(spec.path) {
            return Err(format!(
                "--db is invalid for {}: it {TRANSIENT_NOTE}",
                spec.path
            ));
        }
        if flag != "db" && !words(spec.values, flag) && !words(spec.switches, flag) {
            return Err(format!("unknown option for {}: --{flag}", spec.path));
        }
    }
    if operands.len() > spec.max || (is_group(spec) && !operands.is_empty()) {
        return Err(format!(
            "unknown subcommand or unexpected argument for {}",
            spec.path
        ));
    }
    if help {
        // Extra words are not silently discarded. `help shapes typo` is an
        // error, whereas `shapes load --help` need not supply required inputs.
        if help_command && !operands.is_empty() {
            return Err(format!("unknown help topic: {}", positionals.join(" ")));
        }
        return Ok(Action::Help(spec.path.to_string()));
    }
    if let Some(feature) = feature_gate(spec.path).filter(|f| !built(f)) {
        return Err(format!(
            "{} requires a Unix build with the {feature} cargo feature",
            spec.path
        ));
    }
    if is_group(spec) {
        return Err(format!("{} requires a supported subcommand", spec.path));
    }
    if operands.len() < spec.min || operands.len() > spec.max {
        return Err(format!(
            "unexpected or missing argument; usage: qp {} {}",
            spec.path, spec.operands
        ));
    }
    if spec.path == "fork" && operands.first().is_none_or(|s| s.parse::<i64>().is_err()) {
        return Err("fork requires a transaction number or supported subcommand".into());
    }
    Ok(Action::Run)
}

pub(crate) fn print_help(path: &str) {
    println!("Usage: qp {path} [OPTIONS]");
    if let Some(text) = about::about(path) {
        println!("{text}");
    }
    for spec in SPECS.iter().filter(|s| {
        s.path == path
            || s.path
                .strip_prefix(path)
                .is_some_and(|tail| tail.starts_with(' '))
    }) {
        if is_group(spec) {
            continue;
        }
        let operands = if spec.operands.is_empty() {
            String::new()
        } else {
            format!(" {}", spec.operands)
        };
        println!("    qp {}{operands}", spec.path);
        if is_transient(spec.path) {
            println!("      Transient: {TRANSIENT_NOTE}.");
        }
        for (name, suffix) in spec
            .values
            .split_whitespace()
            .map(|v| (v, " <VALUE>"))
            .chain(spec.switches.split_whitespace().map(|v| (v, "")))
        {
            println!(
                "      --{name}{suffix}: {}",
                catalogue::option_help(spec.path, name).expect("catalogue option description")
            );
        }
    }
    if path == "mini" || path.starts_with("mini ") {
        println!(
            "Owner map: QUIPU_MINI_OWNERS, selected by --owner; no --db, URL or credential override."
        );
    } else if path == "fluent" || path.starts_with("fluent ") {
        print_fluent_scope();
    } else if let Some(feature) = feature_gate(path) {
        print_gate(feature);
    } else {
        print_scope();
    }
}

fn print_fluent_scope() {
    println!(
        "\nHTTP only: --server <URL> is required and names the Quipu HTTP origin; --db is refused and no local store is opened."
    );
    println!(
        "Requires the remote feature. append sends the bearer from QUIPU_AUTH_TOKEN or QUIPU_AUTH_TOKEN_FILE; current sends it when one is set."
    );
    println!("Help (-h/--help or help <command>) never reads configuration or contacts a server.");
}

fn print_gate(feature: &str) {
    let state = if built(feature) {
        "this binary has it"
    } else {
        "this binary lacks it and refuses these verbs"
    };
    println!("\nFeature-gated: requires a Unix build with the {feature} cargo feature; {state}.");
    println!(
        "Each verb opens only the files its flags name: no server, environment variable or argv secret."
    );
    println!("Help (-h/--help or help <command>) never reads configuration or opens a file.");
}

pub(crate) fn print_scope() {
    println!(
        "\nLocal store: --db <path> (default: .bobbin/quipu/quipu.db; configuration may override it)."
    );
    println!("Help (-h/--help or help <command>) never reads configuration or opens a store.");
    println!(
        "Store commands operate on a local database, not the HTTP service; there is no --remote flag."
    );
    println!(
        "fluent is the exception: it uses --server over HTTP, refuses --db and requires the remote feature."
    );
    println!(
        "import can fetch a share URL; read --federation uses configured remotes; mcp starts the local stdio companion."
    );
    println!(
        "Git transport, hook(s) and install-alias operate on local files/configuration rather than a graph store."
    );
    println!(
        "share --project [ID] takes an optional project ID. ontology/explain require the owl feature; reason --reactive requires reactive-reasoner."
    );
    if built(catalogue::PILOT_FEATURE) {
        println!(
            "pilot (Unix, ownership-witness-s3 feature) runs file-level operator verbs; see help pilot."
        );
    }
    println!(
        "-h, --help  Print help and exit. Value options consume the following argument literally."
    );
}

#[cfg(test)]
mod root_tests {
    use super::{Action, catalogue::SPECS, check};

    fn argv(words: &[&str]) -> Vec<String> {
        std::iter::once("qp")
            .chain(words.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn every_family_has_a_root_spec() {
        let missing: Vec<_> = SPECS
            .iter()
            .filter_map(|s| s.path.split_whitespace().next())
            .filter(|root| !SPECS.iter().any(|s| s.path == *root))
            .collect();
        assert!(missing.is_empty(), "add a root spec for: {missing:?}");
    }

    #[test]
    fn entity_ref_group_help_and_refusals_do_not_panic() {
        for words in [&["entity-ref", "--help"][..], &["help", "entity-ref"]] {
            assert!(matches!(check(&argv(words)), Ok(Action::Help(p)) if p == "entity-ref"));
        }
        assert!(matches!(
            check(&argv(&["entity-ref", "mint", "--help"])),
            Ok(Action::Help(p)) if p == "entity-ref mint"
        ));
        assert!(matches!(
            check(&argv(&["entity-ref", "mint", "r.json"])),
            Ok(Action::Run)
        ));
        for words in [
            &["entity-ref"][..],
            &["entity-ref", "bogus"],
            &["help", "entity-ref", "bogus"],
        ] {
            assert!(check(&argv(words)).is_err(), "{words:?}");
        }
    }
}

#[cfg(test)]
mod about_tests {
    use super::{about::ABOUT, catalogue::SPECS};

    #[test]
    fn every_command_has_an_about() {
        let roots: Vec<&str> = SPECS
            .iter()
            .flat_map(|s| {
                let words: Vec<&str> = s.path.split_whitespace().collect();
                (1..=words.len()).map(move |n| {
                    let end = words[..n].iter().map(|w| w.len() + 1).sum::<usize>() - 1;
                    &s.path[..end]
                })
            })
            .collect();
        let missing: Vec<_> = roots
            .iter()
            .filter(|r| super::about::about(r).is_none())
            .collect();
        assert!(missing.is_empty(), "add an ABOUT row for: {missing:?}");
        let stale: Vec<_> = ABOUT
            .iter()
            .filter(|(c, _)| !roots.contains(c))
            .map(|(c, _)| c)
            .collect();
        assert!(stale.is_empty(), "ABOUT names unknown commands: {stale:?}");
    }
}

#[cfg(test)]
mod trust_root_inventory_tests {
    use super::{Action, catalogue::SPECS, check};

    fn argv(words: &[&str]) -> Vec<String> {
        std::iter::once("quipu")
            .chain(words.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn trust_root_admits_exactly_challenge_bootstrap_and_status() {
        let children: Vec<&str> = SPECS
            .iter()
            .filter_map(|s| s.path.strip_prefix("trust-root "))
            .collect();
        assert_eq!(children, ["challenge", "bootstrap", "status"]);
    }

    #[test]
    fn endorse_subcommands_are_refused_before_dispatch() {
        for words in [
            &["trust-root", "endorse-challenge", "--registration", "urn:x"][..],
            &["trust-root", "endorse", "--registration", "urn:x"][..],
            &["trust-root", "endorse"][..],
        ] {
            assert!(check(&argv(words)).is_err(), "admitted: {words:?}");
        }
        assert!(matches!(
            check(&argv(&["trust-root", "status"])),
            Ok(Action::Run)
        ));
    }

    #[test]
    fn usage_advertises_only_admitted_subcommands() {
        let usage = crate::cli_trust_root::USAGE;
        assert!(!usage.contains("endorse"), "{usage}");
        for child in ["challenge", "bootstrap", "status"] {
            assert!(usage.contains(&format!("quipu trust-root {child}")));
        }
    }
}

#[cfg(test)]
mod book_examples_tests;
