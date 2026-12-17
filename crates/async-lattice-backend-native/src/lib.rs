//! Native readiness reactor, explicit runtime and optional worker pool.
//! Creating a reactor or single-thread runtime starts no worker. Windows event
//! waits use the operating system thread pool solely to notify the driver.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#![warn(missing_docs)]

pub mod capability;
#[cfg(windows)]
mod event_wait;
mod poller;
mod reactor;
mod runtime;
mod source;
mod thread_pool;
mod timer;

#[cfg(windows)]
pub use event_wait::{EventWait, UnexpectedEventWaitResult};
pub use reactor::Reactor;
pub use runtime::{Runtime, RuntimeHandle};
pub use source::Registered;
pub use thread_pool::{ThreadPool, ThreadPoolHandle, WorkerPanicked};
pub use timer::SleepUntil;
