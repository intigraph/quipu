//! Store-free wire skeletons shared by supported and unavailable platforms.
use serde_json::{Value, json};

pub(super) fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && !value.contains("..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub(super) fn wants_help(argv: &[String]) -> bool {
    argv.iter()
        .enumerate()
        .any(|(i, a)| (i == 0 || i % 2 == 1) && matches!(a.as_str(), "-h" | "--help"))
}

pub(super) fn empty_descriptor() -> Value {
    json!({"schema":"quipu-mini-descriptor/v1", "outcome":"UNKNOWN",
        "fork_name":null,"owner":null,"home":null,"mini":null,"base":null,
        "writable":null,"references":null,"mini_head":null,"merged_head":null,
        "holds":null,"remainder":null,"merge_id":null,"receipt":null,"error":null})
}

pub(super) fn empty(argv: &[String]) -> Value {
    let name = |flag: &str| {
        argv.windows(2)
            .find(|p| p[0] == flag)
            .map(|p| p[1].as_str())
            .filter(|s| component(s))
    };
    if argv
        .first()
        .is_some_and(|v| ["register", "materialize"].contains(&v.as_str()))
    {
        let mut v = empty_descriptor();
        v["fork_name"] = json!(name("--name"));
        v["owner"] = json!(name("--owner"));
        return v;
    }
    json!({"schema":"quipu-mini-result/v1", "verb":argv.first().filter(|s|
        ["status","promote","plan","merge","receipt","retire","list","recover","hold","refresh"].contains(&s.as_str())),
        "outcome":"UNKNOWN", "fork_name":name("--name"), "owner":name("--owner"),
        "descriptor":null,"mini_head":null,"holds":null,"remainder":null,
        "merge_id":null,"receipt":null,"receipts":null,"plan":null,"retirement":null,
        "state":{"registry":"UNKNOWN","mini_fenced":null},"error":null})
}
