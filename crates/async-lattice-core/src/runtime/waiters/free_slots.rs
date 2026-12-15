//! Recyclable two-level free-slot index. The first machine word is inline.

const BITS: usize = usize::BITS as usize;
const GROUP: usize = BITS + 1;

#[derive(Default)]
pub(super) struct FreeSlots {
    first: usize,
    // While no hierarchy has been materialized in this epoch, one arbitrary
    // nonzero word lives inline. A zero bitmap has no associated slot.
    lone_word: usize,
    lone_bits: usize,
    // Each group starts with a summary followed by up to BITS data words.
    // The final group is only as long as its highest allocated data word.
    // Summaries and data share one allocation without claiming padding slots.
    spill: Vec<usize>,
}

impl FreeSlots {
    #[inline]
    fn position(word: usize) -> (usize, usize, usize) {
        let spill = word - 1;
        let base = (spill / BITS) * GROUP;
        let bit = spill % BITS;
        (base, base + bit + 1, bit)
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, position: usize) {
        self.spill.resize(position + 1, 0);
    }

    #[cold]
    #[inline(never)]
    fn promote(&mut self, word: usize) {
        let (base, position, bit) = Self::position(self.lone_word);
        let (_, new_position, _) = Self::position(word);
        self.grow(position.max(new_position));
        self.spill[position] = self.lone_bits;
        self.spill[base] |= 1 << bit;
        self.lone_bits = 0;
    }

