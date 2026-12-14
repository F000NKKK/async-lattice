//! Runtime-independent stream I/O with borrowed buffers and concrete futures.

use std::{fmt, future::Future, io, ops::Range};

/// An invalid byte range relative to the current buffer view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferRangeError;

impl fmt::Display for BufferRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("byte range exceeds current buffer view")
    }
}

impl std::error::Error for BufferRangeError {}

/// Move-only byte view which retains its original storage owner.
///
/// The owner can be a vector, boxed slice, pool lease, or another type
/// implementing `AsRef<[u8]>`. Narrowing changes offsets, not bytes.
/// Dropping the view drops the owner exactly once; there is no implicit
/// allocation, reference count, copy, or runtime dependency.
///
/// An owner must expose the same initialized byte region throughout its
/// lifetime while held by this view. For mutable owners, `AsMut<[u8]>`
/// must expose the same region as `AsRef<[u8]>`.
#[derive(Debug)]
pub struct OwnedBuffer<B> {
    owner: B,
    range: Range<usize>,
}

impl<B: AsRef<[u8]>> OwnedBuffer<B> {
    /// Moves an existing owner into a view of its initialized bytes.
    pub fn new(owner: B) -> Self {
        let end = owner.as_ref().len();
        Self {
            owner,
            range: 0..end,
        }
    }

    /// Length of the visible byte range.
    pub fn len(&self) -> usize {
        self.range.len()
    }

    /// Whether the visible range is empty.
    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// Current view's range relative to the original owner's byte region.
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    /// Retains only a range relative to the current view.
    /// On failure the owner and previous range are unchanged.
    pub fn retain(&mut self, range: Range<usize>) -> Result<(), BufferRangeError> {
        if range.start > range.end || range.end > self.len() {
            return Err(BufferRangeError);
        }
        let base = self.range.start;
        self.range = base + range.start..base + range.end;
        Ok(())
    }

    /// Moves the storage owner and visible range out without copying.
    /// The caller can return a pool lease or reuse the original allocation.
    pub fn into_parts(self) -> (B, Range<usize>) {
        (self.owner, self.range)
    }
}

impl<B: AsRef<[u8]>> AsRef<[u8]> for OwnedBuffer<B> {
    fn as_ref(&self) -> &[u8] {
        &self.owner.as_ref()[self.range.clone()]
    }
}

impl<B: AsRef<[u8]> + AsMut<[u8]>> AsMut<[u8]> for OwnedBuffer<B> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.owner.as_mut()[self.range.clone()]
    }
}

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
    fn owned_buffer_keeps_allocation_across_layer_ranges() {
        let bytes = b"headpayloadtail".to_vec();
        let pointer = bytes.as_ptr();
        let mut buffer = OwnedBuffer::new(bytes);
        buffer.retain(4..11).unwrap();
        assert_eq!(buffer.as_ref(), b"payload");
        assert_eq!(buffer.as_ref().as_ptr(), pointer.wrapping_add(4));
        buffer.retain(1..6).unwrap();
        assert_eq!(buffer.range(), 5..10);
        buffer.as_mut()[0] = b'A';
        assert_eq!(buffer.as_ref(), b"Ayloa");
        let (bytes, range) = buffer.into_parts();
        assert_eq!(bytes.as_ptr(), pointer);
        assert_eq!(&bytes[range], b"Ayloa");
    }

    #[test]
    fn owned_buffer_invalid_ranges_preserve_view_and_empty_end() {
        let mut buffer = OwnedBuffer::new(b"abc".to_vec());
        buffer.retain(1..3).unwrap();
        assert_eq!(buffer.retain(0..3), Err(BufferRangeError));
        let reversed = Range { start: 2, end: 1 };
        assert_eq!(buffer.retain(reversed), Err(BufferRangeError));
        assert_eq!(buffer.as_ref(), b"bc");
        buffer.retain(2..2).unwrap();
        assert!(buffer.is_empty());
        assert_eq!(buffer.range(), 3..3);
    }

    #[test]
    fn owned_buffer_drops_a_lease_once() {
        struct Lease<'a> {
            bytes: [u8; 8],
            drops: &'a std::cell::Cell<usize>,
        }

        impl AsRef<[u8]> for Lease<'_> {
            fn as_ref(&self) -> &[u8] {
                &self.bytes
            }
        }

        impl Drop for Lease<'_> {
            fn drop(&mut self) {
                self.drops.set(self.drops.get() + 1);
            }
        }

        let drops = std::cell::Cell::new(0);
        let mut buffer = OwnedBuffer::new(Lease {
            bytes: [0; 8],
            drops: &drops,
        });
        buffer.retain(2..6).unwrap();
        let moved = buffer;
        assert_eq!(drops.get(), 0);
        drop(moved);
        assert_eq!(drops.get(), 1);
    }

    #[test]
    fn short_writes_and_interruptions_preserve_order() {
        let mut writer = writer([Ok(2), Err(io::ErrorKind::Interrupted.into()), Ok(1), Ok(3)]);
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
            let error =
                crate::testsupport::block_on(write_all(&mut writer, &[1, 2, 3])).unwrap_err();
            assert_eq!(error.kind(), kind);
        }
    }
}
