use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    io,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

use async_lattice_platform::readiness::Interest;

use crate::Registered;

pub(crate) struct Entry {
    pub(crate) fd: RawFd,
    pub(crate) read: Option<Waker>,
    pub(crate) write: Option<Waker>,
    pub(crate) installed: bool,
    pub(crate) error: Option<i32>,
}

impl Entry {
    pub(crate) fn slot(&mut self, interest: Interest) -> &mut Option<Waker> {
        match interest {
            Interest::Read => &mut self.read,
            Interest::Write => &mut self.write,
        }
    }
}

pub(crate) struct State {
    next: u64,
    pub(crate) entries: HashMap<u64, Entry>,
    pub(crate) timers: BTreeMap<(Instant, u64), Waker>,
    pub(crate) next_timer: u64,
}

pub(crate) struct Inner {
    epoll: OwnedFd,
    wake: OwnedFd,
    state: Mutex<State>,
}

impl Inner {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn update(&self, token: u64, entry: &mut Entry) -> io::Result<()> {
        let mut flags = 0;
        if entry.read.is_some() {
            flags |= libc::EPOLLIN | libc::EPOLLRDHUP;
        }
        if entry.write.is_some() {
            flags |= libc::EPOLLOUT;
        }
        if flags == 0 && !entry.installed {
            return Ok(());
        }
        let operation = match (entry.installed, flags == 0) {
            (true, true) => libc::EPOLL_CTL_DEL,
            (true, false) => libc::EPOLL_CTL_MOD,
            (false, _) => libc::EPOLL_CTL_ADD,
        };
        let mut event = libc::epoll_event {
            events: flags as u32,
            u64: token,
        };
        // SAFETY: the registered source owns the live descriptor; epoll and
        // event storage remain valid throughout the call. DEL ignores event.
        let result =
            unsafe { libc::epoll_ctl(self.epoll.as_raw_fd(), operation, entry.fd, &raw mut event) };
        if result == -1 {
            let error = io::Error::last_os_error();
            entry.error = Some(error.raw_os_error().unwrap_or(libc::EIO));
            return Err(error);
        }
        entry.installed = flags != 0;
        Ok(())
    }

    pub(crate) fn remove(&self, token: u64) {
        let entry = self.lock().entries.remove(&token);
        if let Some(mut entry) = entry {
            let read = entry.read.take();
            let write = entry.write.take();
            let _ = self.update(token, &mut entry);
            // Drop registrations after the map lock has been released.
            drop((read, write));
        }
    }

    // Remove one due timer at a time; foreign wakers execute without the lock.
    fn dispatch_timers(&self) -> usize {
        let mut count = 0;
        loop {
            let waker = {
                let mut state = self.lock();
                if state
                    .timers
                    .first_key_value()
                    .is_some_and(|((deadline, _), _)| *deadline <= Instant::now())
                {
                    state.timers.pop_first().map(|(_, waker)| waker)
                } else {
                    None
                }
            };
            let Some(waker) = waker else {
                return count;
            };
            count += 1;
            waker.wake();
        }
    }

    fn dispatch(&self, token: u64, flags: u32) {
        let mut state = self.lock();
        let Some(entry) = state.entries.get_mut(&token) else {
            return;
        };
        let flags = flags as i32;
        let terminal = flags & (libc::EPOLLERR | libc::EPOLLHUP) != 0;
        let mut read = if terminal || flags & (libc::EPOLLIN | libc::EPOLLRDHUP) != 0 {
            entry.read.take()
        } else {
            None
        };
        let mut write = if terminal || flags & libc::EPOLLOUT != 0 {
            entry.write.take()
        } else {
            None
        };
        if self.update(token, entry).is_err() {
            read = read.or_else(|| entry.read.take());
            write = write.or_else(|| entry.write.take());
        }
        drop(state);
        if let Some(waker) = read {
            waker.wake();
        }
        if let Some(waker) = write {
            waker.wake();
        }
    }
}

/// A cloneable handle to an explicitly driven Linux readiness reactor.
#[derive(Clone)]
pub struct Reactor(pub(crate) Arc<Inner>);

