//! Runtime-independent stream I/O with borrowed buffers and concrete futures.

use std::{future::Future, io};

pub use mem_materia_core::{
    Buffer as OwnedBuffer, BufferChain as SegmentedBuffer, Cursor as BufferCursor,
    RangeError as BufferRangeError, Segment as BufferSegment, SharedBuffer,
};

/// A provider reported more bytes than the operation permitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidIoCount {
    /// Maximum permitted byte count.
    pub limit: usize,
    /// Byte count reported by the provider.
    pub actual: usize,
}

impl std::fmt::Display for InvalidIoCount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "invalid I/O count: limit {}, got {}",
            self.limit, self.actual
        )
    }
}

impl std::error::Error for InvalidIoCount {}

/// Validates a byte count against the available buffer capacity.
pub const fn validate_io_count(limit: usize, actual: usize) -> Result<usize, InvalidIoCount> {
    if actual <= limit {
        Ok(actual)
    } else {
        Err(InvalidIoCount { limit, actual })
    }
}

/// A message-oriented provider reported a successful but incomplete transfer.
/// Unlike a stream short write, a message short write must not be resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMessageCount {
    /// Required complete message length.
    pub expected: usize,
    /// Byte count reported by the provider.
    pub actual: usize,
}

impl std::fmt::Display for InvalidMessageCount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "invalid message count: expected {}, got {}",
            self.expected, self.actual
        )
    }
}

impl std::error::Error for InvalidMessageCount {}

