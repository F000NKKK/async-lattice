//! Native readiness reactor. Applications explicitly drive it;
//! this crate never starts a thread or chooses an executor.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#![warn(missing_docs)]

mod poller;
mod reactor;
mod runtime;
mod source;
mod timer;

pub use reactor::Reactor;
pub use runtime::{Runtime, RuntimeHandle};
pub use source::Registered;
pub use timer::SleepUntil;
