#![cfg(target_os = "linux")]

use std::{
    future::Future,
    io::{Read, Write},
    os::unix::net::UnixStream,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use async_lattice_backend_linux::Reactor;
use async_lattice_platform::readiness::{Interest, ReadySource};

#[test]
fn readiness_after_pending_and_cancelled_wait() {
    let reactor = Reactor::new().unwrap();
    let (a, mut b) = UnixStream::pair().unwrap();
    a.set_nonblocking(true).unwrap();
    let a = reactor.register(a).unwrap();

    {
        let mut wait = async_lattice_core::pin!(a.ready(Interest::Read));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(wait.as_mut().poll(&mut cx), Poll::Pending));
    }

    let result = reactor
        .block_on_until(Instant::now() + Duration::from_secs(2), async {
            async_lattice_core::join!(
                async {
                    let mut data = [0; 1];
                    a.read_with(|mut socket| socket.read(&mut data))
                        .await
                        .unwrap();
                    data[0]
                },
                async {
                    b.write_all(b"x").unwrap();
                }
            )
        })
        .unwrap();
    assert_eq!(result.0, b'x');
}

#[test]
fn timeout_releases_read_registration() {
    let reactor = Reactor::new().unwrap();
    let (a, mut b) = UnixStream::pair().unwrap();
    a.set_nonblocking(true).unwrap();
    let a = reactor.register(a).unwrap();
    let error = reactor
        .block_on_until(
            Instant::now() + Duration::from_millis(20),
            a.ready(Interest::Read),
        )
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    b.write_all(b"x").unwrap();
    reactor
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            a.ready(Interest::Read),
        )
        .unwrap()
        .unwrap();
}

#[test]
fn retrying_writer_lets_a_peer_on_the_same_reactor_register_and_read() {
    use std::{cell::Cell, io::ErrorKind};

    let reactor = Reactor::new().unwrap();
    let (a, b) = UnixStream::pair().unwrap();
    a.set_nonblocking(true).unwrap();
    b.set_nonblocking(true).unwrap();
    let a = reactor.register(a).unwrap();
    let b = reactor.register(b).unwrap();

    let receiver_started = Cell::new(false);
    let interrupted = Cell::new(0);
    let result = reactor
        .block_on_until(Instant::now() + Duration::from_secs(2), async {
            async_lattice_core::try_join!(
                a.write_with(|mut socket| {
                    if !receiver_started.get() {
                        let tries = interrupted.get() + 1;
                        interrupted.set(tries);
                        // The limit makes the original starvation fail promptly.
                        return Err(if tries > 128 {
                            ErrorKind::TimedOut
                        } else {
                            ErrorKind::Interrupted
                        }
                        .into());
                    }
                    socket.write(b"y")
                }),
                async {
                    receiver_started.set(true);
                    let mut data = [0; 1];
                    b.read_with(|mut socket| socket.read(&mut data)).await?;
                    Ok(data[0])
                },
            )
        })
        .unwrap()
        .unwrap();
    assert_eq!(result, (1, b'y'));
    assert!((1..=128).contains(&interrupted.get()));
}
