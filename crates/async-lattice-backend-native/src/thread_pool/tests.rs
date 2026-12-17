use std::{
    future::pending,
    sync::mpsc,
    time::{Duration, Instant},
};

use async_lattice_core::{
    executor::BackgroundTask,
    runtime::{scheduler::TaskStatus, timer::Clock},
};

use super::*;

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn shutdown_reports_worker_panic_and_joins_remaining_workers() {
    use std::sync::atomic::AtomicBool;

    struct PanickingPayload;

    impl Drop for PanickingPayload {
        fn drop(&mut self) {
            panic!("worker panic payload destructor");
        }
    }

    let completed = Arc::new(AtomicBool::new(false));
    let finished = completed.clone();
    let owner = ThreadPool {
        handles: Arc::new(Handles {
            workers: Vec::new(),
            next: AtomicUsize::new(0),
        }),
        workers: vec![
            Worker {
                stop: None,
                thread: thread::spawn(|| std::panic::panic_any(PanickingPayload)),
            },
            Worker {
                stop: None,
                thread: thread::spawn(move || {
                    finished.store(true, Ordering::Release);
                    Ok(())
                }),
            },
        ],
        _owner: PhantomData,
    };

    let error = owner.shutdown().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(
        error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<WorkerPanicked>()),
        Some(&WorkerPanicked)
    );
    assert!(completed.load(Ordering::Acquire));
}

#[test]
fn shutdown_preserves_the_original_reactor_error() {
    let owner = ThreadPool {
        handles: Arc::new(Handles {
            workers: Vec::new(),
            next: AtomicUsize::new(0),
        }),
        workers: vec![Worker {
            stop: None,
            thread: thread::spawn(|| Err(io::Error::from_raw_os_error(123))),
        }],
        _owner: PhantomData,
    };
    assert_eq!(owner.shutdown().unwrap_err().raw_os_error(), Some(123));
}

#[test]
fn worker_stays_available_after_a_task_panic_payload_panics_on_drop() {
    struct PanickingPayload;

    impl Drop for PanickingPayload {
        fn drop(&mut self) {
            panic!("task panic payload destructor");
        }
    }

    let owner = ThreadPool::new(NonZeroUsize::MIN).unwrap();
    let pool = owner.handle();
    let failed = pool.spawn_task(async { std::panic::panic_any(PanickingPayload) });
    let (done, completed) = mpsc::channel();
    let next = pool.spawn_task(async move { done.send(()).unwrap() });

    completed.recv_timeout(LIMIT).unwrap();
    owner.shutdown().unwrap();
    assert_eq!(failed.status(), TaskStatus::Panicked);
    assert_eq!(next.status(), TaskStatus::Completed);
}

#[test]
fn worker_stays_available_after_cancellation_drops_a_panicking_future() {
    struct PanickingDrop;

    impl Drop for PanickingDrop {
        fn drop(&mut self) {
            panic!("cancelled task destructor");
        }
    }

    let owner = ThreadPool::new(NonZeroUsize::MIN).unwrap();
    let pool = owner.handle();
    let (armed, started) = mpsc::channel();
    let probe = PanickingDrop;
    let first = pool.spawn_task(async move {
        let _owned = probe;
        armed.send(()).unwrap();
        pending::<()>().await;
    });
    started.recv_timeout(LIMIT).unwrap();
    first.cancel();

    let (done, completed) = mpsc::channel();
    let next = pool.spawn_task(async move { done.send(()).unwrap() });
    completed.recv_timeout(LIMIT).unwrap();
    owner.shutdown().unwrap();
    assert_eq!(first.status(), TaskStatus::Cancelled);
    assert_eq!(next.status(), TaskStatus::Completed);
}

#[test]
fn jobs_execute_simultaneously_on_two_different_workers() {
    let owner = ThreadPool::new(NonZeroUsize::new(2).unwrap()).unwrap();
    let pool = owner.handle();
    let (arrived, wait) = mpsc::channel();
    let mut releases = Vec::new();
    for _ in 0..2 {
        let arrived = arrived.clone();
        let (release, proceed) = mpsc::channel();
        releases.push(release);
        pool.spawn_task(async move {
            arrived.send(thread::current().id()).unwrap();
            // The test intentionally blocks polls, only long enough to show
            // that a second poll can run at the same time on another worker.
            proceed.recv_timeout(LIMIT).unwrap();
        });
    }
    let first = wait.recv_timeout(LIMIT).unwrap();
    let second = wait.recv_timeout(LIMIT).unwrap();
    assert_ne!(first, second);
    for release in releases {
        release.send(()).unwrap();
    }
    owner.shutdown().unwrap();
}

