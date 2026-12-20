//! Spargebra 0.4.6 accepts only one run of dots in `PN_LOCAL`. Spell subsequent
//! interior dots as `PN_LOCAL_ESC` (`\.`), which expands to the same IRI. This
//! must happen before parsing because VALUES can silently parse a suffix
//! like .2 as a separate decimal.

use super::{iri_end, is_local, skip_string};
use std::borrow::Cow;

pub(super) fn normalize(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut output = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    i += 1;
                }
            }
            q @ (b'\'' | b'"') => i = skip_string(bytes, i, q),
            b'<' => i = iri_end(bytes, i).map_or(i + 1, |end| end + 1),
            b':' => {
                // Blank node labels have their own grammar without escapes.
                let blank = i > 0 && bytes[i - 1] == b'_' && (i == 1 || !is_local(bytes[i - 2]));
                i += 1;
                let start = i;
                let mut seen_dot = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 2, // Includes escaped # and quotes.
                        b'.' => {
                            let run = i;
                            while bytes.get(i) == Some(&b'.') {
                                i += 1;
                            }
                            if run == start
                                || !bytes.get(i).is_some_and(|&c| is_local(c) || c == b'\\')
                            {
                                break; // A statement terminator stays outside the name.
                            }
                            if seen_dot && !blank {
                                output.push_str(&text[copied..run]);
                                for _ in run..i {
                                    output.push_str("\\.");
                                }
                                copied = i;
                            }
                            seen_dot = true;
                        }
                        c if is_local(c) => i += 1,
                        _ => break,
                    }
                }
            }
            _ => i += 1,
        }
    }
    if copied == 0 {
        Cow::Borrowed(text)
    } else {
        output.push_str(&text[copied..]);
        Cow::Owned(output)
    }
}
