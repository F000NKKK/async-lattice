#![cfg(target_os = "linux")]

use std::{
    future::{Future, pending},
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use async_lattice_backend_linux::Reactor;
use async_lattice_core::runtime::timer::{TimeoutError, timeout_at};

#[test]
fn timer_interrupts_pending_io_without_external_executor() {
    let reactor = Reactor::new().unwrap();
    let deadline = Instant::now() + Duration::from_millis(20);
    let result = reactor
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            timeout_at(&reactor, deadline, pending::<()>()),
        )
        .unwrap();
    assert_eq!(result, Err(TimeoutError::Elapsed));
    assert!(Instant::now() >= deadline);
}

#[test]
fn cancelled_timer_does_not_prevent_later_timers() {
    let reactor = Reactor::new().unwrap();
    {
        let mut timer =
            async_lattice_core::pin!(reactor.sleep_until(Instant::now() + Duration::from_secs(10)));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(timer.as_mut().poll(&mut cx), Poll::Pending));
    }
    let deadline = Instant::now() + Duration::from_millis(10);
    reactor
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            reactor.sleep_until(deadline),
        )
        .unwrap();
    assert!(Instant::now() >= deadline);
}

#[test]
fn multiple_deadlines_complete_in_order() {
    let reactor = Reactor::new().unwrap();
    let start = Instant::now();
    reactor
        .block_on_until(start + Duration::from_secs(2), async {
            async_lattice_core::join!(
                async {
                    let deadline = start + Duration::from_millis(10);
                    reactor.sleep_until(deadline).await;
                    assert!(Instant::now() >= deadline);
                },
                async {
                    let deadline = start + Duration::from_millis(30);
                    reactor.sleep_until(deadline).await;
                    assert!(Instant::now() >= deadline);
                }
            );
        })
        .unwrap();
    assert!(Instant::now() >= start + Duration::from_millis(30));
}