#[test]
fn worker_timers_and_shutdown_use_their_native_drivers() {
    struct CountDrop(mpsc::Sender<thread::ThreadId>);
    impl Drop for CountDrop {
        fn drop(&mut self) {
            let _ = self.0.send(thread::current().id());
        }
    }
    let owner = ThreadPool::new(NonZeroUsize::new(2).unwrap()).unwrap();
    let pool = owner.handle();
    let (armed, started) = mpsc::channel();
    let (dropped, drop_notice) = mpsc::channel();
    let tasks = (0..2)
        .map(|_| {
            let handle = pool.next_worker().unwrap();
            let clock = handle.clone();
            let armed = armed.clone();
            let dropped = dropped.clone();
            handle.spawn_task(async move {
                let _probe = CountDrop(dropped);
                clock
                    .sleep_until(Instant::now() + Duration::from_millis(10))
                    .await;
                armed.send(thread::current().id()).unwrap();
                pending::<()>().await;
            })
        })
        .collect::<Vec<_>>();
    let a = started.recv_timeout(LIMIT).unwrap();
    let b = started.recv_timeout(LIMIT).unwrap();
    assert_ne!(a, b);
    owner.shutdown().unwrap();
    let closed = [
        drop_notice.recv_timeout(LIMIT).unwrap(),
        drop_notice.recv_timeout(LIMIT).unwrap(),
    ];
    assert!(closed.contains(&a) && closed.contains(&b));
    assert!(
        tasks
            .iter()
            .all(|task| task.status() == TaskStatus::Cancelled)
    );
    assert!(pool.next_worker().is_none());
    assert_eq!(
        pool.spawn_task(async { panic!("closed pool ran an unowned future") })
            .status(),
        TaskStatus::Cancelled
    );
}

#[test]
fn detached_pool_handle_discards_unsubmitted_future_on_the_caller() {
    struct DropProbe(mpsc::Sender<thread::ThreadId>);

    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
            panic!("a rejected future can have a panicking destructor");
        }
    }

    let owner = ThreadPool::new(NonZeroUsize::MIN).unwrap();
    let handle = owner.handle().clone();
    owner.shutdown().unwrap();
    assert!(handle.next_worker().is_none());

    let (notice, dropped) = mpsc::channel();
    let probe = DropProbe(notice);
    let task = handle.spawn_task(async move {
        pending::<()>().await;
        drop(probe);
    });
    assert_eq!(task.status(), TaskStatus::Cancelled);
    assert_eq!(dropped.try_recv().unwrap(), thread::current().id());
    assert_eq!(dropped.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn separate_workers_read_independent_loopback_udp_sockets() {
    use std::{io::ErrorKind, net::UdpSocket};

    let owner = ThreadPool::new(NonZeroUsize::new(2).unwrap()).unwrap();
    let pool = owner.handle();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (arm, armed) = mpsc::channel();
    let (complete, completed) = mpsc::channel();
    let mut destinations = Vec::new();
    for byte in [17, 91] {
        let local = UdpSocket::bind("127.0.0.1:0").unwrap();
        destinations.push((local.local_addr().unwrap(), byte));
        local.set_nonblocking(true).unwrap();
        let worker = pool.next_worker().unwrap();
        let socket = worker.reactor().register(local).unwrap();
        let (arm, complete) = (arm.clone(), complete.clone());
        worker.spawn_task(async move {
            let mut arm = Some(arm);
            let mut buffer = [0; 8];
            let length = socket
                .read_with(|socket| {
                    let result = socket.recv(&mut buffer);
                    if matches!(&result, Err(error) if error.kind() == ErrorKind::WouldBlock)
                        && let Some(arm) = arm.take()
                    {
                        arm.send(()).unwrap();
                    }
                    result
                })
                .await
                .unwrap();
            assert_eq!(length, 1);
            complete.send((buffer[0], thread::current().id())).unwrap();
        });
    }
    armed.recv_timeout(LIMIT).unwrap();
    armed.recv_timeout(LIMIT).unwrap();
    for (address, byte) in destinations {
        assert_eq!(sender.send_to(&[byte], address).unwrap(), 1);
    }
    let a = completed.recv_timeout(LIMIT).unwrap();
    let b = completed.recv_timeout(LIMIT).unwrap();
    assert_ne!(a.1, b.1);
    let mut received = [a.0, b.0];
    received.sort_unstable();
    assert_eq!(received, [17, 91]);
    owner.shutdown().unwrap();
}
