#![cfg(target_os = "windows")]

use std::{
    future::Future,
    net::UdpSocket,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use async_lattice_backend_windows::Reactor;
use async_lattice_platform::readiness::{Interest, ReadySource};

#[test]
fn cancellation_and_readiness_on_real_winsock_socket() {
    let reactor = Reactor::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let socket = reactor.register(socket).unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    {
        let mut wait = std::pin::pin!(socket.ready(Interest::Read));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(wait.as_mut().poll(&mut cx), Poll::Pending));
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let (result, ()) = reactor
        .block_on_until(deadline, async {
            async_lattice_core::join!(
                async {
                    let mut data = [0; 1];
                    socket
                        .read_with(|socket| socket.recv_from(&mut data))
                        .await?;
                    Ok::<_, std::io::Error>(data[0])
                },
                async {
                    sender.send_to(b"x", address).unwrap();
                }
            )
        })
        .unwrap();
    assert_eq!(result.unwrap(), b'x');
}

#[test]
fn deadline_releases_waiter_and_allows_reregistration() {
    let reactor = Reactor::new().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    socket.set_nonblocking(true).unwrap();
    let socket = reactor.register(socket).unwrap();
    let error = reactor
        .block_on_until(
            Instant::now() + Duration::from_millis(20),
            socket.ready(Interest::Read),
        )
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.send_to(b"x", address).unwrap();
    reactor
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            socket.ready(Interest::Read),
        )
        .unwrap()
        .unwrap();
}

#[test]
fn readiness_drains_more_than_one_native_event_batch() {
    // All waits are active simultaneously, not one socket at a time.
    // The driver's output buffer is 64 events, so the final 32 sockets
    // must be served from a later poll.
    const SOCKETS: usize = 96;
    let reactor = Reactor::new().unwrap();
    let mut sockets = Vec::new();
    let mut addresses = Vec::new();
    for _ in 0..SOCKETS {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        addresses.push(socket.local_addr().unwrap());
        socket.set_nonblocking(true).unwrap();
        sockets.push(reactor.register(socket).unwrap());
    }
    let mut waiters: Vec<_> = sockets
        .iter()
        .map(|socket| Some(Box::pin(socket.ready(Interest::Read))))
        .collect();
    let mut done = 0;
    for waiter in &mut waiters {
        let mut cx = Context::from_waker(Waker::noop());
        assert!(waiter.as_mut().unwrap().as_mut().poll(&mut cx).is_pending());
    }

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    for (index, address) in addresses.into_iter().enumerate() {
        sender.send_to(&[index as u8], address).unwrap();
    }
    reactor
        .block_on_until(
            Instant::now() + Duration::from_secs(5),
            std::future::poll_fn(|cx| {
                for (index, entry) in waiters.iter_mut().enumerate() {
                    let Some(waiter) = entry.as_mut() else {
                        continue;
                    };
                    if let Poll::Ready(result) = waiter.as_mut().poll(cx) {
                        result.unwrap();
                        let mut byte = [0];
                        assert_eq!(sockets[index].get_ref().recv_from(&mut byte).unwrap().0, 1);
                        assert_eq!(byte, [index as u8]);
                        *entry = None;
                        done += 1;
                    }
                }
                if done == SOCKETS {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }),
        )
        .unwrap();
    assert_eq!(done, SOCKETS);
}
