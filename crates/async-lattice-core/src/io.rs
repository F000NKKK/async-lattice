//! Runtime-independent stream I/O with borrowed buffers and concrete futures.

use std::{collections::VecDeque, fmt, future::Future, io, ops::Range, sync::Arc};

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

/// Immutable, independently owned range of shared byte storage.
///
/// Sharing allocates one reference-counted owner, not a copy of the bytes.
/// Range splits share that owner until every range has been released.
#[derive(Debug)]
pub struct SharedBuffer<B> {
    owner: Arc<B>,
    range: Range<usize>,
}

impl<B> Clone for SharedBuffer<B> {
    fn clone(&self) -> Self {
        Self {
            owner: Arc::clone(&self.owner),
            range: self.range.clone(),
        }
    }
}

impl<B: AsRef<[u8]>> SharedBuffer<B> {
    /// Shares an existing exclusive view without copying its contents.
    pub fn from_owned(buffer: OwnedBuffer<B>) -> Self {
        let (owner, range) = buffer.into_parts();
        Self {
            owner: Arc::new(owner),
            range,
        }
    }

    /// Shares the entire initialized region of an existing storage owner.
    pub fn new(owner: B) -> Self {
        Self::from_owned(OwnedBuffer::new(owner))
    }

    /// Number of visible bytes.
    pub fn len(&self) -> usize {
        self.range.len()
    }

    /// Whether this range is empty.
    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// Detaches a prefix without moving or copying bytes.
    /// Invalid lengths leave the original view unchanged.
    pub fn split_to(&mut self, len: usize) -> Result<Self, BufferRangeError> {
        if len > self.len() {
            return Err(BufferRangeError);
        }
        let end = self.range.start + len;
        let prefix = Self {
            owner: Arc::clone(&self.owner),
            range: self.range.start..end,
        };
        self.range.start = end;
        Ok(prefix)
    }

    /// Recovers exclusive ownership if no other shared views remain.
    /// On failure returns the unchanged shared view.
    pub fn try_into_owned(self) -> Result<OwnedBuffer<B>, Self> {
        let Self { owner, range } = self;
        match Arc::try_unwrap(owner) {
            Ok(owner) => Ok(OwnedBuffer { owner, range }),
            Err(owner) => Err(Self { owner, range }),
        }
    }
}

impl<B: AsRef<[u8]>> AsRef<[u8]> for SharedBuffer<B> {
    fn as_ref(&self) -> &[u8] {
        &self.owner.as_ref().as_ref()[self.range.clone()]
    }
}

/// A storage range with exclusive ownership until sharing is necessary.
#[derive(Debug)]
pub enum BufferSegment<B> {
    /// An exclusive storage owner, with no reference-count allocation.
    Owned(OwnedBuffer<B>),
    /// An immutable range sharing storage with another message.
    Shared(SharedBuffer<B>),
}

impl<B: AsRef<[u8]>> BufferSegment<B> {
    /// Moves an existing storage owner into an exclusive segment.
    pub fn new(owner: B) -> Self {
        Self::Owned(OwnedBuffer::new(owner))
    }

    /// Visible bytes in this segment.
    pub fn len(&self) -> usize {
        match self {
            Self::Owned(buffer) => buffer.len(),
            Self::Shared(buffer) => buffer.len(),
        }
    }

    /// Whether the segment contains no visible bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<B: AsRef<[u8]>> AsRef<[u8]> for BufferSegment<B> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Owned(buffer) => buffer.as_ref(),
            Self::Shared(buffer) => buffer.as_ref(),
        }
    }
}

/// A logical byte sequence spanning independently owned storage regions.
///
/// Only segment metadata is allocated. Whole segments move between
/// sequences; a split inside a segment shares its existing owner.
/// The limits bound bytes and segment count independently.
#[derive(Debug)]
pub struct SegmentedBuffer<B> {
    segments: VecDeque<BufferSegment<B>>,
    len: usize,
    max_bytes: usize,
    max_segments: usize,
}

impl<B: AsRef<[u8]>> SegmentedBuffer<B> {
    /// Creates an empty sequence with explicit resource limits.
    pub fn new(max_bytes: usize, max_segments: usize) -> Self {
        Self {
            segments: VecDeque::new(),
            len: 0,
            max_bytes,
            max_segments,
        }
    }

    /// Total logical byte length.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether there are no visible bytes.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of retained nonempty segments.
    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    /// Appends a storage lease, returning it unchanged if limits are exceeded.
    /// Empty segments are released immediately.
    pub fn push(&mut self, segment: BufferSegment<B>) -> Result<(), BufferSegment<B>> {
        if segment.is_empty() {
            return Ok(());
        }
        if segment.len() > self.max_bytes - self.len || self.segments.len() == self.max_segments {
            return Err(segment);
        }
        self.len += segment.len();
        self.segments.push_back(segment);
        Ok(())
    }

