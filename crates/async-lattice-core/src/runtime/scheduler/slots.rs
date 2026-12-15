//! Reusable task slots. A generation prevents stale ready entries or wake
//! producers from accessing a new occupant of the same index.

use super::Work;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TaskId(u64);

impl TaskId {
    pub(super) const INVALID: Self = Self(0);

    fn new(index: u32, generation: u32) -> Self {
        Self((u64::from(generation) << 32) | u64::from(index))
    }

    fn index(self) -> usize {
        self.0 as u32 as usize
    }

    fn generation(self) -> u32 {
        (self.0 >> 32) as u32
    }

    #[cfg(test)]
    pub(super) fn same_slot(self, other: Self) -> bool {
        self.index() == other.index()
    }
}

enum Occupancy {
    Free(Option<u32>),
    // None is still occupied: the single driver has moved out its Work.
    Live(Option<Work>),
}

struct Slot {
    generation: u32,
    occupancy: Occupancy,
}

#[derive(Default)]
pub(super) struct Tasks {
    slots: Vec<Slot>,
    free: Option<u32>,
    live: usize,
}

impl Tasks {
    pub(super) fn len(&self) -> usize {
        self.live
    }

    pub(super) fn reserve(&mut self) -> TaskId {
        let id = if let Some(index) = self.free {
            let slot = &mut self.slots[index as usize];
            let Occupancy::Free(next) = slot.occupancy else {
                unreachable!("free list contains a live slot");
            };
            self.free = next;
            slot.generation += 1;
            slot.occupancy = Occupancy::Live(None);
            TaskId::new(index, slot.generation)
        } else {
            let index = u32::try_from(self.slots.len()).expect("task index space exhausted");
            self.slots.push(Slot {
                generation: 1,
                occupancy: Occupancy::Live(None),
            });
            TaskId::new(index, 1)
        };
        self.live += 1;
        id
    }

    pub(super) fn contains(&self, id: TaskId) -> bool {
        self.slots.get(id.index()).is_some_and(|slot| {
            slot.generation == id.generation() && matches!(slot.occupancy, Occupancy::Live(_))
        })
    }

    fn live_mut(&mut self, id: TaskId) -> Option<&mut Option<Work>> {
        let slot = self.slots.get_mut(id.index())?;
        if slot.generation != id.generation() {
            return None;
        }
        match &mut slot.occupancy {
            Occupancy::Live(work) => Some(work),
            Occupancy::Free(_) => None,
        }
    }

    pub(super) fn take(&mut self, id: TaskId) -> Option<Work> {
        self.live_mut(id)
            .map(|work| work.take().expect("single driver owns task"))
    }

    pub(super) fn restore(&mut self, id: TaskId, work: Work) {
        let destination = self.live_mut(id).expect("driver owns task");
        assert!(destination.is_none());
        *destination = Some(work);
    }

    pub(super) fn release(&mut self, id: TaskId) {
        let slot = &mut self.slots[id.index()];
        assert_eq!(slot.generation, id.generation());
        assert!(matches!(slot.occupancy, Occupancy::Live(None)));
        // A saturated generation is permanently retired; it cannot wrap
        // and accidentally match an arbitrarily old retained Waker.
        if slot.generation == u32::MAX {
            slot.occupancy = Occupancy::Free(None);
        } else {
            slot.occupancy = Occupancy::Free(self.free);
            self.free = Some(id.0 as u32);
        }
        self.live -= 1;
    }

    pub(super) fn owned(&self) -> impl Iterator<Item = &Work> {
        self.slots.iter().filter_map(|slot| match &slot.occupancy {
            Occupancy::Live(Some(work)) => Some(work),
            _ => None,
        })
    }

    pub(super) fn into_owned(self) -> impl Iterator<Item = Work> {
        self.slots
            .into_iter()
            .filter_map(|slot| match slot.occupancy {
                Occupancy::Live(work) => work,
                Occupancy::Free(_) => None,
            })
    }

    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn slot_count(&self) -> usize {
        self.slots.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_saturation_retires_slot_instead_of_wrapping() {
        let mut tasks = Tasks::default();
        let initial = tasks.reserve();
        tasks.release(initial);
        tasks.slots[0].generation = u32::MAX - 1;
        let final_id = tasks.reserve();
        assert_eq!(final_id.generation(), u32::MAX);
        tasks.release(final_id);
        let fresh = tasks.reserve();
        assert!(!initial.same_slot(fresh));
        assert!(!tasks.contains(initial));
        assert!(!tasks.contains(final_id));
        assert!(tasks.contains(fresh));
        tasks.release(fresh);
        assert_eq!(tasks.len(), 0);
    }
}
