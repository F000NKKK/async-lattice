//! Concurrent completion without an executor dependency.

use std::{
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll},
};

fn poll_slot<T>(
    mut future: Pin<&mut impl Future<Output = T>>,
    output: &mut Option<T>,
    cx: &mut Context<'_>,
) {
    if output.is_none()
        && let Poll::Ready(value) = future.as_mut().poll(cx)
    {
        *output = Some(value);
    }
}

/// Polls two independent futures concurrently in source order. Completed
/// futures are not polled again; their outputs are moved into the result.
/// Cancellation drops both futures and any stored results.
pub async fn join<A, B>(first: impl Future<Output = A>, second: impl Future<Output = B>) -> (A, B) {
    let mut first = crate::pin!(first);
    let mut second = crate::pin!(second);
    let mut a = None;
    let mut b = None;
    poll_fn(|cx| {
        poll_slot(first.as_mut(), &mut a, cx);
        poll_slot(second.as_mut(), &mut b, cx);
        if a.is_some() && b.is_some() {
            Poll::Ready((a.take().unwrap(), b.take().unwrap()))
        } else {
            Poll::Pending
        }
    })
    .await
}

/// Concurrently awaits two fallible futures, returning the first observed
/// error immediately. The first future is polled first on each wake.
/// Both futures and stored outputs are dropped before returning an error.
pub async fn try_join<A, B, E>(
    first: impl Future<Output = Result<A, E>>,
    second: impl Future<Output = Result<B, E>>,
) -> Result<(A, B), E> {
    let mut first = crate::pin!(first);
    let mut second = crate::pin!(second);
    let mut a = None;
    let mut b = None;
    poll_fn(|cx| {
        if a.is_none()
            && let Poll::Ready(result) = first.as_mut().poll(cx)
        {
            match result {
                Ok(value) => a = Some(value),
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
        if b.is_none()
            && let Poll::Ready(result) = second.as_mut().poll(cx)
        {
            match result {
                Ok(value) => b = Some(value),
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
        if a.is_some() && b.is_some() {
            Poll::Ready(Ok((a.take().unwrap(), b.take().unwrap())))
        } else {
            Poll::Pending
        }
    })
    .await
}

/// Awaits two futures concurrently, returning their owned outputs in a tuple.
/// Each expression is evaluated once. This macro does not spawn tasks.
///
/// ```
/// # async fn example() {
/// let (a, b) = async_lattice_core::join!(async { 1 }, async { "two" });
/// assert_eq!((a, b), (1, "two"));
/// # }
/// ```
#[macro_export]
macro_rules! join {
    ($first:expr, $second:expr $(,)?) => {
        $crate::runtime::join::join($first, $second).await
    };
}

/// Awaits two fallible futures concurrently, returning on the first error.
/// Both futures must return Results with the same error type.
///
/// ```
/// # async fn example() {
/// let result = async_lattice_core::try_join!(
///     async { Ok::<_, ()>(1) },
///     async { Ok::<_, ()>(2) },
/// );
/// assert_eq!(result, Ok((1, 2)));
/// # }
/// ```
#[macro_export]
macro_rules! try_join {
    ($first:expr, $second:expr $(,)?) => {
        $crate::runtime::join::try_join($first, $second).await
    };
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        future::{pending, ready},
        task::Waker,
    };

    #[test]
    fn join_preserves_owned_allocations_and_does_not_repoll_ready_future() {
        let polls = Cell::new(0);
        let value = Box::new(7);
        let address = std::ptr::from_ref(value.as_ref());
        let mut slot = Some(value);
        let first = poll_fn(|_| Poll::Ready(slot.take().expect("polled after completion")));
        let second = poll_fn(|cx| {
            polls.set(polls.get() + 1);
            if polls.get() < 3 {
                cx.waker().wake_by_ref();
                Poll::Pending
            } else {
                Poll::Ready(9)
            }
        });
        let (value, other) = crate::testsupport::block_on(join(first, second));
        assert_eq!(std::ptr::from_ref(value.as_ref()), address);
        assert_eq!(other, 9);
        assert_eq!(polls.get(), 3);
    }

    struct Probe<'a>(&'a Cell<usize>);

    impl Drop for Probe<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn try_join_releases_completed_output_on_error() {
        let drops = Cell::new(0);
        let result = crate::testsupport::block_on(try_join(
            ready(Ok(Probe(&drops))),
            ready(Err::<(), _>("failed")),
        ));
        assert!(matches!(result, Err("failed")));
        assert_eq!(drops.get(), 1);
    }

    #[test]
    fn try_join_drops_pending_peer_before_returning() {
        let drops = Cell::new(0);
        let probe = Probe(&drops);
        let first = async move {
            pending::<()>().await;
            drop(probe);
            Ok::<(), &str>(())
        };
        let result = crate::testsupport::block_on(try_join(first, ready(Err::<(), _>("failed"))));
        assert_eq!(result, Err("failed"));
        assert_eq!(drops.get(), 1);
    }

    #[test]
    fn cancellation_drops_stored_result_and_pending_future() {
        let drops = Cell::new(0);
        let probe = Probe(&drops);
        let mut future = Box::pin(join(ready(Probe(&drops)), async move {
            pending::<()>().await;
            drop(probe);
        }));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_pending());
        drop(future);
        assert_eq!(drops.get(), 2);
    }

    #[test]
    fn macros_share_the_same_contract() {
        crate::testsupport::block_on(async {
            let (a, b) = crate::join!(ready(1), ready("b"));
            assert_eq!((a, b), (1, "b"));
            let result = crate::try_join!(ready(Ok::<_, ()>(3)), ready(Ok::<_, ()>(4)));
            assert_eq!(result, Ok((3, 4)));
        });
    }
}
