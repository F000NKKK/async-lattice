//! Portable runtime capabilities, independent of OS and CPU detection.

pub use cap_potentia::{CapabilityProvider, DescribedSet};

cap_potentia::capabilities! {
    /// Capabilities actually available from an Async provider.
    pub Capability: u32 {
        /// An initialized driver can register I/O sources and wake waiters
        /// when their requested readiness is observed.
        IO_READINESS = 1 << 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_portable_readiness_capability_is_valid() {
        assert_eq!(Capability::from_bits(0), Some(Capability::empty()));
        assert_eq!(Capability::from_bits(1), Some(Capability::IO_READINESS));
        for bit in 1..u32::BITS {
            assert_eq!(Capability::from_bits(1 << bit), None);
        }
    }
}
