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
//! - [`runtime::semaphore`]: a bounded, fair (FIFO) async semaphore.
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
//! Unit tests and the `testsupport` module compile only under
//! `cfg(all(test, feature = "test-support"))` and `cfg(feature = "test-support")`
//! respectively, so a normal build contains no test code.

#![warn(missing_docs)]

pub mod executor;

/// Executor-neutral admission and deadline primitives.
///
/// Provides shared admission, timers, event channels and wake registration.
pub mod runtime;

#[cfg(feature = "test-support")]
mod testsupport;
