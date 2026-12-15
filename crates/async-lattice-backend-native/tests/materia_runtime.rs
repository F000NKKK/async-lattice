#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]

use std::{
    alloc::Layout,
    collections::HashSet,
    future::{pending, poll_fn},
    num::NonZeroUsize,
    sync::mpsc,
    task::Poll,
    thread,
    time::{Duration, Instant},
};

use async_lattice_backend_native::{Runtime, ThreadPool};
use async_lattice_core::{
    executor::{BackgroundTask, TaskSpawner},
    io::SharedBuffer,
    runtime::oneshot,
};
use mem_materia_backend_native::{AlignedPool, PoolError, PoolLease};

#[test]
fn runtime_reclaims_owned_slab_leases_after_poll_and_shutdown() {
    const CAPACITY: usize = 131;
    let pool = AlignedPool::new(Layout::from_size_align(129, 64).unwrap(), CAPACITY).unwrap();
    let mut runtime = Runtime::new().unwrap();
    let handle = runtime.handle();
    let mut receivers = Vec::new();
    for index in 0..CAPACITY {
        let mut lease = pool.try_acquire().unwrap();
        let value = index as u8;
        lease.as_mut().fill(value);
        let (sender, receiver) = oneshot::channel();
        receivers.push(receiver);
        handle.spawn_task(async move {
            let mut first = true;
            poll_fn(|cx| {
                assert!(lease.as_ref().iter().all(|&byte| byte == value));
                if first {
                    first = false;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            })
            .await;
            drop(lease);
            assert!(sender.send(value).is_ok());
        });
    }
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    runtime
        .block_on_until(Instant::now() + Duration::from_secs(10), async {
            for (index, receiver) in receivers.into_iter().enumerate() {
                assert_eq!(receiver.await.unwrap(), index as u8);
            }
        })
        .unwrap();
    assert_eq!(runtime.task_count(), 0);

    for _ in 0..CAPACITY {
        let mut lease = pool.try_acquire().unwrap();
        assert_eq!(lease.as_ref(), [0; 129]);
        lease.as_mut().fill(42);
        handle.spawn_task(async move {
            pending::<()>().await;
            drop(lease);
        });
    }
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    runtime.shutdown();
    assert_eq!(runtime.task_count(), 0);
    let all: Vec<_> = (0..CAPACITY).map(|_| pool.try_acquire().unwrap()).collect();
    assert!(all.iter().all(|lease| lease.as_ref() == [0; 129]));
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
}

#[test]
fn native_workers_share_pool_without_moving_polled_tasks_or_leaking_leases() {
    const WORKERS: usize = 4;
    const CAPACITY: usize = 131;
    let pool = AlignedPool::new(Layout::from_size_align(129, 64).unwrap(), CAPACITY).unwrap();
    let workers = ThreadPool::new(NonZeroUsize::new(WORKERS).unwrap()).unwrap();
    let handle = workers.handle();
    let leases: Vec<_> = (0..CAPACITY).map(|_| pool.try_acquire().unwrap()).collect();
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    let (sender, receiver) = mpsc::channel();
    for (index, mut lease) in leases.into_iter().enumerate() {
        let sender = sender.clone();
        let value = index as u8;
        lease.as_mut().fill(value);
        handle.spawn_task(async move {
            let mut first_worker = None;
            let worker = poll_fn(|cx| {
                assert!(lease.as_ref().iter().all(|&byte| byte == value));
                let current = thread::current().id();
                if let Some(first) = first_worker {
                    assert_eq!(current, first);
                    Poll::Ready(current)
                } else {
                    first_worker = Some(current);
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            })
            .await;
            drop(lease);
            sender.send((index, worker)).unwrap();
        });
    }
    drop(sender);
    let mut completed = [false; CAPACITY];
    let mut used_workers = HashSet::new();
    for _ in 0..CAPACITY {
        let (index, worker) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!completed[index]);
        completed[index] = true;
        used_workers.insert(worker);
    }
    assert!(completed.into_iter().all(|done| done));
    assert_eq!(used_workers.len(), WORKERS);

    for _ in 0..CAPACITY {
        let mut lease = pool.try_acquire().unwrap();
        assert_eq!(lease.as_ref(), [0; 129]);
        lease.as_mut().fill(42);
        handle.spawn_task(async move {
            pending::<()>().await;
            drop(lease);
        });
    }
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    workers.shutdown().unwrap();
    let all: Vec<_> = (0..CAPACITY).map(|_| pool.try_acquire().unwrap()).collect();
    assert!(all.iter().all(|lease| lease.as_ref() == [0; 129]));
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
}

#[test]
fn cancelling_one_worker_keeps_shared_slab_until_the_other_worker_finishes() {
    struct Held {
        view: Option<SharedBuffer<PoolLease>>,
        released: mpsc::Sender<()>,
    }

    impl Drop for Held {
        fn drop(&mut self) {
            drop(self.view.take());
            let _ = self.released.send(());
        }
    }

    let pool = AlignedPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
    let mut lease = pool.try_acquire().unwrap();
    lease.as_mut()[..17].fill(11);
    lease.as_mut()[17..].fill(22);
    let address = lease.as_ref().as_ptr().addr();
    let mut suffix = SharedBuffer::new(lease);
    let prefix = suffix.split_to(17).unwrap();

    let workers = ThreadPool::new(NonZeroUsize::new(2).unwrap()).unwrap();
    let handle = workers.handle();
    let (armed, started) = mpsc::channel();
    let (released, dropped) = mpsc::channel();
    let first_armed = armed.clone();
    let first = handle.spawn_task(async move {
        let held = Held {
            view: Some(prefix),
            released,
        };
        let view = held.view.as_ref().unwrap();
        assert_eq!(view.as_ref().as_ptr().addr(), address);
        assert_eq!(view.as_ref(), [11; 17]);
        first_armed.send(thread::current().id()).unwrap();
        pending::<()>().await;
        drop(held);
    });

    let (release, proceed) = oneshot::channel();
    let (finished, completed) = mpsc::channel();
    handle.spawn_task(async move {
        assert_eq!(suffix.as_ref().as_ptr().addr(), address + 17);
        assert_eq!(suffix.as_ref(), [22; 47]);
        armed.send(thread::current().id()).unwrap();
        proceed.await.unwrap();
        assert_eq!(suffix.as_ref(), [22; 47]);
        drop(suffix);
        finished.send(()).unwrap();
    });

    let limit = Duration::from_secs(10);
    assert_ne!(
        started.recv_timeout(limit).unwrap(),
        started.recv_timeout(limit).unwrap()
    );
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    first.cancel();
    dropped.recv_timeout(limit).unwrap();
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);

    assert!(release.send(()).is_ok());
    completed.recv_timeout(limit).unwrap();
    workers.shutdown().unwrap();
    let lease = pool.try_acquire().unwrap();
    assert_eq!(lease.as_ref().as_ptr().addr(), address);
    assert_eq!(lease.as_ref(), [0; 64]);
}
