//! The CLI is documented in three places that can drift apart independently.
//!
//! 1. the dispatch arms in `src/main.rs` — what the binary actually accepts
//! 2. `print_usage()` — what `--help` tells a user
//! 3. `docs/book/src/reference/cli.md` and `cli-sharing.md` — the reference pages
//!
//! Checking the pages against `--help` alone is not enough, and that is not a
//! hypothetical: when this test was written, `--help` documented `share`,
//! `status`, `merge` and `unpack` but **not `import`** — the verb that receives
//! a share and the only one that verifies and quarantines. A pages-vs-help test
//! would have called the pages correct while the admission step stayed
//! undiscoverable. So all three are reconciled against the dispatch arms, which
//! are the only surface that cannot lie about what exists.
//!
//! The test reads sources rather than executing the binary on purpose: it must
//! run in the same cheap job as the rest of the suite, and a doc-drift failure
//! should not depend on a release build being available.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[allow(dead_code, unused_imports)]
#[path = "../src/cli_input/catalogue.rs"]
mod catalogue;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// Verbs the binary actually dispatches, from the top-level `match` arms.
///
/// Multi-pattern arms (`"knot" | "load" =>`) contribute every alternative, which
/// a naive `"([a-z]+)" =>` scan silently drops — the first version of this
/// extraction missed `knot` for exactly that reason.
fn dispatch_verbs(main_rs: &str) -> BTreeSet<String> {
    let mut verbs = BTreeSet::new();
    for line in main_rs.lines() {
        // EXACTLY eight spaces: that is the top-level dispatch. Nested
        // subcommand matches (`ontology list|remove`) sit deeper and are not
        // top-level verbs; scanning every indentation level pulls them in and
        // makes this test demand `--help` entries for words that are not
        // commands.
        let Some(rest) = line.strip_prefix("        ") else {
            continue;
        };
        if rest.starts_with(' ') || !rest.starts_with('"') || !rest.contains("=>") {
            continue;
        }
        let head = rest.split("=>").next().unwrap_or("");
        // Guards can contain closures (`|arg|`) and other expressions. Only
        // literal alternatives before the guard contribute command names.
        let patterns = head.split(" if ").next().unwrap_or("");
        for chunk in patterns.split('|') {
            let token = chunk.trim().trim_matches('"').trim();
            // A command never begins with a dash: the same arm that dispatches
            // `help` also dispatches `--help` and `-h`, and those belong under
            // OPTIONS, not COMMANDS.
            if !token.is_empty()
                && !token.starts_with('-')
                && token.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            {
                verbs.insert(token.to_string());
            }
        }
    }
    verbs
}

#[test]
fn dispatch_extraction_separates_patterns_from_closure_guards() {
    let source = r#"
        "report" if args.iter().any(|arg| arg == "--public") => run(),
        "share" | "import" if args.iter().any(|value| value == "--flag") => run(),
    "nested" => run(),
"#;
    assert_eq!(
        dispatch_verbs(source),
        BTreeSet::from(["report".into(), "share".into(), "import".into()])
    );
    // An actual command named arg must still be discovered and checked.
    assert_eq!(
        dispatch_verbs("        \"arg\" => run(),"),
        BTreeSet::from(["arg".into()])
    );
}

/// Verbs named in a block of documentation under either supported command name.
fn documented_verbs(text: &str) -> BTreeSet<String> {
    let mut verbs = BTreeSet::new();
    for prefix in ["quipu ", "qp "] {
        for (index, _) in text.match_indices(prefix) {
            let rest = &text[index + prefix.len()..];
            let token: String = rest
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                .collect();
            if !token.is_empty() {
                verbs.insert(token);
            }
        }
    }
    verbs
}

fn print_usage_body(main_rs: &str) -> String {
    let start = main_rs
        .find("fn print_usage")
        .expect("print_usage must exist — it is what --help emits");
    main_rs[start..].to_string()
}