/// Validates the reported count of a successful atomic message transfer.
pub const fn validate_message_count(
    expected: usize,
    actual: usize,
) -> Result<usize, InvalidMessageCount> {
    if expected == actual {
        Ok(actual)
    } else {
        Err(InvalidMessageCount { expected, actual })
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

    /// Writes a prefix of an ordered list of borrowed byte ranges.
    ///
    /// The default submits the first nonempty range without flattening.
    /// Native adapters may override it with scatter/gather I/O. A short
    /// write reports total bytes consumed, not the number of ranges.
    fn write_vectored<'a>(
        &'a mut self,
        buffers: &'a [io::IoSlice<'a>],
    ) -> impl Future<Output = io::Result<usize>> + Send + 'a {
        async move {
            match buffers.iter().find(|buffer| !buffer.is_empty()) {
                Some(buffer) => validate_io_count(buffer.len(), self.write(buffer).await?)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
                None => Ok(0),
            }
        }
    }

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
            Ok(actual) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    InvalidIoCount {
                        limit: buffer.len(),
                        actual,
                    },
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Writes all ranges in order without merging their payloads.
///
/// Advances local slice descriptors on partial writes. The supplied
/// descriptors may be modified; after error or cancellation the caller
/// must not retry the entire original list as if nothing was written.
pub async fn write_all_vectored<W: AsyncWrite + ?Sized>(
    writer: &mut W,
    mut buffers: &mut [io::IoSlice<'_>],
) -> io::Result<()> {
    let mut remaining = buffers
        .iter()
        .try_fold(0usize, |total, buffer| total.checked_add(buffer.len()))
        .ok_or(io::ErrorKind::InvalidInput)?;
    while remaining != 0 {
        match writer.write_vectored(buffers).await {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) if n <= remaining => {
                io::IoSlice::advance_slices(&mut buffers, n);
                remaining -= n;
            }
            Ok(actual) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    InvalidIoCount {
                        limit: remaining,
                        actual,
                    },
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use std::{collections::VecDeque, ops::Range};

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
    fn shared_ranges_split_and_recover_original_owner() {
        let bytes = b"firstsecond".to_vec();
        let pointer = bytes.as_ptr();
        let mut suffix = SharedBuffer::new(bytes);
        let prefix = suffix.split_to(5).unwrap();
        assert_eq!(prefix.as_ref(), b"first");
        assert_eq!(suffix.as_ref(), b"second");
        assert_eq!(prefix.as_ref().as_ptr(), pointer);
        assert_eq!(suffix.as_ref().as_ptr(), pointer.wrapping_add(5));
        let suffix = suffix.try_into_owned().unwrap_err();
        drop(prefix);
        let (owner, range) = suffix.try_into_owned().unwrap().into_parts();
        assert_eq!(owner.as_ptr(), pointer);
        assert_eq!(range, 5..11);
    }

    #[test]
    fn segmented_messages_preserve_both_sides_of_boundary() {
        let first = b"abc".to_vec();
        let second = b"defNEXT".to_vec();
        let first_ptr = first.as_ptr();
        let second_ptr = second.as_ptr();
        let mut input = SegmentedBuffer::new(32, 4);
        input.push(BufferSegment::new(first)).unwrap();
        input.push(BufferSegment::new(second)).unwrap();

        assert!(input.split_to(11).is_err());
        assert_eq!(input.len(), 10);
        let mut message = input.split_to(6).unwrap();
        let mut chunks = message.chunks();
        assert_eq!(chunks.next().unwrap().as_ptr(), first_ptr);
        let chunk = chunks.next().unwrap();
        assert_eq!(chunk, b"def");
        assert_eq!(chunk.as_ptr(), second_ptr);
        assert_eq!(message.len(), 6);
        assert_eq!(input.chunks().next().unwrap(), b"NEXT");
        assert_eq!(
            input.chunks().next().unwrap().as_ptr(),
            second_ptr.wrapping_add(3)
        );
        drop(chunks);
        assert!(matches!(message.pop_front(), Some(BufferSegment::Owned(_))));
        assert!(matches!(
            message.pop_front(),
            Some(BufferSegment::Shared(_))
        ));
        let suffix = input.pop_front().unwrap();
        assert_eq!(suffix.as_ref(), b"NEXT");
        assert!(matches!(suffix, BufferSegment::Shared(_)));
        assert!(input.is_empty());
    }

    #[test]
    fn full_segmented_transfer_preserves_owners() {
        let first = vec![1, 2];
        let second = vec![3, 4];
        let first_ptr = first.as_ptr();
        let second_ptr = second.as_ptr();
        let mut input = SegmentedBuffer::new(4, 2);
        input.push(BufferSegment::new(first)).unwrap();
        input.push(BufferSegment::new(second)).unwrap();

        assert!(input.split_to(5).is_err());
        assert!(input.split_to(0).unwrap().is_empty());
        let mut all = input.split_to(4).unwrap();
        assert!(input.is_empty());
        let first = all.pop_front().unwrap();
        let second = all.pop_front().unwrap();
        assert_eq!(first.as_ref().as_ptr(), first_ptr);
        assert_eq!(second.as_ref().as_ptr(), second_ptr);
        assert!(matches!(first, BufferSegment::Owned(_)));
        assert!(matches!(second, BufferSegment::Owned(_)));
        assert!(all.is_empty());

        input.push(BufferSegment::new(vec![5; 4])).unwrap();
        assert!(input.push(BufferSegment::new(vec![6])).is_err());
        let mut all = input.split_to(4).unwrap();
        assert!(all.push(BufferSegment::new(vec![7])).is_err());
    }

    #[test]
    fn segmented_chunks_preserve_exact_remaining_count() {
        let mut input = SegmentedBuffer::new(8, 3);
        input.push(BufferSegment::new(vec![1, 2])).unwrap();
        input.push(BufferSegment::new(Vec::new())).unwrap();
        input.push(BufferSegment::new(vec![3])).unwrap();
        {
            let mut chunks = input.chunks();
            assert_eq!(chunks.len(), 2);
            assert_eq!(chunks.next(), Some([1, 2].as_slice()));
            assert_eq!(chunks.len(), 1);
        }
        let mut chunks = input.chunks();
        assert_eq!(chunks.next(), Some([1, 2].as_slice()));
        assert_eq!(chunks.next(), Some([3].as_slice()));
        assert_eq!(chunks.len(), 0);
        assert_eq!(chunks.next(), None);
        assert_eq!(chunks.next(), None);
        assert_eq!(input.segment_count(), 2);
        assert_eq!(input.len(), 3);
    }

    #[test]
    fn cursor_reads_across_segments_without_flattening() {
        let mut input = SegmentedBuffer::new(4, 2);
        input.push(BufferSegment::new(vec![0x12])).unwrap();
        input.push(BufferSegment::new(vec![0x34, 0x56])).unwrap();
        let rejected = input.push(BufferSegment::new(vec![0x78])).unwrap_err();
        assert_eq!(rejected.as_ref(), &[0x78]);
        let mut cursor = input.cursor();
        assert_eq!(cursor.read_u16_be(), Some(0x1234));
        assert_eq!(cursor.remaining(), 1);
        assert_eq!(cursor.read_u16_be(), None);
        assert!(cursor.advance(2).is_err());
        assert_eq!(cursor.read_u8(), Some(0x56));
        assert_eq!(cursor.read_u8(), None);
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
    fn vectored_fallback_preserves_order_through_short_writes() {
        let mut writer = writer([Ok(1), Err(io::ErrorKind::Interrupted.into()), Ok(2), Ok(2)]);
        let mut ranges = [
            io::IoSlice::new(b""),
            io::IoSlice::new(b"abc"),
            io::IoSlice::new(b""),
            io::IoSlice::new(b"de"),
        ];
        crate::testsupport::block_on(write_all_vectored(&mut writer, &mut ranges)).unwrap();
        assert_eq!(writer.bytes, b"abcde");
        assert_eq!(writer.calls, 4);
    }

    #[test]
    fn vectored_write_rejects_invalid_progress() {
        let mut writer = writer([Ok(4)]);
        let mut ranges = [io::IoSlice::new(b"abc")];
        let error =
            crate::testsupport::block_on(write_all_vectored(&mut writer, &mut ranges)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error
                .get_ref()
                .and_then(|source| source.downcast_ref::<InvalidIoCount>()),
            Some(&InvalidIoCount {
                limit: 3,
                actual: 4
            })
        );
    }

    #[test]
    fn vectored_fallback_never_consumes_bytes_from_an_unsubmitted_range() {
        let mut writer = writer([Ok(3)]);
        let mut ranges = [
            io::IoSlice::new(b""),
            io::IoSlice::new(b"ab"),
            io::IoSlice::new(b"cde"),
        ];
        let error = crate::testsupport::block_on(write_all_vectored(&mut writer, &mut ranges))
            .expect_err("the fallback submitted only two bytes");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error
                .get_ref()
                .and_then(|source| source.downcast_ref::<InvalidIoCount>()),
            Some(&InvalidIoCount {
                limit: 2,
                actual: 3
            })
        );
        assert_eq!(writer.calls, 1);
        assert!(writer.bytes.is_empty());
        assert_eq!(&*ranges[1], b"ab");
        assert_eq!(&*ranges[2], b"cde");
    }

    #[test]
    fn invalid_count_after_partial_write_preserves_remaining_limit() {
        let mut writer = writer([Ok(2), Ok(4)]);
        let error = crate::testsupport::block_on(write_all(&mut writer, b"abcde")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error
                .get_ref()
                .and_then(|source| source.downcast_ref::<InvalidIoCount>()),
            Some(&InvalidIoCount {
                limit: 3,
                actual: 4
            })
        );
        assert_eq!(writer.bytes, b"ab");
        assert_eq!(writer.calls, 2);
    }

    #[test]
    fn bounded_io_count_accepts_partial_and_empty_progress() {
        for actual in [0, 1, 5] {
            assert_eq!(validate_io_count(5, actual), Ok(actual));
        }
        assert_eq!(validate_io_count(0, 0), Ok(0));
        assert_eq!(
            validate_io_count(5, 6),
            Err(InvalidIoCount {
                limit: 5,
                actual: 6
            })
        );
        assert_eq!(
            validate_io_count(0, usize::MAX),
            Err(InvalidIoCount {
                limit: 0,
                actual: usize::MAX
            })
        );
    }

    #[test]
    fn atomic_message_count_rejects_short_and_excess_progress() {
        assert_eq!(validate_message_count(5, 5), Ok(5));
        assert_eq!(validate_message_count(0, 0), Ok(0));
        for actual in [0, 4, 6, usize::MAX] {
            assert_eq!(
                validate_message_count(5, actual),
                Err(InvalidMessageCount {
                    expected: 5,
                    actual
                })
            );
        }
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
