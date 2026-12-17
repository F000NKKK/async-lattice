//! Portable cooperative task scheduling, with an explicit single driver.
//!
//! Wakes are coalesced in a FIFO. Once admitted, futures are only polled or
//! destroyed by the owner; cancellation merely queues cleanup.

use std::{
    collections::VecDeque,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    task::{Context, Poll, Waker},
};

use crate::executor::{BackgroundTask, BoxTask, TaskSpawner};

use super::waker::{drop_panic_payload_guarded, isolate, wake_ref_guarded};

#[path = "slots/lib.rs"]
mod slots;
use slots::{TaskId, Tasks};

mod signal;
pub use signal::TaskStatus;
use signal::{ACTIVE, CANCELLED, COMPLETED, PANICKED, Signal};

struct Work {
    signal: Arc<Signal>,
    future: BoxTask,
}

#[derive(Default)]
struct State {
    closed: bool,
    tasks: Tasks,
    ready: VecDeque<TaskId>,
}

struct Queue {
    state: Mutex<State>,
    driver: Waker,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enqueue(&self, id: TaskId) {
        let mut state = self.lock();
        // The producer that changed queued from false to true owns this
        // insertion. A task may have completed before it acquired the lock.
        if !state.tasks.contains(id) {
            return;
        }
        let wake = state.ready.is_empty();
        state.ready.push_back(id);
        drop(state);
        if wake {
            wake_ref_guarded(&self.driver);
        }
    }
}

/// A cancellation handle. Dropping it detaches the task; use a
/// [task guard](crate::executor::TaskGuard) for cancellation on drop.
pub struct TaskHandle(Arc<Signal>);

impl TaskHandle {
    /// Discards an unsubmitted task without polling it and returns a cancelled handle.
    ///
    /// Executors can use this when they cannot admit a task. The future is
    /// released immediately, and panics in its destructor are isolated.
    /// No scheduler, driver or pinned allocation is retained by the handle.
    pub fn cancel_unsubmitted(future: impl Future<Output = ()> + Send + 'static) -> Self {
        isolate(move || drop(future));
        Self(Arc::new(Signal {
            id: TaskId::INVALID,
            queue: Weak::new(),
            status: AtomicU8::new(CANCELLED),
            queued: AtomicBool::new(false),
        }))
    }

    /// Reads the task's current status.
    pub fn status(&self) -> TaskStatus {
        match self.0.status.load(Ordering::Acquire) {
            ACTIVE => TaskStatus::Active,
            COMPLETED => TaskStatus::Completed,
            CANCELLED => TaskStatus::Cancelled,
            _ => TaskStatus::Panicked,
        }
    }
}

impl BackgroundTask for TaskHandle {
    fn is_finished(&self) -> bool {
        self.status() != TaskStatus::Active
    }

    fn cancel(&self) {
        if self
            .0
            .status
            .compare_exchange(ACTIVE, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.0.schedule();
        }
    }
}

/// Cloneable scheduling handle. It does not keep the driver alive.
#[derive(Clone)]
pub struct Spawner(Weak<Queue>);

impl Spawner {
    /// Schedules an already-owned boxed task without boxing it again.
    /// A closed scheduler returns a cancelled handle.
    pub fn spawn_boxed(&self, future: BoxTask) -> TaskHandle {
        if let Some(queue) = self.0.upgrade() {
            let mut state = queue.lock();
            if !state.closed {
                let Some((id, slot)) = state.tasks.reserve() else {
                    drop(state);
                    return TaskHandle::cancel_unsubmitted(future);
                };
                let signal = Arc::new(Signal {
                    id,
                    queue: Arc::downgrade(&queue),
                    status: AtomicU8::new(ACTIVE),
                    queued: AtomicBool::new(true),
                });
                *slot = Some(Work {
                    signal: Arc::clone(&signal),
                    future,
                });
                let wake = state.ready.is_empty();
                state.ready.push_back(id);
                drop(state);
                if wake {
                    wake_ref_guarded(&queue.driver);
                }
                return TaskHandle(signal);
            }
        }
        TaskHandle::cancel_unsubmitted(future)
    }
}

