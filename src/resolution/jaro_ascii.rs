//! Greedy Jaro matching for short ASCII labels using occurrence bitmaps.
//!
//! The first available matching position in each window is the same position
//! the character loop chooses. Scores retain strsim's integer rounding and
//! floating-point operation order. Longer and Unicode labels use that loop.

// For labels of at most 64 bytes the Jaro radius is at most 31.
// Each row gives the inclusive matching windows, clipped at bits 0 and 63.
// Positions beyond the actual name length are always zero in the bitmap.
static WINDOWS: [[u64; 64]; 32] = {
    let mut masks = [[0; 64]; 32];
    let mut radius = 0;
    while radius < 32 {
        let mut i = 0usize;
        while i < 64 {
            masks[radius][i] = (u64::MAX << i.saturating_sub(radius))
                & (u64::MAX >> (63 - i).saturating_sub(radius));
            i += 1;
        }
        radius += 1;
    }
    masks
};

pub(super) fn positions(name: &str) -> Option<[u64; 128]> {
    if name.is_empty() || name.len() > 64 || !name.is_ascii() {
        return None;
    }
    let mut bits = [0; 128];
    for (i, c) in name.bytes().enumerate() {
        bits[usize::from(c)] |= 1u64 << i;
    }
    Some(bits)
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn score(a: &[char], b: &[u8], positions: &[u64; 128]) -> f64 {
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
    let windows = &WINDOWS[(a.len().max(b.len()) / 2).saturating_sub(1)];
    let mut a_flags = prefix_flags;
    let mut b_flags = prefix_flags;
    // For each character, greedy matching pairs the earliest compatible
    // occurrences in the two sorted position lists. Either side can drive
    // that walk: a position too early for its peer can never match a later
    // peer. Walk the label so every comparison reuses the name's bitmap.
    for (i, &c) in b.iter().enumerate().skip(prefix) {
        let available = positions[usize::from(c)] & !a_flags & windows[i];
        b_flags |= u64::from(available != 0) << i;
        // Isolate the lowest available bit (zero when there is no match).
        a_flags |= available.isolate_lowest_one();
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
