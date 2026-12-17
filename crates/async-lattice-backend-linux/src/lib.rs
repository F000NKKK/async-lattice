//! Native Linux epoll/eventfd backend for Async Lattice.
#![cfg(target_os = "linux")]
#![warn(missing_docs)]

pub use async_lattice_backend_native::capability;
pub use async_lattice_backend_native::{
    Reactor, Registered, Runtime, RuntimeHandle, SleepUntil, ThreadPool, ThreadPoolHandle,
    WorkerPanicked,
};
