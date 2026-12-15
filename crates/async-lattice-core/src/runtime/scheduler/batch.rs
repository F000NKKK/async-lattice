//! Bounded stack-owned FIFO extraction with unwind-safe owner restoration.

use super::{Queue, State, Work};
use std::sync::MutexGuard;

const WIDTH: usize = 16;

enum Item {
    Empty,
    Ready(u64, Option<Work>),
    Pending(u64, Work),
}

pub(super) struct ReadyBatch<'a> {
    queue: &'a Queue,
    items: [Item; WIDTH],
    len: usize,
    cursor: usize,
}

impl<'a> ReadyBatch<'a> {
    pub(super) fn take(queue: &'a Queue, mut state: MutexGuard<'_, State>, budget: usize) -> Self {
        let mut batch = Self {
            queue,
            items: core::array::from_fn(|_| Item::Empty),
            len: 0,
            cursor: 0,
        };
        for _ in 0..budget.min(WIDTH) {
            let Some(id) = state.ready.pop_front() else {
                break;
            };
            let work = state
                .tasks
                .get_mut(&id)
                .map(|entry| entry.work.take().expect("single driver owns task"));
            batch.items[batch.len] = Item::Ready(id, work);
            batch.len += 1;
        }
        drop(state);
        batch
    }

    pub(super) fn next(&mut self) -> Option<(u64, Option<Work>)> {
        if self.cursor == self.len {
            return None;
        }
        let item = core::mem::replace(&mut self.items[self.cursor], Item::Empty);
        self.cursor += 1;
        match item {
            Item::Ready(id, work) => Some((id, work)),
            _ => unreachable!("only unvisited items can be polled"),
        }
    }

    pub(super) fn restore_later(&mut self, id: u64, work: Work) {
        debug_assert!(matches!(self.items[self.cursor - 1], Item::Empty));
        self.items[self.cursor - 1] = Item::Pending(id, work);
    }
}

impl Drop for ReadyBatch<'_> {
    fn drop(&mut self) {
        if self.len == 0 {
            return;
        }
        let mut state = self.queue.lock();
        // On unwind, unvisited IDs belong before any newly published IDs.
        // Reverse traversal preserves their original FIFO order.
        for item in self.items[..self.len].iter_mut().rev() {
            match core::mem::replace(item, Item::Empty) {
                Item::Empty => {}
                Item::Ready(id, work) => {
                    if let Some(work) = work {
                        let entry = state.tasks.get_mut(&id).expect("driver owns task");
                        debug_assert!(entry.work.is_none());
                        entry.work = Some(work);
                    }
                    state.ready.push_front(id);
                }
                Item::Pending(id, work) => {
                    let entry = state.tasks.get_mut(&id).expect("driver owns task");
                    debug_assert!(entry.work.is_none());
                    entry.work = Some(work);
                }
            }
        }
    }
}
