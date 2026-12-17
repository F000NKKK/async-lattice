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
    io::Buffer,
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
    let mut buffer = Buffer::new(pool.try_acquire().unwrap());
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

#[test]
fn cancel_owned_read_releases_the_lease_and_the_readiness_slot() {
    let reactor = Reactor::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let address = socket.local_addr().unwrap();
    let source = reactor.register(socket).unwrap();
    let pool = AsyncSlabPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
    let lease = pool.try_acquire().unwrap();
    let original = lease.as_ref().as_ptr();
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut read = std::pin::pin!(source.read_owned(lease, UdpSocket::recv_from));
        assert!(read.as_mut().poll(&mut cx).is_pending());
        assert_eq!(pool.available(), 0);
    }
    assert_eq!(pool.available(), 1);

    let lease = pool.try_acquire().unwrap();
    assert_eq!(lease.as_ref().as_ptr(), original);
    let mut read = std::pin::pin!(source.read_owned(lease, UdpSocket::recv_from));
    assert!(
        read.as_mut().poll(&mut cx).is_pending(),
        "the previous waiter must not block a replacement"
    );
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    assert_eq!(sender.send_to(b"next", address).unwrap(), 4);
    let deadline = Instant::now() + Duration::from_secs(2);
    let (buffer, from) = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "replacement read did not complete");
        reactor.wait(remaining).unwrap();
        if let Poll::Ready(result) = read.as_mut().poll(&mut cx) {
            break result.unwrap();
        }
    };
    assert_eq!(from, sender.local_addr().unwrap());
    assert_eq!(buffer.as_ref(), b"next");
    assert_eq!(buffer.as_ref().as_ptr(), original);
    drop(buffer);
    assert_eq!(pool.available(), 1);
}

#[test]
fn empty_udp_datagram_is_success_and_returns_the_original_lease_on_drop() {
    let reactor = Reactor::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let address = socket.local_addr().unwrap();
    let source = reactor.register(socket).unwrap();
    let pool = AsyncSlabPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
    let lease = pool.try_acquire().unwrap();
    let original = lease.as_ref().as_ptr();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    assert_eq!(sender.send_to(&[], address).unwrap(), 0);
    assert_eq!(sender.send_to(b"after", address).unwrap(), 5);
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut read = std::pin::pin!(source.read_owned(lease, UdpSocket::recv_from));
        let deadline = Instant::now() + Duration::from_secs(2);
        let (buffer, from) = loop {
            if let Poll::Ready(result) = read.as_mut().poll(&mut cx) {
                break result.unwrap();
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "the empty datagram was not delivered");
            reactor.wait(remaining).unwrap();
        };
        assert_eq!(from, sender.local_addr().unwrap());
        assert_eq!(buffer.as_ref(), b"");
        assert_eq!(pool.available(), 0);
    }
    let lease = pool.try_acquire().unwrap();
    assert_eq!(lease.as_ref().as_ptr(), original);
    let mut read = std::pin::pin!(source.read_owned(lease, UdpSocket::recv_from));
    let deadline = Instant::now() + Duration::from_secs(2);
    let buffer = loop {
        if let Poll::Ready(result) = read.as_mut().poll(&mut cx) {
            break result.unwrap().0;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "the next datagram was not delivered");
        reactor.wait(remaining).unwrap();
    };
    assert_eq!(buffer.as_ref(), b"after");
}
