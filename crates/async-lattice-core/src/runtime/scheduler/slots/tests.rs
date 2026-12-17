use super::*;

#[test]
fn reservation_stays_live_before_work_is_installed() {
    let mut tasks = Tasks::default();
    let (id, slot) = tasks.reserve().unwrap();
    assert!(slot.is_none());
    assert_eq!(tasks.len(), 1);
    assert!(tasks.contains(id));
    // A generation is owned even with no Work in the slot; do not reassign it.
    let (another, _) = tasks.reserve().unwrap();
    assert_ne!(id.index(), another.index());
    tasks.release(id);
    tasks.release(another);
    assert_eq!(tasks.len(), 0);
}

#[test]
fn stale_id_cannot_access_reused_slot() {
    let mut tasks = Tasks::default();
    let (old, _) = tasks.reserve().unwrap();
    tasks.release(old);
    let (current, _) = tasks.reserve().unwrap();
    assert_eq!(old.index(), current.index());
    assert_ne!(old, current);
    assert!(!tasks.contains(old));
    assert!(tasks.take(old).is_none());
    assert!(tasks.contains(current));
    tasks.release(current);
    assert_eq!(tasks.len(), 0);
}