impl TaskSpawner for Spawner {
    type Handle = TaskHandle;

    fn spawn_task(&self, task: impl Future<Output = ()> + Send + 'static) -> TaskHandle {
        self.spawn_boxed(Box::pin(task))
    }
}

/// Owns the cooperative scheduler. Only one thread may poll tasks at a time.
/// The supplied driver waker interrupts the caller's external event wait.
pub struct Scheduler(Arc<Queue>);

impl Scheduler {
    /// Creates an empty scheduler without starting any thread.
    pub fn new(driver: Waker) -> Self {
        Self(Arc::new(Queue {
            state: Mutex::new(State::default()),
            driver,
        }))
    }

    /// Returns a non-owning scheduling handle.
    pub fn spawner(&self) -> Spawner {
        Spawner(Arc::downgrade(&self.0))
    }

    /// Number of tasks still owned by the scheduler.
    pub fn task_count(&self) -> usize {
        self.0.lock().tasks.len()
    }

    /// Whether a runnable task is queued.
    pub fn has_ready(&self) -> bool {
        !self.0.lock().ready.is_empty()
    }

    /// Polls or cleans up at most `budget` queued tasks. A self-waking
    /// task joins the end of the FIFO instead of monopolizing the driver.
    pub fn run_ready(&mut self, budget: usize) -> usize {
        if budget == 0 {
            return 0;
        }
        let mut count = 0;
        let mut state = self.0.lock();
        while count < budget {
            let Some(id) = state.ready.pop_front() else {
                break;
            };
            let work = state.tasks.take(id);
            drop(state);
            count += 1;
            if let Some(mut work) = work {
                if Self::poll_work(&mut work) {
                    // Restoring and taking the next ready entry are both
                    // internal operations. Do not reacquire the queue mutex
                    // before taking that entry, and always release it before
                    // calling user code.
                    state = self.0.lock();
                    state.tasks.restore(id, work);
                    continue;
                }
                self.remove_finished(id, work);
            }
            if count == budget {
                return count;
            }
            state = self.0.lock();
        }
        count
    }

    #[inline]
    fn poll_work(work: &mut Work) -> bool {
        // Acquire preceding wake publications immediately before polling.
        work.signal.queued.swap(false, Ordering::AcqRel);
        if work.signal.status.load(Ordering::Acquire) == ACTIVE {
            let waker = Waker::from(Arc::clone(&work.signal));
            let mut cx = Context::from_waker(&waker);
            match catch_unwind(AssertUnwindSafe(|| work.future.as_mut().poll(&mut cx))) {
                Ok(Poll::Pending) => {}
                Ok(Poll::Ready(())) => work.signal.finish(COMPLETED),
                Err(payload) => {
                    work.signal.finish(PANICKED);
                    drop_panic_payload_guarded(payload);
                }
            }
        }
        work.signal.status.load(Ordering::Acquire) == ACTIVE
    }

    #[inline]
    fn remove_finished(&self, id: TaskId, work: Work) {
        self.0.lock().tasks.release(id);
        isolate(move || drop(work));
    }

    /// Closes admission and releases all owned futures. No user future is
    /// dropped while the queue mutex is held. All pending tasks are marked
    /// cancelled before any of their futures are dropped. A destructor panic
    /// does not interrupt cleanup of any other task.
    pub fn close(&mut self) {
        let tasks = {
            let mut state = self.0.lock();
            state.closed = true;
            state.ready.clear();
            std::mem::take(&mut state.tasks)
        };
        for work in tasks.owned() {
            work.signal.finish(CANCELLED);
        }
        for work in tasks.into_owned() {
            isolate(move || drop(work));
        }
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "tests.rs"]
mod tests;
