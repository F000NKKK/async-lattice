//! Native macOS kqueue/EVFILT_USER backend for Async Lattice.
#![cfg(target_os = "macos")]
#![warn(missing_docs)]

pub use async_lattice_backend_native::capability;
pub use async_lattice_backend_native::{
    Reactor, Registered, Runtime, RuntimeHandle, SleepUntil, ThreadPool, ThreadPoolHandle,
    WorkerPanicked,
};
