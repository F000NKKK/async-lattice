//! Async-specific capability flags and provider contracts.

pub use cap_potentia::{CapabilityProvider, DescribedSet};

cap_potentia::capabilities! {
    /// Capabilities relevant to Async bitmap kernels and native I/O.
    pub Capability: u32 {
        /// Bit manipulation instructions for bitmap scanning.
        BMI1 = 1 << 0,
        /// Bit deposit/extract instructions for bitmap selection.
        BMI2 = 1 << 1,
        /// Hardware population count for bitmap accounting.
        POPCNT = 1 << 2,
        /// A successfully initialized Linux epoll reactor.
        EPOLL = 1 << 3,
        /// A successfully initialized macOS kqueue reactor.
        KQUEUE = 1 << 4,
        /// A successfully initialized Windows WSAPoll reactor.
        WSAPOLL = 1 << 5,
    }
}

impl Capability {
    /// No optional capabilities.
    pub const NONE: Self = Self::empty();

    /// Removes capabilities disabled by policy.
    pub const fn without(self, disabled: Self) -> Self {
        self.difference(disabled)
    }
}

/// A typed implementation with explicit capability requirements.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<T> {
    required: Capability,
    implementation: T,
}

impl<T> Candidate<T> {
    /// Declares a candidate without invoking it.
    pub const fn new(required: Capability, implementation: T) -> Self {
        Self {
            required,
            implementation,
        }
    }
}

/// Returns the first supported candidate, or the explicit fallback.
///
/// Ordering is performance policy. This function never invokes a kernel.
pub fn select<T: Copy>(available: Capability, candidates: &[Candidate<T>], fallback: T) -> T {
    candidates
        .iter()
        .find(|candidate| available.contains(candidate.required))
        .map_or(fallback, |candidate| candidate.implementation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_flags_keep_their_bits_and_metadata() {
        let flags = [
            Capability::BMI1,
            Capability::BMI2,
            Capability::POPCNT,
            Capability::EPOLL,
            Capability::KQUEUE,
            Capability::WSAPOLL,
        ];
        for (index, flag) in flags.into_iter().enumerate() {
            assert_eq!(flag.bits(), 1 << index);
            assert_eq!(Capability::from_bits(flag.bits()), Some(flag));
        }
        assert_eq!(Capability::from_bits(1 << 6), None);
        assert_eq!(Capability::ALL.without(Capability::EPOLL).bits(), 0b110111);
        assert!(Capability::NONE.is_empty());
    }

    #[test]
    fn all_flag_sets_select_only_matching_requirements() {
        let flags = [
            Capability::BMI1,
            Capability::BMI2,
            Capability::POPCNT,
            Capability::EPOLL,
            Capability::KQUEUE,
            Capability::WSAPOLL,
        ];
        for mask in 0..64 {
            let available = flags
                .iter()
                .enumerate()
                .filter(|(index, _)| mask & (1 << *index) != 0)
                .fold(Capability::NONE, |set, (_, feature)| set.union(*feature));
            let candidates = [
                Candidate::new(Capability::BMI1.union(Capability::BMI2), 1),
                Candidate::new(Capability::POPCNT, 2),
                Candidate::new(Capability::EPOLL, 3),
                Candidate::new(Capability::KQUEUE, 4),
                Candidate::new(Capability::WSAPOLL, 5),
            ];
            let expected = if mask & 3 == 3 {
                1
            } else if mask & 4 != 0 {
                2
            } else if mask & 8 != 0 {
                3
            } else if mask & 16 != 0 {
                4
            } else if mask & 32 != 0 {
                5
            } else {
                0
            };
            assert_eq!(select(available, &candidates, 0), expected);
        }
    }
}
