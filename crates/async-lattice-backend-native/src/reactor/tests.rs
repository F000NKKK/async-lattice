use super::*;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TestWake {
    wakes: Arc<AtomicUsize>,
    panics: bool,
}

impl Wake for TestWake {
    fn wake(self: Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        assert!(!self.panics, "consumer panicked");
    }
}

#[test]
fn panicking_timer_waker_does_not_skip_other_due_timers() {
    let reactor = Reactor::new().unwrap();
    let bad = Arc::new(AtomicUsize::new(0));
    let good = Arc::new(AtomicUsize::new(0));
    let deadline = Instant::now();
    {
        // Install two already-due timers without relying on real sleeps.
        let mut state = reactor.0.lock();
        for (token, wakes, panics) in [(0, &bad, true), (1, &good, false)] {
            state.timers.insert(
                (deadline, token),
                Waker::from(Arc::new(TestWake {
                    wakes: Arc::clone(wakes),
                    panics,
                })),
            );
        }
    }

    assert_eq!(reactor.wait(Duration::ZERO).unwrap(), 2);
    assert_eq!(bad.load(Ordering::SeqCst), 1);
    assert_eq!(good.load(Ordering::SeqCst), 1);
    assert_eq!(reactor.wait(Duration::ZERO).unwrap(), 0);
}

#[test]
fn panicking_read_waker_does_not_skip_write_notification() {
    use async_lattice_platform::readiness::ReadySource;

    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let registered = reactor.register(socket).unwrap();
    let token = *reactor.0.lock().entries.keys().next().unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));
    let read_waker = Waker::from(Arc::new(TestWake {
        wakes: Arc::clone(&reads),
        panics: true,
    }));
    let write_waker = Waker::from(Arc::new(TestWake {
        wakes: Arc::clone(&writes),
        panics: false,
    }));
    let mut read_cx = Context::from_waker(&read_waker);
    let mut write_cx = Context::from_waker(&write_waker);
    let mut read = async_lattice_core::pin!(registered.ready(Interest::Read));
    let mut write = async_lattice_core::pin!(registered.ready(Interest::Write));
    assert!(read.as_mut().poll(&mut read_cx).is_pending());
    assert!(write.as_mut().poll(&mut write_cx).is_pending());

    // Supply a combined readiness event without depending on OS coalescing.
    reactor.0.dispatch(token, READ | WRITE);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert!(matches!(
        read.as_mut().poll(&mut read_cx),
        Poll::Ready(Ok(()))
    ));
    assert!(matches!(
        write.as_mut().poll(&mut write_cx),
        Poll::Ready(Ok(()))
    ));
    reactor.0.dispatch(token, READ | WRITE);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(writes.load(Ordering::SeqCst), 1);
}

struct DropPanic(Arc<AtomicUsize>);

impl Wake for DropPanic {
    fn wake(self: Arc<Self>) {
        // Cancellation must release the registration without waking it.
        self.0.fetch_add(2, Ordering::SeqCst);
    }
}

impl Drop for DropPanic {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("test waker destructor panicked");
    }
}

#[test]
fn removing_registration_releases_both_panicking_wakers() {
    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let registered = reactor.register(socket).unwrap();
    let token = *reactor.0.lock().entries.keys().next().unwrap();
    let read_drops = Arc::new(AtomicUsize::new(0));
    let write_drops = Arc::new(AtomicUsize::new(0));
    {
        let mut state = reactor.0.lock();
        let entry = state.entries.get_mut(&token).unwrap();
        entry.read = Some(Waker::from(Arc::new(DropPanic(Arc::clone(&read_drops)))));
        entry.write = Some(Waker::from(Arc::new(DropPanic(Arc::clone(&write_drops)))));
    }
    drop(registered);
    assert!(reactor.0.lock().entries.is_empty());
    assert_eq!(read_drops.load(Ordering::SeqCst), 1);
    assert_eq!(write_drops.load(Ordering::SeqCst), 1);
}

#[test]
fn cancelling_timer_releases_panicking_waker() {
    let reactor = Reactor::new().unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut timer = reactor.sleep_until(deadline);
    let mut other = reactor.sleep_until(deadline);
    {
        let waker = Waker::from(Arc::new(DropPanic(Arc::clone(&drops))));
        assert!(
            Pin::new(&mut timer)
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
    }
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut other).poll(&mut cx).is_pending());
    assert_eq!(reactor.0.lock().timers.len(), 2);

    drop(timer);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(reactor.0.lock().timers.len(), 1);
    assert!(Pin::new(&mut other).poll(&mut cx).is_pending());
    drop(other);
    assert!(reactor.0.lock().timers.is_empty());
}

