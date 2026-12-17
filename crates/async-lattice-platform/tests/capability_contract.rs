use async_lattice_platform::{Capability, CapabilityProvider, DescribedSet};

struct Synthetic;

impl CapabilityProvider for Synthetic {
    type Set = Capability;

    fn capabilities(&self) -> Capability {
        Capability::BMI1
    }
}

#[test]
fn provider_reports_missing_requirements() {
    let provider = Synthetic;
    let requested = Capability::BMI1.union(Capability::BMI2);
    let error = provider.require(requested).unwrap_err();
    assert_eq!(error.requested(), requested);
    assert_eq!(error.available(), Capability::BMI1);
    assert_eq!(error.missing(), Capability::BMI2);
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
