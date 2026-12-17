use super::{Queue, TaskId};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use std::task::Wake;

pub(super) const ACTIVE: u8 = 0;
pub(super) const COMPLETED: u8 = 1;
pub(super) const CANCELLED: u8 = 2;
pub(super) const PANICKED: u8 = 3;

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

pub(super) struct Signal {
    pub(super) id: TaskId,
    pub(super) queue: Weak<Queue>,
    pub(super) status: AtomicU8,
    // True means a ready entry exists or a producer owns its publication.
    pub(super) queued: AtomicBool,
}

impl Signal {
    #[inline]
    pub(super) fn schedule(&self) {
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

    pub(super) fn finish(&self, status: u8) {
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
