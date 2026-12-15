//! Async-specific capability flags and provider contracts.

/// Capabilities relevant to Async bitmap kernels and native I/O.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capability(u32);

impl Capability {
    /// No optional capabilities.
    pub const NONE: Self = Self(0);
    /// Bit manipulation instructions for bitmap scanning.
    pub const BMI1: Self = Self(1 << 0);
    /// Bit deposit/extract instructions for bitmap selection.
    pub const BMI2: Self = Self(1 << 1);
    /// Hardware population count for bitmap accounting.
    pub const POPCNT: Self = Self(1 << 2);
    /// A successfully initialized Linux epoll reactor.
    pub const EPOLL: Self = Self(1 << 3);
    /// A successfully initialized macOS kqueue reactor.
    pub const KQUEUE: Self = Self(1 << 4);
    /// A successfully initialized Windows WSAPoll reactor.
    pub const WSAPOLL: Self = Self(1 << 5);

    /// Combines capability requirements.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Retains only shared capabilities.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Tests whether all requested capabilities are present.
    pub const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    /// Removes capabilities disabled by policy.
    pub const fn without(self, disabled: Self) -> Self {
        Self(self.0 & !disabled.0)
    }
}

/// Reports the available Async capabilities of a provider.
pub trait CapabilityProvider {
    /// Returns the provider's capability set.
    fn capabilities(&self) -> Capability;

    /// Tests every requested capability.
    fn supports(&self, required: Capability) -> bool {
        self.capabilities().contains(required)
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
