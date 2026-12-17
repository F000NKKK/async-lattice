#![cfg(all(
    feature = "materia-pool",
    any(
        all(feature = "linux", target_os = "linux"),
        all(feature = "macos", target_os = "macos"),
        all(feature = "windows", target_os = "windows")
    )
))]

use std::{
    alloc::Layout,
    future::Future,
    net::UdpSocket,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use async_lattice::{
    io::OwnedBuffer,
    memory::AsyncSlabPool,
    native::Reactor,
    platform::{Capability, CapabilityProvider},
    readiness::{Interest, ReadySource},
};

#[test]
fn portable_readiness_receives_directly_into_a_reusable_materia_slot() {
    let reactor = Reactor::new().unwrap();
    assert_eq!(reactor.capabilities(), Capability::IO_READINESS);
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let address = socket.local_addr().unwrap();
    let source = reactor.register(socket).unwrap();

    let mut read = std::pin::pin!(source.ready(Interest::Read));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(read.as_mut().poll(&mut cx).is_pending());

    let pool = AsyncSlabPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
    let mut buffer = OwnedBuffer::new(pool.try_acquire().unwrap());
    let original = buffer.as_ref().as_ptr();
    assert_eq!(original.addr() % 64, 0);
    assert_eq!(pool.available(), 0);

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    assert_eq!(sender.send_to(b"ping", address).unwrap(), 4);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "the reactor did not report UDP readiness"
        );
        reactor.wait(remaining).unwrap();
        if let Poll::Ready(result) = read.as_mut().poll(&mut cx) {
            result.unwrap();
            break;
        }
    }

    let (size, _) = source.get_ref().recv_from(buffer.as_mut()).unwrap();
    assert_eq!(&buffer.as_ref()[..size], b"ping");
    assert_eq!(buffer.as_ref().as_ptr(), original);
    drop(buffer);
    assert_eq!(pool.available(), 1);
    let reused = pool.try_acquire().unwrap();
    assert_eq!(reused.as_ref().as_ptr(), original);
}
