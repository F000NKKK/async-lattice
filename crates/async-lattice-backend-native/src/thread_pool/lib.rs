//! Explicit native worker ownership without sharing poll drivers.

use std::{
    fmt, io,
    marker::PhantomData,
    num::NonZeroUsize,
    rc::Rc,
    sync::{
        Arc, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

use async_lattice_core::{
    executor::TaskSpawner,
    runtime::{
        oneshot,
        scheduler::{Spawner, TaskHandle},
        waker::drop_panic_payload_guarded,
    },
};

use crate::{Runtime, RuntimeHandle};

/// An unexpected panic escaped a native worker's runtime.
///
/// Returned as the inner error of an `io::Error` by [`ThreadPool::shutdown`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkerPanicked;

impl fmt::Display for WorkerPanicked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Async Lattice worker panicked")
    }
}

impl std::error::Error for WorkerPanicked {}

/// Starts a fixed number of native workers when constructed explicitly.
///
/// Each worker owns a reactor, scheduler and monotonic timer queue. Tasks
/// are assigned round-robin and stay on that worker across wakeups. This
/// pool does not steal work or run blocking jobs. Future polls must not block.
///
/// The owner stays on its creating thread. Use the thread-safe handle to
/// submit from other threads. Dropping the owner cancels and joins workers.
pub struct ThreadPool {
    handles: Arc<Handles>,
    workers: Vec<Worker>,
    // An owned pool must not end up inside one of the Send futures that
    // it has to join. Cloneable handles are free to cross thread boundaries.
    _owner: PhantomData<Rc<()>>,
}

struct Worker {
    stop: Option<oneshot::Sender<()>>,
    thread: JoinHandle<io::Result<()>>,
}

struct Handles {
    workers: Vec<RuntimeHandle>,
    next: AtomicUsize,
}

/// Thread-safe submission and native I/O handles for a native worker pool.
///
/// Holding this handle does not keep workers or their schedulers running.
#[derive(Clone)]
pub struct ThreadPoolHandle {
    handles: Weak<Handles>,
    fallback: Spawner,
}

impl ThreadPool {
    /// Creates and starts exactly the requested number of workers, or stops
    /// and joins any already-started workers if creation fails.
    pub fn new(count: NonZeroUsize) -> io::Result<Self> {
        let count = count.get();
        let mut runtimes = Vec::new();
        let mut handles = Vec::new();
        let mut workers = Vec::new();
        runtimes
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        handles.try_reserve_exact(count).map_err(io::Error::other)?;
        workers.try_reserve_exact(count).map_err(io::Error::other)?;
        for _ in 0..count {
            let runtime = Runtime::new()?;
            handles.push(runtime.handle());
            runtimes.push(runtime);
        }
        let mut pool = Self {
            handles: Arc::new(Handles {
                workers: handles,
                next: AtomicUsize::new(0),
            }),
            workers,
            _owner: PhantomData,
        };
        for (index, mut runtime) in runtimes.into_iter().enumerate() {
            let (stop, stopped) = oneshot::channel();
            let thread = thread::Builder::new()
                .name(format!("async-lattice-{index}"))
                .spawn(move || runtime.run_worker(stopped))?;
            pool.workers.push(Worker {
                stop: Some(stop),
                thread,
            });
        }
        Ok(pool)
    }

    /// Clones a handle that can submit work to this pool from any thread.
    pub fn handle(&self) -> ThreadPoolHandle {
        ThreadPoolHandle {
            handles: Arc::downgrade(&self.handles),
            fallback: self.handles.workers[0].spawner.clone(),
        }
    }

    /// Stops every worker, cancels remaining tasks and waits for teardown.
    ///
    /// Reports the first reactor error or an unexpected worker panic after
    /// joining all workers. An executing poll must return before shutdown.
    /// A worker panic is reported with [`WorkerPanicked`] as the inner
    /// error; reactor I/O errors retain their original kind and OS code.
    pub fn shutdown(mut self) -> io::Result<()> {
        self.stop_and_join()
    }

    fn stop_and_join(&mut self) -> io::Result<()> {
        // Wake all workers before joining any of them.
        for worker in &mut self.workers {
            if let Some(stop) = worker.stop.take() {
                let _ = stop.send(());
            }
        }
        let mut result = Ok(());
        for worker in self.workers.drain(..) {
            let outcome = match worker.thread.join() {
                Ok(outcome) => outcome,
                Err(payload) => {
                    drop_panic_payload_guarded(payload);
                    Err(io::Error::other(WorkerPanicked))
                }
            };
            if result.is_ok() {
                result = outcome;
            }
        }
        result
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        let _ = self.stop_and_join();
    }
}

impl ThreadPoolHandle {
    /// Selects the next worker round-robin. Register native I/O through
    /// the returned handle and use that same handle to spawn related tasks
    /// when their reactor affinity matters.
    /// Returns none after the pool owner is gone.
    pub fn next_worker(&self) -> Option<RuntimeHandle> {
        let handles = self.handles.upgrade()?;
        let index = handles.next.fetch_add(1, Ordering::Relaxed) % handles.workers.len();
        Some(handles.workers[index].clone())
    }
}

impl TaskSpawner for ThreadPoolHandle {
    type Handle = TaskHandle;

    fn spawn_task(&self, task: impl Future<Output = ()> + Send + 'static) -> TaskHandle {
        if let Some(worker) = self.next_worker() {
            worker.spawn_task(task)
        } else {
            self.fallback.spawn_task(task)
        }
    }
}

#[cfg(test)]
mod tests;
