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

#[test]
fn fixed_width_fields_read_across_four_owners_without_consuming_the_next_byte() {
    const FIELD: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz+/";
    let reads: [Cell<usize>; 5] = std::array::from_fn(|_| Cell::new(0));
    let mut buffer = SegmentedBuffer::new(65, 5);
    let (parts, remainder) = FIELD.as_chunks::<16>();
    assert!(remainder.is_empty());
    let parts = parts.iter().map(<[u8; 16]>::as_slice).chain([&b"!"[..]]);
    for (count, part) in reads.iter().zip(parts) {
        buffer.push(BufferSegment::new(Chunk(count, part))).unwrap();
        count.set(0);
    }

    let mut cursor = buffer.cursor();
    assert_eq!(cursor.read_array::<66>(), None);
    assert_eq!(cursor.read_array::<0>(), Some([]));
    assert!(reads.iter().all(|count| count.get() == 0));
    assert_eq!(cursor.remaining(), 65);

    assert_eq!(cursor.read_array::<64>(), Some(*FIELD));
    assert!(reads[..4].iter().all(|count| count.get() == 1));
    assert_eq!(reads[4].get(), 0);
    assert_eq!(cursor.remaining(), 1);
    assert_eq!(cursor.read_array::<1>(), Some(*b"!"));
    assert!(cursor.chunk().is_empty());
    assert_eq!(reads[4].get(), 1);
    assert_eq!(buffer.len(), 65);
}
