#![cfg(target_os = "linux")]

use std::{
    future::{pending, poll_fn},
    task::Poll,
    time::{Duration, Instant},
};

use async_lattice_backend_linux::Runtime;
use async_lattice_core::{
    executor::{BackgroundExecutor, BackgroundTask, TaskSpawner},
    runtime::{oneshot, scheduler::TaskStatus, timer::Clock},
};

#[test]
fn background_tasks_share_the_native_clock() {
    let mut runtime = Runtime::new().unwrap();
    let handle = runtime.handle();
    let (sender, receiver) = oneshot::channel();
    let clock = handle.clone();
    let task = handle.spawn_task(async move {
        clock
            .sleep_until(Instant::now() + Duration::from_millis(10))
            .await;
        sender.send(42).unwrap();
    });
    let result = runtime
        .block_on_until(Instant::now() + Duration::from_secs(2), receiver)
        .unwrap();
    assert_eq!(result.unwrap(), 42);
    assert_eq!(task.status(), TaskStatus::Completed);
    assert_eq!(runtime.task_count(), 0);
}

#[test]
fn self_waking_task_cannot_starve_timer_or_root() {
    let mut runtime = Runtime::new().unwrap();
    let handle = runtime.handle();
    let spinner = handle.spawn_task(poll_fn(|cx| {
        cx.waker().wake_by_ref();
        Poll::Pending
    }));
    runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            handle.sleep_until(Instant::now() + Duration::from_millis(20)),
        )
        .unwrap();
    spinner.cancel();
    runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            handle.sleep_until(Instant::now() + Duration::from_millis(10)),
        )
        .unwrap();
    assert_eq!(runtime.task_count(), 0);
}

#[test]
fn dynamic_executor_and_shutdown_share_task_ownership() {
    let mut runtime = Runtime::new().unwrap();
    let handle = runtime.handle();
    let executor: &dyn BackgroundExecutor = &handle;
    let (sender, receiver) = oneshot::channel();
    let clock = handle.clone();
    let task = executor.spawn(Box::pin(async move {
        clock.sleep(Duration::from_millis(5)).await;
        sender.send(()).unwrap();
    }));
    runtime
        .block_on_until(
            Instant::now() + Duration::from_secs(2),
            receiver,
        )
        .unwrap()
        .unwrap();
    assert!(task.is_finished());
    let pending = handle.spawn_task(pending());
    runtime.shutdown();
    assert_eq!(pending.status(), TaskStatus::Cancelled);
    assert_eq!(runtime.task_count(), 0);
}
