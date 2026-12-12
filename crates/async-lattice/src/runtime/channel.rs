//! Bounded, executor-neutral event channels with overflow resynchronization.
//!
//! The queue holds at most `capacity` ordinary items plus one pending
//! resynchronization marker. Sender and receiver have one logical owner each;
//! the sender may be shared through `Arc`. No runtime or background worker
//! is created. The caller supplies its own event and error types.

use std::{
    collections::VecDeque,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

/// Producer of ordered events and terminal errors.
pub struct Sender<E, F> {
    state: Arc<Mutex<Channel<E>>>,
    terminal_error: Arc<Mutex<Option<F>>>,
    capacity: usize,
    panic_error: fn() -> F,
}

/// Single consumer of events and terminal errors.
pub struct Receiver<E, F> {
    state: Arc<Mutex<Channel<E>>>,
    terminal_error: Arc<Mutex<Option<F>>>,
}

struct Channel<E> {
    queue: VecDeque<E>,
    sender_alive: bool,
    receiver_alive: bool,
    pending_resync: Option<E>,
    generating_resync: bool,
    waker: Option<Waker>,
}

/// Creates a bounded channel. A zero capacity retains only the resync marker.
/// If an overflow marker factory panics, the channel closes with the error
/// produced by `panic_error` and resumes the original panic. The error
/// factory must not panic.
pub fn bounded_resync<E, F>(
    capacity: usize,
    panic_error: fn() -> F,
) -> (Sender<E, F>, Receiver<E, F>) {
    let state = Arc::new(Mutex::new(Channel {
        queue: VecDeque::new(),
        sender_alive: true,
        receiver_alive: true,
        pending_resync: None,
        generating_resync: false,
        waker: None,
    }));
    let terminal_error = Arc::new(Mutex::new(None));
    (
        Sender {
            state: Arc::clone(&state),
            terminal_error: Arc::clone(&terminal_error),
            capacity,
            panic_error,
        },
        Receiver {
            state,
            terminal_error,
        },
    )
}

impl<E, F> Receiver<E, F> {
    /// Polls the next item, draining queued events, the pending marker and
    /// finally any terminal error before returning end-of-stream.
    pub fn poll_recv(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<E, F>>> {
        let mut next_waker = None;
        loop {
            let mut state = self.state.lock().expect("event channel poisoned");
            let event = state
                .queue
                .pop_front()
                .or_else(|| state.pending_resync.take());
            if let Some(event) = event {
                let old = state.waker.take();
                drop(state);
                discard_waker(old);
                discard_waker(next_waker);
                return Poll::Ready(Some(Ok(event)));
            }
            if !state.sender_alive {
                let old = state.waker.take();
                drop(state);
                discard_waker(old);
                discard_waker(next_waker);
                return Poll::Ready(
                    self.terminal_error
                        .lock()
                        .expect("async event sender poisoned")
                        .take()
                        .map(Err),
                );
            }
            if state
                .waker
                .as_ref()
                .is_some_and(|w| w.will_wake(cx.waker()))
            {
                drop(state);
                discard_waker(next_waker);
                return Poll::Pending;
            }
            if let Some(waker) = next_waker.take() {
                let old = state.waker.replace(waker);
                drop(state);
                discard_waker(old);
                return Poll::Pending;
            }
            // Clone outside the lock and recheck readiness before installing
            // the waker, so a concurrent send cannot be lost.
            drop(state);
            next_waker = Some(cx.waker().clone());
        }
    }
}

impl<E, F> Sender<E, F> {
    /// Enqueues an event without waiting for capacity. Overflow coalesces
    /// events into one ordered resync marker, even if no later event arrives.
    /// Returns false if the receiver has disconnected or the sender closed.
    pub fn send(&self, event: E, resync: impl FnOnce() -> E) -> bool {
        let mut state = self.state.lock().expect("event channel poisoned");
        if !state.receiver_alive || !state.sender_alive {
            return false;
        }
        if state.generating_resync {
            return true;
        }
        if let Some(marker) = state.pending_resync.take() {
            if state.queue.len() == self.capacity {
                state.pending_resync = Some(marker);
                return true;
            }
            state.queue.push_back(marker);
        }
        if state.queue.len() == self.capacity {
            state.generating_resync = true;
            drop(state);
            let marker = std::panic::catch_unwind(std::panic::AssertUnwindSafe(resync));
            let mut state = self.state.lock().expect("event channel poisoned");
            match marker {
                Ok(marker) => {
                    state.generating_resync = false;
                    if !state.receiver_alive {
                        return false;
                    }
                    state.pending_resync = Some(marker);
                }
                Err(panic) => {
                    // The error factory must be evaluated outside channel locks.
                    drop(state);
                    let error = (self.panic_error)();
                    let mut state = self.state.lock().expect("event channel poisoned");
                    state.generating_resync = false;
                    state.sender_alive = false;
                    if !state.receiver_alive {
                        // Receiver drop already detached its buffered values.
                        // Do not publish a new error into the orphaned channel.
                        drop(state);
                        drop(error);
                        std::panic::resume_unwind(panic);
                    }
                    let old = self
                        .terminal_error
                        .lock()
                        .expect("async event sender poisoned")
                        .replace(error);
                    let waker = state.waker.take();
                    drop(state);
                    drop(old);
                    if let Some(waker) = waker {
                        super::waker::wake_guarded(waker);
                    }
                    std::panic::resume_unwind(panic);
                }
            }
            let waker = state.waker.take();
            drop(state);
            if let Some(waker) = waker {
                super::waker::wake_guarded(waker);
            }
            return true;
        }
        state.queue.push_back(event);
        let waker = state.waker.take();
        drop(state);
        if let Some(waker) = waker {
            super::waker::wake_guarded(waker);
        }
        true
    }

    /// Records a terminal error delivered after sender closure and queue
    /// drain. A later error replaces the previous one.
    pub fn send_error(&self, error: F) -> bool {
        let state = self.state.lock().expect("event channel poisoned");
        if !state.receiver_alive || !state.sender_alive {
            return false;
        }
        // Keep closure and error publication ordered with the sender state.
        // On poisoning, release the state guard before propagating the panic.
        let mut terminal = match self.terminal_error.lock() {
            Ok(terminal) => terminal,
            Err(poisoned) => {
                drop(state);
                drop(poisoned);
                panic!("async event sender poisoned");
            }
        };
        let old = terminal.replace(error);
        drop(terminal);
        drop(state);
        drop(old);
        true
    }
}

impl<E, F> Drop for Sender<E, F> {
    fn drop(&mut self) {
        let mut state = self.state.lock().expect("event channel poisoned");
        state.sender_alive = false;
        let waker = state.waker.take();
        drop(state);
        if let Some(waker) = waker {
            super::waker::wake_guarded(waker);
        }
    }
}

impl<E, F> Drop for Receiver<E, F> {
    fn drop(&mut self) {
        let (queued, marker, error, waker) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.receiver_alive = false;
            let error = self
                .terminal_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            (
                std::mem::take(&mut state.queue),
                state.pending_resync.take(),
                error,
                state.waker.take(),
            )
        };
        // No application destructor may run under either channel lock.
        // Release all retained resources even while the sender stays alive.
        discard_waker(waker);
        drop((queued, marker, error));
    }
}

fn discard_waker(waker: Option<Waker>) {
    if let Some(waker) = waker {
        super::waker::drop_guarded(waker);
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "channel/tests.rs"]
mod tests;
