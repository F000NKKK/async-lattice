//! Runtime-independent readiness and retry contracts for nonblocking I/O.

use std::{future::Future, io};

/// Direction of an I/O readiness notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interest {
    /// A read or accept may make progress.
    Read,
    /// A write or connect may make progress.
    Write,
}

/// A registered nonblocking source. Notifications may be spurious.
/// Implementations must not lose readiness between WouldBlock and waiting.
/// Dropping the readiness future releases its waiter registration.
/// At most one waiter per direction is required; overlap must fail explicitly.
pub trait ReadySource: Send + Sync {
    /// Waits until the source may make progress in the requested direction.
    fn ready(&self, interest: Interest) -> impl Future<Output = io::Result<()>> + Send + '_;
}

/// Retries a nonblocking syscall on readiness. The operation must return
/// WouldBlock without consuming data or changing caller-visible buffer length.
/// Interruptions are retried; all other errors propagate unchanged.
pub async fn retry_io<T>(
    source: &impl ReadySource,
    interest: Interest,
    mut operation: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    loop {
        match operation() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                source.ready(interest).await?;
            }
            result => return result,
        }
    }
}
