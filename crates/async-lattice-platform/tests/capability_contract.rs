use async_lattice_platform::{Capability, CapabilityProvider, DescribedSet};

struct Synthetic(Capability);

impl CapabilityProvider for Synthetic {
    type Set = Capability;

    fn capabilities(&self) -> Capability {
        self.0
    }
}

#[test]
fn provider_reports_missing_readiness() {
    let provider = Synthetic(Capability::empty());
    let requested = Capability::IO_READINESS;
    let error = provider.require(requested).unwrap_err();
    assert_eq!(error.requested(), requested);
    assert_eq!(error.available(), Capability::empty());
    assert_eq!(error.missing(), requested);
    assert!(Synthetic(requested).require(requested).is_ok());
}

#[test]
fn metadata_covers_the_domain_without_overlap() {
    let mut seen = Capability::empty();
    for flag in Capability::FLAGS {
        assert_eq!(flag.value.count(), 1);
        assert!(!seen.intersects(flag.value));
        seen = seen.union(flag.value);
    }
    assert_eq!(seen, Capability::ALL);
}
