use super::*;
use std::{
    future::Future,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll, Wake, Waker},
};

use crate::io::OwnedBuffer;

fn pool(capacity: usize) -> AsyncSlabPool {
    AsyncSlabPool::new(Layout::from_size_align(64, 64).unwrap(), capacity).unwrap()
}

#[derive(Default)]
struct Count(AtomicUsize);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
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
    assert!(matches!(pool.try_acquire(), Err(PoolError::Exhausted)));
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
    let pool = pool(1);
    let first = pool.try_acquire().unwrap();
    let address = first.as_ref().as_ptr() as usize;
    let wakes = Arc::new(Count::default());
    let waker = Waker::from(Arc::clone(&wakes));
    let mut cx = Context::from_waker(&waker);
    let mut waiting = std::pin::pin!(pool.borrow());
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    std::thread::spawn(move || drop(first)).join().unwrap();
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    assert!(matches!(pool.try_borrow(), Err(PoolError::Exhausted)));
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
fn rejects_empty_storage_and_bounds_live_owners() {
    let layout = Layout::from_size_align(64, 64).unwrap();
    assert!(matches!(
        AsyncSlabPool::new(layout, 0),
        Err(PoolError::InvalidLayout)
    ));
    assert!(matches!(
        AsyncSlabPool::new(Layout::from_size_align(0, 1).unwrap(), 1),
        Err(PoolError::InvalidLayout)
    ));
    let pool = pool(2);
    let a = pool.try_borrow().unwrap();
    let b = pool.try_acquire().unwrap();
    assert_ne!(a.as_ref().as_ptr(), b.as_ref().as_ptr());
    assert!(matches!(pool.try_borrow(), Err(PoolError::Exhausted)));
    drop(a);
    assert_eq!(pool.available(), 1);
    drop(b);
    assert_eq!(pool.available(), 2);
}
