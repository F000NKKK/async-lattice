//! Runtime-independent readiness and retry contracts for nonblocking I/O.

use std::{
    future::{Future, poll_fn},
    io,
    task::Poll,
};

const RETRIES_PER_TURN: usize = 64;

/// Direction of an I/O readiness notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interest {
    /// A read or accept may make progress.
    Read,
    /// A write or connect may make progress.
    Write,
}

/// A registered nonblocking source. Notifications may be spurious.
/// Implementations must not lose readiness between WouldBlock and waiting.
/// Dropping the readiness future releases its waiter registration.
/// At most one waiter per direction is required; overlap must fail explicitly.
pub trait ReadySource: Send + Sync {
    /// Waits until the source may make progress in the requested direction.
    fn ready(&self, interest: Interest) -> impl Future<Output = io::Result<()>> + Send + '_;
}

/// Retries a nonblocking syscall on readiness. The operation must return
/// WouldBlock without consuming data or changing caller-visible buffer length.
/// Interruptions are retried; all other errors propagate unchanged.
/// Long runs of interruptions or immediately stale readiness yield to the
/// executor before trying again, without changing the operation's result.
pub async fn retry_io<T>(
    source: &impl ReadySource,
    interest: Interest,
    mut operation: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut retries = 0;
    loop {
        match operation() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                source.ready(interest).await?;
            }
            result => return result,
        }
        retries += 1;
        if retries == RETRIES_PER_TURN {
            retries = 0;
            let mut yielded = false;
            poll_fn(|cx| {
                if std::mem::replace(&mut yielded, true) {
                    Poll::Ready(())
                } else {
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            })
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        future::{pending, ready},
        pin::pin,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::{Context, Poll, Wake, Waker},
    };

    struct ReadyCounter(AtomicUsize);
    impl ReadySource for ReadyCounter {
        async fn ready(&self, _: Interest) -> io::Result<()> {
            self.0.fetch_add(1, Ordering::Relaxed);
            ready(Ok(())).await
        }
    }

    #[derive(Default)]
    struct WakeCounter(AtomicUsize);

    impl Wake for WakeCounter {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn immediate_readiness_and_interruptions_cannot_monopolize_one_poll() {
        let source = ReadyCounter(AtomicUsize::new(0));
        let wake = Arc::new(WakeCounter::default());
        let waker = Waker::from(Arc::clone(&wake));
        let mut cx = Context::from_waker(&waker);
        let attempts = Cell::new(0);
        let mut future = pin!(retry_io(&source, Interest::Read, || {
            let i = attempts.get();
            attempts.set(i + 1);
            if i == 150 {
                Ok(42)
            } else if i % 2 == 0 {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Err(io::ErrorKind::WouldBlock.into())
            }
        }));
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert_eq!(attempts.get(), 64);
        assert_eq!(source.0.load(Ordering::Relaxed), 32);
        assert_eq!(wake.0.load(Ordering::Relaxed), 1);
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert_eq!(attempts.get(), 128);
        let Poll::Ready(Ok(42)) = future.as_mut().poll(&mut cx) else {
            panic!("retry did not return the original result");
        };
        assert_eq!(attempts.get(), 151);
        assert_eq!(source.0.load(Ordering::Relaxed), 75);
        assert_eq!(wake.0.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn actual_pending_registration_can_be_cancelled_without_self_wake() {
        struct Waiting(AtomicUsize);
        struct Guard<'a>(&'a AtomicUsize);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        impl ReadySource for Waiting {
            async fn ready(&self, _: Interest) -> io::Result<()> {
                self.0.fetch_add(1, Ordering::Relaxed);
                let _guard = Guard(&self.0);
                pending().await
            }
        }
        let source = Waiting(AtomicUsize::new(0));
        let wake = Arc::new(WakeCounter::default());
        let waker = Waker::from(Arc::clone(&wake));
        let mut cx = Context::from_waker(&waker);
        let op = || Err::<usize, _>(io::ErrorKind::WouldBlock.into());
        let mut future = Box::pin(retry_io(&source, Interest::Write, op));
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert_eq!(source.0.load(Ordering::Relaxed), 1);
        assert_eq!(wake.0.load(Ordering::Relaxed), 0);
        drop(future);
        assert_eq!(source.0.load(Ordering::Relaxed), 0);
    }
}