impl Reactor {
    /// Creates the epoll and wake descriptors without starting a worker.
    pub fn new() -> io::Result<Self> {
        // SAFETY: successful calls return newly owned descriptors.
        let epoll = owned(unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) })?;
        let wake = owned(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) })?;
        let mut event = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: 0,
        };
        // SAFETY: both owned descriptors and event storage are valid.
        if unsafe {
            libc::epoll_ctl(
                epoll.as_raw_fd(),
                libc::EPOLL_CTL_ADD,
                wake.as_raw_fd(),
                &raw mut event,
            )
        } == -1
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(Arc::new(Inner {
            epoll,
            wake,
            state: Mutex::new(State {
                next: 1,
                entries: HashMap::new(),
                timers: BTreeMap::new(),
                next_timer: 0,
            }),
        })))
    }

    /// Takes ownership of a nonblocking source. Tokens are never recycled.
    /// The caller must configure nonblocking mode before registration.
    pub fn register<T: AsFd + Send + Sync>(&self, source: T) -> io::Result<Registered<T>> {
        let fd = source.as_fd().as_raw_fd();
        let mut state = self.0.lock();
        let token = state.next;
        state.next = token
            .checked_add(1)
            .ok_or_else(|| io::Error::other("reactor registration token space exhausted"))?;
        state.entries.insert(
            token,
            Entry {
                fd,
                read: None,
                write: None,
                installed: false,
                error: None,
            },
        );
        drop(state);
        Ok(Registered::new(source, self.clone(), token))
    }

    /// Returns a waker that interrupts the reactor's event wait.
    /// Useful for integrating an application-owned task scheduler.
    pub fn driver_waker(&self) -> Waker {
        Waker::from(Arc::clone(&self.0))
    }

    /// Dispatches readiness notifications. A nonzero timeout may block the
    /// calling thread: call this only from an explicit reactor driver, not
    /// inside an asynchronous operation. One driver may wait at a time.
    pub fn wait(&self, timeout: Duration) -> io::Result<usize> {
        let expired = self.0.dispatch_timers();
        let timeout = if expired != 0 {
            Duration::ZERO
        } else {
            let state = self.0.lock();
            state
                .timers
                .first_key_value()
                .map_or(timeout, |((deadline, _), _)| {
                    timeout.min(deadline.saturating_duration_since(Instant::now()))
                })
        };
        // Round up: sub-millisecond deadlines must not busy-spin.
        let milliseconds = timeout.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        let mut events = [libc::epoll_event { events: 0, u64: 0 }; 64];
        // SAFETY: the buffer contains 64 initialized event records.
        let count = unsafe {
            libc::epoll_wait(
                self.0.epoll.as_raw_fd(),
                events.as_mut_ptr(),
                events.len() as i32,
                milliseconds,
            )
        };
        if count == -1 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(expired + self.0.dispatch_timers());
            }
            return Err(error);
        }
        for event in &events[..count as usize] {
            let token = event.u64;
            if token == 0 {
                let mut value = 0u64;
                // SAFETY: eventfd reads exactly eight initialized bytes.
                unsafe {
                    libc::read(self.0.wake.as_raw_fd(), (&raw mut value).cast(), 8);
                }
            } else {
                self.0.dispatch(token, event.events);
            }
        }
        Ok(expired + count as usize + self.0.dispatch_timers())
    }

    /// Drives one root future on this thread until it completes or reaches
    /// the deadline. This is an explicit single-root driver, not a task pool.
    /// The future is dropped on timeout. Do not nest or concurrently drive it.
    pub fn block_on_until<T>(
        &self,
        deadline: Instant,
        future: impl Future<Output = T>,
    ) -> io::Result<T> {
        let waker = Waker::from(Arc::clone(&self.0));
        let mut context = Context::from_waker(&waker);
        let mut future = async_lattice_core::pin!(future);
        loop {
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                return Ok(value);
            }
            self.wait(deadline.saturating_duration_since(Instant::now()))?;
        }
    }
}

impl Wake for Inner {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let value = 1u64;
        // SAFETY: valid eventfd and an eight-byte initialized input. A full
        // nonblocking counter already represents a pending wake.
        loop {
            let result =
                unsafe { libc::write(self.wake.as_raw_fd(), (&raw const value).cast(), 8) };
            if result >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break;
            }
        }
    }
}

fn owned(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: callers transfer a new descriptor returned by the kernel.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}
