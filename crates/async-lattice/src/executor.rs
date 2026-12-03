//! Executor-independent scheduling interfaces for background work.
//!
//! The crate never starts a runtime or a thread of its own. Every place that
//! needs to run work in the background, wait for a deadline, or wake a waiting
//! task goes through the application-owned [`BackgroundExecutor`]. The public
//! contracts in this module — [`BackgroundExecutor`], [`BackgroundTask`] and
//! [`BoxTask`] — mention no runtime crate, so an application may supply a
//! Tokio, `async-io`, `futures::executor` or custom scheduler without the
//! library knowing which one is in use.
//!
//! # Cancellation
//!
//! [`BackgroundTask::cancel`] requests cooperative cancellation of a spawned
//! task and must be safe to call repeatedly. The application owns the task
//! handle, so dropping it is the only cleanup the contract prescribes; a
//! caller that keeps several handles may cancel each of them explicitly.

use std::{future::Future, pin::Pin, time::Duration};

/// A sendable background task or delay.
pub type BoxTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Handle for a scheduled background task.
pub trait BackgroundTask: Send {
    /// Whether the task has completed or been cancelled.
    fn is_finished(&self) -> bool;
    /// Requests cancellation and eventual drop of the task future, including
    /// when it is pending.
    ///
    /// Must be nonblocking and safe to call repeatedly, and a cancelled task
    /// must still report [`is_finished`](Self::is_finished) as `true`.
    fn cancel(&self);
}

/// Application-provided task scheduling and timer operations.
///
/// `spawn` must schedule work independently, without synchronously polling it
/// or invoking callbacks before returning. The returned handle must remain
/// valid until completion or cancellation. `sleep` must complete no earlier
/// than its requested duration. The application owns the executor.
///
/// The trait deliberately exposes no runtime-specific types: an adapter for a
/// particular scheduler implements it in the application, keeping this crate
/// free of any single runtime dependency.
pub trait BackgroundExecutor: Send + Sync {
    /// Schedules a sendable task and returns its cancellation handle.
    fn spawn(&self, task: BoxTask) -> Box<dyn BackgroundTask>;
    /// Creates a timer future.
    fn sleep(&self, duration: Duration) -> BoxTask;
}
