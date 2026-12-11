//! Greedy Jaro matching for short ASCII labels using occurrence bitmaps.
//!
//! The first available matching position in each window is the same position
//! the character loop chooses. Scores retain strsim's integer rounding and
//! floating-point operation order. Longer and Unicode labels use that loop.

#[allow(clippy::cast_precision_loss)]
pub(super) fn score(a: &[char], b: &[u8]) -> f64 {
    // Greedy matching must pair every identical leading character with its
    // own position: all earlier positions have already been consumed. Keep
    // those matches without building or walking their occurrence bitmaps.
    let prefix = a
        .iter()
        .zip(b)
        .take_while(|(x, y)| **x == char::from(**y))
        .count();
    let below = |n| if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
    let prefix_flags = below(prefix);
    let mut positions = [0u64; 128];
    for (j, &byte) in b.iter().enumerate().skip(prefix) {
        positions[usize::from(byte)] |= 1u64 << j;
    }
    let window = (a.len().max(b.len()) / 2).saturating_sub(1);
    let mut a_flags = prefix_flags;
    let mut b_flags = prefix_flags;
    for (i, &c) in a.iter().enumerate().skip(prefix) {
        let lower = i.saturating_sub(window);
        let upper = b.len().min(i + window + 1);
        let available = positions[c as usize] & !b_flags & below(upper) & !below(lower);
        if available != 0 {
            a_flags |= 1u64 << i;
            b_flags |= 1u64 << available.trailing_zeros();
        }
    }
    let matches = a_flags.count_ones() as usize;
    if matches == 0 {
        return 0.0;
    }
    let mut left = a_flags & !prefix_flags;
    let mut right = b_flags & !prefix_flags;
    let mut transpositions = 0usize;
    while left != 0 {
        let i = left.trailing_zeros() as usize;
        let j = right.trailing_zeros() as usize;
        transpositions += usize::from(a[i] != char::from(b[j]));
        left &= left - 1;
        right &= right - 1;
    }
    transpositions /= 2;
    let sim = ((matches as f64 / a.len() as f64)
        + (matches as f64 / b.len() as f64)
        + ((matches - transpositions) as f64 / matches as f64))
        / 3.0;
    let prefix = prefix.min(4) as f64;
    if sim > 0.7 {
        sim + 0.1 * prefix * (1.0 - sim)
    } else {
        sim
    }
}