/// `--help` lists these under OPTIONS/ALIASES rather than COMMANDS, so they
/// are dispatchable without being commands in the catalogue sense.
const NOT_COMMANDS: &[&str] = &["load", "query", "help"];

/// Verbs whose reference page lives elsewhere in the book. The sharing pages
/// own the share/import/pack family; the rest of the CLI is documented in
/// `reference/cli.md` and is out of scope for THIS test, which exists to keep
/// the sharing primitive discoverable.
const SHARING_VERBS: &[&str] = &[
    "share",
    "import",
    "status",
    "merge",
    "pack",
    "unpack",
    "knot",
    "git-merge",
    "merge-driver",
    "pendant-resolve",
    "pendant-check",
    "diff-textconv",
];

#[test]
fn every_dispatchable_verb_is_in_help() {
    let main_rs = read("src/main.rs");
    let dispatch = dispatch_verbs(&main_rs);
    let help = documented_verbs(&print_usage_body(&main_rs));

    assert!(
        dispatch.len() > 20,
        "dispatch extraction found only {} verbs — the extractor is broken, not the CLI",
        dispatch.len()
    );

    let missing: Vec<_> = dispatch
        .iter()
        .filter(|v| !help.contains(*v) && !NOT_COMMANDS.contains(&v.as_str()))
        .cloned()
        .collect();

    assert!(
        missing.is_empty(),
        "these verbs dispatch but `--help` never mentions them, so a user cannot \
         discover them: {missing:?}. Add them to print_usage()."
    );
}

#[test]
fn help_does_not_document_verbs_that_do_not_exist() {
    let main_rs = read("src/main.rs");
    let dispatch = dispatch_verbs(&main_rs);
    let help = documented_verbs(&print_usage_body(&main_rs));

    // `--help` legitimately names subcommands (`quipu import promote`) and
    // option words; only flag tokens that look like a top-level verb and are
    // not one. A verb removed from dispatch but left in --help is the drift
    // this catches.
    let phantom: Vec<_> = help
        .iter()
        .filter(|v| !dispatch.contains(*v) && v.len() > 2)
        .cloned()
        .collect();

    assert!(
        phantom.is_empty(),
        "`--help` documents verbs the binary does not dispatch: {phantom:?}"
    );
}

#[test]
fn the_sharing_reference_page_covers_every_sharing_verb() {
    let page = read("docs/book/src/reference/cli-sharing.md");
    let documented = documented_verbs(&page);

    let missing: Vec<_> = SHARING_VERBS
        .iter()
        .filter(|v| !documented.contains(**v))
        .collect();

    assert!(
        missing.is_empty(),
        "the sharing CLI reference page does not document: {missing:?}"
    );
}

/// `--help` usage lines for `verb`, under either supported command name.
///
/// The usage text spells commands `qp <verb>` while the pages say
/// `quipu <verb>`; matching only one prefix makes the flag check vacuous, which
/// is how the first version of this test passed while comparing nothing.
fn usage_lines<'a>(help: &'a str, verb: &str) -> Vec<&'a str> {
    help.lines()
        .filter(|line| names_command(line, verb))
        .collect()
}

/// Whether `text` names `verb` as a whole word after either command name:
/// `qp merge` names `merge`, `qp merge-driver` and `qp databook import` do not
/// name `merge` or `import`.
fn names_command(text: &str, verb: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-';
    ["quipu ", "qp "].iter().any(|prefix| {
        let needle = format!("{prefix}{verb}");
        text.match_indices(&needle).any(|(i, _)| {
            text[..i].chars().next_back().is_none_or(|c| !word(c))
                && text[i + needle.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !word(c))
        })
    })
}