#[test]
fn cancelling_read_releases_panicking_waker_and_rearms() {
    use async_lattice_platform::readiness::ReadySource;

    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let registered = reactor.register(socket).unwrap();
    let token = *reactor.0.lock().entries.keys().next().unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let mut read = Box::pin(registered.ready(Interest::Read));
    {
        let waker = Waker::from(Arc::new(DropPanic(Arc::clone(&drops))));
        assert!(
            read.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
    }
    assert!(reactor.0.lock().entries[&token].read.is_some());

    drop(read);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(reactor.0.lock().entries[&token].read.is_none());

    let mut retry = async_lattice_core::pin!(registered.ready(Interest::Read));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(retry.as_mut().poll(&mut cx).is_pending());
    reactor.0.dispatch(token, READ);
    assert!(matches!(retry.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
}

#[test]
fn replacing_timer_waker_still_notifies_its_new_owner() {
    let reactor = Reactor::new().unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let wakes = Arc::new(AtomicUsize::new(0));
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut timer = reactor.sleep_until(deadline);
    {
        let waker = Waker::from(Arc::new(DropPanic(Arc::clone(&drops))));
        assert!(
            Pin::new(&mut timer)
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
    }
    let waker = Waker::from(Arc::new(TestWake {
        wakes: Arc::clone(&wakes),
        panics: false,
    }));
    assert!(
        Pin::new(&mut timer)
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    {
        let mut state = reactor.0.lock();
        let ((_, token), parked) = state.timers.pop_first().unwrap();
        assert!(parked.will_wake(&waker));
        state.timers.insert((Instant::now(), token), parked);
    }
    reactor.wait(Duration::ZERO).unwrap();
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn replacing_socket_waker_still_notifies_its_new_owner() {
    use async_lattice_platform::readiness::ReadySource;

    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let registered = reactor.register(socket).unwrap();
    let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let wakes = Arc::new(AtomicUsize::new(0));
    let mut read = async_lattice_core::pin!(registered.ready(Interest::Read));
    {
        let waker = Waker::from(Arc::new(DropPanic(Arc::clone(&drops))));
        assert!(
            read.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
    }
    let waker = Waker::from(Arc::new(TestWake {
        wakes: Arc::clone(&wakes),
        panics: false,
    }));
    let mut cx = Context::from_waker(&waker);
    assert!(read.as_mut().poll(&mut cx).is_pending());
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    peer.send_to(b"x", registered.get_ref().local_addr().unwrap())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while wakes.load(Ordering::SeqCst) == 0 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "replacement waker did not receive UDP readiness"
        );
        reactor.wait(remaining).unwrap();
    }
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(matches!(read.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
    let mut data = [0];
    assert_eq!(registered.get_ref().recv_from(&mut data).unwrap().0, 1);
    assert_eq!(&data, b"x");
}

#[test]
fn repeated_timer_poll_keeps_one_registration_and_token() {
    let reactor = Reactor::new().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut timer = reactor.sleep_until(deadline);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut timer).poll(&mut cx).is_pending());
    let next_token = reactor.0.lock().next_timer;

    for _ in 0..16 {
        assert!(Pin::new(&mut timer).poll(&mut cx).is_pending());
        let state = reactor.0.lock();
        assert_eq!(state.timers.len(), 1);
        assert_eq!(state.next_timer, next_token);
    }

    let replacement = Waker::from(Arc::new(TestWake {
        wakes: Arc::new(AtomicUsize::new(0)),
        panics: false,
    }));
    assert!(
        Pin::new(&mut timer)
            .poll(&mut Context::from_waker(&replacement))
            .is_pending()
    );
    {
        let state = reactor.0.lock();
        assert_eq!(state.timers.len(), 1);
        assert_eq!(state.next_timer, next_token);
        assert!(
            state
                .timers
                .first_key_value()
                .unwrap()
                .1
                .will_wake(&replacement)
        );
    }
    drop(timer);
    assert!(reactor.0.lock().timers.is_empty());
}

#[test]
fn expired_timer_is_ready_without_registration() {
    let reactor = Reactor::new().unwrap();
    let mut timer = reactor.sleep_until(Instant::now());
    let mut cx = Context::from_waker(Waker::noop());
    let next_token = reactor.0.lock().next_timer;

    assert!(Pin::new(&mut timer).poll(&mut cx).is_ready());
    {
        let state = reactor.0.lock();
        assert!(state.timers.is_empty());
        assert_eq!(state.next_timer, next_token);
    }
    drop(timer);
    assert!(reactor.0.lock().timers.is_empty());
}

#[test]
fn expired_root_releases_only_its_registered_timer_without_polling() {
    let reactor = Reactor::new().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut root_timer = reactor.sleep_until(deadline);
    let mut other_timer = reactor.sleep_until(deadline);
    assert!(Pin::new(&mut root_timer).poll(&mut cx).is_pending());
    assert!(Pin::new(&mut other_timer).poll(&mut cx).is_pending());
    assert_eq!(reactor.0.lock().timers.len(), 2);

    let future = std::future::poll_fn(move |_: &mut Context<'_>| -> Poll<()> {
        let _retain = &root_timer;
        panic!("expired root must not be polled")
    });
    let error = reactor.block_on_until(Instant::now(), future).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_eq!(reactor.0.lock().timers.len(), 1);
    assert!(Pin::new(&mut other_timer).poll(&mut cx).is_pending());
    drop(other_timer);
    assert!(reactor.0.lock().timers.is_empty());
    assert_eq!(
        reactor
            .block_on_until(deadline, std::future::ready(7))
            .unwrap(),
        7
    );
}

#[test]
fn readiness_survives_data_arrival_between_would_block_and_wait() {
    use async_lattice_platform::readiness::ReadySource;

    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = reactor.register(socket).unwrap();
    let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut buffer = [0; 1];

    for value in [7, 8, 9] {
        assert_eq!(
            source.get_ref().recv_from(&mut buffer).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        // Send after WouldBlock but before the next readiness future exists.
        // An edge-triggered poller might dispatch this event while no waiter
        // is installed, so a later waiter must still observe readability.
        peer.send_to(&[value], address).unwrap();
        reactor.wait(Duration::ZERO).unwrap();
        reactor
            .block_on_until(
                Instant::now() + Duration::from_secs(2),
                source.ready(Interest::Read),
            )
            .unwrap()
            .unwrap();
        assert_eq!(source.get_ref().recv_from(&mut buffer).unwrap().0, 1);
        assert_eq!(buffer, [value]);
    }
}

#[test]
fn repeated_direct_readiness_does_not_consume_unread_datagram() {
    use async_lattice_platform::readiness::ReadySource;

    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = reactor.register(socket).unwrap();
    let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    peer.send_to(b"x", address).unwrap();

    // Direct readiness is an advisory notification, not a receive operation.
    // Repeated calls must work even when no new edge has occurred.
    for _ in 0..3 {
        reactor
            .block_on_until(
                Instant::now() + Duration::from_secs(2),
                source.ready(Interest::Read),
            )
            .unwrap()
            .unwrap();
    }
    let mut buffer = [0; 1];
    assert_eq!(source.get_ref().recv_from(&mut buffer).unwrap().0, 1);
    assert_eq!(&buffer, b"x");
    assert_eq!(
        source.get_ref().recv_from(&mut buffer).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn overlapping_read_is_rejected_without_cancelling_the_original_waiter() {
    use async_lattice_platform::readiness::ReadySource;

    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = reactor.register(socket).unwrap();
    let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut original = async_lattice_core::pin!(source.ready(Interest::Read));
    assert!(original.as_mut().poll(&mut cx).is_pending());

    {
        let mut overlapping = async_lattice_core::pin!(source.ready(Interest::Read));
        let Poll::Ready(Err(error)) = overlapping.as_mut().poll(&mut cx) else {
            panic!("overlapping read must fail explicitly");
        };
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    }
    {
        let mut write = async_lattice_core::pin!(source.ready(Interest::Write));
        // The opposite direction can be either ready or parked. Cancelling
        // it must not remove the original read registration.
        assert!(!matches!(write.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
    }
    peer.send_to(b"x", address).unwrap();
    reactor
        .block_on_until(Instant::now() + Duration::from_secs(2), original.as_mut())
        .unwrap()
        .unwrap();
    let mut buffer = [0; 1];
    assert_eq!(source.get_ref().recv_from(&mut buffer).unwrap().0, 1);
    assert_eq!(&buffer, b"x");
}

#[test]
fn stale_registration_event_cannot_wake_a_new_source() {
    use async_lattice_platform::readiness::ReadySource;

    let reactor = Reactor::new().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let old = reactor.register(socket).unwrap();
    let old_token = *reactor.0.lock().entries.keys().next().unwrap();
    drop(old);

    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let current = reactor.register(socket).unwrap();
    let token = *reactor.0.lock().entries.keys().next().unwrap();
    assert_ne!(old_token, token);

    let wakes = Arc::new(AtomicUsize::new(0));
    let waker = Waker::from(Arc::new(TestWake {
        wakes: Arc::clone(&wakes),
        panics: false,
    }));
    let mut cx = Context::from_waker(&waker);
    let mut read = async_lattice_core::pin!(current.ready(Interest::Read));
    assert!(read.as_mut().poll(&mut cx).is_pending());

    // Inject an event already copied out of a kernel event queue before the
    // old source was removed. It must not be delivered to a new source.
    reactor.0.dispatch(old_token, READ);
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    assert!(read.as_mut().poll(&mut cx).is_pending());

    let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    peer.send_to(b"x", address).unwrap();
    reactor
        .block_on_until(Instant::now() + Duration::from_secs(2), read.as_mut())
        .unwrap()
        .unwrap();
    let mut buffer = [0; 1];
    assert_eq!(current.get_ref().recv_from(&mut buffer).unwrap().0, 1);
    assert_eq!(&buffer, b"x");
}
