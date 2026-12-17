//! Native Windows socket readiness and system event waits.
#![cfg(target_os = "windows")]
#![warn(missing_docs)]

pub use async_lattice_backend_native::capability;
pub use async_lattice_backend_native::{
    EventWait, Reactor, Registered, Runtime, RuntimeHandle, SleepUntil, ThreadPool,
    ThreadPoolHandle, UnexpectedEventWaitResult, WorkerPanicked,
};
