//! Caller-locked, allocation-recycling async waiter registration.
//!
//! The owner supplies synchronization and the readiness predicate. The
//! registry only manages keys and two reusable buffers. Foreign waker clone,
//! wake and drop must run outside the owner's lock.

use std::{mem, task::Waker};

use super::waker::wake_guarded;

#[path = "waiters/free_slots.rs"]
mod free_slots;
use free_slots::FreeSlots;

/// Generation and slot of a registered waiter. Each logical waiter owns
/// its key exclusively; do not copy it into another waiter's state.
pub type WaiterKey = (u64, usize);

/// Waiter state for a caller-owned lock and predicate. No runtime, worker,
/// timer, internal mutex or per-notification allocation is introduced.
#[derive(Default)]
pub struct WaiterRegistry {
    waiters: Vec<Option<Waker>>,
    spare: Vec<Option<Waker>>,
    live: usize,
    // Inline first and isolated spill words, with a reusable hierarchy.
    // Storage is retained across epochs; zero bits never own a waker.
    free_slots: FreeSlots,
    // Every slot before this cursor is occupied. Dense registrations append
    // without scanning the bitmap, and cancellation moves it back.
    next_free: usize,
    epoch: u64,
    draining: bool,
    redrain: bool,
}

impl WaiterRegistry {
    #[inline]
    fn mark_free(&mut self, idx: usize) {
        self.free_slots.insert(idx);
        self.next_free = self.next_free.min(idx);
    }

    #[inline]
    fn mark_occupied(&mut self, idx: usize) {
        self.free_slots.remove(idx);
    }

    #[cfg(test)]
    #[inline]
    fn first_free(&self) -> Option<usize> {
        if self.live == self.waiters.len() {
            return None;
        }
        self.free_slots.first(self.next_free)
    }

    fn reset_free(&mut self) {
        self.free_slots.clear();
        self.next_free = 0;
    }

    /// Creates an empty registry without allocating either buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks an existing registration by reference, without cloning a waker.
    /// This is a best-effort comparison: a false result may still refer
    /// to the same task and only requires normal re-registration.
    /// The caller must hold the same lock used for registration and removal.
    pub fn matches(&self, entry: Option<WaiterKey>, waker: &Waker) -> bool {
        entry.is_some_and(|(epoch, idx)| {
            epoch == self.epoch
                && self
                    .waiters
                    .get(idx)
                    .and_then(Option::as_ref)
                    .is_some_and(|stored| stored.will_wake(waker))
        })
    }

    /// Registers a pre-cloned waker. Returns a displaced or unused waker
    /// that must be dropped after releasing the caller's lock.
    pub fn register(&mut self, entry: &mut Option<WaiterKey>, waker: Waker) -> Option<Waker> {
        if let Some((epoch, idx)) = *entry
            && epoch == self.epoch
            && let Some(slot) = self.waiters.get_mut(idx)
        {
            return match slot {
                Some(old) if old.will_wake(&waker) => Some(waker),
                Some(old) => Some(mem::replace(old, waker)),
                None => {
                    *slot = Some(waker);
                    self.mark_occupied(idx);
                    self.live += 1;
                    None
                }
            };
        }
        let free = if self.live == self.waiters.len() {
            None
        } else {
            self.free_slots.take_first(self.next_free)
        };
        let idx = match free {
            Some(idx) => {
                debug_assert!(self.waiters[idx].is_none());
                self.waiters[idx] = Some(waker);
                idx
            }
            None => {
                self.waiters.push(Some(waker));
                self.waiters.len() - 1
            }
        };
        self.next_free = idx + 1;
        self.live += 1;
        *entry = Some((self.epoch, idx));
        None
    }

    /// Unregisters this waiter if its key still belongs to the current
    /// generation. Drop the returned waker outside the caller's lock.
    pub fn remove(&mut self, entry: &mut Option<WaiterKey>) -> Option<Waker> {
        let (epoch, idx) = entry.take()?;
        if epoch != self.epoch {
            return None;
        }
        let waker = self.waiters.get_mut(idx)?.take();
        if waker.is_some() {
            self.live -= 1;
            self.mark_free(idx);
        }
        waker
    }

    /// Starts a wake pass, or requests a second pass of an active drainer.
    /// A returned buffer belongs to the drainer until `finish_drain` or
    /// `abort_drain`; invoke its wakers outside the caller's lock.
    /// Tombstones alone are cleared in place without swapping buffers.
    pub fn start_drain(&mut self) -> Option<Vec<Option<Waker>>> {
        if self.live == 0 {
            if !self.waiters.is_empty() {
                self.waiters.clear();
                self.reset_free();
                self.epoch = self.epoch.wrapping_add(1);
            }
            return None;
        }
        if self.draining {
            self.redrain = true;
            return None;
        }
        let spare = mem::take(&mut self.spare);
        let drained = mem::replace(&mut self.waiters, spare);
        self.epoch = self.epoch.wrapping_add(1);
        self.live = 0;
        self.reset_free();
        self.draining = true;
        Some(drained)
    }

    /// Recycles an emptied drain buffer. Returns true if an overlapping
    /// notification requires waking the next batch; in that case the
    /// supplied buffer now contains that batch. Otherwise it is empty.
    ///
    /// Call only from the active drainer, after waking the entire batch.
    pub fn finish_drain(&mut self, drained: &mut Vec<Option<Waker>>) -> bool {
        debug_assert!(self.draining && drained.is_empty());
        if self.redrain && self.live > 0 {
            self.redrain = false;
            mem::swap(&mut self.waiters, drained);
            self.epoch = self.epoch.wrapping_add(1);
            self.live = 0;
            self.reset_free();
            return true;
        }
        self.redrain = false;
        self.draining = false;
        self.spare = mem::take(drained);
        false
    }

    /// Resets a drain interrupted by unwinding and returns any newly
    /// registered waiters. The owner must wake those outside its lock.
    /// Intended for the active drainer's unwind guard.
    pub fn abort_drain(&mut self) -> Option<Vec<Option<Waker>>> {
        self.draining = false;
        self.redrain = false;
        (self.live > 0).then(|| {
            self.epoch = self.epoch.wrapping_add(1);
            self.live = 0;
            self.reset_free();
            mem::take(&mut self.waiters)
        })
    }

    /// Number of live registrations.
    pub fn live_count(&self) -> usize {
        self.live
    }

    /// Number of slots in the active buffer, including tombstones.
    pub fn registered_slots(&self) -> usize {
        self.waiters.len()
    }

    /// Whether a wake pass is currently in progress.
    pub fn is_draining(&self) -> bool {
        self.draining
    }

    /// Diagnostic allocation identities and capacities of the two buffers,
    /// for verifying storage reuse. Identities must not be dereferenced.
    pub fn buffer_storage(&self) -> (usize, usize, usize, usize) {
        (
            self.waiters.as_ptr().addr(),
            self.waiters.capacity(),
            self.spare.as_ptr().addr(),
            self.spare.capacity(),
        )
    }
}

/// Wakes a drained batch outside the caller's lock. Each wake is individually
/// panic-isolated, including panic payload destruction, and the empty buffer
/// retains its allocation.
pub fn wake_drained(drained: &mut Vec<Option<Waker>>) {
    for waker in drained.drain(..).flatten() {
        wake_guarded(waker);
    }
}

/// Drops a displaced or cancelled waker outside the caller's lock, catching
/// a panic in its destructor and isolating custom panic payloads.
pub fn drop_guarded(waker: Waker) {
    super::waker::drop_guarded(waker);
}

#[cfg(all(test, feature = "test-support"))]
#[path = "waiters/tests.rs"]
mod tests;
