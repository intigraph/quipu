//! A clap `Command` tree built from the CLI catalogue.
//!
//! The `quipu` binary parses with `src/cli_input` (store-free admission over
//! `SPECS`), not clap. This tree exists only so `clap_mangen` and `clap_complete`
//! can render that same catalogue; it is never used to parse arguments.

use clap::{Arg, ArgAction, Command};

use crate::about::about;
use crate::catalogue::{SPECS, Spec, feature_gate, is_group, is_transient, option_help};

/// Root-level text shared by the man page and the completions.
const ROOT_ABOUT: &str = "AI-native knowledge graph with strict ontology enforcement";
const ROOT_LONG: &str = "Quipu stores RDF facts in one SQLite file, queries them with SPARQL, \
validates writes against SHACL shapes and keeps every fact's transaction and valid time. \
`qp` is the same binary under its short name. Run `quipu prime` for an agent primer.\n\n\
Store commands operate on a local database (--db, default .bobbin/quipu/quipu.db; \
configuration may override it), not the HTTP service. Help never reads configuration \
or opens a store.";

/// The whole tree, rooted at `bin` (`quipu` or `qp`).
pub fn build(bin: &str) -> Command {
    let mut root = Command::new(bin.to_string())
        .about(ROOT_ABOUT)
        .long_about(ROOT_LONG)
        .subcommand_required(true)
        .disable_help_subcommand(true)
        .arg(db_arg());
    for spec in SPECS {
        let words: Vec<&str> = spec.path.split_whitespace().collect();
        root = insert(root, &words, 1, spec);
    }
    root
}

/// Commands that never open a store. `main.rs` dispatches them without the
/// resolved store path, so they either ignore `--db` or refuse it as an
/// unexpected argument, and their generated help must not advertise it.
/// `fluent` is HTTP-only and refuses a local store explicitly. A test reads
/// `main.rs` and fails when a store-free handler is missing here.
const STORE_FREE: &[&[&str]] = &[
    &["fluent"],
    &["mini"],
    &["competency"],
    &["install-alias"],
    &["git-mergetool"],
    &["git-merge"],
    &["merge-driver"],
    &["pendant-resolve"],
    &["pendant-check"],
    &["databook-merge-driver"],
    &["databook-check"],
    &["diff-textconv"],
    &["asof-rdf"],
    &["hook"],
    &["hooks"],
    &["version"],
    &["validate"],
    &["share", "diff"],
];

/// Transient commands also run without a store.
fn store_free(words: &[&str]) -> bool {
    is_transient(&words.join(" ")) || STORE_FREE.iter().any(|prefix| words.starts_with(prefix))
}

/// `--db`, which admission accepts on store commands. Added to each command
/// rather than marked global, so every store command's man page lists it.
fn db_arg() -> Arg {
    Arg::new("db")
        .long("db")
        .value_name("PATH")
        .help("Store file (default: .bobbin/quipu/quipu.db; configuration may override it)")
}

/// Place `spec` under `cmd` at `spec.path`'s words from `depth` on, creating
/// intermediate commands, each described by its own path's ABOUT row.
fn insert(mut cmd: Command, words: &[&str], depth: usize, spec: &Spec) -> Command {
    let head = words[depth - 1];
    if !cmd.get_subcommands().any(|c| c.get_name() == head) {
        let mut child = Command::new(head.to_string());
        // Pilot verbs declare their own file options in the catalogue.
        if words[0] != "pilot" && !store_free(&words[..depth]) {
            child = child.arg(db_arg());
        }
        let path = words[..depth].join(" ");
        if let Some(text) = about(&path) {
            child = child.about(text);
        }
        if let Some(feature) = feature_gate(&path) {
            child = child.after_help(crate::book::gate_note(feature).replace(['*', '`'], ""));
        }
        cmd = cmd.subcommand(child);
    }
    cmd.mut_subcommand(head, |child| {
        if depth == words.len() {
            apply(child, spec)
        } else {
            insert(child, words, depth + 1, spec)
        }
    })
}