/// Every long flag token on `line`.
fn long_flags(line: &str) -> Vec<String> {
    line.split_whitespace()
        .map(|token| token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-'))
        .filter(|flag| flag.starts_with("--") && flag.len() > 2)
        .map(str::to_string)
        .collect()
}

/// The page text that documents `verb`: every section (with its subsections)
/// whose heading names `quipu <verb>` or `qp <verb>`. A flag documented only
/// under another command's heading does not document this command's flag.
/// `None` when no heading names the verb, in which case the whole page is the
/// documentation for it.
fn command_sections(page: &str, verb: &str) -> Option<String> {
    let mut out = String::new();
    let mut found = false;
    let mut inside: Option<usize> = None;
    let mut fenced = false;
    for line in page.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        // `# comment` inside a code block is not a heading.
        let level = if fenced {
            0
        } else {
            line.chars().take_while(|c| *c == '#').count()
        };
        if level > 0 && line[level..].starts_with(' ') {
            if inside.is_some_and(|open| level <= open) {
                inside = None;
            }
            if inside.is_none() && names_command(line, verb) {
                inside = Some(level);
                found = true;
            }
        }
        if inside.is_some() {
            out.push_str(line);
            out.push('\n');
        }
    }
    found.then_some(out)
}

/// Checks every flag advertised for each sharing verb against the page.
/// Returns how many (verb, flag) pairs were compared and which were missing.
fn undocumented_sharing_flags(help: &str, page: &str, verbs: &[&str]) -> (usize, Vec<String>) {
    let mut checked = BTreeSet::new();
    let mut missing = BTreeSet::new();
    for verb in verbs {
        let local = command_sections(page, verb);
        let scope = local.as_deref().unwrap_or(page);
        for line in usage_lines(help, verb) {
            for flag in long_flags(line) {
                if !scope.contains(&flag) {
                    missing.insert(format!("{verb}: {flag}"));
                }
                checked.insert((verb.to_string(), flag));
            }
        }
    }
    (checked.len(), missing.into_iter().collect())
}

#[test]
fn sharing_flag_check_reads_both_command_names_and_reports_missing_flags() {
    let page = "## `quipu share` — produce a share\n\nUse `--output` and `--graph`.\n\n\
                ## `quipu import` — receive\n\nUse `--actor`.\n";
    for prefix in ["qp", "quipu"] {
        let help = format!(
            "    {prefix} share --output <dir> [--graph IRI] [--turtle]\n\
             {prefix} import <dir> [--actor <id>]\n\
             {prefix} databook import <f> [--with-shapes]\n"
        );
        let (checked, missing) = undocumented_sharing_flags(&help, page, &["share", "import"]);
        assert_eq!(checked, 4, "{prefix}: every advertised flag is compared");
        assert_eq!(
            missing,
            vec!["share: --turtle".to_string()],
            "{prefix}: an advertised flag absent from the page fails"
        );
    }
}

#[test]
fn sharing_flag_check_is_command_local() {
    // `--actor` is documented, but only under `import`; `share` advertising it
    // is still undocumented for `share`.
    let page = "## `quipu share`\n\n`--output`\n\n## `qp import`\n\n`--actor`\n";
    let help = "    qp share --output <d> [--actor <id>]\n    qp import <d> [--actor <id>]\n";
    let (checked, missing) = undocumented_sharing_flags(help, page, &["share", "import"]);
    assert_eq!(checked, 3);
    assert_eq!(missing, vec!["share: --actor".to_string()]);
}

#[test]
fn the_sharing_reference_page_matches_the_help_text_flags() {
    let main_rs = read("src/main.rs");
    let help = print_usage_body(&main_rs);
    let page = read("docs/book/src/reference/cli-sharing.md");

    // For each sharing verb, every long flag `--help` advertises must appear on
    // the page, in that command's own section when it has one. The reverse is
    // not asserted: a page may explain a flag that `--help` compresses away,
    // and prose is allowed to be richer than usage.
    let (checked, missing) = undocumented_sharing_flags(&help, &page, SHARING_VERBS);

    assert!(
        checked >= 40,
        "only {checked} advertised sharing flags were compared — the usage \
         extraction is broken, not the CLI"
    );
    assert!(
        missing.is_empty(),
        "flags advertised by `--help` but absent from the sharing reference page: {missing:?}"
    );
}

