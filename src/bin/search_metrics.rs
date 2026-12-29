//! Export a private counters-only snapshot without opening the graph.
#[cfg(unix)]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let directory = args.next();
    let age = args.next().and_then(|arg| arg.to_str()?.parse().ok());
    match (directory, age, args.next()) {
        (Some(dir), Some(max_age), None) => print!(
            "{}",
            quipu::search_outcome::local_search_metrics(std::path::Path::new(&dir), max_age)
        ),
        _ => {
            eprintln!(
                "Usage: quipu-search-metrics <absolute-directory> <positive-max-age-seconds>"
            );
            std::process::exit(2);
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("Search counter export requires Unix");
    std::process::exit(2);
}
