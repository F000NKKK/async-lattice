//! Runtime-independent stream I/O with borrowed buffers and concrete futures.

use std::{future::Future, io};

/// An asynchronous byte reader which can append to existing owned storage.
///
/// The adapter must append exactly the returned number of bytes, preserve
/// existing data, and not exceed the buffer's spare capacity. A zero result
/// with nonzero spare capacity means end-of-stream. The caller must provide
/// spare capacity before reading. No intermediate buffer is required.
pub trait AsyncRead: Send {
    /// Appends available bytes into the caller's existing allocation.
    fn read_append<'a>(
        &'a mut self,
        buffer: &'a mut Vec<u8>,
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a;
}

/// An asynchronous byte writer. Concrete adapters return concrete futures,
/// without mandatory boxing, copying or allocation.
pub trait AsyncWrite: Send {
    /// Writes up to the supplied slice's length, returning bytes consumed.
    fn write<'a>(
        &'a mut self,
        buffer: &'a [u8],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a;

    /// Flushes buffered output to the underlying transport.
    fn flush(&mut self) -> impl Future<Output = io::Result<()>> + Send + '_;
}

/// Writes the entire borrowed slice, handling short writes and interruption.
///
/// A zero write on a nonempty slice is an error. Cancellation may leave a
/// partially written prefix on the transport; the caller owns recovery.
pub async fn write_all<W: AsyncWrite + ?Sized>(
    writer: &mut W,
    mut buffer: &[u8],
) -> io::Result<()> {
    while !buffer.is_empty() {
        match writer.write(buffer).await {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) if n <= buffer.len() => buffer = &buffer[n..],
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Writer {
        steps: VecDeque<io::Result<usize>>,
        bytes: Vec<u8>,
        calls: usize,
    }

    impl AsyncWrite for Writer {
        async fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            let n = self.steps.pop_front().unwrap_or(Ok(buffer.len()))?;
            if n <= buffer.len() {
                self.bytes.extend_from_slice(&buffer[..n]);
            }
            Ok(n)
        }

        async fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn writer(steps: impl IntoIterator<Item = io::Result<usize>>) -> Writer {
        Writer {
            steps: steps.into_iter().collect(),
            bytes: Vec::new(),
            calls: 0,
        }
    }

    #[test]
    fn short_writes_and_interruptions_preserve_order() {
        let mut writer = writer([
            Ok(2),
            Err(io::ErrorKind::Interrupted.into()),
            Ok(1),
            Ok(3),
        ]);
        let data = [1, 2, 3, 4, 5, 6];
        crate::testsupport::block_on(write_all(&mut writer, &data)).unwrap();
        assert_eq!(writer.bytes, data);
        assert_eq!(writer.calls, 4);
    }

    #[test]
    fn empty_buffer_does_not_poll_writer() {
        let mut writer = writer([]);
        crate::testsupport::block_on(write_all(&mut writer, &[])).unwrap();
        assert_eq!(writer.calls, 0);
    }

    #[test]
    fn invalid_progress_is_rejected() {
        for (count, kind) in [
            (0, io::ErrorKind::WriteZero),
            (4, io::ErrorKind::InvalidData),
        ] {
            let mut writer = writer([Ok(count)]);
            let error = crate::testsupport::block_on(write_all(&mut writer, &[1, 2, 3]))
                .unwrap_err();
            assert_eq!(error.kind(), kind);
        }
    }
}