// ── The catalogue against the reference pages ──────────────────────────────

const CLI_PAGE: &str = "docs/book/src/reference/cli.md";
const SHARING_PAGE: &str = "docs/book/src/reference/cli-sharing.md";

/// Verbs that are another name for a documented verb.
const ALIASES: &[(&str, &str)] = &[("load", "knot"), ("query", "read")];

/// Verbs whose options are left to the generated command index. Their section
/// must link to it.
const OPTIONS_IN_INDEX: &[&str] = &["mini", "pilot"];

/// Whether `text` holds `word` with no letter, digit or dash on either side.
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '-';
    text.match_indices(word).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(part)
            && !text[i + word.len()..].chars().next().is_some_and(part)
    })
}

/// The row of the "described on other pages" table that names `verb`, with the
/// text of every page the row links to.
fn table_scope(cli: &str, verb: &str) -> Option<String> {
    let cell = format!("`{verb}`");
    let row = cli.lines().find(|line| {
        line.starts_with("| `") && line.split('|').nth(1).is_some_and(|c| c.contains(&cell))
    })?;
    let mut scope = row.to_string();
    for link in row.split("](").skip(1) {
        let target = link.split([')', '#']).next().unwrap_or("");
        if !target.is_empty() {
            scope.push_str(&read(&format!("docs/book/src/reference/{target}")));
        }
    }
    Some(scope)
}

/// Catalogue commands and options that a reader of the two pages cannot find.
///
/// The scope is everything written about the top-level verb. An option that two
/// subcommands share counts as described once one of them names it.
fn undocumented_commands(cli: &str, sharing: &str) -> Vec<String> {
    let mut missing = Vec::new();
    for spec in catalogue::SPECS {
        let typed = spec.path.split(' ').next().unwrap();
        let verb = ALIASES
            .iter()
            .find(|(alias, _)| *alias == typed)
            .map_or(typed, |(_, verb)| *verb);
        let names = BTreeSet::from([typed, verb]);
        let sections: String = [cli, sharing]
            .iter()
            .flat_map(|page| names.iter().map(move |name| command_sections(page, name)))
            .flatten()
            .collect();
        let scope = if sections.is_empty() {
            table_scope(cli, verb)
        } else {
            Some(sections)
        };
        let Some(scope) = scope else {
            missing.push(spec.path.to_string());
            continue;
        };
        for word in spec.path.split(' ') {
            if !has_word(&scope, word) {
                missing.push(format!("{}: {word}", spec.path));
            }
        }
        if OPTIONS_IN_INDEX.contains(&verb) {
            if !scope.contains("cli-commands.md") {
                missing.push(format!("{verb}: link to the command index"));
            }
            continue;
        }
        for name in spec.values.split(' ').chain(spec.switches.split(' ')) {
            let flag = format!("--{name}");
            if !name.is_empty() && !has_word(&scope, &flag) {
                missing.push(format!("{}: {flag}", spec.path));
            }
        }
    }
    missing
}

#[test]
fn every_catalogue_command_and_option_is_on_the_reference_pages() {
    assert!(catalogue::SPECS.len() > 200, "the catalogue is incomplete");
    let missing = undocumented_commands(&read(CLI_PAGE), &read(SHARING_PAGE));
    assert!(
        missing.is_empty(),
        "commands or options in src/cli_input/catalogue.rs that {CLI_PAGE} and \
         {SHARING_PAGE} do not describe: {missing:#?}"
    );
}

