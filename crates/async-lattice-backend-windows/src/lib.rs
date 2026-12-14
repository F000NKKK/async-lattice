//! Native Windows WSAPoll readiness backend.
#![cfg(target_os = "windows")]
#![warn(missing_docs)]

pub use async_lattice_backend_native::{Reactor, Registered, Runtime, RuntimeHandle, SleepUntil};
