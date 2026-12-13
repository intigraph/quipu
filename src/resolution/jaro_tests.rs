use super::{Matcher, ascii};
use crate::resolution::LabelProfile;
use proptest::prelude::*;

fn pair(a: &str, b: &str) {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let expected = strsim::jaro_winkler(&a, &b);
    let prefix = a
        .chars()
        .zip(b.chars())
        .take(4)
        .take_while(|(a, b)| a == b)
        .count();
    let upper = LabelProfile::of(&a).upper_bound_with_prefix(&LabelProfile::of(&b), prefix);
    assert!(
        upper >= expected,
        "prefix bound lost {a:?}/{b:?}: {upper}/{expected}"
    );
    let mut matcher = Matcher::new(&a);
    if a.is_ascii()
        && b.is_ascii()
        && !a.is_empty()
        && !b.is_empty()
        && a.len() <= 64
        && b.len() <= 64
    {
        assert_eq!(
            ascii::score(
                &a.chars().collect::<Vec<_>>(),
                b.as_bytes(),
                &ascii::positions(&a).unwrap()
            )
            .to_bits(),
            expected.to_bits(),
            "bitmap {a:?}/{b:?}"
        );
    }
    for threshold in [0.0, 0.7, 0.85, expected, 1.0] {
        let actual = matcher.score(&b, threshold);
        if expected >= threshold {
            assert!(
                actual.is_some(),
                "early exit lost {a:?}/{b:?} at {threshold}"
            );
        }
        if let Some(actual) = actual {
            assert_eq!(actual.to_bits(), expected.to_bits(), "{a:?}/{b:?}");
        }
    }
}

#[test]
fn exact_boundaries_unicode_transpositions_and_buffer_reuse() {
    for (a, b) in [
        ("", ""),
        ("", "x"),
        ("x", ""),
        ("a", "a"),
        ("abcd", "abdc"),             // Clears 0.85 without a shared trigram.
        ("aaaaaaaaaa", "aaaaaaabbb"), // Real score exactly 0.88.
        ("MARTHA", "MARHTA"),
        ("DIXON", "DICKSONX"),
        ("İstanbul ΩΣ", "i\u{307}stanbul ωσ"),
    ] {
        pair(a, b);
    }
    pair(&"a".repeat(300), &format!("{}b", "a".repeat(299)));
    pair(&"a".repeat(64), &"a".repeat(64));
    pair(&"a".repeat(64), &format!("{}b", "a".repeat(63)));
    pair(
        &format!("{}ab", "a".repeat(62)),
        &format!("{}ba", "a".repeat(62)),
    );
    for a in [1, 2, 31, 32, 63, 64, 65] {
        for b in [1, 2, 31, 32, 63, 64, 65] {
            pair(&"ab".repeat(a)[..a], &"ba".repeat(b)[..b]);
        }
    }
    let mut matcher = Matcher::new("abcd");
    for b in ["abdc", "", "zzzzzzzzzzzz", "abcd", "a", "abdc"] {
        assert_eq!(
            matcher.score(b, 0.0).unwrap().to_bits(),
            strsim::jaro_winkler("abcd", b).to_bits()
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]
    #[test]
    fn retained_scores_and_prefix_bounds_match_strsim(
        a in "[a-zA-Z0-9À-ÿΩΣ _/-]{0,80}",
        b in "[a-zA-Z0-9À-ÿΩΣ _/-]{0,80}",
    ) { pair(&a, &b); }

    #[test]
    fn ascii_bitmap_matches_strsim(
        a in "[a-zA-Z0-9 _/.-]{1,64}",
        b in "[a-zA-Z0-9 _/.-]{1,64}",
    ) { pair(&a, &b); }

    #[test]
    fn shared_ascii_prefix_preserves_greedy_matching(
        prefix in "[a-z0-9./_-]{0,48}",
        a in "[a-z0-9./_-]{0,16}",
        b in "[a-z0-9./_-]{0,16}",
    ) { pair(&format!("{prefix}{a}"), &format!("{prefix}{b}")); }
}

#[test]
fn reused_name_matches_repeated_characters_at_every_window_radius() {
    for n in 1..=64 {
        let name = &"abacaba".repeat(10)[..n];
        let mut matcher = Matcher::new(name);
        for m in 1..=65 {
            let label = &"baabaca".repeat(10)[..m];
            assert_eq!(
                matcher.score(label, 0.0).unwrap().to_bits(),
                strsim::jaro_winkler(name, label).to_bits(),
                "lengths {n}, {m}"
            );
        }
    }
}
