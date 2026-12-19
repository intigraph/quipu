//! Book pages whose `quipu` examples must pass the real argument admission.
//!
//! A reader copies these lines verbatim, so a flag the CLI refuses (`share
//! --out`, `shapes load --name`) is a broken example even when the prose is
//! right. Each example is run through `check`, the same syntax gate the binary
//! applies before it opens a store.

use super::{Action, check};

const PAGES: &[&str] = &[
    "docs/book/src/sharing/index.md",
    "docs/book/src/concepts/shacl-validation.md",
    "docs/book/src/recipes/knowledge-ingestion.md",
];

/// Splits one shell line into words: quotes group, `[`/`]` synopsis brackets
/// are dropped so optional parts are checked too, and a `#` comment, `<<`
/// heredoc or pipe ends the command.
fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => (quote, started) = (Some(c), true),
            (None, '[' | ']') => {}
            (None, '#' | '|') if !started => break,
            (None, '<') if !started && chars.peek() == Some(&'<') => break,
            (None, c) if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut word));
                }
                started = false;
            }
            (None, c) => (started, _) = (true, word.push(c)),
        }
    }
    if started {
        out.push(word);
    }
    out
}

/// Every `quipu ...` command inside a fenced code block, with `\`
/// continuations joined.
fn examples(page: &str) -> Vec<String> {
    let (mut found, mut fenced, mut pending) = (Vec::new(), false, None::<String>);
    for raw in page.lines() {
        let line = raw.trim();
        if line.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced {
            continue;
        }
        let line = line.strip_prefix("$ ").unwrap_or(line);
        let current = match pending.take() {
            Some(mut head) => {
                head.push(' ');
                head.push_str(line);
                head
            }
            None if line.starts_with("quipu ") => line.to_string(),
            None => continue,
        };
        match current.strip_suffix('\\') {
            Some(head) => pending = Some(head.to_string()),
            None => found.push(current),
        }
    }
    found
}

#[test]
fn shell_words_follow_quotes_comments_and_heredocs() {
    assert_eq!(
        words("quipu pack <f> [--into <g>]   # note"),
        ["quipu", "pack", "<f>", "--into", "<g>"]
    );
    assert_eq!(
        words("quipu query 'SELECT # x' --db a.db <<'EOF'"),
        ["quipu", "query", "SELECT # x", "--db", "a.db"]
    );
}

#[test]
fn refused_spellings_are_refused() {
    for line in [
        "quipu share --out child --since <parent-share>",
        "quipu shapes load --name homelab --file h.ttl --db h.db",
    ] {
        assert!(check(&words(line)).is_err(), "admitted: {line}");
    }
}

#[test]
fn book_examples_pass_argument_admission() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut refused = Vec::new();
    let mut seen = 0;
    for page in PAGES {
        let text = std::fs::read_to_string(root.join(page)).expect("book page");
        for example in examples(&text) {
            seen += 1;
            match check(&words(&example)) {
                Ok(Action::Run) => {}
                Ok(Action::Help(_)) => refused.push(format!("{page}: {example} => help")),
                Err(error) => refused.push(format!("{page}: {example} => {error}")),
            }
        }
    }
    assert!(seen > 20, "example extraction found only {seen} commands");
    assert!(
        refused.is_empty(),
        "refused examples:\n{}",
        refused.join("\n")
    );
}
