//! Runtime-agnostic admission and deadline primitives.
//!
//! These modules provide admission and deadline building blocks that do not
//! select or start any async runtime. The application still owns scheduling
//! through the application-provided `BackgroundExecutor`; these primitives
//! coordinate waiters directly through their task `Waker`s (no runtime channel
//! or notification crate is involved).
//!
//! - `semaphore` is a bounded, fair (FIFO) async permit pool that replaces
//!   `tokio::sync::Semaphore` for admission control.
//! - `timer` builds a deadline future from the executor's timer and races a
//!   user future against it.

/// Bounded, executor-neutral event channels with resynchronization.
#[path = "channel/lib.rs"]
pub mod channel;
/// One-shot broadcast completion.
#[path = "completion/lib.rs"]
pub mod completion;
/// Bounded FIFO for blocking producers and asynchronous consumers.
#[path = "fifo/lib.rs"]
pub mod fifo;
/// Concurrent completion of independent futures.
pub mod join;
/// Move-only single-result delivery.
pub mod oneshot;
/// Allocation-free composition of competing futures.
pub mod race;
/// Explicitly driven, portable background task scheduler.
#[path = "scheduler/lib.rs"]
pub mod scheduler;
#[path = "semaphore/lib.rs"]
pub mod semaphore;
/// Repeatable predicate-based change notifications.
#[path = "signal/lib.rs"]
pub mod signal;
#[path = "timer/lib.rs"]
pub mod timer;
/// Caller-locked allocation-recycling waiter registry.
#[path = "waiters/lib.rs"]
pub mod waiters;
/// Single-consumer wake registration.
#[path = "waker/lib.rs"]
pub mod waker;