#[test]
fn removing_one_name_from_a_reference_page_is_reported() {
    let (cli, sharing) = (read(CLI_PAGE), read(SHARING_PAGE));
    // (text to remove, what the check must then report)
    for (text, report) in [
        ("| `explain` |", "explain"),
        ("`--depth <N>`", "explain: --depth"),
        ("`--chunk <N>`", "ingest: --chunk"),
        ("`--entailment <regime>`", "query: --entailment"),
    ] {
        assert!(cli.contains(text), "{CLI_PAGE} no longer contains {text}");
        let missing = undocumented_commands(&cli.replace(text, ""), &sharing);
        assert!(missing.iter().any(|m| m == report), "{text}: {missing:?}");
    }
}

// ── Citation rot ───────────────────────────────────────────────────────────
//
// The sharing docs cite proof as (`path`, `symbol`) pairs rather than line
// numbers, so they survive code moving around. They do NOT survive a RENAME,
// and that is not hypothetical: `aegis-iv3df7.5` renamed
// `share_import::verify_request` to `verify_share` within hours of the chapter
// publishing, leaving a public page citing a symbol that no longer existed.
// The claim stayed true and its proof pointer died — which is exactly how a
// page that nobody edits becomes false.
//
// These tests read the PAGES, so they cannot drift from what the pages
// actually claim.

/// Pages whose citations must resolve.
const CITING_PAGES: &[&str] = &[
    "docs/book/src/sharing/index.md",
    "docs/book/src/reference/cli-sharing.md",
];

/// Every `` `src/...` `` path mentioned in a page, and every `` `symbol` ``
/// that immediately follows it in the same parenthesised citation.
fn citations(page: &str) -> Vec<(String, Option<String>)> {
    let mut found = Vec::new();
    for (index, _) in page.match_indices("`src/") {
        let rest = &page[index + 1..];
        let Some(end) = rest.find('`') else { continue };
        let path = rest[..end].to_string();
        // A citation of the form (`path`, `symbol`) — take the symbol when the
        // very next backticked token follows a comma before the paren closes.
        let after = &rest[end + 1..];
        // A symbol, not another path: `(`a.rs`: `x`, `y`.)` and prose that
        // simply mentions two files in a row must not pair file-with-file.
        let symbol = after
            .strip_prefix(", `")
            .and_then(|tail| tail.find('`').map(|e| tail[..e].to_string()))
            .filter(|candidate| !candidate.contains('/'));
        found.push((path, symbol));
    }
    found
}

#[test]
fn every_cited_source_path_exists() {
    for page in CITING_PAGES {
        let text = read(page);
        let cited = citations(&text);
        assert!(
            !cited.is_empty(),
            "{page} cites no source files — the extractor is broken, not the page"
        );
        for (path, _) in cited {
            // A page may cite a module directory (`src/provider/`) as well as a
            // file; both are real proof pointers.
            let target = repo_root().join(&path);
            assert!(
                target.is_file() || target.is_dir(),
                "{page} cites `{path}`, which does not exist"
            );
        }
    }
}

#[test]
fn every_cited_symbol_still_resolves() {
    let mut broken: Vec<String> = Vec::new();
    for page in CITING_PAGES {
        let text = read(page);
        for (path, symbol) in citations(&text) {
            let Some(symbol) = symbol else { continue };
            let Ok(source) = std::fs::read_to_string(repo_root().join(&path)) else {
                continue; // the path test above owns this failure
            };
            if !source.contains(&symbol) {
                broken.push(format!("{page}: `{path}` no longer contains `{symbol}`"));
            }
        }
    }
    broken.sort();
    assert!(
        broken.is_empty(),
        "documentation cites symbols that have been renamed or removed. The claim may \
         still be true, but its proof is dead — fix the citation or the code: {broken:#?}"
    );
}

#[test]
fn documentation_extraction_accepts_both_command_names() {
    assert_eq!(
        documented_verbs("quipu share FILE\nqp import FILE\nqp --help"),
        BTreeSet::from([
            "share".to_string(),
            "import".to_string(),
            "--help".to_string()
        ])
    );
}
