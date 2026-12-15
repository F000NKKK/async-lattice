use std::{
    collections::VecDeque,
    future::{Future, pending},
    io::{self, IoSlice},
    task::{Context, Poll, Waker},
};

use async_lattice::io::{AsyncWrite, write_all_vectored};

enum Step {
    Interrupted,
    Accept(usize),
    Wait,
}

struct Writer {
    steps: VecDeque<Step>,
    calls: Vec<Vec<(usize, usize)>>,
    bytes: Vec<u8>,
}

impl Writer {
    fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            calls: Vec::new(),
            bytes: Vec::new(),
        }
    }
}

impl AsyncWrite for Writer {
    async fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        panic!("vectored writes must not go through the scalar path");
    }

    async fn flush(&mut self) -> io::Result<()> {
        panic!("write_all_vectored must not implicitly flush");
    }

    async fn write_vectored<'a>(&'a mut self, ranges: &'a [IoSlice<'a>]) -> io::Result<usize> {
        self.calls.push(
            ranges
                .iter()
                .filter(|range| !range.is_empty())
                .map(|range| (range.as_ptr().addr(), range.len()))
                .collect(),
        );

        match self.steps.pop_front().expect("unexpected write attempt") {
            Step::Interrupted => Err(io::ErrorKind::Interrupted.into()),
            Step::Wait => pending().await,
            Step::Accept(count) => {
                let mut left = count;
                for range in ranges {
                    let take = left.min(range.len());
                    self.bytes.extend_from_slice(&range[..take]);
                    left -= take;
                }
                assert_eq!(left, 0, "test writer cannot consume beyond supplied data");
                Ok(count)
            }
        }
    }
}

#[test]
fn short_vectored_write_crosses_ranges_and_retries_only_the_unsent_suffix() {
    let (a, b, c) = (b"ab", b"cde", b"fghi");
    let mut ranges = [
        IoSlice::new(b""),
        IoSlice::new(a),
        IoSlice::new(b""),
        IoSlice::new(b),
        IoSlice::new(c),
    ];
    let mut writer = Writer::new([
        Step::Interrupted,
        Step::Accept(4),
        Step::Interrupted,
        Step::Accept(5),
    ]);
    {
        let future = write_all_vectored(&mut writer, &mut ranges);
        let mut future = std::pin::pin!(future);
        assert!(matches!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(()))
        ));
    }
    let full = [
        (a.as_ptr().addr(), 2),
        (b.as_ptr().addr(), 3),
        (c.as_ptr().addr(), 4),
    ];
    let tail = [(b[2..].as_ptr().addr(), 1), (c.as_ptr().addr(), 4)];
    assert_eq!(
        writer.calls,
        [full.to_vec(), full.to_vec(), tail.to_vec(), tail.to_vec()]
    );
    assert_eq!(writer.bytes, b"abcdefghi");
}

#[test]
fn cancelling_a_pending_vectored_write_does_not_repeat_the_committed_prefix() {
    let (a, b, c) = (b"ab", b"cde", b"fg");
    let mut ranges = [IoSlice::new(a), IoSlice::new(b), IoSlice::new(c)];
    let mut writer = Writer::new([Step::Accept(3), Step::Wait]);
    {
        let future = write_all_vectored(&mut writer, &mut ranges);
        let mut future = std::pin::pin!(future);
        assert!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
    }
    assert_eq!(writer.bytes, b"abc");
    assert_eq!(writer.calls.len(), 2);
    assert_eq!(
        writer.calls[1],
        [(b[1..].as_ptr().addr(), 2), (c.as_ptr().addr(), 2)]
    );
    assert_eq!(&*ranges[1], b"de");
    assert_eq!(&*ranges[2], b"fg");
}
