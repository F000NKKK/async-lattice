//! Runtime-agnostic async building blocks for the Lattice networking stack.
//!
//! `async-lattice` provides the small, executor-neutral primitives that the
//! Lattice crates share: the application-owned
//! [`BackgroundExecutor`](executor::BackgroundExecutor) contract, deadline
//! helpers ([`Sleep`](runtime::timer::Sleep),
//! [`timeout`](runtime::timer::timeout)), a bounded, fair
//! [`Semaphore`](runtime::semaphore::Semaphore), event channels and waker slots. Nothing in this crate starts a runtime,
//! spawns a thread, or references a scheduler crate; an application supplies a
//! [`BackgroundExecutor`](executor::BackgroundExecutor) adapter for whatever
//! runtime it uses.
//!
//! # Modules
//!
//! - [`executor`]: background task and timer interfaces.
//! - [`io`]: owned-buffer stream I/O contracts and partial-write handling.
//! - [`runtime::semaphore`]: a bounded, fair (FIFO) async semaphore.
//! - [`runtime::join`]: concurrent completion with move-only outputs.
//! - [`runtime::race`]: allocation-free races and the [`select!`] macro.
//! - [`runtime::timer`]: deadline helpers built on the executor's timer.
//! - [`runtime::completion`]: one-shot broadcast completion.
//! - [`runtime::signal`]: repeatable predicate-based change notifications.
//! - [`runtime::waiters`]: allocation-recycling waiter registration.
//! - [`runtime::fifo`]: bounded FIFO for blocking producers and async consumers.
//! - [`runtime::channel`]: bounded event channels with overflow resynchronization.
//! - [`runtime::waker`]: single-consumer wake registration.
//!
//! The public API is feature-free: every item above is always available. The
//! single Cargo feature, `test-support`, is empty and gates only test code.
//! Generic memory ownership is supplied by `mem-materia-core`.
//! Unit tests and the `testsupport` module compile only under
//! `cfg(all(test, feature = "test-support"))` and `cfg(feature = "test-support")`
//! respectively, so a normal build contains no test code.

#![warn(missing_docs)]

/// Standard Rust stack pinning, re-exported without changing its semantics.
///
/// This is the original standard-library macro, not a new pinning mechanism.
/// It neither allocates nor clones the pinned value.
///
/// ```
/// use async_lattice_core::pin;
/// let mut value = pin!(42);
/// assert_eq!(*value.as_mut().get_mut(), 42);
/// ```
pub use core::pin::pin;

/// Standard Rust polling short-circuit, re-exported unchanged.
///
/// ```
/// use async_lattice_core::ready;
/// use std::task::Poll;
/// fn forward(value: Poll<u32>) -> Poll<u32> {
///     Poll::Ready(ready!(value))
/// }
/// assert_eq!(forward(Poll::Pending), Poll::Pending);
/// assert_eq!(forward(Poll::Ready(7)), Poll::Ready(7));
/// ```
pub use core::task::ready;

/// Common async macros under one import. All standard macros are direct
/// re-exports; Lattice-specific macros use the shared runtime primitives.
///
/// ```
/// use async_lattice_core::prelude::*;
/// # async fn example() {
/// let mut future = pin!(async { 7 });
/// let result = select! {
///     value = future.as_mut() => value,
///     value = std::future::pending::<i32>() => value,
/// };
/// assert_eq!(result, 7);
/// # }
/// ```
pub mod prelude {
    pub use crate::{join, pin, ready, select, try_join};
}

#[path = "executor/lib.rs"]
pub mod executor;
pub mod io;

/// Executor-neutral admission and deadline primitives.
///
/// Provides shared admission, timers, event channels and wake registration.
#[path = "runtime/lib.rs"]
pub mod runtime;

#[cfg(feature = "test-support")]
#[path = "testsupport/lib.rs"]
mod testsupport;
