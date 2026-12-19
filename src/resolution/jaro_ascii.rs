//! Greedy Jaro matching for short ASCII labels using occurrence bitmaps.
//!
//! The first available matching position in each window is the same position
//! the character loop chooses. Scores retain strsim's integer rounding and
//! floating-point operation order. Longer and Unicode labels use that loop.

/// One incoming name is compared with every label. Keep its occurrences
/// across comparisons.
pub(super) struct Pattern {
    positions: [u64; 128],
}

// For each possible radius and label position, the bits in range of
// that position. Occurrence masks already exclude bits beyond the name.
static WINDOWS: [[u64; 64]; 32] = {
    let mut windows = [[0; 64]; 32];
    let mut radius = 0;
    while radius < 32 {
        let mut i: usize = 0;
        while i < 64 {
            windows[radius][i] = (u64::MAX << i.saturating_sub(radius))
                & (u64::MAX >> (63 - i).saturating_sub(radius));
            i += 1;
        }
        radius += 1;
    }
    windows
};

impl Pattern {
    pub(super) fn new(name: &[u8]) -> Self {
        let mut positions = [0; 128];
        for (i, &byte) in name.iter().enumerate() {
            positions[usize::from(byte)] |= 1u64 << i;
        }
        Self { positions }
    }

    #[allow(clippy::cast_precision_loss)]
    pub(super) fn score(&self, a: &[char], b: &[u8]) -> f64 {
        // Equal leading characters necessarily match their own positions.
        let prefix = a
            .iter()
            .zip(b)
            .take_while(|(x, y)| **x == char::from(**y))
            .count();
        let prefix_flags = if prefix == 64 {
            u64::MAX
        } else {
            (1u64 << prefix) - 1
        };
        let radius = (a.len().max(b.len()) / 2).saturating_sub(1);
        let windows = &WINDOWS[radius];
        // Greedy matching is symmetric for each character: discard the earlier
        // occurrence if the two earliest are too far apart, otherwise pair them.
        // Walking the stored label lets us reuse the incoming name's bitmaps.
        let mut a_flags = prefix_flags;
        let mut b_flags = prefix_flags;
        for (j, &byte) in b.iter().enumerate().skip(prefix) {
            let available = self.positions[usize::from(byte)] & !a_flags & windows[j];
            if available != 0 {
                a_flags |= 1u64 << available.trailing_zeros();
                b_flags |= 1u64 << j;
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
}
