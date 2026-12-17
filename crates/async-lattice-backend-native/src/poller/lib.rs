#[cfg(unix)]
use std::{
    io,
    os::fd::{FromRawFd, OwnedFd, RawFd},
};

#[cfg(unix)]
pub(crate) type Handle = RawFd;
#[cfg(windows)]
pub(crate) type Handle = std::sync::Arc<dyn std::os::windows::io::AsSocket + Send + Sync>;

#[cfg(unix)]
pub(crate) const DEFAULT_ERROR: i32 = libc::EIO;
#[cfg(windows)]
pub(crate) const DEFAULT_ERROR: i32 = 10014; // WSAEFAULT

pub(crate) const READ: u8 = 1;
pub(crate) const WRITE: u8 = 2;

#[derive(Clone, Copy, Default)]
pub(crate) struct Event {
    pub(crate) token: u64,
    pub(crate) flags: u8,
}

#[cfg(target_os = "macos")]
mod darwin;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub(crate) use darwin::Poller;
#[cfg(target_os = "linux")]
pub(crate) use linux::Poller;
#[cfg(windows)]
pub(crate) use windows::Poller;

#[cfg(unix)]
fn owned(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: callers transfer a new descriptor returned by the kernel.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}
