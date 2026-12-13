//! Bounded FIFO between a blocking producer and an asynchronous consumer.

use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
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

/// A single logical producer, which may be shared by reference across tasks.
/// Sending can block only via the explicit
/// [`send_blocking`](Self::send_blocking) method.
pub struct Sender<T> {
    shared: Arc<Shared<T>>,
}

/// Nonblocking receive failure.
#[derive(Debug, PartialEq, Eq)]
pub enum TryRecvError {
    /// No item is currently queued.
    Empty,
    /// The producer is gone and the queue has drained.
    Disconnected,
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
    /// Removes the next item without registering a waker or waiting for it.
    /// Queued values are moved, including after the producer disconnects.
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        let (result, consumer, blocked, discarded) = {
            let mut state = self.shared.lock();
            if let Some(item) = state.queue.pop_front() {
                (
                    Ok(item),
                    state.consumer.take(),
                    state.blocked_senders != 0,
                    None,
                )
            } else if !state.sender_alive || !state.receiver_alive {
                (
                    Err(TryRecvError::Disconnected),
                    state.consumer.take(),
                    false,
                    Some(std::mem::take(&mut state.queue)),
                )
            } else {
                return Err(TryRecvError::Empty);
            }
        };
        if blocked {
            self.shared.space.notify_one();
        }
        if let Some(consumer) = consumer {
            drop_guarded(consumer);
        }
        drop(discarded);
        result
    }

    /// Waits asynchronously for the next item or end-of-stream.
    /// Cancelling the future clears its wake registration without removing
    /// any queued value.
    pub fn recv(&mut self) -> Recv<'_, T> {
        Recv { receiver: self }
    }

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

/// A borrowed, cancellation-safe receive future.
pub struct Recv<'a, T> {
    receiver: &'a mut Receiver<T>,
}

impl<T> Future for Recv<'_, T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.get_mut().receiver.poll_recv(cx)
    }
}

impl<T> Drop for Recv<'_, T> {
    fn drop(&mut self) {
        let consumer = self.receiver.shared.lock().consumer.take();
        if let Some(consumer) = consumer {
            drop_guarded(consumer);
        }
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
