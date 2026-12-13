//! Allocation-free, executor-neutral future composition.

use std::{future::Future, task::Poll};

/// The winning result of a two-future race.
#[derive(Debug, PartialEq, Eq)]
pub enum Either<A, B> {
    /// The first future completed.
    First(A),
    /// The second future completed.
    Second(B),
}

/// Polls the first future before the second on each wake. Returns the first
/// ready output, moving it without cloning. The losing future is dropped
/// before this function returns; cancelling the race drops both futures.
/// No task, timer, thread or heap allocation is created by the combinator.
pub async fn race<A, B>(
    first: impl Future<Output = A>,
    second: impl Future<Output = B>,
) -> Either<A, B> {
    let mut first = std::pin::pin!(first);
    let mut second = std::pin::pin!(second);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = first.as_mut().poll(cx) {
            return Poll::Ready(Either::First(value));
        }
        if let Poll::Ready(value) = second.as_mut().poll(cx) {
            return Poll::Ready(Either::Second(value));
        }
        Poll::Pending
    })
    .await
}

/// Waits for either of two futures, with priority given to the first branch.
///
/// Both future expressions are evaluated once, in source order. The losing
/// future is dropped before either handler runs. Outputs are moved, not
/// cloned. This macro does not allocate or spawn tasks.
///
/// Use inside an async context. Patterns must be irrefutable.
///
/// ```
/// # async fn example() {
/// let value = async_lattice::select! {
///     first = async { 7 } => first + 1,
///     second = std::future::pending::<i32>() => second,
/// };
/// assert_eq!(value, 8);
/// # }
/// ```
#[macro_export]
macro_rules! select {
    ($first:pat = $first_future:expr => $first_body:expr,
     $second:pat = $second_future:expr => $second_body:expr $(,)?) => {{
        match $crate::runtime::race::race($first_future, $second_future).await {
            $crate::runtime::race::Either::First($first) => $first_body,
            $crate::runtime::race::Either::Second($second) => $second_body,
        }
    }};
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use std::{
        future::{pending, ready},
        task::{Context, Waker},
    };

    #[test]
    fn first_ready_wins_and_second_can_win_when_first_is_pending() {
        assert_eq!(
            crate::testsupport::block_on(race(ready(1), ready(2))),
            Either::First(1)
        );
        assert_eq!(
            crate::testsupport::block_on(race(pending::<()>(), ready(2))),
            Either::Second(2)
        );
    }

    #[test]
    fn select_evaluates_futures_once_and_moves_the_winner() {
        let evaluations = std::cell::Cell::new(0);
        let value = Box::new(7);
        let address = std::ptr::from_ref(value.as_ref());
        let result = crate::testsupport::block_on(async {
            crate::select! {
                first = {
                    evaluations.set(evaluations.get() + 1);
                    ready(value)
                } => first,
                second = {
                    evaluations.set(evaluations.get() + 1);
                    pending::<Box<i32>>()
                } => second,
            }
        });
        assert_eq!(evaluations.get(), 2);
        assert_eq!(std::ptr::from_ref(result.as_ref()), address);
    }

    #[test]
    fn select_drops_loser_before_running_handler() {
        struct Probe<'a>(&'a std::cell::Cell<bool>);
        impl Drop for Probe<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let dropped = std::cell::Cell::new(false);
        let probe = Probe(&dropped);
        crate::testsupport::block_on(async {
            crate::select! {
                () = ready(()) => assert!(dropped.get()),
                () = async move {
                    pending::<()>().await;
                    drop(probe);
                } => unreachable!(),
            }
        });
    }

    #[test]
    fn loser_and_cancelled_futures_release_owned_resources() {
        struct Probe<'a>(&'a std::cell::Cell<usize>);
        impl Drop for Probe<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let drops = std::cell::Cell::new(0);
        let probe = Probe(&drops);
        let loser = async move {
            pending::<()>().await;
            drop(probe);
        };
        assert_eq!(
            crate::testsupport::block_on(race(ready(7), loser)),
            Either::First(7)
        );
        assert_eq!(drops.get(), 1);

        let a = Probe(&drops);
        let b = Probe(&drops);
        let mut future = Box::pin(race(
            async move {
                pending::<()>().await;
                drop(a);
            },
            async move {
                pending::<()>().await;
                drop(b);
            },
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_pending());
        drop(future);
        assert_eq!(drops.get(), 3);
    }
}
