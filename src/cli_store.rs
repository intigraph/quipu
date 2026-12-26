//! Explicit local disk-store ownership operations; never invoked on ordinary open.
pub fn run(args: &[String], destination: &str) {
    if args.get(2).map(String::as_str) == Some("init") {
        let space = crate::cli::flag_value(args, "--space");
        let home = crate::cli::flag_value(args, "--home");
        let result = (|| -> quipu::Result<quipu::Store> {
            if space.is_some() && home.is_some() {
                return Err(quipu::Error::Store("choose --space or --home".into()));
            }
            let space = match (space, home) {
                (Some(value), _) => value
                    .parse::<i64>()
                    .map_err(|_| quipu::Error::Store("invalid term space".into()))?,
                (_, Some(home)) => {
                    // A typo must not create a new allocation domain.
                    if !std::path::Path::new(home).is_file() {
                        return Err(quipu::Error::Store("home store does not exist".into()));
                    }
                    quipu::Store::open(home)?.allocate_term_space(destination)?
                }
                _ => 0,
            };
            quipu::Store::create_in_space(destination, space)
        })();
        match result {
            Ok(store) => println!(
                "{}",
                serde_json::json!({"space":store.local_term_space().unwrap(), "store_id":store.store_id().unwrap()})
            ),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.get(2).map(String::as_str) == Some("status") {
        match quipu::Store::open_read_only(destination).and_then(|s| s.ownership_state()) {
            Ok(state) => println!("{}", serde_json::json!({"ownership":state})),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let result = match args.get(2).map(String::as_str) {
        Some("adopt") => quipu::Store::adopt(destination),
        Some("restore") => {
            restore(args, destination);
            return;
        }
        _ => unreachable!("syntax admission validates store operation"),
    };
    match result {
        Ok(epoch) => println!("{}", serde_json::json!({"log_epoch":epoch, "owned":true})),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

/// A restore never retires its source, so the receipt always says that the
/// placement is not exclusive and names the shared lineage.
fn restore(args: &[String], destination: &str) {
    let mut words = args.iter().skip(3);
    let source = loop {
        let word = words.next().expect("syntax admission requires a source");
        if word == "--db" {
            words.next();
        } else if !word.starts_with("--") {
            break word;
        }
    };
    let independent = args.iter().any(|arg| arg == "--independent-recovery");
    let in_place = args
        .windows(2)
        .any(|pair| pair[0] != "--db" && pair[1] == "--in-place");
    let destination = if in_place {
        source.as_str()
    } else {
        destination
    };
    let restored = if in_place {
        if !independent || args.iter().any(|arg| arg == "--db") {
            eprintln!("--in-place requires --independent-recovery and refuses --db");
            std::process::exit(1);
        }
        eprintln!(
            "warning: the snapshot file itself becomes the store. The archive will be the only untouched copy."
        );
        #[cfg(target_os = "linux")]
        {
            quipu::Store::restore_independent_in_place(source)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(quipu::Error::Store(
                "--in-place requires Linux file leases".into(),
            ))
        }
    } else if independent {
        quipu::Store::restore_independent(source, destination)
    } else {
        quipu::Store::restore(source, destination)
    };
    match restored.and_then(|epoch| {
        let id = quipu::Store::open_read_only(destination)?.store_id()?;
        Ok((epoch, id))
    }) {
        Ok((epoch, id)) => {
            eprintln!(
                "warning: this restore is not exclusive. The source, or any other copy of store \
                 {id}, can still write under the same store_id"
            );
            println!(
                "{}",
                serde_json::json!({
                    "log_epoch":epoch, "owned":true, "exclusive":false, "store_id":id
                })
            );
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
