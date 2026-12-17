use super::BackgroundTask;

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
