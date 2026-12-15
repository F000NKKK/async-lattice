use std::{
    cell::Cell,
    collections::VecDeque,
    future::{Future, pending},
    io,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
};

use async_lattice_platform::readiness::{Interest, ReadySource, retry_io};

#[derive(Debug, Clone, Copy)]
enum Readiness {
    Ready,
    Fail(i32),
    Block,
}

struct Source {
    readiness: Readiness,
    seen: Mutex<Vec<Interest>>,
    active: AtomicUsize,
}

struct Registration<'a>(&'a AtomicUsize);

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Source {
    const fn new(readiness: Readiness) -> Self {
        Self {
            readiness,
            seen: Mutex::new(Vec::new()),
            active: AtomicUsize::new(0),
        }
    }

    fn expect_interests(&self, interests: &[Interest]) {
        assert_eq!(&*self.seen.lock().unwrap(), interests);
    }
}

impl ReadySource for Source {
    async fn ready(&self, interest: Interest) -> io::Result<()> {
        self.seen.lock().unwrap().push(interest);
        self.active.fetch_add(1, Ordering::Relaxed);
        let _registration = Registration(&self.active);
        match self.readiness {
            Readiness::Ready => Ok(()),
            Readiness::Fail(code) => Err(io::Error::from_raw_os_error(code)),
            Readiness::Block => pending().await,
        }
    }
}

#[test]
fn interrupted_syscalls_skip_waiting_and_spurious_readiness_rearms() {
    let source = Source::new(Readiness::Ready);
    let mut steps = VecDeque::from([
        Err(io::ErrorKind::Interrupted),
        Err(io::ErrorKind::WouldBlock),
        Err(io::ErrorKind::WouldBlock),
        Err(io::ErrorKind::Interrupted),
        Ok(b'x'),
    ]);
    let mut future = std::pin::pin!(retry_io(&source, Interest::Read, || steps
        .pop_front()
        .expect("unexpected extra syscall")
        .map_err(io::Error::from)));
    let Poll::Ready(result) = future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("this source completes each readiness wait immediately");
    };
    assert_eq!(result.unwrap(), b'x');
    source.expect_interests(&[Interest::Read, Interest::Read]);
    assert_eq!(source.active.load(Ordering::Relaxed), 0);
}

#[test]
fn cancellation_drops_the_registration_without_retrying_the_operation() {
    let source = Source::new(Readiness::Block);
    let calls = Cell::new(0);
    {
        let operation = || -> io::Result<()> {
            calls.set(calls.get() + 1);
            Err(io::ErrorKind::WouldBlock.into())
        };
        let mut future = std::pin::pin!(retry_io(&source, Interest::Write, operation));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert_eq!(source.active.load(Ordering::Relaxed), 1);
    }
    assert_eq!(calls.get(), 1);
    source.expect_interests(&[Interest::Write]);
    assert_eq!(source.active.load(Ordering::Relaxed), 0);
}

#[test]
fn readiness_error_is_forwarded_without_an_extra_syscall() {
    const RAW_ERROR: i32 = 12345;
    let source = Source::new(Readiness::Fail(RAW_ERROR));
    let calls = Cell::new(0);
    let mut future = std::pin::pin!(retry_io(&source, Interest::Write, || -> io::Result<()> {
        calls.set(calls.get() + 1);
        Err(io::ErrorKind::WouldBlock.into())
    }));
    let Poll::Ready(result) = future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("the readiness error must be returned immediately");
    };
    assert_eq!(result.unwrap_err().raw_os_error(), Some(RAW_ERROR));
    assert_eq!(calls.get(), 1);
    source.expect_interests(&[Interest::Write]);
    assert_eq!(source.active.load(Ordering::Relaxed), 0);
}
