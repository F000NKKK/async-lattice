//! Tests for the [`block_on`] test driver itself.

use super::*;

#[test]
fn block_on_returns_ready_value() {
    assert_eq!(block_on(async { 42u8 }), 42);
}

#[test]
fn block_on_wakes_from_external_thread() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let ready = Arc::new(AtomicBool::new(false));
    let setter = Arc::clone(&ready);
    let value = block_on(async move {
        std::future::poll_fn(|cx| {
            if ready.load(Ordering::Acquire) {
                return Poll::Ready("woken");
            }
            let waker = cx.waker().clone();
            let setter = Arc::clone(&setter);
            std::thread::spawn(move || {
                setter.store(true, Ordering::Release);
                waker.wake();
            });
            Poll::Pending
        })
        .await
    });
    assert_eq!(value, "woken");
}