    #[inline]
    pub(super) fn insert(&mut self, index: usize) {
        let word = index / BITS;
        let bit = 1 << (index % BITS);
        if word == 0 {
            self.first |= bit;
            return;
        }
        if self.spill.is_empty() {
            if self.lone_bits == 0 || self.lone_word == word {
                self.lone_word = word;
                self.lone_bits |= bit;
                return;
            }
            self.promote(word);
        }
        let (base, position, summary_bit) = Self::position(word);
        if position >= self.spill.len() {
            self.grow(position);
        }
        let value = &mut self.spill[position];
        let was_empty = *value == 0;
        *value |= bit;
        if was_empty {
            self.spill[base] |= 1 << summary_bit;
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
        if self.spill.is_empty() {
            if self.lone_word == word {
                self.lone_bits &= !bit;
            }
            return;
        }
        let (base, position, summary_bit) = Self::position(word);
        if let Some(value) = self.spill.get_mut(position) {
            let before = *value;
            *value &= !bit;
            if before != 0 && *value == 0 {
                self.spill[base] &= !(1 << summary_bit);
            }
        }
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn first(&self, cursor: usize) -> Option<usize> {
        let word = cursor / BITS;
        let mask = usize::MAX << (cursor % BITS);
        if word == 0 {
            let available = self.first & mask;
            if available != 0 {
                return Some(available.trailing_zeros() as usize);
            }
        }
        if self.spill.is_empty() {
            if self.lone_bits == 0 || self.lone_word < word {
                return None;
            }
            let available = if self.lone_word == word {
                self.lone_bits & mask
            } else {
                self.lone_bits
            };
            return (available != 0)
                .then(|| self.lone_word * BITS + available.trailing_zeros() as usize);
        }
        let start = if word == 0 {
            0
        } else {
            // Ordered refill typically finds the next slot in this word.
            // Inspect it directly, then use the hierarchy only to skip gaps.
            let (_, position, _) = Self::position(word);
            let available = *self.spill.get(position)? & mask;
            if available != 0 {
                return Some(word * BITS + available.trailing_zeros() as usize);
            }
            word
        };
        let group = start / BITS;
        let base = group * GROUP;
        let summaries = self.spill.get(base..)?;
        for (offset, &summary) in summaries.iter().step_by(GROUP).enumerate() {
            let candidates = if offset == 0 {
                summary & (usize::MAX << (start % BITS))
            } else {
                summary
            };
            if candidates != 0 {
                let bit = candidates.trailing_zeros() as usize;
                let position = base + offset * GROUP + bit + 1;
                let available = self.spill[position];
                debug_assert_ne!(available, 0);
                let word = (group + offset) * BITS + bit + 1;
                return Some(word * BITS + available.trailing_zeros() as usize);
            }
        }
        None
    }

    // Consume a vacancy in the same word lookup used to discover it.
    // MASK_CURSOR=false requires every slot below cursor to be occupied.
    // The registry maintains that invariant across registration and removal.
    // The masked variant remains available to exercise arbitrary cursors
    // against the ordered reference model in tests.
    #[inline]
    pub(super) fn take_first<const MASK_CURSOR: bool>(&mut self, cursor: usize) -> Option<usize> {
        let word = cursor / BITS;
        let mask = if MASK_CURSOR {
            usize::MAX << (cursor % BITS)
        } else {
            usize::MAX
        };
        if word == 0 {
            debug_assert!(MASK_CURSOR || self.first & !(usize::MAX << (cursor % BITS)) == 0);
            let available = self.first & mask;
            if available != 0 {
                let bit = available.trailing_zeros() as usize;
                self.first &= !(1 << bit);
                return Some(bit);
            }
        }
        if self.spill.is_empty() {
            debug_assert!(
                MASK_CURSOR
                    || self.lone_bits == 0
                    || self.lone_word > word
                    || (self.lone_word == word
                        && self.lone_bits & !(usize::MAX << (cursor % BITS)) == 0)
            );
            if self.lone_bits == 0 || self.lone_word < word {
                return None;
            }
            let available = if self.lone_word == word {
                self.lone_bits & mask
            } else {
                self.lone_bits
            };
            if available == 0 {
                return None;
            }
            let bit = available.trailing_zeros() as usize;
            self.lone_bits &= !(1 << bit);
            return Some(self.lone_word * BITS + bit);
        }
        if word != 0 {
            let (base, position, summary_bit) = Self::position(word);
            let value = self.spill.get_mut(position)?;
            debug_assert!(MASK_CURSOR || *value & !(usize::MAX << (cursor % BITS)) == 0);
            let available = *value & mask;
            if available != 0 {
                let bit = available.trailing_zeros() as usize;
                *value &= !(1 << bit);
                if *value == 0 {
                    self.spill[base] &= !(1 << summary_bit);
                }
                return Some(word * BITS + bit);
            }
        }
        // The current word has no eligible bits. Start at the following
        // spill word and consume the first summarized vacancy directly.
        self.take_after_word(word)
    }

    #[cold]
    #[inline(never)]
    fn take_after_word(&mut self, word: usize) -> Option<usize> {
        // Spill index zero describes absolute word one. Absolute word
        // 'word' has already been checked (including the inline word).
        let group = word / BITS;
        let mut base = group * GROUP;
        let mut word_base = group * BITS + 1;
        let mut mask = usize::MAX << (word % BITS);
        while let Some(&summary) = self.spill.get(base) {
            let candidates = summary & mask;
            if candidates != 0 {
                let bit = candidates.trailing_zeros() as usize;
                let value = &mut self.spill[base + bit + 1];
                debug_assert_ne!(*value, 0);
                let slot = value.trailing_zeros() as usize;
                *value &= !(1 << slot);
                if *value == 0 {
                    self.spill[base] &= !(1 << bit);
                }
                return Some((word_base + bit) * BITS + slot);
            }
            base += GROUP;
            word_base += BITS;
            mask = usize::MAX;
        }
        None
    }

    pub(super) fn clear(&mut self) {
        self.first = 0;
        self.lone_bits = 0;
        self.spill.clear();
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.first == 0
            && self.lone_bits == 0
            && self.spill.iter().step_by(GROUP).all(|&word| word == 0)
    }

    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.spill.capacity()
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.first.count_ones() as usize
            + self.lone_bits.count_ones() as usize
            + self
                .spill
                .chunks(GROUP)
                .flat_map(|group| &group[1..])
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
        assert_eq!(free.capacity(), 0);
        for index in 0..BITS {
            assert_eq!(free.first(0), Some(index));
            free.remove(index);
        }
        assert!(free.is_empty());
        assert_eq!(free.capacity(), 0);
    }

    #[test]
    fn isolated_high_word_stays_inline_until_second_word() {
        let mut free = FreeSlots::default();
        let high = BITS * BITS * 3;
        free.insert(high + 1);
        free.insert(high + 5);
        free.insert(2);
        assert_eq!(free.capacity(), 0);
        assert_eq!(free.first(0), Some(2));
        assert_eq!(free.first(high + 2), Some(high + 5));
        assert_eq!(free.first(high + 6), None);
        free.remove(high + 1);
        free.remove(high + 5);
        free.insert(high - BITS);
        assert_eq!(free.capacity(), 0);
        free.insert(high + 3);
        assert!(free.capacity() > 0);
        assert_eq!(free.count(), 3);
        assert_eq!(free.first(BITS), Some(high - BITS));
        free.remove(high - BITS);
        assert_eq!(free.first(BITS), Some(high + 3));
        let capacity = free.capacity();
        free.clear();
        assert!(free.is_empty());
        free.insert(high + 7);
        assert_eq!(free.first(BITS), Some(high + 7));
        assert!(free.spill.is_empty());
        assert_eq!(free.capacity(), capacity);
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
        let capacities = free.capacity();
        free.clear();
        assert_eq!(free.capacity(), capacities);
        assert_eq!(free.first(0), None);
    }

    #[test]
    fn interleaved_summary_and_partial_group_preserve_order() {
        let mut free = FreeSlots::default();
        let boundary = BITS * (BITS + 1);
        for index in [boundary + BITS + 3, BITS + 2, boundary - 1, boundary] {
            free.insert(index);
            free.insert(index);
        }
        assert_eq!(free.count(), 4);
        assert_eq!(free.first(BITS + 3), Some(boundary - 1));
        assert_eq!(free.first(boundary), Some(boundary));
        free.remove(boundary);
        free.remove(boundary);
        assert_eq!(free.first(boundary), Some(boundary + BITS + 3));
        free.remove(boundary + BITS + 3);
        assert_eq!(free.first(boundary), None);
        assert_eq!(free.first(usize::MAX), None);
        assert_eq!(free.count(), 2);
        let capacity = free.capacity();
        free.clear();
        assert_eq!(free.capacity(), capacity);
        assert_eq!(free.first(0), None);
    }

    #[test]
    fn take_first_preserves_earlier_bits_and_summary_boundaries() {
        let mut free = FreeSlots::default();
        let boundary = BITS * (BITS + 1);
        for index in [1, 3, BITS, BITS + 7, boundary, boundary + 2] {
            free.insert(index);
        }
        for (cursor, expected) in [
            (2, 3),
            (BITS + 1, BITS + 7),
            (boundary + 1, boundary + 2),
            (0, 1),
            (0, BITS),
            (0, boundary),
        ] {
            assert_eq!(free.take_first::<true>(cursor), Some(expected));
        }
        assert_eq!(free.take_first::<true>(0), None);
        assert!(free.is_empty());

        free.clear();
        free.insert(boundary);
        free.insert(boundary + 2);
        assert_eq!(free.take_first::<true>(boundary + 1), Some(boundary + 2));
        assert_eq!(free.take_first::<true>(boundary + 1), None);
        assert_eq!(free.take_first::<true>(0), Some(boundary));
        assert!(free.is_empty());
    }

    #[test]
    fn take_first_skips_empty_summary_groups_without_removing_earlier_slots() {
        let mut free = FreeSlots::default();
        let far = BITS * (BITS * 4 + 1);
        for index in [BITS + 1, far, far + BITS - 1, far + BITS] {
            free.insert(index);
        }
        assert_eq!(free.take_first::<true>(BITS + 2), Some(far));
        assert_eq!(free.take_first::<true>(far + 1), Some(far + BITS - 1));
        assert_eq!(free.take_first::<true>(far + 1), Some(far + BITS));
        assert_eq!(free.take_first::<true>(far), None);
        assert_eq!(free.take_first::<true>(0), Some(BITS + 1));
        assert!(free.is_empty());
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
            let cursor = (rng >> 16) as usize % (BITS * BITS * 4 + 19);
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
            if step % 7 == 0 {
                let expected = reference.range(cursor..).next().copied();
                assert_eq!(free.take_first::<true>(cursor), expected);
                if let Some(index) = expected {
                    reference.remove(&index);
                }
            }
            if step % 11 == 0 {
                let expected = reference.first().copied();
                let lower = expected.map_or(cursor, |first| cursor.min(first));
                assert_eq!(free.take_first::<false>(lower), expected);
                if let Some(index) = expected {
                    reference.remove(&index);
                }
            }
            assert_eq!(free.first(0), reference.first().copied());
            assert_eq!(
                free.first(cursor),
                reference.range(cursor..).next().copied()
            );
            assert_eq!(free.count(), reference.len());
        }
    }
}
