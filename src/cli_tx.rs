//! Strict parsing of a CLI transaction-number flag.
//!
//! A transaction number is a plain non-negative decimal that fits in `i64`.
//! Anything else (signed, empty, non-digit, overflowing or missing) is a usage
//! error: the caller asked for a specific snapshot, so silently dropping the
//! value would answer a different question than the one asked.

/// Parse one transaction number, explaining why a value is not one.
pub fn parse_tx(value: &str) -> Result<i64, String> {
    if value.is_empty() {
        return Err("is empty".to_string());
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("is not a plain non-negative decimal".to_string());
    }
    value
        .parse::<i64>()
        .map_err(|_| format!("exceeds the largest transaction number {}", i64::MAX))
}

/// Read `flag` from `args` as a transaction number, if present.
///
/// `Ok(None)` when the flag is absent. A flag with no following value, or a
/// value [`parse_tx`] rejects, is an error naming the flag and the value.
pub fn tx_option(args: &[String], flag: &str) -> Result<Option<i64>, String> {
    let Some(pos) = args.iter().position(|a| a == flag) else {
        return Ok(None);
    };
    let Some(value) = args.get(pos + 1) else {
        return Err(format!("{flag} requires a transaction number"));
    };
    parse_tx(value)
        .map(Some)
        .map_err(|why| format!("{flag} must be a transaction number; {value:?} {why}"))
}

/// [`tx_option`], exiting with status 2 (usage error) and nothing on stdout
/// when the value is malformed. Call it before opening the store.
pub fn tx_option_or_exit(args: &[String], flag: &str) -> Option<i64> {
    tx_option(args, flag).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(2);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_string()).collect()
    }

    #[test]
    fn accepts_plain_decimals() {
        assert_eq!(parse_tx("0"), Ok(0));
        assert_eq!(parse_tx("42"), Ok(42));
        assert_eq!(parse_tx(&i64::MAX.to_string()), Ok(i64::MAX));
    }

    #[test]
    fn rejects_everything_else() {
        for bad in [
            "",
            "abc",
            "-1",
            "+1",
            " 1",
            "1.0",
            "0x1",
            "9223372036854775808",
        ] {
            assert!(parse_tx(bad).is_err(), "{bad:?} accepted");
        }
    }

    #[test]
    fn option_is_absent_present_or_an_error_naming_the_value() {
        assert_eq!(tx_option(&args(&["unravel"]), "--tx"), Ok(None));
        assert_eq!(
            tx_option(&args(&["unravel", "--tx", "7"]), "--tx"),
            Ok(Some(7))
        );
        let junk = tx_option(&args(&["unravel", "--tx", "abc"]), "--tx").unwrap_err();
        assert!(junk.contains("--tx") && junk.contains("\"abc\""), "{junk}");
        let missing = tx_option(&args(&["unravel", "--tx"]), "--tx").unwrap_err();
        assert!(missing.contains("requires"), "{missing}");
    }
}
