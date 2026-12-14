//! Native readiness reactor. Applications explicitly drive it;
//! it never creates an executor or a dedicated worker thread. Windows event
//! waits use the operating system thread pool solely to notify the driver.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#![warn(missing_docs)]

#[cfg(windows)]
mod event_wait;
mod poller;
mod reactor;
mod runtime;
mod source;
mod timer;

#[cfg(windows)]
pub use event_wait::EventWait;
pub use reactor::Reactor;
pub use runtime::{Runtime, RuntimeHandle};
pub use source::Registered;
pub use timer::SleepUntil;
