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
        atomic::{AtomicU8, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use crate::executor::{BackgroundTask, BoxTask, TaskSpawner};

use super::waker::{drop_panic_payload_guarded, isolate, wake_ref_guarded};

const ACTIVE: u8 = 0;
const COMPLETED: u8 = 1;
const CANCELLED: u8 = 2;
const PANICKED: u8 = 3;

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
}

impl Signal {
    fn schedule(&self) {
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

struct Entry {
    signal: Arc<Signal>,
    future: Option<BoxTask>,
    queued: bool,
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
        let Some(entry) = state.tasks.get_mut(&id) else {
            return;
        };
        if entry.queued {
            return;
        }
        entry.queued = true;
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
                });
                state.tasks.insert(
                    id,
                    Entry {
                        signal: Arc::clone(&signal),
                        future: Some(future),
                        queued: true,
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
            let work = {
                let mut state = self.0.lock();
                let Some(id) = state.ready.pop_front() else {
                    break;
                };
                state.tasks.get_mut(&id).map(|entry| {
                    entry.queued = false;
                    (
                        id,
                        Arc::clone(&entry.signal),
                        entry.future.take().expect("single driver owns task"),
                    )
                })
            };
            // Count stale queue entries too, so cleanup remains bounded.
            count += 1;
            let Some((id, signal, mut future)) = work else {
                continue;
            };
            if signal.status.load(Ordering::Acquire) == ACTIVE {
                let waker = Waker::from(Arc::clone(&signal));
                let mut cx = Context::from_waker(&waker);
                match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(&mut cx))) {
                    Ok(Poll::Pending) => {}
                    Ok(Poll::Ready(())) => signal.finish(COMPLETED),
                    Err(payload) => {
                        signal.finish(PANICKED);
                        drop_panic_payload_guarded(payload);
                    }
                }
            }
            if signal.status.load(Ordering::Acquire) == ACTIVE {
                self.0
                    .lock()
                    .tasks
                    .get_mut(&id)
                    .expect("driver owns task")
                    .future = Some(future);
            } else {
                let entry = self.0.lock().tasks.remove(&id);
                drop(entry);
                isolate(move || drop(future));
            }
        }
        count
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
        for entry in tasks.values() {
            entry.signal.finish(CANCELLED);
        }
        for entry in tasks.into_values() {
            if let Some(future) = entry.future {
                isolate(move || drop(future));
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
