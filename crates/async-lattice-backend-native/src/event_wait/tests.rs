use std::{
    os::windows::io::{AsHandle, FromRawHandle},
    sync::atomic::AtomicBool,
    task::Wake,
    time::{Duration, Instant},
};

use super::*;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(
        attributes: *mut c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> *mut c_void;
    fn SetEvent(event: *mut c_void) -> i32;
}

fn event() -> OwnedHandle {
    // SAFETY: NULL attributes/name request a new anonymous auto-reset event.
    let raw = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
    assert!(!raw.is_null());
    // SAFETY: the successful call returned a fresh owned handle.
    unsafe { OwnedHandle::from_raw_handle(raw) }
}

fn signal(event: &OwnedHandle) {
    // SAFETY: the handle owns a live event.
    assert_ne!(unsafe { SetEvent(event.as_raw_handle()) }, 0);
}

#[test]
fn event_signal_interrupts_a_blocked_reactor_wait() {
    let reactor = Reactor::new().unwrap();
    let event = event();
    // SAFETY: event() creates an event with full access.
    let wait = unsafe { reactor.wait_event(event.as_handle()) }.unwrap();
    let sender = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        signal(&event);
    });
    reactor
        .block_on_until(Instant::now() + Duration::from_secs(2), wait)
        .unwrap()
        .unwrap();
    sender.join().unwrap();
}

#[test]
fn timeout_cancels_wait_and_allows_rearming_the_same_event() {
    let reactor = Reactor::new().unwrap();
    let event = event();
    // SAFETY: both registrations use the live event created above.
    let wait = unsafe { reactor.wait_event(event.as_handle()) }.unwrap();
    assert_eq!(
        reactor
            .block_on_until(Instant::now() + Duration::from_millis(20), wait)
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    signal(&event);
    let wait = unsafe { reactor.wait_event(event.as_handle()) }.unwrap();
    reactor
        .block_on_until(Instant::now() + Duration::from_secs(2), wait)
        .unwrap()
        .unwrap();
    assert!(reactor.0.event_waits.state.lock().unwrap().1.is_empty());
}

struct Notified(AtomicBool);
impl Wake for Notified {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

#[test]
fn panicking_event_waker_does_not_interrupt_other_notifications() {
    struct PanickingWake;

    impl Wake for PanickingWake {
        fn wake(self: Arc<Self>) {
            panic!("event waker");
        }
    }

    let waits = EventWaits::default();
    let first = Arc::new(Completion::new());
    let second = Arc::new(Completion::new());
    let notified = Arc::new(Notified(AtomicBool::new(false)));
    first
        .waker
        .register_owned(Waker::from(Arc::new(PanickingWake)));
    second.waker.register_owned(Waker::from(notified.clone()));
    waits.insert(&first).unwrap();
    waits.insert(&second).unwrap();
    first.result.store(WAIT_OBJECT_0, Ordering::Release);
    second.result.store(WAIT_OBJECT_0, Ordering::Release);

    assert_eq!(waits.dispatch(), 2);
    assert!(notified.0.load(Ordering::Acquire));
    assert_eq!(waits.dispatch(), 0);
}

#[test]
fn unexpected_event_status_is_preserved_in_typed_error() {
    let reactor = Reactor::new().unwrap();
    let event = event();
    // SAFETY: event() creates an event with full access.
    let mut wait = Box::pin(unsafe { reactor.wait_event(event.as_handle()) }.unwrap());
    wait.context.completion.result.store(123, Ordering::Release);
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(Err(error)) = wait.as_mut().poll(&mut cx) else {
        panic!("expected an event wait error");
    };
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(
        error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<UnexpectedEventWaitResult>()),
        Some(&UnexpectedEventWaitResult { status: 123 })
    );
}

#[test]
fn application_waker_is_dispatched_only_by_the_reactor() {
    let reactor = Reactor::new().unwrap();
    let event = event();
    // SAFETY: event() creates an event with full access.
    let mut wait = Box::pin(unsafe { reactor.wait_event(event.as_handle()) }.unwrap());
    let notified = Arc::new(Notified(AtomicBool::new(false)));
    let waker = Waker::from(notified.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    signal(&event);
    let deadline = Instant::now() + Duration::from_secs(2);
    while wait.context.completion.result.load(Ordering::Acquire) == PENDING {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(!notified.0.load(Ordering::Acquire));
    reactor.wait(Duration::ZERO).unwrap();
    assert!(notified.0.load(Ordering::Acquire));
    assert!(matches!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
}
