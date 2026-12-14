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