/// Operands, value options and switches of one catalogue row.
fn apply(mut cmd: Command, spec: &Spec) -> Command {
    if is_group(spec) {
        return cmd.subcommand_required(true);
    }
    let mut taken: Vec<String> = Vec::new();
    // Alternatives (`<pack>... | <key=pack>...`) document the first form; the
    // others are spellings of the same operands.
    let first_form = spec.operands.split('|').next().unwrap_or("");
    for (i, token) in first_form.split_whitespace().enumerate() {
        let many = token.ends_with("...");
        let inner = token
            .trim_end_matches("...")
            .trim_matches(|c| matches!(c, '<' | '>' | '[' | ']'));
        let id = format!("arg-{}", sanitize(inner));
        if taken.contains(&id) {
            continue;
        }
        taken.push(id.clone());
        let mut arg = Arg::new(id)
            .value_name(inner.to_string())
            .required(i < spec.min);
        if many {
            arg = arg.num_args(1..).action(ArgAction::Append);
        }
        cmd = cmd.arg(arg);
    }
    for name in spec.values.split_whitespace() {
        let own_db = spec.path.starts_with("pilot ");
        if (name == "db" && !own_db) || taken.iter().any(|t| t == name) {
            continue;
        }
        taken.push(name.to_string());
        cmd = cmd.arg(
            Arg::new(name.to_string())
                .long(name.to_string())
                .value_name("VALUE")
                .help(option_help(spec.path, name).expect("catalogue option description"))
                .action(ArgAction::Append),
        );
    }
    for name in spec.switches.split_whitespace() {
        if taken.iter().any(|t| t == name) {
            continue;
        }
        taken.push(name.to_string());
        cmd = cmd.arg(
            Arg::new(name.to_string())
                .long(name.to_string())
                .help(option_help(spec.path, name).expect("catalogue switch description"))
                .action(ArgAction::SetTrue),
        );
    }
    cmd
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_is_a_valid_clap_command_with_every_catalogue_path() {
        let cmd = build("quipu");
        cmd.clone().debug_assert();
        for spec in SPECS {
            let mut node = &cmd;
            for word in spec.path.split_whitespace() {
                node = node
                    .find_subcommand(word)
                    .unwrap_or_else(|| panic!("missing {}", spec.path));
            }
            for value in spec
                .values
                .split_whitespace()
                .chain(spec.switches.split_whitespace())
                .filter(|v| *v != "db")
            {
                assert!(
                    node.get_arguments().any(|a| a.get_long() == Some(value)
                        && a.get_help()
                            .is_some_and(|h| !h.to_string().trim().is_empty())),
                    "{}: --{value}",
                    spec.path
                );
            }
        }
    }

    #[test]
    fn commands_carry_their_about_and_db() {
        let cmd = build("quipu");
        let knot = cmd.find_subcommand("knot").unwrap();
        assert_eq!(
            knot.get_about().unwrap().to_string(),
            about("knot").unwrap()
        );
        let load = cmd
            .find_subcommand("shapes")
            .and_then(|c| c.find_subcommand("load"))
            .unwrap();
        assert_eq!(
            load.get_about().unwrap().to_string(),
            about("shapes load").unwrap()
        );
        assert!(load.get_arguments().any(|a| a.get_long() == Some("db")));
        let fluent = cmd.find_subcommand("fluent").unwrap();
        for command in std::iter::once(fluent).chain(fluent.get_subcommands()) {
            assert!(!command.get_arguments().any(|a| a.get_long() == Some("db")));
        }
        let import = cmd.find_subcommand("import").unwrap();
        assert!(import.get_arguments().any(|a| a.get_long() == Some("db")));
        let delta = import.find_subcommand("delta").unwrap();
        assert!(!delta.get_arguments().any(|a| a.get_long() == Some("db")));
    }

    /// Store-free commands must not offer `--db`, while store-backed parents
    /// (such as `share` above `share diff`) keep it.
    #[test]
    fn store_free_commands_do_not_advertise_db() {
        let cmd = build("quipu");
        let has_db = |c: &Command| c.get_arguments().any(|a| a.get_long() == Some("db"));
        for prefix in STORE_FREE {
            let mut node = &cmd;
            for word in *prefix {
                node = node
                    .find_subcommand(word)
                    .unwrap_or_else(|| panic!("store-free path missing: {prefix:?}"));
            }
            let mut stack = vec![node];
            while let Some(c) = stack.pop() {
                assert!(!has_db(c), "{prefix:?}: {} advertises --db", c.get_name());
                stack.extend(c.get_subcommands());
            }
        }
        assert!(has_db(cmd.find_subcommand("share").unwrap()));
        assert!(has_db(cmd.find_subcommand("query").unwrap()));
        let pilot = cmd.find_subcommand("pilot").unwrap();
        assert!(!has_db(pilot));
        assert!(has_db(pilot.find_subcommand("fence").unwrap()));
        assert!(has_db(pilot.find_subcommand("reverse").unwrap()));
        assert!(!has_db(pilot.find_subcommand("catalog").unwrap()));
    }

    /// Handlers that parse `--db` from their own arguments instead of taking
    /// the resolved store path.
    const READS_DB_ITSELF: &[&str] = &["mcp", "gate"];

    /// Store-free dispatch read from `main.rs`: every command routed before
    /// the `--db` flag is parsed, plus every store-phase command none of whose
    /// arms receive the store path or the configuration.
    fn store_free_dispatch() -> Vec<Vec<String>> {
        let main = include_str!("../../main.rs");
        let early_start = main
            .find("    match args[1].as_str() {")
            .expect("early dispatch match");
        let early_end = main.find("// Parse --db flag").expect("--db parse marker");
        let late_start = main.find("    match cmd {").expect("store dispatch match");
        let late_end = late_start + main[late_start..].find("\n        _ =>").unwrap();
        let mut found: Vec<Vec<String>> = Vec::new();
        // A command with any store-backed arm (`follow` refuses only in a
        // build without `remote`) is a store command.
        let mut backed: Vec<String> = Vec::new();
        for (region, early) in [
            (&main[early_start..early_end], true),
            (&main[late_start..late_end], false),
        ] {
            for arm in arms(region) {
                let (head, body) = arm.split_once("=>").expect("match arm");
                let (names, guard) = head.split_once(" if ").unwrap_or((head, ""));
                let names: Vec<String> = names
                    .split('|')
                    .map(|n| n.trim().trim_matches('"').to_string())
                    .filter(|n| !n.starts_with('-') && n != "help")
                    .collect();
                if !early && (body.contains("db_path") || body.contains("config")) {
                    backed.extend(names);
                    continue;
                }
                for name in names {
                    if READS_DB_ITSELF.contains(&name.as_str()) {
                        continue;
                    }
                    if guard.is_empty() {
                        found.push(vec![name]);
                    } else if let Some(sub) = guard
                        .split_once("args.get(2)")
                        .and_then(|(_, rest)| rest.split_once("Some(\""))
                        .and_then(|(_, rest)| rest.split_once('"'))
                    {
                        // A guard on the next word routes one subcommand.
                        found.push(vec![name, sub.0.to_string()]);
                    }
                    // Other guards (`report --public`) depend on a flag, not
                    // a command path, so the command stays store-backed.
                }
            }
        }
        found.retain(|path| path.len() > 1 || !backed.contains(&path[0]));
        found
    }

    /// The match arms in `region`: each starts with a string pattern at arm
    /// indentation and runs until the next one.
    fn arms(region: &str) -> Vec<String> {
        let mut arms: Vec<String> = Vec::new();
        for line in region.lines() {
            if line.starts_with("        \"") {
                arms.push(String::new());
            }
            if let Some(last) = arms.last_mut() {
                last.push_str(line.trim());
                last.push(' ');
            }
        }
        arms
    }

    /// Fails when `main.rs` gains a store-free handler that the generated
    /// help would still advertise `--db` on.
    #[test]
    fn every_store_free_handler_in_main_is_listed() {
        let found = store_free_dispatch();
        for expected in [&["validate"][..], &["hooks"], &["share", "diff"]] {
            assert!(
                found.iter().any(|f| f == expected),
                "scan missed {expected:?}"
            );
        }
        assert!(!found.iter().any(|f| f == &["query"] || f == &["report"]));
        for path in found {
            let words: Vec<&str> = path.iter().map(String::as_str).collect();
            assert!(
                store_free(&words),
                "{words:?} is dispatched without a store but tree.rs STORE_FREE omits it"
            );
        }
    }
}
