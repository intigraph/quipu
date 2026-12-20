//! Admit direct `quipu` commands in book shell fences without executing them.
//! This is a small subset of shell syntax. Variables and synopsis placeholders
//! stand for one argument. Inline prose, other executables (including
//! quipu-server), commands after pipes, and shell expansion are out of scope.
//! The gardener's final <(quipu ...) is checked separately as a nested command.

use super::{Action, check};
use std::path::Path;

#[derive(Debug)]
struct Example {
    line: usize,
    args: Vec<String>,
}

/// None means another physical line is needed to finish a quoted argument
/// or backslash continuation. Ignore shell comments and downstream pipes.
fn words(line: &str) -> Option<Vec<String>> {
    let (mut out, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None | Some('"'), '\\') => {
                let next = chars.next()?;
                if next != '\n' {
                    word.push(next);
                    started = true;
                }
            }
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => (quote, started) = (Some(c), true),
            (None, '[' | ']') => {} // optional synopsis arguments
            (None, '#') if !started => break,
            (None, '|') if !started => break,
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
    quote.is_none().then_some(out)
}

fn examples(page: &str) -> Vec<Example> {
    let mut found = Vec::new();
    let mut lines = page.lines().enumerate();
    while let Some((_, raw)) = lines.next() {
        let raw = raw.trim();
        let marker = &raw[..raw.len() - raw.trim_start_matches(['`', '~']).len()];
        if marker.len() < 3 {
            continue;
        }
        let shell = matches!(
            raw[marker.len()..].trim(),
            "" | "bash" | "sh" | "shell" | "console"
        );
        let mut block = lines.by_ref().take_while(|(_, s)| s.trim() != marker);
        while let Some((index, raw)) = block.next() {
            if !shell {
                continue;
            }
            let line = index + 1;
            let raw = raw.trim_start();
            let raw = raw.strip_prefix("$ ").unwrap_or(raw);
            let direct = raw == "quipu" || raw.starts_with("quipu ");
            if !direct && !raw.contains("<<") {
                continue;
            }
            let mut command = raw.to_owned();
            let mut args = loop {
                if let Some(args) = words(&command) {
                    break args;
                }
                let (_, more) = block
                    .next()
                    .unwrap_or_else(|| panic!("unfinished command at line {line}"));
                command.push('\n');
                command.push_str(more);
            };
            // Skip heredoc data even when the producer is e.g. cat.
            if let Some(i) = args.iter().position(|a| a.starts_with("<<")) {
                let mut end = args.remove(i).split_off(2);
                if end.is_empty() {
                    end = args.remove(i);
                }
                assert!(
                    block.any(|(_, s)| s.trim() == end),
                    "unterminated heredoc at line {line}"
                );
            }
            if !direct {
                continue;
            }
            if let Some(i) = args.iter().position(|a| a == ">") {
                args.drain(i..=i + 1);
            }
            if let Some(i) = args.iter().position(|a| a == "<(quipu") {
                let mut inner = args.split_off(i);
                inner[0] = "quipu".into();
                assert_eq!(inner.last_mut().unwrap().pop(), Some(')'));
                found.push(Example { line, args: inner });
                args.push("input-file".into());
            }
            found.push(Example { line, args });
        }
    }
    found
}

fn admit(example: &Example, page: &str) -> Result<(), String> {
    let args = &example.args;
    match check(args) {
        Ok(Action::Run) => {}
        Ok(Action::Help(_)) => return Err("unexpected help".into()),
        // Reduced builds still check pilot options and reject extra operands
        // before the feature gate. Accept only that exact refusal for a leaf.
        Err(error) => {
            let feature = super::catalogue::PILOT_FEATURE;
            if !super::built(feature)
                && args.get(1).is_some_and(|a| a == "pilot")
                && args.get(2).is_some_and(|verb| {
                    error
                        == format!(
                            "pilot {verb} requires a Unix build with the {feature} cargo feature"
                        )
                })
            {
                return Ok(());
            }
            return Err(error);
        }
    }
    match args[1].as_str() {
        "knot" if args.get(2).is_some_and(|a| a == "-") => {
            return Err("knot reads a file path, '-' is not stdin".into());
        }
        "reason"
            if args.iter().any(|a| a == "--reactive")
                && !page
                    .lines()
                    .skip(example.line)
                    .take(12)
                    .any(|s| s.contains("process")) =>
        {
            return Err("--reactive must be explained as process-local".into());
        }
        _ => {}
    }
    Ok(())
}

#[test]
fn shell_words_follow_quotes_comments_and_heredocs() {
    let page = r#"quipu outside
```rust
quipu ignored
```
    ```bash
    $ quipu pack <f> [--into <g>]   # note
cat > data <<'END'
quipu ignored
END
quipu query 'SELECT # x
WHERE { ?s ?p ?o }' \
  --db "a db" <<EOF
quipu ignored
EOF
quipu export --db a.db > data.nt
```"#;
    let found = examples(page);
    assert_eq!(found.len(), 3);
    assert_eq!(found[0].args, ["quipu", "pack", "<f>", "--into", "<g>"]);
    assert_eq!(found[1].line, 10);
    assert_eq!(
        found[1].args,
        [
            "quipu",
            "query",
            "SELECT # x\nWHERE { ?s ?p ?o }",
            "--db",
            "a db"
        ]
    );
    assert_eq!(found[2].args, ["quipu", "export", "--db", "a.db"]);
}

#[test]
fn refused_spellings_are_refused() {
    for command in [
        "quipu share --out child --since <parent-share>",
        "quipu shapes load --name homelab --file h.ttl --db h.db",
        "quipu shapes remove --name old-shapes",
        "quipu read 'SELECT *\nWHERE { ?s ?p ?o }' --refused-book-option",
        "quipu pilot set-status --refused-book-option",
        "quipu knot -",
        "quipu reason --rules rules.ttl --reactive",
    ] {
        let page = format!("```sh\n{command}\n```");
        let found = examples(&page);
        assert_eq!(found.len(), 1);
        assert!(admit(&found[0], &page).is_err(), "admitted: {command}");
    }
}

#[test]
fn book_examples_pass_argument_admission() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/book/src");
    let mut refused = Vec::new();
    for (section, minimum) in [
        ("sharing/index.md", 17),
        ("concepts/shacl-validation.md", 6),
        ("tutorials", 34),
        ("recipes", 36),
    ] {
        let path = root.join(section);
        let pages = if path.is_dir() {
            std::fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "md"))
                .collect()
        } else {
            vec![path]
        };
        let mut seen = 0;
        for path in pages {
            let page = std::fs::read_to_string(&path).expect("book page");
            for example in examples(&page) {
                seen += 1;
                if let Err(error) = admit(&example, &page) {
                    refused.push(format!(
                        "{}:{}: {:?} => {error}",
                        path.display(),
                        example.line,
                        example.args
                    ));
                }
            }
        }
        assert!(seen >= minimum, "{section}: extracted only {seen} commands");
    }
    assert!(
        refused.is_empty(),
        "refused examples:\n{}",
        refused.join("\n")
    );
}
