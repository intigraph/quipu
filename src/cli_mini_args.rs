//! Strict, store-free parsing for the owner-bound mini adapter.
use std::collections::BTreeMap;

use super::Failure;

#[derive(Debug)]
pub(super) struct Args {
    pub verb: String,
    pub owner: String,
    pub name: String,
    pub file: String,
    pub values: BTreeMap<String, Vec<String>>,
}

pub(super) use super::json::component;

impl Args {
    pub fn parse(argv: &[String]) -> Result<Self, Failure> {
        let verb = argv.first().ok_or_else(Failure::argv)?.clone();
        let extra: &[&str] = match verb.as_str() {
            "register" | "materialize" => &[
                "--writable",
                "--reference",
                "--timestamp",
                "--base-row-budget",
            ],
            "status" => &[],
            "bind" | "promote" | "release" => &[],
            "refresh" => &["--timestamp"],
            "list" => &[],
            "recover" => &["--lease-seconds"],
            "hold" => &["--lease-token"],
            "plan" => &["--mode", "--timestamp"],
            "merge" => &["--mode", "--decisions", "--timestamp"],
            "receipt" => &["--merge-id", "--incoming", "--mode", "--decisions"],
            "retire" => &["--reason", "--timestamp"],
            _ => return Err(Failure::argv()),
        };
        let mut values: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for pair in argv[1..].chunks(2) {
            if pair.len() != 2
                || pair[1].starts_with("--")
                || pair[1].is_empty()
                || !["--owner", "--name", "--mini"].contains(&pair[0].as_str())
                    && !extra.contains(&pair[0].as_str())
            {
                return Err(Failure::argv());
            }
            let slot = values.entry(pair[0].clone()).or_default();
            if !slot.is_empty() && !["--writable", "--reference"].contains(&pair[0].as_str()) {
                return Err(Failure::argv());
            }
            slot.push(pair[1].clone());
        }
        let required = |key: &str| {
            values
                .get(key)
                .and_then(|v| v.first())
                .cloned()
                .ok_or_else(Failure::argv)
        };
        let owner = required("--owner")?;
        let name = if verb == "list" {
            if values.contains_key("--name") || values.contains_key("--mini") {
                return Err(Failure::argv());
            }
            "listing".into()
        } else {
            required("--name")?
        };
        let file = values
            .get("--mini")
            .map_or_else(|| format!("{name}.db"), |v| v[0].clone());
        if !component(&owner)
            || !component(&name)
            // Appending .db must not introduce native-forbidden consecutive dots.
            || name.ends_with('.')
            // The default adds a trusted suffix to an already validated name.
            // Only caller-supplied filenames have the 128-byte component limit.
            || values.get("--mini").is_some_and(|v| !component(&v[0]))
            || verb == "receipt" && values.contains_key("--mini")
        {
            return Err(Failure::argv());
        }
        if [
            "register",
            "materialize",
            "plan",
            "merge",
            "retire",
            "refresh",
        ]
        .contains(&verb.as_str())
        {
            let timestamp = required("--timestamp")?;
            if !valid_timestamp(&timestamp) {
                return Err(Failure::argv());
            }
        }
        if ["register", "materialize"].contains(&verb.as_str())
            && !values.contains_key("--writable")
        {
            return Err(Failure::argv());
        }
        if verb == "receipt"
            && (values.contains_key("--merge-id") == values.contains_key("--incoming")
                || values.contains_key("--merge-id")
                    && (values.contains_key("--mode") || values.contains_key("--decisions")))
        {
            return Err(Failure::argv());
        }
        if verb == "retire"
            && !["final-merge", "abandoned", "promoted"].contains(&required("--reason")?.as_str())
        {
            return Err(Failure::argv());
        }
        if values
            .get("--mode")
            .is_some_and(|v| !["atomic", "partial-entity", "partial-slot"].contains(&v[0].as_str()))
        {
            return Err(Failure::argv());
        }
        if values.get("--base-row-budget").is_some_and(|v| {
            !v[0].bytes().all(|b| b.is_ascii_digit()) || v[0].parse::<usize>().is_err()
        }) {
            return Err(Failure::argv());
        }
        if verb == "hold" && !values.contains_key("--lease-token") {
            return Err(Failure::argv());
        }
        if values.get("--lease-seconds").is_some_and(|v| {
            !v[0].bytes().all(|b| b.is_ascii_digit())
                || !v[0].parse::<u32>().is_ok_and(|n| (1..=3600).contains(&n))
        }) {
            return Err(Failure::argv());
        }
        Ok(Self {
            verb,
            owner,
            name,
            file,
            values,
        })
    }

    pub fn get(&self, flag: &str) -> Option<&str> {
        self.values.get(flag).map(|v| v[0].as_str())
    }
}

fn valid_timestamp(value: &str) -> bool {
    let Ok(pattern) =
        regex::Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$")
    else {
        return false;
    };
    pattern.is_match(value) && value.parse::<oxsdatatypes::DateTime>().is_ok()
}
