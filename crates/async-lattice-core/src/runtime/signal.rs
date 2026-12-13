//! Repeatable broadcast change notifications for predicate-based waits.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
};

use super::waiters::{WaiterKey, WaiterRegistry, drop_guarded, wake_drained};

#[derive(Default)]
struct State {
    generation: u64,
    waiters: WaiterRegistry,
}

/// Notifies listeners that a separately owned state may have changed.
///
/// Take a listener **before** checking the state, then wait on it if the
/// predicate is still false. A notification between the check and the wait
/// is retained by that listener. Notifications do not accumulate for future
/// listeners; this is neither a semaphore nor a counting channel.
///
/// No worker, timer or runtime is created. Multiple consumers may listen
/// independently, and dropping a listener does not affect the others.
pub struct ChangeSignal {
    state: Arc<Mutex<State>>,
}

impl Default for ChangeSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl ChangeSignal {
    /// Creates a signal with no pending change.
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    /// Snapshots the current generation. Call this before reading the
    /// predicate guarded by the signal.
    pub fn listen(&self) -> ChangeListener {
        let generation = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .generation;
        ChangeListener {
            state: Arc::clone(&self.state),
            generation,
        }
    }

    /// Marks all current listeners ready, leaving later listeners pending.
    ///
    /// Publish the associated state change before calling this method.
    /// No foreign waker is invoked while the state mutex is held.
    /// Notification reuses registry storage rather than creating a new
    /// completion for each generation.
    pub fn notify(&self) {
        let mut batch = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.generation = state.generation.wrapping_add(1);
            let Some(batch) = state.waiters.start_drain() else {
                return;
            };
            batch
        };
        loop {
            wake_drained(&mut batch);
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if !state.waiters.finish_drain(&mut batch) {
                break;
            }
        }
    }
}

/// A snapshot of one notification generation.
///
/// A listener may outlive its signal. It is not automatically notified by
/// dropping the signal; the owner of the predicate controls shutdown.
/// The generation counter wraps after 2^64 notifications.
pub struct ChangeListener {
    state: Arc<Mutex<State>>,
    generation: u64,
}

impl ChangeListener {
    /// Returns whether this generation has been notified.
    pub fn is_notified(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .generation
            != self.generation
    }

    /// Waits until a change is published for this generation.
    /// Dropping this future cancels only its own wait registration.
    pub async fn wait(&self) {
        ListenerWait {
            listener: self,
            key: None,
        }
        .await;
    }
}

struct ListenerWait<'a> {
    listener: &'a ChangeListener,
    key: Option<WaiterKey>,
}

impl Future for ListenerWait<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        let listener = this.listener;
        {
            let mut state = listener
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.generation != listener.generation {
                let old = state.waiters.remove(&mut this.key);
                drop(state);
                if let Some(old) = old {
                    drop_guarded(old);
                }
                return Poll::Ready(());
            }
            if state.waiters.matches(this.key, cx.waker()) {
                return Poll::Pending;
            }
        }
        // Foreign clone callbacks cannot run under the state mutex.
        let waker = cx.waker().clone();
        let mut state = listener
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.generation != listener.generation {
            let old = state.waiters.remove(&mut this.key);
            drop(state);
            drop_guarded(waker);
            if let Some(old) = old {
                drop_guarded(old);
            }
            return Poll::Ready(());
        }
        let old = state.waiters.register(&mut this.key, waker);
        drop(state);
        if let Some(old) = old {
            drop_guarded(old);
        }
        Poll::Pending
    }
}

impl Drop for ListenerWait<'_> {
    fn drop(&mut self) {
        if self.key.is_some() {
            let old = self
                .listener
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .waiters
                .remove(&mut self.key);
            if let Some(old) = old {
                drop_guarded(old);
            }
        }
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "signal/tests.rs"]
mod tests;
