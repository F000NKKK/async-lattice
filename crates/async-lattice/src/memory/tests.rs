use super::*;
use std::{
    future::Future,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    task::{Context, Poll, Wake, Waker},
};

use crate::io::OwnedBuffer;

fn pool(capacity: usize) -> AsyncSlabPool {
    AsyncSlabPool::new(Layout::from_size_align(64, 64).unwrap(), capacity).unwrap()
}

struct ReleaseProbe {
    pool: Arc<AsyncSlabPool>,
    wakes: AtomicUsize,
    storage_returned: AtomicBool,
}

impl Wake for ReleaseProbe {
    fn wake(self: Arc<Self>) {
        // Test the physical slab in the wake callback itself, not just
        // after drop returns. Bypass admission only for this test probe.
        let returned = self.pool.slab.try_borrow().is_ok();
        self.storage_returned.store(returned, Ordering::SeqCst);
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn borrowed_and_owned_leases_share_one_slot_and_original_address() {
    let pool = pool(1);
    let mut lease = pool.try_borrow().unwrap();
    let address = lease.as_ref().as_ptr() as usize;
    lease.as_mut()[0] = 9;
    let mut buffer = OwnedBuffer::new(lease);
    buffer.retain(0..1).unwrap();
    assert_eq!(buffer.as_ref(), &[9]);
    assert!(matches!(
        pool.try_acquire(),
        Err(AsyncPoolError::TryAcquire(
            crate::runtime::semaphore::TryAcquireError::NoPermits
        ))
    ));
    drop(buffer);
    let lease = pool.try_acquire().unwrap();
    assert_eq!(lease.as_ref().as_ptr() as usize, address);
    assert_eq!(lease.as_ref()[0], 0);
    drop(pool);
    std::thread::spawn(move || {
        assert_eq!(lease.as_ref().as_ptr() as usize, address);
    })
    .join()
    .unwrap();
}

#[test]
fn drop_returns_storage_before_waiter_is_admitted() {
    let pool = Arc::new(pool(1));
    let first = pool.try_acquire().unwrap();
    let address = first.as_ref().as_ptr() as usize;
    let probe = Arc::new(ReleaseProbe {
        pool: Arc::clone(&pool),
        wakes: AtomicUsize::new(0),
        storage_returned: AtomicBool::new(false),
    });
    let waker = Waker::from(Arc::clone(&probe));
    let mut cx = Context::from_waker(&waker);
    let mut waiting = std::pin::pin!(pool.borrow());
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    std::thread::spawn(move || drop(first)).join().unwrap();
    assert_eq!(probe.wakes.load(Ordering::SeqCst), 1);
    assert!(probe.storage_returned.load(Ordering::SeqCst));
    assert!(matches!(
        pool.try_borrow(),
        Err(AsyncPoolError::TryAcquire(
            crate::runtime::semaphore::TryAcquireError::NoPermits
        ))
    ));
    let Poll::Ready(Ok(lease)) = waiting.as_mut().poll(&mut cx) else {
        panic!("waiter must receive the released slot");
    };
    assert_eq!(lease.as_ref().as_ptr() as usize, address);
    assert_eq!(pool.available(), 0);
    drop(lease);
    assert_eq!(pool.available(), 1);
}

#[test]
fn cancelled_head_does_not_strand_capacity() {
    let pool = pool(1);
    let lease = pool.try_borrow().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut first = Box::pin(pool.acquire());
    let mut second = std::pin::pin!(pool.borrow());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    drop(first);
    drop(lease);
    let Poll::Ready(Ok(next)) = second.as_mut().poll(&mut cx) else {
        panic!("cancelled head must not block successor");
    };
    drop(next);
    assert_eq!(pool.available(), 1);
}

#[test]
fn cancel_after_head_wake_hands_capacity_to_fifo_successor() {
    let pool = pool(1);
    let held = pool.try_acquire().unwrap();
    let address = held.as_ref().as_ptr();
    let mut cx = Context::from_waker(Waker::noop());
    let mut head = Box::pin(pool.borrow());
    let mut next = std::pin::pin!(pool.acquire());
    let mut last = std::pin::pin!(pool.borrow());
    assert!(head.as_mut().poll(&mut cx).is_pending());
    assert!(next.as_mut().poll(&mut cx).is_pending());
    assert!(last.as_mut().poll(&mut cx).is_pending());

    drop(held);
    assert!(matches!(
        pool.try_acquire(),
        Err(AsyncPoolError::TryAcquire(
            crate::runtime::semaphore::TryAcquireError::NoPermits
        ))
    ));
    // Cancel the already-notified waiter, before its next poll.
    drop(head);
    assert!(last.as_mut().poll(&mut cx).is_pending());
    let Poll::Ready(Ok(lease)) = next.as_mut().poll(&mut cx) else {
        panic!("the next FIFO waiter must receive the released slot");
    };
    assert_eq!(lease.as_ref().as_ptr(), address);
    assert_eq!(pool.available(), 0);
    drop(lease);
    let Poll::Ready(Ok(lease)) = last.as_mut().poll(&mut cx) else {
        panic!("the final waiter must receive the released slot");
    };
    assert_eq!(lease.as_ref().as_ptr(), address);
    drop(lease);
    assert_eq!(pool.available(), 1);
}

#[test]
fn rejects_empty_storage_and_bounds_live_owners() {
    let layout = Layout::from_size_align(64, 64).unwrap();
    assert!(matches!(
        AsyncSlabPool::new(layout, 0),
        Err(AsyncPoolError::Storage(PoolError::EmptyPool))
    ));
    assert!(matches!(
        AsyncSlabPool::new(Layout::from_size_align(0, 1).unwrap(), 1),
        Err(AsyncPoolError::Storage(PoolError::EmptySlot))
    ));
    assert!(matches!(
        AsyncSlabPool::new(Layout::from_size_align(0, 1).unwrap(), 0),
        Err(AsyncPoolError::Storage(PoolError::EmptySlot))
    ));
    let pool = pool(2);
    let a = pool.try_borrow().unwrap();
    let b = pool.try_acquire().unwrap();
    assert_ne!(a.as_ref().as_ptr(), b.as_ref().as_ptr());
    assert!(matches!(
        pool.try_borrow(),
        Err(AsyncPoolError::TryAcquire(
            crate::runtime::semaphore::TryAcquireError::NoPermits
        ))
    ));
    drop(a);
    assert_eq!(pool.available(), 1);
    drop(b);
    assert_eq!(pool.available(), 2);
}

#[test]
fn closed_admission_is_not_pool_exhaustion() {
    let pool = pool(1);
    pool.admission.close();
    assert!(matches!(
        pool.try_acquire(),
        Err(AsyncPoolError::TryAcquire(
            crate::runtime::semaphore::TryAcquireError::Closed
        ))
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pending = std::pin::pin!(pool.borrow());
    assert!(matches!(
        pending.as_mut().poll(&mut cx),
        Poll::Ready(Err(AsyncPoolError::Acquire(
            crate::runtime::semaphore::AcquireError::Closed
        )))
    ));
    assert_eq!(pool.available(), 1);
}
