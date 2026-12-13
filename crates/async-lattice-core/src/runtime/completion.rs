//! One-shot broadcast completion, independent of the executor.

use std::{
    future::Future,
    pin::Pin,
    sync::{Mutex, OnceLock, PoisonError},
    task::{Context, Poll},
};

use super::waiters::{WaiterKey, WaiterRegistry, drop_guarded, wake_drained};

/// A value published once and observed by any number of independent waiters.
///
/// Publication is permanent: late waiters are immediately ready. Dropping
/// a pending wait unregisters only that waiter, not the shared completion.
/// No task or thread is spawned.
pub struct Completion<T> {
    value: OnceLock<T>,
    waiters: Mutex<WaiterRegistry>,
}

impl<T> Default for Completion<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Completion<T> {
    /// Creates an unpublished completion.
    pub fn new() -> Self {
        Self {
            value: OnceLock::new(),
            waiters: Mutex::new(WaiterRegistry::new()),
        }
    }

    /// Returns the published value, if available.
    pub fn get(&self) -> Option<&T> {
        self.value.get()
    }

    /// Publishes the value and wakes all current waiters. If already
    /// published, returns the rejected value without replacing the first.
    pub fn complete(&self, value: T) -> Result<(), T> {
        self.value.set(value)?;
        // Once the value is visible, no new waiter can register. A waiter
        // that passed its initial check must recheck under this same lock.
        let mut waiters = {
            let mut registered = self.waiters.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *registered)
        };
        if let Some(mut drained) = waiters.start_drain() {
            wake_drained(&mut drained);
            let again = waiters.finish_drain(&mut drained);
            debug_assert!(!again);
        }
        // The detached registry and its buffers are freed here: a completed
        // value cannot register new waiters.
        Ok(())
    }

    /// Creates a cancellation-safe future for this completion's value.
    pub fn wait(&self) -> Wait<'_, T> {
        Wait {
            completion: self,
            key: None,
        }
    }
}

/// A single independent waiter, removed from registration when dropped.
pub struct Wait<'a, T> {
    completion: &'a Completion<T>,
    key: Option<WaiterKey>,
}

impl<'a, T> Future for Wait<'a, T> {
    type Output = &'a T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if let Some(value) = this.completion.get() {
            return Poll::Ready(value);
        }
        // A repeated poll of the same task only needs a borrowed comparison.
        if this.key.is_some() {
            let waiters = this
                .completion
                .waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(value) = this.completion.get() {
                return Poll::Ready(value);
            }
            if waiters.matches(this.key, cx.waker()) {
                return Poll::Pending;
            }
        }
        // Cloning a foreign waker may run arbitrary code. Recheck after it.
        let waker = cx.waker().clone();
        let mut waiters = this
            .completion
            .waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = this.completion.get() {
            drop(waiters);
            drop_guarded(waker);
            return Poll::Ready(value);
        }
        let old = waiters.register(&mut this.key, waker);
        drop(waiters);
        if let Some(old) = old {
            drop_guarded(old);
        }
        Poll::Pending
    }
}

impl<T> Drop for Wait<'_, T> {
    fn drop(&mut self) {
        if self.key.is_some() {
            let old = self
                .completion
                .waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&mut self.key);
            if let Some(old) = old {
                drop_guarded(old);
            }
        }
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "completion/tests.rs"]
mod tests;
