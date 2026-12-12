//! One-shot broadcast completion, independent of the executor.

use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Mutex, OnceLock, PoisonError},
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct Waiters {
    next: usize,
    entries: BTreeMap<usize, Waker>,
}

/// A value published once and observed by any number of independent waiters.
///
/// Publication is permanent: late waiters are immediately ready. Dropping
/// a pending wait unregisters only that waiter, not the shared completion.
/// No task or thread is spawned.
pub struct Completion<T> {
    value: OnceLock<T>,
    waiters: Mutex<Waiters>,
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
            waiters: Mutex::new(Waiters::default()),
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
        let entries = {
            let mut waiters = self.waiters.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut waiters.entries)
        };
        for (_, waker) in entries {
            // A foreign waker must not prevent other waiters from waking.
            if let Err(payload) =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker.wake()))
            {
                // A custom panic payload can itself panic on drop.
                std::mem::forget(payload);
            }
        }
        Ok(())
    }

    /// Creates a cancellation-safe future for this completion's value.
    pub fn wait(&self) -> Wait<'_, T> {
        Wait {
            completion: self,
            id: None,
        }
    }
}

/// A single independent waiter, removed from registration when dropped.
pub struct Wait<'a, T> {
    completion: &'a Completion<T>,
    id: Option<usize>,
}

impl<'a, T> Future for Wait<'a, T> {
    type Output = &'a T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if let Some(value) = this.completion.get() {
            return Poll::Ready(value);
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
            drop(waker);
            return Poll::Ready(value);
        }
        let id = *this.id.get_or_insert_with(|| {
            let id = waiters.next;
            waiters.next = waiters.next.checked_add(1).expect("waiter ID exhausted");
            id
        });
        let old = waiters.entries.insert(id, waker);
        drop(waiters);
        drop(old);
        Poll::Pending
    }
}

impl<T> Drop for Wait<'_, T> {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let old = self
                .completion
                .waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entries
                .remove(&id);
            drop(old);
        }
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "completion/tests.rs"]
mod tests;
