use std::{
    future::poll_fn,
    io,
    sync::atomic::{AtomicBool, Ordering},
    task::{Context, Poll},
};

use async_lattice_core::{
    io::{Buffer, validate_io_count},
    runtime::{waiters::drop_guarded, waker::wake_guarded},
};
use async_lattice_platform::readiness::{Interest, ReadySource, retry_io};

use crate::Reactor;

#[cfg(unix)]
pub(crate) type OwnedSource<T> = T;
#[cfg(windows)]
pub(crate) type OwnedSource<T> = std::sync::Arc<T>;

/// Owns a registered source. Deregistration precedes closing the descriptor.
pub struct Registered<T> {
    source: OwnedSource<T>,
    reactor: Reactor,
    token: u64,
    read: AtomicBool,
    write: AtomicBool,
}

impl<T> Registered<T> {
    pub(crate) fn new(source: OwnedSource<T>, reactor: Reactor, token: u64) -> Self {
        Self {
            source,
            reactor,
            token,
            read: AtomicBool::new(false),
            write: AtomicBool::new(false),
        }
    }

    /// Borrows the owning reactor for registering newly accepted sources.
    pub fn reactor(&self) -> &Reactor {
        &self.reactor
    }

    /// Borrows the nonblocking source.
    pub fn get_ref(&self) -> &T {
        &self.source
    }
}

impl<T: Send + Sync> Registered<T> {
    /// Retries a nonblocking read or accept on readiness.
    pub async fn read_with<R>(
        &self,
        mut operation: impl FnMut(&T) -> io::Result<R>,
    ) -> io::Result<R> {
        retry_io(self, Interest::Read, || operation(&self.source)).await
    }

    /// Reads into caller-owned initialized storage and returns its received prefix.
    ///
    /// The nonblocking operation receives the full mutable destination and returns
    /// the byte count plus any metadata, such as a datagram's sender. The owner
    /// must expose the same bytes via `AsRef` and `AsMut`. Empty destinations are
    /// rejected, but a successful zero-byte read returns an empty view.
    ///
    /// On success the same storage is returned without a user-space copy. On
    /// error or cancellation the owner is dropped, so a lease can rejoin its pool.
    pub async fn read_owned<B, R>(
        &self,
        mut owner: B,
        mut operation: impl FnMut(&T, &mut [u8]) -> io::Result<(usize, R)>,
    ) -> io::Result<(Buffer<B>, R)>
    where
        B: AsRef<[u8]> + AsMut<[u8]> + Send,
    {
        let (count, metadata) = self
            .read_with(|source| {
                let destination = owner.as_mut();
                let capacity = destination.len();
                if capacity == 0 {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                let (count, metadata) = operation(source, destination)?;
                Ok((validate_io_count(capacity, count)?, metadata))
            })
            .await?;
        let mut received = Buffer::new(owner);
        received
            .retain(0..count)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        Ok((received, metadata))
    }

    /// Retries a nonblocking write on readiness.
    pub async fn write_with<R>(
        &self,
        mut operation: impl FnMut(&T) -> io::Result<R>,
    ) -> io::Result<R> {
        retry_io(self, Interest::Write, || operation(&self.source)).await
    }
}

impl<T> Drop for Registered<T> {
    fn drop(&mut self) {
        self.reactor.0.remove(self.token);
    }
}

impl<T: Send + Sync> ReadySource for Registered<T> {
    async fn ready(&self, interest: Interest) -> io::Result<()> {
        let active = match interest {
            Interest::Read => &self.read,
            Interest::Write => &self.write,
        };
        if active.swap(true, Ordering::AcqRel) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut waiter = Waiter {
            source: self,
            interest,
            active,
            registered: false,
        };
        poll_fn(|cx| waiter.poll(cx)).await
    }
}

struct Waiter<'a, T> {
    source: &'a Registered<T>,
    interest: Interest,
    active: &'a AtomicBool,
    registered: bool,
}

impl<T> Waiter<'_, T> {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let reactor = &self.source.reactor.0;
        let token = self.source.token;
        // Only an already-installed waiter needs the reuse/delivery check.
        // The active flag excludes other waiters in this direction.
        if self.registered {
            let mut state = reactor.lock();
            let entry = state.entries.get_mut(&token).expect("live registration");
            if let Some(error) = entry.error {
                return Poll::Ready(Err(io::Error::from_raw_os_error(error)));
            }
            let slot = entry.slot(self.interest);
            if slot.is_none() {
                self.registered = false;
                return Poll::Ready(Ok(()));
            }
            if slot
                .as_ref()
                .is_some_and(|waker| waker.will_wake(cx.waker()))
            {
                return Poll::Pending;
            }
        }
        // Never clone or drop an external waker under the reactor lock.
        let waker = cx.waker().clone();
        let mut state = reactor.lock();
        let entry = state.entries.get_mut(&token).expect("live registration");
        if let Some(error) = entry.error {
            drop(state);
            drop_guarded(waker);
            return Poll::Ready(Err(io::Error::from_raw_os_error(error)));
        }
        let slot = entry.slot(self.interest);
        if self.registered && slot.is_none() {
            self.registered = false;
            drop(state);
            drop_guarded(waker);
            return Poll::Ready(Ok(()));
        }
        let old = slot.replace(waker);
        self.registered = true;
        let result = reactor.update(token, entry);
        let (read, write) = if result.is_err() {
            (entry.read.take(), entry.write.take())
        } else {
            (None, None)
        };
        drop(state);
        if let Some(old) = old {
            drop_guarded(old);
        }
        if let Some(waker) = read {
            wake_guarded(waker);
        }
        if let Some(waker) = write {
            wake_guarded(waker);
        }
        match result {
            Ok(()) => Poll::Pending,
            Err(error) => Poll::Ready(Err(error)),
        }
    }
}

impl<T> Drop for Waiter<'_, T> {
    fn drop(&mut self) {
        if !self.registered {
            self.active.store(false, Ordering::Release);
            return;
        }
        let reactor = &self.source.reactor.0;
        let token = self.source.token;
        let mut state = reactor.lock();
        let entry = state.entries.get_mut(&token).expect("live registration");
        let old = entry.slot(self.interest).take();
        let (read, write) = if old.is_some() && reactor.update(token, entry).is_err() {
            (entry.read.take(), entry.write.take())
        } else {
            (None, None)
        };
        drop(state);
        self.active.store(false, Ordering::Release);
        if let Some(old) = old {
            drop_guarded(old);
        }
        if let Some(waker) = read {
            wake_guarded(waker);
        }
        if let Some(waker) = write {
            wake_guarded(waker);
        }
    }
}

#[cfg(test)]
mod tests;
