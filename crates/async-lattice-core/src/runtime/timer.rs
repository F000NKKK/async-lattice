//! Runtime-neutral deadline helpers built on the executor's timer.
//!
//! [`Sleep`] wraps a timer future supplied by the application's
//! [`BackgroundExecutor`], and [`timeout`] races any future against it. Neither
//! types nor functions here reference a scheduler crate: the only source of
//! time is [`BackgroundExecutor::sleep`], supplied by the native runtime
//! or a deterministic test clock.
//!
//! # Determinism
//!
//! Tests should not rely on wall-clock timing. Supply an executor whose
//! [`BackgroundExecutor::sleep`] resolves from a controllable clock, then read
//! the requested durations to drive the deadline. The [`timeout`] helper polls
//! the user future before the timer on every wake-up, so a future that is
//! already ready wins even when the deadline is zero.
//!
//! [`BackgroundExecutor`]: crate::executor::BackgroundExecutor
//! [`BackgroundExecutor::sleep`]: crate::executor::BackgroundExecutor::sleep
//!
//! # Examples
//!
//! ```
//! use std::{
//!     future::{Future, pending},
//!     pin::Pin,
//!     task::{Context, Poll},
//!     time::{Duration, Instant},
//! };
//!
//! use async_lattice_core::{
//!     executor::{BackgroundExecutor, BackgroundTask, BoxTask},
//!     runtime::timer::timeout,
//! };
//!
//! /// Executor whose timers never fire: the deadline never elapses.
//! struct NeverExecutor;
//!
//! impl BackgroundExecutor for NeverExecutor {
//!     fn spawn(&self, _task: BoxTask) -> Box<dyn BackgroundTask> {
//!         struct Finished;
//!         impl BackgroundTask for Finished {
//!             fn is_finished(&self) -> bool {
//!                 true
//!             }
//!             fn cancel(&self) {}
//!         }
//!         Box::new(Finished)
//!     }
//!
//!     fn sleep(&self, _duration: Duration) -> BoxTask {
//!         Box::pin(pending())
//!     }
//! }
//!
//! /// A future that is ready on its first poll.
//! struct Ready;
//!
//! impl Future for Ready {
//!     type Output = u8;
//!
//!     fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<u8> {
//!         Poll::Ready(7)
//!     }
//! }
//!
//! # fn main() {
//! let executor = NeverExecutor;
//! let future = timeout(&executor, Duration::from_secs(1), Ready);
//! let mut future = async_lattice_core::pin!(future);
//! let mut cx = Context::from_waker(std::task::Waker::noop());
//! // The ready user future wins before the never-firing timer is consulted
//! // for the outcome, so one poll is enough.
//! assert!(matches!(
//!     future.as_mut().poll(&mut cx),
//!     Poll::Ready(Ok(7))
//! ));
//! # }
//! ```

use std::{
    fmt,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::{Duration, Instant},
};

use crate::executor::{BackgroundExecutor, BoxTask};

/// A single-shot deadline backed by the executor's timer.
///
/// The timer future is created eagerly by [`Sleep::new`] and never re-armed;
/// once it has completed, polling it again returns [`Poll::Ready`]
/// immediately. Dropping the `Sleep` drops the underlying timer, releasing any
/// timer resource the executor reserved for it.
pub struct Sleep {
    timer: BoxTask,
    /// Set once the timer has completed; prevents resuming a finished future.
    done: bool,
}

impl Sleep {
    /// Creates a deadline `duration` from now using `executor`'s timer.
    ///
    /// The timer future is created eagerly by calling
    /// [`BackgroundExecutor::sleep`] at construction, so the deadline is
    /// measured from `Sleep::new` (not from the first poll) for adapters whose
    /// timer starts when created. The
    /// executor contract only guarantees that the timer resolves no earlier
    /// than the requested duration; it does not require the countdown to begin
    /// at first poll, so callers must treat the deadline as starting here.
    pub fn new(executor: &dyn BackgroundExecutor, duration: Duration) -> Self {
        Self {
            timer: executor.sleep(duration),
            done: false,
        }
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(());
        }
        let result = this.timer.as_mut().poll(cx);
        this.done = result.is_ready();
        result
    }
}

