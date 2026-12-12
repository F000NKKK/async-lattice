//! Bounded FIFO between a blocking producer and an asynchronous consumer.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
};

use super::waker::{drop_guarded, wake_guarded};

struct State<T> {
    queue: VecDeque<T>,
    sender_alive: bool,
    receiver_alive: bool,
    consumer: Option<Waker>,
    blocked_senders: usize,
}

struct Shared<T> {
    capacity: usize,
    state: Mutex<State<T>>,
    space: Condvar,
}

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Nonblocking send failure. Both variants return the original item.
#[derive(Debug, PartialEq, Eq)]
pub enum TrySendError<T> {
    /// The queue is at capacity.
    Full(T),
    /// The receiver has closed.
    Disconnected(T),
}

/// A single logical producer. Sending can block only via the explicit
/// [`send_blocking`](Self::send_blocking) method.
pub struct Sender<T> {
    shared: Arc<Shared<T>>,
}

/// A single asynchronous consumer. Polling never waits for a producer.
pub struct Receiver<T> {
    shared: Arc<Shared<T>>,
}

/// Creates a FIFO with an exact positive capacity.
///
/// The caller owns any worker thread. This primitive does not create one.
/// # Panics
///
/// Panics if `capacity` is zero.
pub fn bounded<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0, "FIFO capacity must be positive");
    let shared = Arc::new(Shared {
        capacity,
        state: Mutex::new(State {
            queue: VecDeque::new(),
            sender_alive: true,
            receiver_alive: true,
            consumer: None,
            blocked_senders: 0,
        }),
        space: Condvar::new(),
    });
    (
        Sender {
            shared: Arc::clone(&shared),
        },
        Receiver { shared },
    )
}

impl<T> Sender<T> {
    /// Attempts to enqueue without waiting for capacity.
    pub fn try_send(&self, item: T) -> Result<(), TrySendError<T>> {
        let mut state = self.shared.lock();
        if !state.receiver_alive {
            return Err(TrySendError::Disconnected(item));
        }
        if state.queue.len() == self.shared.capacity {
            return Err(TrySendError::Full(item));
        }
        state.queue.push_back(item);
        let consumer = state.consumer.take();
        drop(state);
        if let Some(consumer) = consumer {
            wake_guarded(consumer);
        }
        Ok(())
    }

    /// Enqueues an item, blocking the calling thread only while the queue is
    /// full. Closing the receiver wakes the producer and returns its item.
    ///
    /// Call this only on a blocking worker, not an async executor thread.
    pub fn send_blocking(&self, item: T) -> Result<(), T> {
        let mut state = self.shared.lock();
        while state.receiver_alive && state.queue.len() == self.shared.capacity {
            state.blocked_senders += 1;
            state = self
                .shared
                .space
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            state.blocked_senders -= 1;
        }
        if !state.receiver_alive {
            return Err(item);
        }
        state.queue.push_back(item);
        let consumer = state.consumer.take();
        drop(state);
        if let Some(consumer) = consumer {
            wake_guarded(consumer);
        }
        Ok(())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let consumer = {
            let mut state = self.shared.lock();
            state.sender_alive = false;
            state.consumer.take()
        };
        if let Some(consumer) = consumer {
            wake_guarded(consumer);
        }
    }
}

impl<T> Receiver<T> {
    /// Polls one item. Queued items are delivered before end-of-stream
    /// following sender drop.
    pub fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut candidate = None;
        loop {
            let mut state = self.shared.lock();
            if let Some(item) = state.queue.pop_front() {
                let consumer = state.consumer.take();
                let blocked = state.blocked_senders != 0;
                drop(state);
                // No condition-variable operation on the uncontended path.
                if blocked {
                    self.shared.space.notify_one();
                }
                if let Some(consumer) = consumer {
                    drop_guarded(consumer);
                }
                if let Some(candidate) = candidate {
                    drop_guarded(candidate);
                }
                return Poll::Ready(Some(item));
            }
            if !state.sender_alive || !state.receiver_alive {
                let consumer = state.consumer.take();
                let queue = std::mem::take(&mut state.queue);
                drop(state);
                if let Some(consumer) = consumer {
                    drop_guarded(consumer);
                }
                if let Some(candidate) = candidate {
                    drop_guarded(candidate);
                }
                drop(queue);
                return Poll::Ready(None);
            }
            if state
                .consumer
                .as_ref()
                .is_some_and(|stored| stored.will_wake(cx.waker()))
            {
                drop(state);
                if let Some(candidate) = candidate {
                    drop_guarded(candidate);
                }
                return Poll::Pending;
            }
            if let Some(candidate) = candidate {
                let previous = state.consumer.replace(candidate);
                drop(state);
                if let Some(previous) = previous {
                    drop_guarded(previous);
                }
                return Poll::Pending;
            }
            // Clone only outside the queue lock, then recheck readiness.
            drop(state);
            candidate = Some(cx.waker().clone());
        }
    }

    /// Disconnects the producer and discards buffered items. Idempotent.
    /// The blocked producer is released before queued values are dropped.
    pub fn close(&mut self) {
        let (discarded, consumer, blocked) = {
            let mut state = self.shared.lock();
            state.receiver_alive = false;
            (
                std::mem::take(&mut state.queue),
                state.consumer.take(),
                state.blocked_senders != 0,
            )
        };
        if blocked {
            self.shared.space.notify_all();
        }
        if let Some(consumer) = consumer {
            wake_guarded(consumer);
        }
        drop(discarded);
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "fifo/tests.rs"]
mod tests;
