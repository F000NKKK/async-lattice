use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
    time::Duration,
};

use super::{Event, Handle, READ, WRITE, owned};

pub(crate) struct Poller {
    epoll: OwnedFd,
    wake: OwnedFd,
}

impl Poller {
    pub(crate) fn new() -> io::Result<Self> {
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
        Ok(Self { epoll, wake })
    }

    pub(crate) fn update(
        &self,
        token: u64,
        fd: &Handle,
        installed: &mut u8,
        wanted: u8,
    ) -> io::Result<()> {
        // The socket registration is level-triggered, not one-shot. A new
        // userspace waker does not need to rearm an unchanged kernel mask.
        if *installed == wanted {
            return Ok(());
        }
        let mut flags = 0;
        if wanted & READ != 0 {
            flags |= libc::EPOLLIN | libc::EPOLLRDHUP;
        }
        if wanted & WRITE != 0 {
            flags |= libc::EPOLLOUT;
        }
        let operation = match (*installed != 0, wanted == 0) {
            (true, true) => libc::EPOLL_CTL_DEL,
            (true, false) => libc::EPOLL_CTL_MOD,
            (false, _) => libc::EPOLL_CTL_ADD,
        };
        let mut event = libc::epoll_event {
            events: flags as u32,
            u64: token,
        };
        // SAFETY: the source owns fd and event storage is valid.
        if unsafe { libc::epoll_ctl(self.epoll.as_raw_fd(), operation, *fd, &raw mut event) } == -1
        {
            return Err(io::Error::last_os_error());
        }
        *installed = wanted;
        Ok(())
    }

    pub(crate) fn wait(&self, timeout: Duration, out: &mut [Event; 64]) -> io::Result<usize> {
        let milliseconds = timeout.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        let mut events = [libc::epoll_event { events: 0, u64: 0 }; 64];
        // SAFETY: the buffer contains 64 initialized event records.
        let count = unsafe {
            libc::epoll_wait(
                self.epoll.as_raw_fd(),
                events.as_mut_ptr(),
                events.len() as i32,
                milliseconds,
            )
        };
        if count == -1 {
            return Err(io::Error::last_os_error());
        }
        for (event, item) in events[..count as usize].iter().zip(out) {
            let token = event.u64;
            let flags = event.events as i32;
            if token == 0 {
                let mut value = 0u64;
                // SAFETY: eventfd reads eight bytes into initialized storage.
                unsafe {
                    libc::read(self.wake.as_raw_fd(), (&raw mut value).cast(), 8);
                }
            }
            let terminal = flags & (libc::EPOLLERR | libc::EPOLLHUP) != 0;
            *item = Event {
                token,
                flags: u8::from(terminal || flags & (libc::EPOLLIN | libc::EPOLLRDHUP) != 0) * READ
                    + u8::from(terminal || flags & libc::EPOLLOUT != 0) * WRITE,
            };
        }
        Ok(count as usize)
    }

    pub(crate) fn wake(&self) {
        let value = 1u64;
        // SAFETY: valid eventfd and an eight-byte initialized input.
        loop {
            let result =
                unsafe { libc::write(self.wake.as_raw_fd(), (&raw const value).cast(), 8) };
            if result >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_interest_does_not_consult_the_descriptor() {
        let poller = Poller::new().unwrap();
        // An invalid descriptor makes any accidental epoll_ctl call fail.
        let unavailable = -1;
        let mut installed = READ;
        poller
            .update(1, &unavailable, &mut installed, READ)
            .unwrap();
        assert_eq!(installed, READ);
        let error = poller
            .update(1, &unavailable, &mut installed, 0)
            .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EBADF));
        assert_eq!(installed, READ);
    }
}
