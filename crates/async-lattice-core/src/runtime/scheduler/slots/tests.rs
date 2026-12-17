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

#[test]
fn stale_id_cannot_access_reused_slot() {
    let mut tasks = Tasks::default();
    let old = tasks.reserve();
    tasks.release(old);
    let current = tasks.reserve();
    assert!(old.same_slot(current));
    assert_ne!(old, current);
    assert!(!tasks.contains(old));
    assert!(tasks.take(old).is_none());
    assert!(tasks.contains(current));
    tasks.release(current);
    assert_eq!(tasks.len(), 0);
}
