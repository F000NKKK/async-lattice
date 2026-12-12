//! Single-consumer wake registration shared by asynchronous bridges.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Mutex, MutexGuard, PoisonError},
    task::Waker,
};

/// Stores at most one consumer waker. The caller must recheck its readiness
/// condition after registering to avoid a lost wake. Foreign waker clone,
/// drop and wake operations occur outside the slot mutex.
pub struct WakerSlot(Mutex<Option<Waker>>);

impl Default for WakerSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl WakerSlot {
    /// Creates an empty slot and eagerly initializes its platform mutex.
    pub fn new() -> Self {
        let this = Self(Mutex::new(None));
        drop(this.lock());
        this
    }

    fn lock(&self) -> MutexGuard<'_, Option<Waker>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers the current consumer. A previous waker is replaced only
    /// if it would wake a different task.
    pub fn register(&self, waker: &Waker) {
        let waker = waker.clone();
        let mut slot = self.lock();
        let unused = match &mut *slot {
            Some(stored) if stored.will_wake(&waker) => Some(waker),
            other => other.replace(waker),
        };
        drop(slot);
        drop(unused);
    }

    /// Removes and returns the registered waker, if any.
    pub fn take(&self) -> Option<Waker> {
        self.lock().take()
    }

    /// Takes and wakes the consumer, isolating a panic from foreign wake code.
    pub fn wake(&self) {
        if let Some(waker) = self.take() {
            let _ = catch_unwind(AssertUnwindSafe(move || waker.wake()));
        }
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "waker/tests.rs"]
mod tests;