/// Why a [`timeout`] future returned without a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutError {
    /// The deadline elapsed before the user future completed.
    Elapsed,
}

impl fmt::Display for TimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimeoutError::Elapsed => f.write_str("deadline elapsed"),
        }
    }
}

impl std::error::Error for TimeoutError {}

/// Races `future` against a deadline built from `executor`'s timer.
///
/// Returns the value when `future` completes first and
/// [`TimeoutError::Elapsed`] when the timer wins. The user future is
/// polled before the timer on every wake-up, so an already-ready future wins
/// even with a zero duration.
///
/// # Resource lifetimes
///
/// - When the user future wins, the executor timer is dropped as this
///   function returns, releasing the executor's timer resource.
/// - When the deadline wins, the user future is dropped, releasing whatever it
///   holds (admits, sockets, in-flight slots).
///
/// The returned future is cancel-safe: dropping it drops both sides.
pub async fn timeout<T>(
    executor: &dyn BackgroundExecutor,
    duration: Duration,
    future: impl Future<Output = T>,
) -> Result<T, TimeoutError> {
    timeout_with_future(executor.sleep(duration), future).await
}

/// Races an operation against a caller-supplied timer.
/// Both concrete and already boxed futures are accepted without adding boxing.
/// A ready operation takes precedence over a simultaneously ready timer.
pub async fn timeout_with_future<T>(
    timer: impl Future<Output = ()>,
    future: impl Future<Output = T>,
) -> Result<T, TimeoutError> {
    match super::race::race(future, timer).await {
        super::race::Either::First(value) => Ok(value),
        super::race::Either::Second(()) => Err(TimeoutError::Elapsed),
    }
}

/// A monotonic clock and its matching asynchronous timer.
///
/// Both methods must use the same time domain, including virtual clocks.
/// Constructing or polling a timer must not block. Dropping it must release
/// any outstanding timer registration. Concrete implementations need not
/// allocate or erase the timer future.
pub trait Clock: Send + Sync {
    /// Returns the current instant in this clock's time domain.
    fn now(&self) -> Instant;

    /// Returns a future that completes at or after the given instant.
    fn sleep_until(&self, deadline: Instant) -> impl Future<Output = ()> + Send + '_;
}

/// Enforces an absolute deadline against a clock and its matching timer.
///
/// An already expired deadline does not construct a timer or poll the
/// operation. The same clock is used for all subsequent deadline checks.
pub async fn timeout_at<T>(
    clock: &impl Clock,
    deadline: Instant,
    future: impl Future<Output = T>,
) -> Result<T, TimeoutError> {
    if clock.now() >= deadline {
        return Err(TimeoutError::Elapsed);
    }
    timeout_with_deadline(
        clock.sleep_until(deadline),
        || clock.now() >= deadline,
        future,
    )
    .await
}

/// Strict timeout using a caller-supplied monotonic clock predicate and timer.
///
/// The predicate must report whether the deadline has elapsed, and the timer
/// must wake at that deadline. Both must use the same clock, including when
/// the clock is virtual. The predicate is checked before and after polling
/// the operation. Neither future needs to be boxed by the caller.
/// For a system-monotonic deadline, pass `|| Instant::now() >= deadline`
/// and a timer bound to the same deadline.
pub async fn timeout_with_deadline<T>(
    timer: impl Future<Output = ()>,
    mut expired: impl FnMut() -> bool,
    future: impl Future<Output = T>,
) -> Result<T, TimeoutError> {
    let mut future = crate::pin!(future);
    let mut timer = crate::pin!(timer);
    std::future::poll_fn(|cx| {
        if expired() {
            return Poll::Ready(Err(TimeoutError::Elapsed));
        }
        if let Poll::Ready(value) = future.as_mut().poll(cx) {
            return Poll::Ready(if expired() {
                Err(TimeoutError::Elapsed)
            } else {
                Ok(value)
            });
        }
        if expired() || timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(TimeoutError::Elapsed));
        }
        Poll::Pending
    })
    .await
}

#[cfg(all(test, feature = "test-support"))]
#[path = "timer/tests.rs"]
mod tests;
