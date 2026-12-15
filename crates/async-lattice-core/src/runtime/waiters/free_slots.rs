//! Recyclable two-level free-slot index with one cached spill word.

const BITS: usize = usize::BITS as usize;

#[derive(Default)]
pub(super) struct FreeSlots {
    first: usize,
    // One spill word is owned by the cache, not the indexed storage.
    // Zero denotes no cached spill word; the first word is separate.
    cached_word: usize,
    cached_mask: usize,
    // Spill word i describes slots (i + 1) * BITS .. (i + 2) * BITS.
    words: Vec<usize>,
    // Bit i is set exactly when spill word i is nonempty.
    summary: Vec<usize>,
}

impl FreeSlots {
    #[inline]
    pub(super) fn insert(&mut self, index: usize) {
        let word = index / BITS;
        let bit = 1 << (index % BITS);
        if word == 0 {
            self.first |= bit;
            return;
        }
        if self.cached_word != word {
            self.switch_word(word);
        }
        self.cached_mask |= bit;
    }

    // Spill only when cancellation moves to another word. The indexed
    // summary never contains the cached word, even if it is nonempty.
    #[cold]
    fn switch_word(&mut self, word: usize) {
        if self.cached_mask != 0 {
            let spill = self.cached_word - 1;
            let group = spill / BITS;
            if spill >= self.words.len() {
                self.summary.resize(group + 1, 0);
                self.words.resize(spill + 1, 0);
            }
            self.words[spill] = self.cached_mask;
            self.summary[group] |= 1 << (spill % BITS);
        }

        let spill = word - 1;
        self.cached_word = word;
        self.cached_mask = self.words.get_mut(spill).map_or(0, core::mem::take);
        if self.cached_mask != 0 {
            self.summary[spill / BITS] &= !(1 << (spill % BITS));
        }
    }

    #[inline]
    pub(super) fn remove(&mut self, index: usize) {
        let word = index / BITS;
        let bit = 1 << (index % BITS);
        if word == 0 {
            self.first &= !bit;
            return;
        }
        if word == self.cached_word {
            self.cached_mask &= !bit;
            return;
        }
        let spill = word - 1;
        if let Some(value) = self.words.get_mut(spill) {
            *value &= !bit;
            if *value == 0 {
                self.summary[spill / BITS] &= !(1 << (spill % BITS));
            }
        }
    }

    #[inline]
    pub(super) fn first(&self, cursor: usize) -> Option<usize> {
        // Caller guarantees all slots before cursor are occupied. We still
        // mask the first word/group to make boundary handling explicit.
        let word = cursor / BITS;
        if word == 0 && self.first != 0 {
            let available = self.first & (usize::MAX << (cursor % BITS));
            if available != 0 {
                return Some(available.trailing_zeros() as usize);
            }
        }
        let cached = if self.cached_mask != 0 && self.cached_word >= word {
            let mut available = self.cached_mask;
            if self.cached_word == word {
                available &= usize::MAX << (cursor % BITS);
            }
            (available != 0)
                .then(|| self.cached_word * BITS + available.trailing_zeros() as usize)
        } else {
            None
        };
        // There cannot be an indexed hole before a cached hole in the
        // cursor's own word: that word is excluded from the summary.
        if self.cached_word == word && cached.is_some() {
            return cached;
        }
        let spill = word.saturating_sub(1);
        let group = spill / BITS;
        let Some(summaries) = self.summary.get(group..) else {
            return cached;
        };
        for (offset, &summary) in summaries.iter().enumerate() {
            let mut candidates = if offset == 0 {
                summary & (usize::MAX << (spill % BITS))
            } else {
                summary
            };
            while candidates != 0 {
                let bit = candidates.trailing_zeros() as usize;
                let spill_index = (group + offset) * BITS + bit;
                if cached.is_some_and(|index| index / BITS < spill_index + 1) {
                    return cached;
                }
                let mut available = self.words[spill_index];
                if word != 0 && spill_index == spill {
                    available &= usize::MAX << (cursor % BITS);
                }
                if available != 0 {
                    return Some((spill_index + 1) * BITS + available.trailing_zeros() as usize);
                }
                candidates &= candidates - 1;
            }
        }
        cached
    }

