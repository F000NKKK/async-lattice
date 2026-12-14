//! Native macOS kqueue/EVFILT_USER backend for Async Lattice.
#![cfg(target_os = "macos")]
#![warn(missing_docs)]

pub use async_lattice_backend_unix::{Reactor, Registered, Runtime, RuntimeHandle, SleepUntil};
