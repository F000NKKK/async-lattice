//! Single-consumer wake registration shared by asynchronous bridges.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Mutex, MutexGuard, PoisonError},
    task::Waker,
};

/// Stores at most one consumer waker. The caller must recheck its readiness
/// condition after registering to avoid a lost wake. Foreign waker clone,
/// drop and wake operations occur outside the slot mutex. Owners must clear
/// obsolete registrations on terminal transitions to break potential cycles.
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

    /// Registers the current consumer. Repeated registration of the same
    /// task neither clones its waker nor replaces the stored owner.
    pub fn register(&self, waker: &Waker) {
        {
            let slot = self.lock();
            if slot.as_ref().is_some_and(|stored| stored.will_wake(waker)) {
                return;
            }
        }
        // Clone only when an independently owned registration is needed.
        // Foreign clone callbacks must never execute under the slot lock.
        self.register_owned(waker.clone());
    }

    /// Transfers an already-owned waker into the slot without cloning it.
    /// A displaced or redundant waker is destroyed outside the mutex.
    pub fn register_owned(&self, waker: Waker) {
        let mut slot = self.lock();
        let unused = match &mut *slot {
            Some(stored) if stored.will_wake(&waker) => Some(waker),
            other => other.replace(waker),
        };
        drop(slot);
        if let Some(unused) = unused {
            drop_guarded(unused);
        }
    }

    /// Removes and returns the registered waker, if any.
    pub fn take(&self) -> Option<Waker> {
        self.lock().take()
    }

    /// Discards the registration without waking it.
    /// Call on cancellation or when readiness makes a pending registration
    /// obsolete, especially if the task can own a reference to its source.
    pub fn clear(&self) {
        if let Some(waker) = self.take() {
            drop_guarded(waker);
        }
    }

    /// Takes and wakes the consumer, isolating a panic from foreign wake code.
    pub fn wake(&self) {
        if let Some(waker) = self.take() {
            wake_guarded(waker);
        }
    }
}

// Foreign wakers can panic with arbitrary payloads, including payloads
// whose destructors panic. Never let those destructors interrupt another
// task's notification or a cleanup path during unwinding.
fn isolate(action: impl FnOnce()) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(action)) {
        std::mem::forget(payload);
    }
}

/// Invokes a foreign waker without propagating its panic.
pub(crate) fn wake_guarded(waker: Waker) {
    isolate(move || waker.wake());
}

/// Drops a foreign waker without propagating its panic.
pub(crate) fn drop_guarded(waker: Waker) {
    isolate(move || drop(waker));
}

#[cfg(all(test, feature = "test-support"))]
#[path = "waker/tests.rs"]
mod tests;
