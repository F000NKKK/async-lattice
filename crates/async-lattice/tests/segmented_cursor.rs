use std::cell::Cell;

use async_lattice::io::{BufferSegment, SegmentedBuffer};

#[derive(Debug)]
struct Chunk<'a>(&'a Cell<usize>, &'static [u8]);

impl AsRef<[u8]> for Chunk<'_> {
    fn as_ref(&self) -> &[u8] {
        self.0.set(self.0.get() + 1);
        self.1
    }
}

#[test]
fn length_prefixed_records_read_headers_once_and_skip_their_payloads() {
    let first = Cell::new(0);
    let second = Cell::new(0);
    // Two complete records and one incomplete length field, delivered with
    // the second record's header split between storage owners.
    let mut buffer = SegmentedBuffer::new(10, 2);
    buffer
        .push(BufferSegment::new(Chunk(&first, b"\0\x02ab\0")))
        .unwrap();
    buffer
        .push(BufferSegment::new(Chunk(&second, b"\x03cde\x01")))
        .unwrap();
    first.set(0);
    second.set(0);

    let mut cursor = buffer.cursor();
    let length = cursor.read_u16_be().unwrap();
    assert_eq!(length, 2);
    cursor.advance(usize::from(length)).unwrap();
    assert_eq!((first.get(), second.get()), (1, 0));

    let length = cursor.read_u16_be().unwrap();
    assert_eq!(length, 3);
    cursor.advance(usize::from(length)).unwrap();
    assert_eq!((first.get(), second.get()), (2, 1));
    assert_eq!(cursor.read_u16_be(), None);
    assert_eq!(cursor.remaining(), 1);
    assert_eq!((first.get(), second.get()), (2, 1));

    cursor.advance(1).unwrap();
    assert_eq!(cursor.remaining(), 0);
    assert!(cursor.chunk().is_empty());
    assert_eq!((first.get(), second.get()), (2, 1));
    assert_eq!(buffer.len(), 10);
}
