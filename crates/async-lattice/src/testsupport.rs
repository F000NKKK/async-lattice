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
pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let signal = Arc::new(Signal::default());
    let waker = Waker::from(Arc::clone(&signal));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(value) = Future::poll(future.as_mut(), &mut cx) {
            return value;
        }
        // Block until a waker signals progress. Taking the flag under the lock
        // before the next poll avoids a lost wake-up race with a waker that
        // fires between the last poll and this wait.
        let mut woken = signal.woken.lock().unwrap();
        while !*woken {
            woken = signal.condvar.wait(woken).unwrap();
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
