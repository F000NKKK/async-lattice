use super::{BackgroundTask, TaskSpawner};
use std::future::Future;

/// Owns background task handles and requests cancellation of outstanding
/// work on drop. The application still owns scheduling and execution.
pub struct TaskSet<T: BackgroundTask>(Vec<T>);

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
        self.0.reserve(1);
        self.0.push(executor.spawn_task(task));
    }
}

impl<T: BackgroundTask> Drop for TaskSet<T> {
    fn drop(&mut self) {
        for task in &self.0 {
            task.cancel();
        }
    }
}
