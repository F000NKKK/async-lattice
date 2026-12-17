use mem_materia_core::GenerationalSlab;

pub(super) use mem_materia_core::GenerationKey as TaskId;

use super::Work;

#[derive(Default)]
pub(super) struct Tasks(GenerationalSlab<Option<Work>>);

impl Tasks {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn reserve(&mut self) -> Option<(TaskId, &mut Option<Work>)> {
        self.0.try_insert_entry(None).ok()
    }

    pub(super) fn contains(&self, id: TaskId) -> bool {
        self.0.contains(id)
    }

    pub(super) fn take(&mut self, id: TaskId) -> Option<Work> {
        self.0
            .get_mut(id)
            .map(|work| work.take().expect("single driver owns task"))
    }

    pub(super) fn restore(&mut self, id: TaskId, work: Work) {
        let destination = self.0.get_mut(id).expect("driver owns task");
        assert!(destination.is_none());
        *destination = Some(work);
    }

    pub(super) fn release(&mut self, id: TaskId) {
        assert!(matches!(self.0.remove(id), Some(None)));
    }

    pub(super) fn owned(&self) -> impl Iterator<Item = &Work> {
        self.0.iter().filter_map(|(_, entry)| entry.as_ref())
    }

    pub(super) fn into_owned(self) -> impl Iterator<Item = Work> {
        self.0.into_values().flatten()
    }

    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn slot_count(&self) -> usize {
        self.0.capacity()
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
