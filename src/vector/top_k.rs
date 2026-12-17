/// Bounded top-`k` by score, ties broken by scan order (earlier wins).
///
/// Equivalent to collecting every `(score, seq)`, stable-sorting by score
/// descending and truncating to `k`, without holding a score per stored row.
pub(super) struct TopK {
    k: usize,
    items: Vec<(f64, usize, i64)>,
    worst: usize,
}

impl TopK {
    pub(super) fn new(k: usize) -> Self {
        Self {
            k,
            items: Vec::with_capacity(k),
            worst: 0,
        }
    }

    /// Whether `a` ranks ahead of `b`: higher score, or equal score seen first.
    fn ahead(a: (f64, usize), b: (f64, usize)) -> bool {
        match a.0.partial_cmp(&b.0) {
            Some(std::cmp::Ordering::Greater) => true,
            Some(std::cmp::Ordering::Less) => false,
            _ => a.1 < b.1,
        }
    }

    pub(super) fn offer(&mut self, score: f64, seq: usize, entity_id: i64) {
        if self.k == 0 {
            return;
        }
        if self.items.len() < self.k {
            self.items.push((score, seq, entity_id));
            if self.items.len() == self.k {
                self.recompute_worst();
            }
            return;
        }
        let w = self.items[self.worst];
        if Self::ahead((score, seq), (w.0, w.1)) {
            self.items[self.worst] = (score, seq, entity_id);
            self.recompute_worst();
        }
    }

    fn recompute_worst(&mut self) {
        let mut worst = 0;
        for i in 1..self.items.len() {
            let (a, b) = (self.items[i], self.items[worst]);
            if Self::ahead((b.0, b.1), (a.0, a.1)) {
                worst = i;
            }
        }
        self.worst = worst;
    }

    pub(super) fn into_sorted(mut self) -> Vec<(i64, f64)> {
        self.items.sort_by(|a, b| {
            if Self::ahead((a.0, a.1), (b.0, b.1)) {
                std::cmp::Ordering::Less
            } else if Self::ahead((b.0, b.1), (a.0, a.1)) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        });
        self.items
            .into_iter()
            .map(|(score, _, id)| (id, score))
            .collect()
    }
}
