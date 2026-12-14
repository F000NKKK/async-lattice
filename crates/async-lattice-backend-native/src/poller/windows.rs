use std::{
    collections::BTreeMap,
    io,
    net::UdpSocket,
    os::windows::io::AsRawSocket,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use super::{Event, Handle, READ, WRITE};

// Winsock2.h native readiness flags. Only normal read/write interests
// are submitted; terminal conditions are returned by Winsock.
const POLLRDNORM: i16 = 0x0100;
const POLLWRNORM: i16 = 0x0010;
const TERMINAL: i16 = 0x0001 | 0x0002 | 0x0004;

#[repr(C)]
struct PollFd {
    fd: usize,
    events: i16,
    revents: i16,
}

#[link(name = "ws2_32")]
unsafe extern "system" {
    #[link_name = "WSAPoll"]
    fn wsa_poll(fds: *mut PollFd, count: u32, timeout: i32) -> i32;
    #[link_name = "WSAGetLastError"]
    fn last_error() -> i32;
}

pub(crate) struct Poller {
    receiver: UdpSocket,
    sender: UdpSocket,
    active: Mutex<BTreeMap<u64, (Handle, u8)>>,
    cursor: Mutex<u64>,
}

impl Poller {
    pub(crate) fn new() -> io::Result<Self> {
        // std initializes Winsock and owns both private wake sockets.
        let receiver = UdpSocket::bind("127.0.0.1:0")?;
        let sender = UdpSocket::bind("127.0.0.1:0")?;
        receiver.connect(sender.local_addr()?)?;
        sender.connect(receiver.local_addr()?)?;
        receiver.set_nonblocking(true)?;
        sender.set_nonblocking(true)?;
        Ok(Self {
            receiver,
            sender,
            active: Mutex::new(BTreeMap::new()),
            cursor: Mutex::new(0),
        })
    }

    pub(crate) fn update(
        &self,
        token: u64,
        socket: &Handle,
        installed: &mut u8,
        wanted: u8,
    ) -> io::Result<()> {
        if *installed == wanted {
            return Ok(());
        }
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if wanted == 0 {
            active.remove(&token);
        } else {
            active.insert(token, (socket.clone(), wanted));
        }
        *installed = wanted;
        drop(active);
        // Interrupt a wait whose snapshot predates this registration.
        self.wake();
        Ok(())
    }

    pub(crate) fn wait(&self, timeout: Duration, out: &mut [Event; 64]) -> io::Result<usize> {
        let cursor = *self.cursor.lock().unwrap_or_else(PoisonError::into_inner);
        // Keep sockets alive across a concurrent registration cancellation.
        let snapshot: Vec<_> = {
            let active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            active
                .range((
                    std::ops::Bound::Excluded(cursor),
                    std::ops::Bound::Unbounded,
                ))
                .chain(active.range(..=cursor))
                .map(|(&token, (handle, flags))| (token, handle.clone(), *flags))
                .collect()
        };
        let mut fds = Vec::with_capacity(snapshot.len() + 1);
        fds.push(PollFd {
            fd: self.receiver.as_raw_socket() as usize,
            events: POLLRDNORM,
            revents: 0,
        });
        for (_, socket, flags) in &snapshot {
            let events = i16::from(flags & READ != 0) * POLLRDNORM
                + i16::from(flags & WRITE != 0) * POLLWRNORM;
            fds.push(PollFd {
                fd: socket.as_socket().as_raw_socket() as usize,
                events,
                revents: 0,
            });
        }
        let count = u32::try_from(fds.len()).map_err(io::Error::other)?;
        let millis = timeout.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        // SAFETY: count initialized ABI-compatible records; sockets remain alive.
        if unsafe { wsa_poll(fds.as_mut_ptr(), count, millis) } == -1 {
            // SAFETY: reads the calling thread's Winsock error immediately.
            return Err(io::Error::from_raw_os_error(unsafe { last_error() }));
        }
        if fds[0].revents != 0 {
            let mut byte = [0; 1];
            // Bounded drain prevents a wake storm starving socket dispatch.
            for _ in 0..64 {
                match self.receiver.recv(&mut byte) {
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(error),
                }
            }
        }
        let mut written = 0;
        for ((token, _, _), fd) in snapshot.iter().zip(&fds[1..]) {
            if fd.revents == 0 {
                continue;
            }
            let terminal = fd.revents & TERMINAL != 0;
            out[written] = Event {
                token: *token,
                flags: u8::from(terminal || fd.revents & POLLRDNORM != 0) * READ
                    + u8::from(terminal || fd.revents & POLLWRNORM != 0) * WRITE,
            };
            written += 1;
            *self.cursor.lock().unwrap_or_else(PoisonError::into_inner) = *token;
            if written == out.len() {
                break;
            }
        }
        Ok(written)
    }

    pub(crate) fn wake(&self) {
        // A full receive queue already contains a pending wake.
        loop {
            match self.sender.send(&[1]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                _ => break,
            }
        }
    }
}
