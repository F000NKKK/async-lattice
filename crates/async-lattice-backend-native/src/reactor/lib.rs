use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd};
#[cfg(windows)]
use std::os::windows::io::AsSocket;

use async_lattice_core::runtime::{waiters::drop_guarded, waker::wake_guarded};
use async_lattice_platform::readiness::Interest;

use crate::{
    Registered,
    poller::{DEFAULT_ERROR, Event, Handle, Poller, READ, WRITE},
};

pub(crate) struct Entry {
    pub(crate) handle: Handle,
    pub(crate) read: Option<Waker>,
    pub(crate) write: Option<Waker>,
    pub(crate) installed: u8,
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
    poller: Poller,
    state: Mutex<State>,
    #[cfg(windows)]
    pub(crate) event_waits: crate::event_wait::EventWaits,
}

impl Inner {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn update(&self, token: u64, entry: &mut Entry) -> io::Result<()> {
        let mut wanted = 0;
        if entry.read.is_some() {
            wanted |= READ;
        }
        if entry.write.is_some() {
            wanted |= WRITE;
        }
        if let Err(error) = self
            .poller
            .update(token, &entry.handle, &mut entry.installed, wanted)
        {
            entry.error = Some(error.raw_os_error().unwrap_or(DEFAULT_ERROR));
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn remove(&self, token: u64) {
        let entry = self.lock().entries.remove(&token);
        if let Some(mut entry) = entry {
            let read = entry.read.take();
            let write = entry.write.take();
            let _ = self.update(token, &mut entry);
            // Drop registrations after the map lock has been released.
            if let Some(waker) = read {
                drop_guarded(waker);
            }
            if let Some(waker) = write {
                drop_guarded(waker);
            }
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
            wake_guarded(waker);
        }
    }

    fn dispatch(&self, token: u64, flags: u8) {
        let mut state = self.lock();
        let Some(entry) = state.entries.get_mut(&token) else {
            return;
        };
        let mut read = if flags & READ != 0 {
            entry.read.take()
        } else {
            None
        };
        let mut write = if flags & WRITE != 0 {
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
            wake_guarded(waker);
        }
        if let Some(waker) = write {
            wake_guarded(waker);
        }
    }
}

/// A cloneable handle to an explicitly driven native readiness reactor.
#[derive(Clone)]
pub struct Reactor(pub(crate) Arc<Inner>);

impl Reactor {
    /// Creates the native poller and wake source without starting a worker.
    pub fn new() -> io::Result<Self> {
        Ok(Self(Arc::new(Inner {
            poller: Poller::new()?,
            #[cfg(windows)]
            event_waits: crate::event_wait::EventWaits::default(),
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
    #[cfg(unix)]
    pub fn register<T: AsFd + Send + Sync>(&self, source: T) -> io::Result<Registered<T>> {
        let handle = source.as_fd().as_raw_fd();
        self.register_source(source, handle)
    }

    /// Takes ownership of a nonblocking Winsock socket. Tokens never recycle.
    /// The caller must configure nonblocking mode before registration.
    #[cfg(windows)]
    pub fn register<T: AsSocket + Send + Sync + 'static>(
        &self,
        source: T,
    ) -> io::Result<Registered<T>> {
        let source = Arc::new(source);
        let handle: Handle = source.clone();
        self.register_source(source, handle)
    }

    fn register_source<T>(
        &self,
        source: crate::source::OwnedSource<T>,
        handle: Handle,
    ) -> io::Result<Registered<T>> {
        let mut state = self.0.lock();
        let token = state.next;
        state.next = token
            .checked_add(1)
            .ok_or_else(|| io::Error::other("reactor registration token space exhausted"))?;
        state.entries.insert(
            token,
            Entry {
                handle,
                read: None,
                write: None,
                installed: 0,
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
        #[cfg(windows)]
        let expired = expired + self.0.event_waits.dispatch();
        let timeout = if expired != 0 || timeout.is_zero() {
            Duration::ZERO
        } else {
            let deadline = self
                .0
                .lock()
                .timers
                .first_key_value()
                .map(|((deadline, _), _)| *deadline);
            // Reading the clock does not require holding the queue lock.
            deadline.map_or(timeout, |deadline| {
                timeout.min(deadline.saturating_duration_since(Instant::now()))
            })
        };
        let mut events = [Event::default(); 64];
        let count = match self.0.poller.wait(timeout, &mut events) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => 0,
            Err(error) => return Err(error),
        };
        for event in &events[..count] {
            if event.token != 0 {
                self.0.dispatch(event.token, event.flags);
            }
        }
        #[cfg(windows)]
        let count = count + self.0.event_waits.dispatch();
        Ok(expired + count + self.0.dispatch_timers())
    }

    /// Drives one root future on this thread until it completes or reaches
    /// the deadline. This is an explicit single-root driver, not a task pool.
    /// The future is dropped on timeout. Do not nest or concurrently drive it.
    pub fn block_on_until<T>(
        &self,
        deadline: Instant,
        future: impl Future<Output = T>,
    ) -> io::Result<T> {
        self.drive(future, Some(deadline), || false)
    }

    /// The callback pumps background work and reports whether it is still
    /// ready. A bare reactor has no scheduler and supplies a no-op callback.
    pub(crate) fn drive<T>(
        &self,
        future: impl Future<Output = T>,
        deadline: Option<Instant>,
        mut pump_ready: impl FnMut() -> bool,
    ) -> io::Result<T> {
        // A stop or enqueued task wakes the reactor. The finite idle timeout
        // is only a fallback and keeps time conversion portable.
        const IDLE_WAIT: Duration = Duration::from_secs(60);
        let expired = || deadline.is_some_and(|end| Instant::now() >= end);
        let waker = self.driver_waker();
        let mut cx = Context::from_waker(&waker);
        let mut future = async_lattice_core::pin!(future);
        loop {
            if expired() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                if expired() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                return Ok(value);
            }

            let timeout = if pump_ready() {
                Duration::ZERO
            } else {
                deadline.map_or(IDLE_WAIT, |end| {
                    end.saturating_duration_since(Instant::now())
                })
            };
            self.wait(timeout)?;
        }
    }
}

impl Wake for Inner {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.poller.wake();
    }
}

#[cfg(test)]
mod tests;
