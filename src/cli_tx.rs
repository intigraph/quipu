//! Strict parsing of a CLI transaction-number flag.
//!
//! A transaction number is a plain non-negative decimal that fits in `i64`.
//! Anything else (signed, empty, non-digit, overflowing or missing) is a usage
//! error: the caller asked for a specific snapshot, so silently dropping the
//! value would answer a different question than the one asked.

#[derive(Debug, PartialEq)]
enum InvalidTx {
    Empty,
    NonDecimal,
    Overflow,
}

fn parse_tx(value: &str) -> Result<i64, InvalidTx> {
    if value.is_empty() {
        return Err(InvalidTx::Empty);
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(InvalidTx::NonDecimal);
    }
    value.parse().map_err(|_| InvalidTx::Overflow)
}

/// Keep the query usage diagnostic and unravel's more detailed value errors.
fn tx_option(args: &[String], query_usage: Option<&str>) -> Result<Option<i64>, String> {
    let Some(pos) = args.iter().position(|a| a == "--tx") else {
        return Ok(None);
    };
    let Some(value) = args.get(pos + 1) else {
        return Err("--tx requires a transaction number".to_string());
    };
    parse_tx(value).map(Some).map_err(|why| {
        if query_usage.is_some() {
            return match why {
                InvalidTx::Overflow => {
                    format!("--tx is out of range for a transaction number, got {value:?}")
                }
                _ => format!("--tx must be a non-negative transaction number, got {value:?}"),
            };
        }
        let detail = match why {
            InvalidTx::Empty => "is empty".to_string(),
            InvalidTx::NonDecimal => "is not a plain non-negative decimal".to_string(),
            InvalidTx::Overflow => format!("exceeds the largest transaction number {}", i64::MAX),
        };
        format!("--tx must be a transaction number; {value:?} {detail}")
    })
}

/// Validate before opening the store. Only read/query append a usage line.
pub fn tx_option_or_exit(args: &[String], query_usage: Option<&str>) -> Option<i64> {
    tx_option(args, query_usage).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        if let Some(usage) = query_usage {
            eprintln!("{usage}");
        }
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
        assert_eq!(tx_option(&args(&["unravel"]), None), Ok(None));
        assert_eq!(
            tx_option(&args(&["unravel", "--tx", "7"]), None),
            Ok(Some(7))
        );
        let junk = tx_option(&args(&["unravel", "--tx", "abc"]), None).unwrap_err();
        assert!(junk.contains("--tx") && junk.contains("\"abc\""), "{junk}");
        let missing = tx_option(&args(&["unravel", "--tx"]), None).unwrap_err();
        assert!(missing.contains("requires"), "{missing}");
    }
}
