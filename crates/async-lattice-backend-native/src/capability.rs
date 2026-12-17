//! Native Async capability reporting with inherited Materia CPU observations.

use crate::{Reactor, RuntimeHandle};
pub use async_lattice_platform::{Capability, CapabilityProvider};
use mem_materia_backend_native::hardware::{
    Capability as MemoryCapability, NativeCapabilities as MemoryProvider,
};

/// Native CPU capabilities relevant to Async, excluding reactor capabilities.
///
/// This provider reads Materia's cached CPU snapshot. It starts no runtime
/// and creates no OS resources. Reactor capabilities require an actual reactor.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeCapabilities;

impl CapabilityProvider for NativeCapabilities {
    type Set = Capability;

    fn capabilities(&self) -> Capability {
        map_memory(MemoryProvider.capabilities())
    }
}

fn map_memory(memory: MemoryCapability) -> Capability {
    [
        (MemoryCapability::BMI1, Capability::BMI1),
        (MemoryCapability::BMI2, Capability::BMI2),
        (MemoryCapability::POPCNT, Capability::POPCNT),
    ]
    .into_iter()
    .filter(|(source, _)| memory.contains(*source))
    .fold(Capability::NONE, |set, (_, local)| set.union(local))
}

impl CapabilityProvider for Reactor {
    type Set = Capability;

    fn capabilities(&self) -> Capability {
        #[cfg(target_os = "linux")]
        let readiness = Capability::EPOLL;
        #[cfg(target_os = "macos")]
        let readiness = Capability::KQUEUE;
        #[cfg(windows)]
        let readiness = Capability::WSAPOLL;
        NativeCapabilities.capabilities().union(readiness)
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
    fn maps_only_the_needed_intersection() {
        let inherited = [
            (MemoryCapability::BMI1, Capability::BMI1),
            (MemoryCapability::BMI2, Capability::BMI2),
            (MemoryCapability::POPCNT, Capability::POPCNT),
        ];
        let unrelated = MemoryCapability::SSE2
            .union(MemoryCapability::AVX)
            .union(MemoryCapability::AVX2)
            .union(MemoryCapability::AVX512F)
            .union(MemoryCapability::AVX512BW)
            .union(MemoryCapability::AVX512VL)
            .union(MemoryCapability::NEON);
        for mask in 0..8 {
            let mut input = unrelated;
            let mut expected = Capability::NONE;
            for (index, (source, target)) in inherited.iter().enumerate() {
                if mask & (1 << index) != 0 {
                    input = input.union(*source);
                    expected = expected.union(*target);
                }
            }
            assert_eq!(map_memory(input), expected);
        }
        assert_eq!(map_memory(MemoryCapability::empty()), Capability::NONE);
    }

    #[test]
    fn native_provider_reports_the_cached_materia_intersection() {
        let expected = map_memory(mem_materia_backend_native::hardware::features());
        assert_eq!(NativeCapabilities.capabilities(), expected);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(move || {
                    for _ in 0..128 {
                        assert_eq!(NativeCapabilities.capabilities(), expected);
                    }
                });
            }
        });
    }

    #[test]
    fn runtime_reports_only_the_constructed_reactor() {
        let runtime = crate::Runtime::new().unwrap();
        let handle = runtime.handle();
        let actual = handle.capabilities();
        assert_eq!(actual, handle.reactor().capabilities());
        assert!(actual.contains(NativeCapabilities.capabilities()));
        assert_eq!(
            actual.contains(Capability::EPOLL),
            cfg!(target_os = "linux")
        );
        assert_eq!(
            actual.contains(Capability::KQUEUE),
            cfg!(target_os = "macos")
        );
        assert_eq!(actual.contains(Capability::WSAPOLL), cfg!(windows));
    }
}
