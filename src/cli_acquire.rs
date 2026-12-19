//! `quipu acquire scope` — bounded physical scope of a direct-main acquisition
//! (aegis-ehf G1). The contract lives on `acquisition::scope`; this is argument
//! plumbing. The store is opened read-only, with no migration.

const USAGE: &str = "usage: quipu acquire scope --source-store-id <id> --graph <iri> \
     [--graph <iri>]... [--tx <n>] --max-vm-steps <n> --deadline-ms <n> [--db <path>]";

/// The value of a singleton option, refusing ambiguity before the store opens.
///
/// Only the first occurrence used to be read, so `--tx 1 --tx abc` ran at tx 1
/// and never looked at `abc`. A repeated singleton, or one with no value, now
/// exits 2 naming what was given, the same refusal as sibling verbs'
/// "given twice". `--graph` is repeatable and is not read through here.
fn single<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let positions: Vec<usize> = (0..args.len()).filter(|&i| args[i] == flag).collect();
    let values: Vec<&str> = positions
        .iter()
        .filter_map(|&i| args.get(i + 1).map(String::as_str))
        .collect();
    if values.len() < positions.len() {
        eprintln!("{flag} requires a value\n{USAGE}");
        std::process::exit(2);
    }
    match values.as_slice() {
        [] => None,
        [value] => Some(value),
        many => {
            eprintln!("{flag} given more than once ({many:?}); pass it once\n{USAGE}");
            std::process::exit(2);
        }
    }
}

fn number(args: &[String], flag: &str) -> Option<u64> {
    single(args, flag).map(|s| {
        s.parse::<u64>().unwrap_or_else(|_| {
            eprintln!("{flag} must be a non-negative integer, got {s:?}");
            std::process::exit(1);
        })
    })
}

fn required(args: &[String], flag: &str) -> u64 {
    number(args, flag).unwrap_or_else(|| {
        eprintln!("{flag} is required: the run's budget is explicit\n{USAGE}");
        std::process::exit(1);
    })
}

/// `quipu acquire scope ...`: prints one measurement as JSON, or exits 1.
pub fn cmd_acquire(args: &[String], db_path: &str) {
    if args.get(2).map(String::as_str) != Some("scope") {
        eprintln!("{USAGE}");
        std::process::exit(1);
    }
    // Every singleton is checked for repeats before any value is parsed, so the
    // refusal does not depend on which occurrence is malformed or in what order.
    for flag in [
        "--source-store-id",
        "--tx",
        "--max-vm-steps",
        "--deadline-ms",
    ] {
        single(args, flag);
    }
    let Some(source_store_id) = single(args, "--source-store-id") else {
        eprintln!("--source-store-id is required\n{USAGE}");
        std::process::exit(1);
    };
    let mut graphs = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--graph"
            && let Some(iri) = it.next()
        {
            graphs.push(iri.clone());
        }
    }
    let tx = number(args, "--tx").map(|tx| {
        i64::try_from(tx).unwrap_or_else(|_| {
            eprintln!("--tx is out of range");
            std::process::exit(1);
        })
    });
    let request = quipu::acquisition::scope::Request {
        source_store_id: source_store_id.to_string(),
        graphs,
        tx,
        max_vm_steps: required(args, "--max-vm-steps"),
        deadline_ms: required(args, "--deadline-ms"),
    };
    let store = quipu::Store::open_read_only(db_path).unwrap_or_else(|e| {
        eprintln!("error opening store read-only: {e}");
        std::process::exit(1);
    });
    match quipu::acquisition::scope::measure(&store, &request) {
        Ok(measurement) => println!(
            "{}",
            serde_json::to_string_pretty(&measurement).expect("measurement serializes")
        ),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
