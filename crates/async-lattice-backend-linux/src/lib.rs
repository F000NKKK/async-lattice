//! Native Linux epoll/eventfd reactor. Applications explicitly drive it;
//! this crate never starts a thread or chooses an executor.
#![cfg(target_os = "linux")]
#![warn(missing_docs)]

mod reactor;
mod runtime;
mod source;
mod timer;

pub use reactor::Reactor;
pub use runtime::{Runtime, RuntimeHandle};
pub use source::Registered;
pub use timer::SleepUntil;
