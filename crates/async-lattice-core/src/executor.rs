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

impl<T: BackgroundTask + ?Sized> BackgroundTask for Box<T> {
    fn is_finished(&self) -> bool {
        (**self).is_finished()
    }

    fn cancel(&self) {
        (**self).cancel();
    }
}

/// Owns a task handle and requests cancellation when dropped.
///
/// Concrete handles stay inline: the guard adds no heap allocation, clone
/// or synchronization. Boxed handles from a dynamic executor are also
/// supported. Cancellation is nonblocking and repeat-safe by contract.
#[derive(Debug)]
pub struct TaskGuard<T: BackgroundTask>(T);

impl<T: BackgroundTask> TaskGuard<T> {
    /// Takes ownership of an already scheduled task.
    pub fn new(task: T) -> Self {
        Self(task)
    }

    /// Reports whether the owned task has finished or been cancelled.
    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    /// Requests cancellation without consuming the guard.
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

impl<T: BackgroundTask> Drop for TaskGuard<T> {
    fn drop(&mut self) {
        self.0.cancel();
    }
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

/// Statically dispatched task scheduling with a concrete cancellation handle.
///
/// Unlike the object-safe executor contract, this interface accepts an owned
/// future directly. A concrete adapter can hand it to its scheduler without
/// first boxing it or erasing its task handle. The same nonblocking and
/// independent scheduling contract as [`BackgroundExecutor::spawn`] applies.
pub trait TaskSpawner: Send + Sync {
    /// Concrete cancellation handle returned by this scheduler.
    type Handle: BackgroundTask;

    /// Schedules the future and transfers ownership of its task handle.
    fn spawn_task(&self, task: impl Future<Output = ()> + Send + 'static) -> Self::Handle;

    /// Schedules the future with cancellation on guard drop.
    fn spawn_guarded(
        &self,
        task: impl Future<Output = ()> + Send + 'static,
    ) -> TaskGuard<Self::Handle> {
        TaskGuard::new(self.spawn_task(task))
    }
}

impl TaskSpawner for dyn BackgroundExecutor + '_ {
    type Handle = Box<dyn BackgroundTask>;

    fn spawn_task(&self, task: impl Future<Output = ()> + Send + 'static) -> Self::Handle {
        self.spawn(Box::pin(task))
    }
}

/// Owns background task handles and requests cancellation of outstanding
/// work on drop. The application still owns scheduling and execution.
pub struct TaskSet<T: BackgroundTask = Box<dyn BackgroundTask>>(Vec<T>);

impl<T: BackgroundTask> Default for TaskSet<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: BackgroundTask> TaskSet<T> {
    /// Retains an owned task handle without erasing its type.
    pub fn insert(&mut self, task: T) {
        self.0.push(task);
    }

    /// Removes handles whose tasks have finished.
    pub fn prune(&mut self) {
        self.0.retain(|task| !task.is_finished());
    }

    /// Returns the number of retained handles, including unpruned finished tasks.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns whether no handles are retained.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Schedules work through the typed spawner and retains its handle.
    pub fn spawn(
        &mut self,
        executor: &(impl TaskSpawner<Handle = T> + ?Sized),
        task: impl Future<Output = ()> + Send + 'static,
    ) {
        self.insert(executor.spawn_task(task));
    }
}

impl<T: BackgroundTask> Drop for TaskSet<T> {
    fn drop(&mut self) {
        for task in &self.0 {
            task.cancel();
        }
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "executor/tests.rs"]
mod tests;
