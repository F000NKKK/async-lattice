use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
    ptr,
    time::Duration,
};

use super::{Event, Handle, READ, WRITE, owned};

pub(crate) struct Poller {
    queue: OwnedFd,
}

fn event(ident: usize, filter: i16, flags: u16, fflags: u32, token: usize) -> libc::kevent {
    libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data: 0,
        udata: token as *mut libc::c_void,
    }
}

impl Poller {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: kqueue returns a new descriptor.
        let queue = owned(unsafe { libc::kqueue() })?;
        // SAFETY: fcntl operates on the owned descriptor.
        if unsafe { libc::fcntl(queue.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
        let poller = Self { queue };
        poller.change(event(
            0,
            libc::EVFILT_USER,
            libc::EV_ADD | libc::EV_CLEAR,
            0,
            0,
        ))?;
        Ok(poller)
    }

    fn change(&self, event: libc::kevent) -> io::Result<()> {
        loop {
            // SAFETY: valid owned queue and one initialized change record.
            let result = unsafe {
                libc::kevent(
                    self.queue.as_raw_fd(),
                    &event,
                    1,
                    ptr::null_mut(),
                    0,
                    ptr::null(),
                )
            };
            if result >= 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    pub(crate) fn update(
        &self,
        token: u64,
        fd: &Handle,
        installed: &mut u8,
        wanted: u8,
    ) -> io::Result<()> {
        let token = usize::try_from(token)
            .map_err(|_| io::Error::other("reactor token exceeds pointer width"))?;
        for (bit, filter) in [(READ, libc::EVFILT_READ), (WRITE, libc::EVFILT_WRITE)] {
            if *installed & bit == wanted & bit {
                continue;
            }
            let adding = wanted & bit != 0;
            let flags = if adding {
                libc::EV_ADD
            } else {
                libc::EV_DELETE
            };
            self.change(event(*fd as usize, filter, flags, 0, token))?;
            if adding {
                *installed |= bit;
            } else {
                *installed &= !bit;
            }
        }
        Ok(())
    }

    pub(crate) fn wait(&self, timeout: Duration, out: &mut [Event; 64]) -> io::Result<usize> {
        let timeout = libc::timespec {
            tv_sec: timeout.as_secs().min(i64::MAX as u64) as libc::time_t,
            tv_nsec: timeout.subsec_nanos().into(),
        };
        let mut events = [event(0, 0, 0, 0, 0); 64];
        // SAFETY: the queue, timeout and initialized output records are valid.
        let count = unsafe {
            libc::kevent(
                self.queue.as_raw_fd(),
                ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as i32,
                &timeout,
            )
        };
        if count == -1 {
            return Err(io::Error::last_os_error());
        }
        for (event, item) in events[..count as usize].iter().zip(out) {
            let flags = match event.filter {
                libc::EVFILT_READ => READ,
                libc::EVFILT_WRITE => WRITE,
                _ => 0,
            };
            *item = Event {
                token: event.udata as usize as u64,
                flags,
            };
        }
        Ok(count as usize)
    }

    pub(crate) fn wake(&self) {
        let _ = self.change(event(0, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER, 0));
    }
}
