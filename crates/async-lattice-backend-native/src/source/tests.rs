use std::{
    future::Future,
    io,
    net::UdpSocket,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Waker},
    time::{Duration, Instant},
};

use crate::Runtime;

struct Owner {
    bytes: Box<[u8]>,
    drops: Arc<AtomicUsize>,
}

impl AsRef<[u8]> for Owner {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl AsMut<[u8]> for Owner {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::Relaxed);
    }
}

fn owner(drops: &Arc<AtomicUsize>) -> Owner {
    Owner {
        bytes: vec![0xAA; 16].into_boxed_slice(),
        drops: Arc::clone(drops),
    }
}

#[test]
fn owned_read_returns_the_original_storage_with_only_the_received_prefix() {
    let mut runtime = Runtime::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = runtime.handle().reactor().register(socket).unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.send_to(b"packet", address).unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let input = owner(&drops);
    let allocation = input.bytes.as_ptr();
    let (result, peer) = runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            source.read_owned(input, UdpSocket::recv_from),
        )
        .unwrap()
        .unwrap();
    assert_eq!(peer, sender.local_addr().unwrap());
    assert_eq!(result.as_ref(), b"packet");
    assert_eq!(result.as_ref().as_ptr(), allocation);
    assert_eq!(drops.load(Ordering::Relaxed), 0);
    drop(result);
    assert_eq!(drops.load(Ordering::Relaxed), 1);

    // Empty datagrams are legitimate and must not expose old bytes.
    sender.send_to(b"", address).unwrap();
    let (result, _) = runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            source.read_owned(owner(&drops), UdpSocket::recv_from),
        )
        .unwrap()
        .unwrap();
    assert!(result.as_ref().is_empty());
}

#[test]
fn cancellation_and_invalid_progress_return_the_owner_exactly_once() {
    let mut runtime = Runtime::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = runtime.handle().reactor().register(socket).unwrap();
    let drops = Arc::new(AtomicUsize::new(0));

    for expected in [1, 2] {
        {
            let mut receive =
                std::pin::pin!(source.read_owned(owner(&drops), UdpSocket::recv_from));
            assert!(
                receive
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            assert_eq!(drops.load(Ordering::Relaxed), expected - 1);
        }
        assert_eq!(drops.load(Ordering::Relaxed), expected);
    }
    let Err(error) = runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            source.read_owned(owner(&drops), |_, bytes| Ok((bytes.len() + 1, ()))),
        )
        .unwrap()
    else {
        panic!("adapter must not report bytes outside the destination");
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let details = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<async_lattice_core::io::InvalidIoCount>())
        .expect("native receive should preserve the shared invalid-count diagnosis");
    assert_eq!(details.actual, details.limit + 1);
    assert_eq!(drops.load(Ordering::Relaxed), 3);
}

#[test]
fn aligned_materia_lease_survives_udp_receive_until_the_last_view_is_gone() {
    use std::{alloc::Layout, num::NonZeroUsize};

    use mem_materia_backend_native::AlignedPool;

    let pool =
        AlignedPool::new(Layout::from_size_align(32, 64).unwrap(), NonZeroUsize::MIN).unwrap();
    let mut runtime = Runtime::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = runtime.handle().reactor().register(socket).unwrap();
    let lease = pool.try_acquire().unwrap().unwrap();
    let pointer = lease.as_ref().as_ptr();
    {
        let mut read = std::pin::pin!(source.read_owned(lease, UdpSocket::recv_from));
        assert!(
            read.as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert!(pool.try_acquire().unwrap().is_none());
    }
    let lease = pool.try_acquire().unwrap().unwrap();
    assert_eq!(lease.as_ref().as_ptr(), pointer);
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.send_to(b"packet", address).unwrap();
    let (received, returned_peer) = runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            source.read_owned(lease, UdpSocket::recv_from),
        )
        .unwrap()
        .unwrap();
    assert_eq!(returned_peer, sender.local_addr().unwrap());
    assert_eq!(received.as_ref(), b"packet");
    assert_eq!(received.as_ref().as_ptr(), pointer);
    let mut suffix = received.share();
    let prefix = suffix.split_to(3).unwrap();
    drop(suffix);
    assert_eq!(prefix.as_ref(), b"pac");
    assert!(pool.try_acquire().unwrap().is_none());
    drop(prefix);
    let recovered = pool.try_acquire().unwrap().unwrap();
    assert_eq!(recovered.as_ref().as_ptr(), pointer);
    assert!(recovered.as_ref().iter().all(|&byte| byte == 0));
}

#[test]
fn pooled_owned_receive_returns_slot_after_cancellation_error_and_delivery() {
    use mem_materia_backend_native::{PoolError, SlabPool};
    use std::alloc::Layout;

    let pool = SlabPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
    let mut runtime = Runtime::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = runtime.handle().reactor().register(socket).unwrap();
    let mut lease = pool.try_acquire().unwrap();
    let pointer = lease.as_ref().as_ptr();
    lease.as_mut().fill(42);
    {
        let mut receive = std::pin::pin!(source.read_owned(lease, UdpSocket::recv_from));
        assert!(
            receive
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    }

    let lease = pool.try_acquire().unwrap();
    assert_eq!(lease.as_ref().as_ptr(), pointer);
    assert_eq!(lease.as_ref(), [0; 64]);
    let Err(error) = runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            source.read_owned(lease, |_, bytes| Ok((bytes.len() + 1, ()))),
        )
        .unwrap()
    else {
        panic!("invalid receive count must release the lease");
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);

    let lease = pool.try_acquire().unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.send_to(b"pooled", address).unwrap();
    let (received, peer) = runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            source.read_owned(lease, UdpSocket::recv_from),
        )
        .unwrap()
        .unwrap();
    assert_eq!(received.as_ref(), b"pooled");
    assert_eq!(received.as_ref().as_ptr(), pointer);
    assert_eq!(peer, sender.local_addr().unwrap());
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    drop(received);
    let recycled = pool.try_acquire().unwrap();
    assert_eq!(recycled.as_ref().as_ptr(), pointer);
    assert_eq!(recycled.as_ref(), [0; 64]);
}

#[test]
fn readiness_delivery_clears_the_waiter_before_releasing_its_direction() {
    use super::{Interest, Waiter};
    use std::future::poll_fn;

    let mut runtime = Runtime::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let source = runtime.handle().reactor().register(socket).unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();

    for _ in 0..2 {
        assert!(!source.read.swap(true, Ordering::AcqRel));
        let mut waiter = Waiter {
            source: &source,
            interest: Interest::Read,
            active: &source.read,
            registered: false,
        };
        assert!(
            waiter
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert!(waiter.registered);
        sender.send_to(b"x", address).unwrap();
        runtime
            .block_on_until(
                Instant::now() + Duration::from_secs(2),
                poll_fn(|cx| waiter.poll(cx)),
            )
            .unwrap()
            .unwrap();
        assert!(!waiter.registered);
        assert!(source.read.load(Ordering::Acquire));
        drop(waiter);
        assert!(!source.read.load(Ordering::Acquire));
        assert_eq!(source.get_ref().recv_from(&mut [0; 1]).unwrap().0, 1);
    }
}
