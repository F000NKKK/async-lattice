//! Test-support utilities shared by the crate's test suites.
//!
//! These are implementations of test infrastructure, not tests: a
//! self-contained [`block_on`] driver, a [`noop_waker`] replacement, and the
//! waker signal state behind them. Everything here is compiled only under the
//! `test-support` feature (its tests additionally under `cfg(test)`); the crate
//! itself has zero dependencies, so the suites cannot pull a runtime or utility
//! crate for these.
//!
//! Deterministic tests live in sibling test modules
//! (`runtime/*/tests.rs`, and the driver's own `tests` submodule below).

// The module is built with the `test-support` feature but not used by the
// crate's own normal build (its only consumers are the gated test modules and
// downstream test harnesses), so without this allow an ordinary
// `cargo build --features test-support` reports dead code.
#![allow(dead_code)]

use std::{
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

#[cfg(all(test, feature = "test-support"))]
#[path = "testsupport/tests.rs"]
mod tests;

/// Park state: `woken` is set by any waker until the driver consumes it.
#[derive(Default)]
struct Signal {
    woken: Mutex<bool>,
    condvar: Condvar,
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        *self.woken.lock().unwrap() = true;
        self.condvar.notify_one();
    }
}

/// Runs `future` to completion on the current thread.
/// A lost wake fails the test instead of hanging the entire suite.
pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    block_on_timeout(future, Duration::from_secs(10))
}

/// Runs a test future with a bounded wait for progress.
pub(crate) fn block_on_timeout<F: std::future::Future>(future: F, timeout: Duration) -> F::Output {
    let deadline = Instant::now() + timeout;
    let signal = Arc::new(Signal::default());
    let waker = Waker::from(Arc::clone(&signal));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(value) = Future::poll(future.as_mut(), &mut cx) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "test future did not make progress"
        );
        // Block until a waker signals progress. Taking the flag under the lock
        // before the next poll avoids a lost wake-up race with a waker that
        // fires between the last poll and this wait.
        let mut woken = signal.woken.lock().unwrap();
        while !*woken {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "test future did not make progress");
            let (guard, _) = signal.condvar.wait_timeout(woken, remaining).unwrap();
            woken = guard;
        }
        *woken = false;
    }
}

/// Returns a waker that ignores every wake-up.
///
/// This is a dependency-free replacement for `futures_util::task::noop_waker`,
/// so tests can poll a future once without a live driver.
pub(crate) fn noop_waker() -> Waker {
    Waker::noop().clone()
}

/// A no-op waker that counts clone callbacks, not just live references.
/// Used to verify that borrowed fast paths avoid even transient clones.
pub(crate) fn clone_counting_waker(clones: &'static std::sync::atomic::AtomicUsize) -> Waker {
    use std::task::{RawWaker, RawWakerVTable};

    unsafe fn clone(data: *const ()) -> RawWaker {
        // SAFETY: data always points to the static counter supplied below.
        let counter = unsafe { &*data.cast::<std::sync::atomic::AtomicUsize>() };
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        RawWaker::new(data, &VTABLE)
    }

    unsafe fn noop(_: *const ()) {}

    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let raw = RawWaker::new(std::ptr::from_ref(clones).cast(), &VTABLE);
    // SAFETY: the data has static lifetime, is thread-safe, and all four
    // callbacks operate without allocating or taking ownership of it.
    unsafe { Waker::from_raw(raw) }
}
