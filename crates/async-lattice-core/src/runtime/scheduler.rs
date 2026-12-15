//! Portable cooperative task scheduling, with an explicit single driver.
//!
//! Wakes are coalesced in a FIFO. Once admitted, futures are only polled or
//! destroyed by the owner; cancellation merely queues cleanup.

use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use crate::executor::{BackgroundTask, BoxTask, TaskSpawner};

use super::waker::{drop_panic_payload_guarded, isolate, wake_ref_guarded};

#[path = "scheduler/batch.rs"]
mod batch;
use batch::ReadyBatch;

const ACTIVE: u8 = 0;
const COMPLETED: u8 = 1;
const CANCELLED: u8 = 2;
const PANICKED: u8 = 3;

// A two-entry batch did not repay the fixed stack setup in paired runs.
const BATCH_MIN: usize = 4;

/// Terminal or running state of a scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    /// Scheduled or currently running.
    Active,
    /// Returned normally.
    Completed,
    /// Cancellation requested; the driver will release the future.
    Cancelled,
    /// The future panicked while being polled.
    Panicked,
}

struct Signal {
    id: u64,
    queue: Weak<Queue>,
    status: AtomicU8,
    // True means a ready entry exists or a producer owns its publication.
    queued: AtomicBool,
}

impl Signal {
    #[inline]
    fn schedule(&self) {
        // Every wake participates in the RMW publication order, even when
        // coalesced. The driver acquires the preceding writes when it
        // clears this flag immediately before polling.
        if self.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(queue) = self.queue.upgrade() {
            queue.enqueue(self.id);
        }
    }

    fn finish(&self, status: u8) {
        let _ = self
            .status
            .compare_exchange(ACTIVE, status, Ordering::AcqRel, Ordering::Acquire);
    }
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.schedule();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.schedule();
    }
}

struct Work {
    signal: Arc<Signal>,
    future: BoxTask,
}

struct Entry {
    work: Option<Work>,
}

#[derive(Default)]
struct State {
    next: u64,
    closed: bool,
    tasks: HashMap<u64, Entry>,
    ready: VecDeque<u64>,
}

struct Queue {
    state: Mutex<State>,
    driver: Waker,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enqueue(&self, id: u64) {
        let mut state = self.lock();
        // The producer that changed queued from false to true owns this
        // insertion. A task may have completed before it acquired the lock.
        if !state.tasks.contains_key(&id) {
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
                let id = state.next;
                state.next = id.checked_add(1).expect("task ID space exhausted");
                let signal = Arc::new(Signal {
                    id,
                    queue: Arc::downgrade(&queue),
                    status: AtomicU8::new(ACTIVE),
                    queued: AtomicBool::new(true),
                });
                state.tasks.insert(
                    id,
                    Entry {
                        work: Some(Work {
                            signal: Arc::clone(&signal),
                            future,
                        }),
                    },
                );
                let wake = state.ready.is_empty();
                state.ready.push_back(id);
                drop(state);
                if wake {
                    wake_ref_guarded(&queue.driver);
                }
                return TaskHandle(signal);
            }
        }
        // No driver can own this task. Destroy it outside scheduler locks.
        isolate(move || drop(future));
        TaskHandle(Arc::new(Signal {
            id: 0,
            queue: Weak::new(),
            status: AtomicU8::new(CANCELLED),
            queued: AtomicBool::new(false),
        }))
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
        let mut count = 0;
        while count < budget {
            let mut state = self.0.lock();
            let remaining = budget - count;
            if state.ready.len().min(remaining) >= BATCH_MIN {
                count += self.run_batch(state, remaining);
                continue;
            }

            // Small ready queues and short budgets do not repay batch setup.
            let Some(id) = state.ready.pop_front() else {
                break;
            };
            let work = state
                .tasks
                .get_mut(&id)
                .map(|entry| entry.work.take().expect("single driver owns task"));
            drop(state);
            count += 1;
            let Some(mut work) = work else {
                continue;
            };
            if Self::poll_work(&mut work) {
                self.0
                    .lock()
                    .tasks
                    .get_mut(&id)
                    .expect("driver owns task")
                    .work = Some(work);
            } else {
                self.remove_finished(id, work);
            }
        }
        count
    }

    // Isolate the large stack-owned batch from the singleton hot path.
    // Reuse the lock acquired for the queue-length decision.
    #[inline(never)]
    fn run_batch(&self, state: MutexGuard<'_, State>, budget: usize) -> usize {
        let mut batch = ReadyBatch::take(&self.0, state, budget);
        let mut count = 0;
        while let Some((id, work)) = batch.next() {
            count += 1;
            let Some(mut work) = work else {
                continue;
            };
            if Self::poll_work(&mut work) {
                batch.restore_later(id, work);
            } else {
                self.remove_finished(id, work);
            }
        }
        count
    }

    #[inline]
    fn poll_work(work: &mut Work) -> bool {
        // Clear immediately before this poll, not at batch extraction.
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
    fn remove_finished(&self, id: u64, work: Work) {
        let entry = self.0.lock().tasks.remove(&id);
        drop(entry);
        isolate(move || drop(work));
    }

    /// Closes admission and releases all owned futures. No user future is
    /// dropped while the queue mutex is held. A destructor panic does not
    /// interrupt cleanup of any other task.
    pub fn close(&mut self) {
        let tasks = {
            let mut state = self.0.lock();
            state.closed = true;
            state.ready.clear();
            std::mem::take(&mut state.tasks)
        };
        for work in tasks.values().filter_map(|entry| entry.work.as_ref()) {
            work.signal.finish(CANCELLED);
        }
        for entry in tasks.into_values() {
            if let Some(work) = entry.work {
                isolate(move || drop(work));
            }
        }
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "scheduler/tests.rs"]
mod tests;
