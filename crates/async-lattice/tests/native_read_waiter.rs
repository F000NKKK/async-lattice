#![cfg(any(
    all(feature = "linux", target_os = "linux"),
    all(feature = "macos", target_os = "macos"),
    all(feature = "windows", target_os = "windows"),
))]

use std::{
    future::Future,
    io,
    net::UdpSocket,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

use async_lattice::{
    native::Reactor,
    readiness::{Interest, ReadySource},
};

#[derive(Default)]
struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn wait_for_wake(reactor: &Reactor, count: &WakeCount) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while count.0.load(Ordering::Relaxed) == 0 {
        assert!(
            Instant::now() < deadline,
            "UDP readiness did not wake the active waiter"
        );
        reactor
            .wait(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
    }
}

#[test]
fn read_readiness_wakes_only_the_latest_waker_and_rejects_a_second_waiter() {
    let reactor = Reactor::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = reactor.register(socket).unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();

    let old_count = Arc::new(WakeCount::default());
    let latest_count = Arc::new(WakeCount::default());
    let old = Waker::from(Arc::clone(&old_count));
    let latest = Waker::from(Arc::clone(&latest_count));
    {
        let mut active = std::pin::pin!(source.ready(Interest::Read));
        assert!(
            active
                .as_mut()
                .poll(&mut Context::from_waker(&old))
                .is_pending()
        );
        {
            let mut duplicate = std::pin::pin!(source.ready(Interest::Read));
            let Poll::Ready(Err(error)) = duplicate
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            else {
                panic!("a second reader must not take over the active wait");
            };
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        }
        let mut cx = Context::from_waker(&latest);
        assert!(active.as_mut().poll(&mut cx).is_pending());

        assert_eq!(sender.send_to(b"r", address).unwrap(), 1);
        wait_for_wake(&reactor, &latest_count);
        assert!(matches!(active.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        assert_eq!(old_count.0.load(Ordering::Relaxed), 0);
    }
    let mut byte = [0];
    assert_eq!(source.get_ref().recv_from(&mut byte).unwrap().0, 1);
    assert_eq!(byte, *b"r");
}

#[test]
fn cancelled_read_never_wakes_after_a_new_waiter_takes_its_place() {
    let reactor = Reactor::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = reactor.register(socket).unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();

    let cancelled_count = Arc::new(WakeCount::default());
    let cancelled_waker = Waker::from(Arc::clone(&cancelled_count));
    {
        let mut cancelled = std::pin::pin!(source.ready(Interest::Read));
        assert!(
            cancelled
                .as_mut()
                .poll(&mut Context::from_waker(&cancelled_waker))
                .is_pending()
        );
    }

    let replacement_count = Arc::new(WakeCount::default());
    let replacement_waker = Waker::from(Arc::clone(&replacement_count));
    let mut cx = Context::from_waker(&replacement_waker);
    let mut replacement = std::pin::pin!(source.ready(Interest::Read));
    assert!(replacement.as_mut().poll(&mut cx).is_pending());
    assert_eq!(sender.send_to(b"n", address).unwrap(), 1);
    wait_for_wake(&reactor, &replacement_count);
    assert!(matches!(
        replacement.as_mut().poll(&mut cx),
        Poll::Ready(Ok(()))
    ));
    assert_eq!(cancelled_count.0.load(Ordering::Relaxed), 0);
}
