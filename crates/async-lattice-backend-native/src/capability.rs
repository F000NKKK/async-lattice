//! Capability reporting for initialized native readiness drivers.

use crate::{Reactor, RuntimeHandle};
use async_lattice_platform::{Capability, CapabilityProvider};

impl CapabilityProvider for Reactor {
    type Set = Capability;

    fn capabilities(&self) -> Capability {
        Capability::IO_READINESS
    }
}

impl CapabilityProvider for RuntimeHandle {
    type Set = Capability;

    fn capabilities(&self) -> Capability {
        self.reactor().capabilities()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialized_handle_has_portable_io_readiness() {
        let runtime = crate::Runtime::new().unwrap();
        let handle = runtime.handle();
        assert_eq!(handle.capabilities(), Capability::IO_READINESS);
        assert_eq!(handle.capabilities(), handle.reactor().capabilities());
        assert!(handle.supports(Capability::IO_READINESS));
    }
}
