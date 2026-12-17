//! Unified asynchronous API for the Lattice networking framework.
//!
//! Core primitives and platform contracts are always available. Native
//! readiness is opt-in and explicitly driven by the application.
#![forbid(unsafe_code)]

pub use async_lattice_core::{executor, io, join, pin, prelude, ready, runtime, select, try_join};
pub use async_lattice_platform as platform;
pub use async_lattice_platform::readiness;

/// Shared asynchronous leases over canonical Materia slabs.
#[cfg(feature = "materia-pool")]
#[path = "memory/lib.rs"]
pub mod memory;

/// Native Linux readiness backend, available with the `native` feature.
#[cfg(all(feature = "linux", target_os = "linux"))]
pub use async_lattice_backend_linux as native;

/// Native macOS readiness backend, available with the `macos` or `native` feature.
#[cfg(all(feature = "macos", target_os = "macos"))]
pub use async_lattice_backend_darwin as native;

/// Native Winsock readiness, available with `windows` or `native`.
#[cfg(all(feature = "windows", target_os = "windows"))]
pub use async_lattice_backend_windows as native;
