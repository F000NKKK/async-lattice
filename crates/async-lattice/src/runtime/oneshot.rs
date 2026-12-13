//! Single-result delivery with ownership transfer and executor-neutral wakes.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
};

use super::waker::{drop_guarded, wake_guarded};

struct State<T> {
    value: Option<T>,
    sender_alive: bool,
    receiver_alive: bool,
    waiter: Option<Waker>,
}

struct Shared<T>(Mutex<State<T>>);

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The unique publishing endpoint. Sending consumes this endpoint.
pub struct Sender<T> {
    shared: Option<Arc<Shared<T>>>,
}

/// The unique receiving future. Its output owns the original value.
pub struct Receiver<T> {
    shared: Arc<Shared<T>>,
}

/// The sender was dropped without delivering a value.
#[derive(Debug, PartialEq, Eq)]
pub struct Closed;

impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("oneshot sender closed")
    }
}

impl std::error::Error for Closed {}

/// Creates a one-shot channel with one shared allocation. Neither endpoint
/// nor the payload needs to implement Clone or Copy.
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Shared(Mutex::new(State {
        value: None,
        sender_alive: true,
        receiver_alive: true,
        waiter: None,
    })));
    (
        Sender {
            shared: Some(Arc::clone(&shared)),
        },
        Receiver { shared },
    )
}

impl<T> Sender<T> {
    /// Moves a value to the receiver, or returns it if the receiver closed.
    /// No payload destructor or waker callback executes under the state lock.
    pub fn send(mut self, value: T) -> Result<(), T> {
        let shared = self.shared.take().expect("unique sender");
        let waiter = {
            let mut state = shared.lock();
            state.sender_alive = false;
            if !state.receiver_alive {
                return Err(value);
            }
            state.value = Some(value);
            state.waiter.take()
        };
        if let Some(waiter) = waiter {
            wake_guarded(waiter);
        }
        Ok(())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.take() {
            let waiter = {
                let mut state = shared.lock();
                state.sender_alive = false;
                state.waiter.take()
            };
            if let Some(waiter) = waiter {
                wake_guarded(waiter);
            }
        }
    }
}

impl<T> Future for Receiver<T> {
    type Output = Result<T, Closed>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut candidate = None;
        loop {
            let mut state = self.shared.lock();
            if state.value.is_some() || !state.sender_alive {
                let result = state.value.take().ok_or(Closed);
                state.receiver_alive = false;
                let old = state.waiter.take();
                drop(state);
                if let Some(old) = old {
                    drop_guarded(old);
                }
                if let Some(candidate) = candidate {
                    drop_guarded(candidate);
                }
                return Poll::Ready(result);
            }
            if state
                .waiter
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
                let old = state.waiter.replace(candidate);
                drop(state);
                if let Some(old) = old {
                    drop_guarded(old);
                }
                return Poll::Pending;
            }
            // Clone only when registration changes, outside the state lock.
            drop(state);
            candidate = Some(cx.waker().clone());
        }
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let (value, waiter) = {
            let mut state = self.shared.lock();
            state.receiver_alive = false;
            (state.value.take(), state.waiter.take())
        };
        if let Some(waiter) = waiter {
            drop_guarded(waiter);
        }
        drop(value);
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn moves_payload_without_copying_its_allocation() {
        let (sender, receiver) = channel();
        let value = Box::new([7_u8; 128]);
        let address = value.as_ptr();
        sender.send(value).unwrap();
        let value = crate::testsupport::block_on(receiver).unwrap();
        assert_eq!(address, value.as_ptr());
    }

    #[test]
    fn cancellation_returns_unpublished_payload() {
        let (sender, receiver) = channel();
        drop(receiver);
        let value = Box::new(5);
        let address = std::ptr::from_ref(value.as_ref());
        let returned = sender.send(value).unwrap_err();
        assert_eq!(address, std::ptr::from_ref(returned.as_ref()));
    }

    #[test]
    fn sender_drop_completes_pending_receiver() {
        let (sender, mut receiver) = channel::<()>();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Pin::new(&mut receiver).poll(&mut cx).is_pending());
        drop(sender);
        assert_eq!(
            Pin::new(&mut receiver).poll(&mut cx),
            Poll::Ready(Err(Closed))
        );
    }

    #[test]
    fn unchanged_pending_poll_clones_waker_only_once() {
        static CLONES: AtomicUsize = AtomicUsize::new(0);
        let (sender, mut receiver) = channel();
        let waker = crate::testsupport::clone_counting_waker(&CLONES);
        let mut cx = Context::from_waker(&waker);
        for _ in 0..1024 {
            assert!(Pin::new(&mut receiver).poll(&mut cx).is_pending());
        }
        assert_eq!(CLONES.load(Ordering::SeqCst), 1);
        sender.send(7).unwrap();
        assert_eq!(Pin::new(&mut receiver).poll(&mut cx), Poll::Ready(Ok(7)));
        assert_eq!(CLONES.load(Ordering::SeqCst), 1);
    }
}
