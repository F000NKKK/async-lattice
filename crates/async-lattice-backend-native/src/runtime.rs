use std::{
    future::{Future, pending},
    io,
    task::{Context, Poll},
    time::{Duration, Instant},
};

use async_lattice_core::{
    executor::{BackgroundExecutor, BackgroundTask, BoxTask, TaskSpawner},
    runtime::{
        scheduler::{Scheduler, Spawner, TaskHandle},
        timer::Clock,
    },
};

use crate::Reactor;

const POLL_BUDGET: usize = 64;

/// An explicitly owned, single-thread cooperative native runtime.
///
/// Creating it starts no thread. The calling thread drives the root future,
/// scheduled tasks, I/O and timers together. Background tasks remain owned
/// between calls to the driver and are cancelled when the runtime is dropped.
pub struct Runtime {
    scheduler: Scheduler,
    reactor: Reactor,
}

/// A cloneable runtime handle for library injection. Scheduling handles
/// cannot keep the scheduler alive after its owning runtime is dropped.
#[derive(Clone)]
pub struct RuntimeHandle {
    pub(crate) spawner: Spawner,
    reactor: Reactor,
}

impl Runtime {
    /// Creates a runtime with a native reactor and portable scheduler.
    pub fn new() -> io::Result<Self> {
        let reactor = Reactor::new()?;
        let scheduler = Scheduler::new(reactor.driver_waker());
        Ok(Self { scheduler, reactor })
    }

    /// Returns an injectable clock, task spawner and reactor handle.
    pub fn handle(&self) -> RuntimeHandle {
        RuntimeHandle {
            spawner: self.scheduler.spawner(),
            reactor: self.reactor.clone(),
        }
    }

    /// Number of background tasks still owned by this runtime.
    pub fn task_count(&self) -> usize {
        self.scheduler.task_count()
    }

    /// Drives a root future and background tasks up to an absolute deadline.
    /// A finite poll budget ensures ready tasks cannot starve the root or I/O.
    /// Individual future polls must still cooperate and must not block.
    pub fn block_on_until<T>(
        &mut self,
        deadline: Instant,
        future: impl Future<Output = T>,
    ) -> io::Result<T> {
        let waker = self.reactor.driver_waker();
        let mut cx = Context::from_waker(&waker);
        let mut future = async_lattice_core::pin!(future);
        loop {
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                return Ok(value);
            }

            self.scheduler.run_ready(POLL_BUDGET);
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout = if self.scheduler.has_ready() {
                Duration::ZERO
            } else {
                remaining
            };
            self.reactor.wait(timeout)?;
        }
    }

    pub(crate) fn run_worker(
        &mut self,
        stopped: async_lattice_core::runtime::oneshot::Receiver<()>,
    ) -> io::Result<()> {
        // A stop or enqueued task wakes the reactor. The finite idle timeout
        // is only a fallback and keeps time conversion portable.
        const IDLE_WAIT: Duration = Duration::from_secs(60);
        let waker = self.reactor.driver_waker();
        let mut cx = Context::from_waker(&waker);
        let mut stopped = async_lattice_core::pin!(stopped);
        loop {
            if stopped.as_mut().poll(&mut cx).is_ready() {
                self.shutdown();
                return Ok(());
            }
            self.scheduler.run_ready(POLL_BUDGET);
            let timeout = if self.scheduler.has_ready() {
                Duration::ZERO
            } else {
                IDLE_WAIT
            };
            self.reactor.wait(timeout)?;
        }
    }

    /// Closes task admission and releases all background futures immediately.
    /// The reactor remains usable for a root future without background tasks.
    pub fn shutdown(&mut self) {
        self.scheduler.close();
    }
}

impl RuntimeHandle {
    /// Borrows the native reactor for nonblocking socket registration.
    pub fn reactor(&self) -> &Reactor {
        &self.reactor
    }
}

impl Clock for RuntimeHandle {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep_until(&self, deadline: Instant) -> impl Future<Output = ()> + Send + '_ {
        self.reactor.sleep_until(deadline)
    }
}

impl TaskSpawner for RuntimeHandle {
    type Handle = TaskHandle;

    fn spawn_task(&self, task: impl Future<Output = ()> + Send + 'static) -> TaskHandle {
        self.spawner.spawn_task(task)
    }
}

impl BackgroundExecutor for RuntimeHandle {
    fn spawn(&self, task: BoxTask) -> Box<dyn BackgroundTask> {
        Box::new(self.spawner.spawn_boxed(task))
    }

    fn sleep(&self, duration: Duration) -> BoxTask {
        let reactor = self.reactor.clone();
        let deadline = Instant::now().checked_add(duration);
        Box::pin(async move {
            if let Some(deadline) = deadline {
                reactor.sleep_until(deadline).await;
            } else {
                pending::<()>().await;
            }
        })
    }
}
