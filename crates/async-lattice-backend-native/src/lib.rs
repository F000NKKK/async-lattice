//! Native readiness reactor, explicit runtime and optional worker pool.
//! Creating a reactor or single-thread runtime starts no worker. Windows event
//! waits use the operating system thread pool solely to notify the driver.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#![warn(missing_docs)]

mod capability;
#[cfg(windows)]
#[path = "event_wait/lib.rs"]
mod event_wait;
#[path = "poller/lib.rs"]
mod poller;
#[path = "reactor/lib.rs"]
mod reactor;
#[path = "runtime/lib.rs"]
mod runtime;
#[path = "source/lib.rs"]
mod source;
#[path = "thread_pool/lib.rs"]
mod thread_pool;
mod timer;

#[cfg(windows)]
pub use event_wait::{EventWait, UnexpectedEventWaitResult};
pub use reactor::Reactor;
pub use runtime::{Runtime, RuntimeHandle};
pub use source::Registered;
pub use thread_pool::{ThreadPool, ThreadPoolHandle, WorkerPanicked};
pub use timer::SleepUntil;
