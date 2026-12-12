//! Bounded FIFO between a blocking producer and an asynchronous consumer.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll},
};

use super::waker::WakerSlot;

struct State<T> {
    queue: VecDeque<T>,
    sender_alive: bool,
    receiver_alive: bool,
}

struct Shared<T> {
    capacity: usize,
    state: Mutex<State<T>>,
    space: Condvar,
    consumer: WakerSlot,
}

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn receive(&self) -> Poll<Option<T>> {
        let mut state = self.lock();
        if let Some(item) = state.queue.pop_front() {
            drop(state);
            self.space.notify_one();
            Poll::Ready(Some(item))
        } else if !state.sender_alive || !state.receiver_alive {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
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
        }),
        space: Condvar::new(),
        consumer: WakerSlot::new(),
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
        drop(state);
        self.shared.consumer.wake();
        Ok(())
    }

    /// Enqueues an item, blocking the calling thread only while the queue is
    /// full. Closing the receiver wakes the producer and returns its item.
    ///
    /// Call this only on a blocking worker, not an async executor thread.
    pub fn send_blocking(&self, item: T) -> Result<(), T> {
        let mut state = self.shared.lock();
        while state.receiver_alive && state.queue.len() == self.shared.capacity {
            state = self
                .shared
                .space
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if !state.receiver_alive {
            return Err(item);
        }
        state.queue.push_back(item);
        drop(state);
        self.shared.consumer.wake();
        Ok(())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.shared.lock().sender_alive = false;
        self.shared.consumer.wake();
    }
}

impl<T> Receiver<T> {
    /// Polls one item. Queued items are delivered before end-of-stream
    /// following sender drop.
    pub fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let result = self.shared.receive();
        if result.is_ready() {
            if let Some(waker) = self.shared.consumer.take() {
                super::waker::drop_guarded(waker);
            }
            return result;
        }
        // Register, then recheck: a send between the first check and
        // registration cannot strand the consumer.
        self.shared.consumer.register(cx.waker());
        let result = self.shared.receive();
        if result.is_ready() && let Some(waker) = self.shared.consumer.take() {
            super::waker::drop_guarded(waker);
        }
        result
    }

    /// Disconnects the producer and discards buffered items. Idempotent.
    /// The blocked producer is released before queued values are dropped.
    pub fn close(&mut self) {
        let discarded = {
            let mut state = self.shared.lock();
            state.receiver_alive = false;
            std::mem::take(&mut state.queue)
        };
        self.shared.space.notify_all();
        self.shared.consumer.wake();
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