    /// Borrows every segment in logical order without flattening.
    pub fn chunks(&self) -> impl ExactSizeIterator<Item = &[u8]> + '_ {
        self.segments.iter().map(AsRef::as_ref)
    }

    /// Removes exactly `len` leading bytes as another owned sequence.
    /// A nonempty full transfer moves the existing descriptor allocation.
    /// Zero-length and out-of-range requests leave this sequence unchanged.
    pub fn split_to(&mut self, len: usize) -> Result<Self, BufferRangeError> {
        if len > self.len {
            return Err(BufferRangeError);
        }
        if len == 0 {
            return Ok(Self::new(self.max_bytes, self.max_segments));
        }
        if len == self.len {
            let empty = Self::new(self.max_bytes, self.max_segments);
            return Ok(std::mem::replace(self, empty));
        }
        let mut prefix = Self::new(self.max_bytes, self.max_segments);
        let mut remaining = len;
        while remaining != 0 {
            let front_len = self.segments.front().expect("nonempty sequence").len();
            if front_len <= remaining {
                prefix
                    .segments
                    .push_back(self.segments.pop_front().expect("nonempty sequence"));
                remaining -= front_len;
            } else {
                let segment = self.segments.pop_front().expect("nonempty sequence");
                let mut shared = match segment {
                    BufferSegment::Owned(buffer) => SharedBuffer::from_owned(buffer),
                    BufferSegment::Shared(buffer) => buffer,
                };
                // remaining is strictly smaller than this segment's length.
                let part = shared.split_to(remaining).expect("validated split");
                prefix.segments.push_back(BufferSegment::Shared(part));
                self.segments.push_front(BufferSegment::Shared(shared));
                remaining = 0;
            }
        }
        prefix.len = len;
        self.len -= len;
        Ok(prefix)
    }

    /// Removes one complete leading storage view.
    pub fn pop_front(&mut self) -> Option<BufferSegment<B>> {
        let segment = self.segments.pop_front()?;
        self.len -= segment.len();
        Some(segment)
    }

    /// Starts a non-owning parser cursor at the first byte.
    pub fn cursor(&self) -> BufferCursor<'_, B> {
        BufferCursor {
            segments: &self.segments,
            index: 0,
            offset: 0,
            remaining: self.len,
        }
    }
}

/// A forward-only cursor over discontiguous initialized byte ranges.
pub struct BufferCursor<'a, B> {
    segments: &'a VecDeque<BufferSegment<B>>,
    index: usize,
    offset: usize,
    remaining: usize,
}

impl<'a, B: AsRef<[u8]>> BufferCursor<'a, B> {
    /// Bytes not yet consumed by this cursor.
    pub fn remaining(&self) -> usize {
        self.remaining
    }

    /// Borrows the next contiguous portion, or an empty slice at EOF.
    pub fn chunk(&self) -> &'a [u8] {
        self.segments
            .get(self.index)
            .map_or(&[], |segment| &segment.as_ref()[self.offset..])
    }

    /// Advances across segment boundaries without reading or copying bytes.
    /// Failure leaves the cursor unchanged.
    pub fn advance(&mut self, count: usize) -> Result<(), BufferRangeError> {
        if count > self.remaining {
            return Err(BufferRangeError);
        }
        self.remaining -= count;
        let mut left = count;
        while left != 0 {
            let available = self.chunk().len();
            if left < available {
                self.offset += left;
                break;
            }
            left -= available;
            self.index += 1;
            self.offset = 0;
        }
        Ok(())
    }

    /// Reads one scalar byte, including across segment boundaries.
    pub fn read_u8(&mut self) -> Option<u8> {
        let byte = *self.chunk().first()?;
        self.advance(1).ok()?;
        Some(byte)
    }

    /// Reads a big-endian scalar without flattening the underlying sequence.
    /// Insufficient input leaves the cursor unchanged.
    pub fn read_u16_be(&mut self) -> Option<u16> {
        if self.remaining < 2 {
            return None;
        }
        Some(u16::from_be_bytes([self.read_u8()?, self.read_u8()?]))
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
                Some(buffer) => self.write(buffer).await,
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
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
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
    fn full_segmented_transfer_reuses_descriptor_allocation() {
        let first = vec![1, 2];
        let second = vec![3, 4];
        let first_ptr = first.as_ptr();
        let second_ptr = second.as_ptr();
        let mut input = SegmentedBuffer::new(4, 2);
        input.push(BufferSegment::new(first)).unwrap();
        input.push(BufferSegment::new(second)).unwrap();
        let descriptors = input.segments.as_slices().0.as_ptr();
        let capacity = input.segments.capacity();

        assert!(input.split_to(5).is_err());
        assert!(input.split_to(0).unwrap().is_empty());
        assert_eq!(input.segments.as_slices().0.as_ptr(), descriptors);
        let mut all = input.split_to(4).unwrap();
        assert_eq!(all.segments.as_slices().0.as_ptr(), descriptors);
        assert_eq!(all.segments.capacity(), capacity);
        assert_eq!(input.segments.capacity(), 0);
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