    pub(super) fn clear(&mut self) {
        self.first = 0;
        self.cached_word = 0;
        self.cached_mask = 0;
        self.words.clear();
        self.summary.clear();
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.first == 0 && self.cached_mask == 0 && self.summary.iter().all(|&word| word == 0)
    }

    #[cfg(test)]
    pub(super) fn capacities(&self) -> (usize, usize) {
        (self.words.capacity(), self.summary.capacity())
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.first.count_ones() as usize
            + self.cached_mask.count_ones() as usize
            + self
                .words
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn inline_word_never_allocates() {
        let mut free = FreeSlots::default();
        for index in (0..BITS).rev() {
            free.insert(index);
        }
        assert_eq!(free.capacities(), (0, 0));
        for index in 0..BITS {
            assert_eq!(free.first(0), Some(index));
            free.remove(index);
        }
        assert!(free.is_empty());
        assert_eq!(free.capacities(), (0, 0));
    }

    #[test]
    fn cached_word_switches_preserve_order_and_do_not_duplicate_bits() {
        let mut free = FreeSlots::default();
        let low = BITS + 3;
        let high = BITS * (BITS + 2) + 7;
        free.insert(high);
        free.insert(high);
        assert_eq!(free.capacities(), (0, 0));
        assert_eq!(free.count(), 1);
        assert_eq!(free.first(0), Some(high));

        free.insert(low);
        free.insert(high + 1);
        free.insert(high);
        assert_eq!(free.count(), 3);
        assert_eq!(free.first(0), Some(low));
        assert_eq!(free.first(low + 1), Some(high));
        free.remove(high);
        assert_eq!(free.first(high), Some(high + 1));
        free.remove(low);
        assert_eq!(free.first(0), Some(high + 1));
        free.remove(high + 1);
        assert!(free.is_empty());

        free.insert(low);
        free.insert(0);
        assert_eq!(free.first(0), Some(0));
        let capacities = free.capacities();
        free.clear();
        assert_eq!(free.first(0), None);
        assert_eq!(free.count(), 0);
        assert_eq!(free.capacities(), capacities);
    }

    #[test]
    fn hierarchy_skips_empty_words_and_summary_groups() {
        let mut free = FreeSlots::default();
        let indices = [
            0,
            BITS - 1,
            BITS,
            BITS * BITS,
            BITS * (BITS + 1),
            BITS * (BITS * 3 + 2) + 7,
        ];
        for index in indices.into_iter().rev() {
            free.insert(index);
        }
        for index in indices {
            assert_eq!(free.first(0), Some(index));
            assert_eq!(free.first(index), Some(index));
            free.remove(index);
        }
        assert!(free.is_empty());
        let capacities = free.capacities();
        free.clear();
        assert_eq!(free.capacities(), capacities);
        assert_eq!(free.first(0), None);
    }

    #[test]
    fn sparse_churn_matches_ordered_reference() {
        let mut free = FreeSlots::default();
        let mut reference = BTreeSet::new();
        let mut rng = 0x9e37_79b9_u64;
        let rounds = if cfg!(miri) { 1024 } else { 32768 };
        for step in 0..rounds {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let index = rng as usize % (BITS * BITS * 4 + 19);
            if step % 251 == 0 {
                free.clear();
                reference.clear();
            } else if rng & 1 == 0 {
                free.insert(index);
                reference.insert(index);
            } else {
                free.remove(index);
                reference.remove(&index);
            }
            let cursor = (rng >> 16) as usize % (BITS * BITS * 4 + 19);
            assert_eq!(free.first(0), reference.first().copied());
            assert_eq!(
                free.first(cursor),
                reference.range(cursor..).next().copied()
            );
            assert_eq!(free.count(), reference.len());
        }
    }
}
