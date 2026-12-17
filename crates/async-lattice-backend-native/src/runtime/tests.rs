use super::*;
use std::{
    cell::Cell,
    future::poll_fn,
    sync::Arc,
    task::{Context, Poll},
};

#[test]
fn unrepresentable_dynamic_timer_does_not_retain_the_reactor() {
    let runtime = Runtime::new().unwrap();
    let handle = runtime.handle();
    let refs = Arc::strong_count(&handle.reactor.0);
    let mut sleep = BackgroundExecutor::sleep(&handle, Duration::MAX);
    assert_eq!(Arc::strong_count(&handle.reactor.0), refs);
    assert!(
        sleep
            .as_mut()
            .poll(&mut Context::from_waker(std::task::Waker::noop()))
            .is_pending()
    );
    assert!(handle.reactor.0.lock().timers.is_empty());
}

#[test]
fn borrowed_and_owned_timers_register_lazily_and_remove_only_their_own_slots() {
    let runtime = Runtime::new().unwrap();
    let handle = runtime.handle();
    let reactor = handle.reactor();
    let refs = Arc::strong_count(&reactor.0);
    let mut borrowed = reactor.sleep_until(Instant::now() + Duration::from_secs(60));
    assert_eq!(Arc::strong_count(&reactor.0), refs);
    let mut owned = BackgroundExecutor::sleep(&handle, Duration::from_secs(60));
    assert_eq!(Arc::strong_count(&reactor.0), refs + 1);
    assert!(reactor.0.lock().timers.is_empty());
    let mut cx = Context::from_waker(std::task::Waker::noop());
    assert!(std::pin::Pin::new(&mut borrowed).poll(&mut cx).is_pending());
    assert!(owned.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reactor.0.lock().timers.len(), 2);
    drop(owned);
    assert_eq!(Arc::strong_count(&reactor.0), refs);
    assert_eq!(reactor.0.lock().timers.len(), 1);
    drop(borrowed);
    assert!(reactor.0.lock().timers.is_empty());
}

#[test]
fn expired_root_is_never_polled_and_runtime_can_be_driven_again() {
    let mut runtime = Runtime::new().unwrap();
    let polls = Cell::new(0);
    let value = poll_fn(|_| {
        polls.set(polls.get() + 1);
        Poll::Ready(7)
    });
    let error = runtime.block_on_until(Instant::now(), value).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_eq!(polls.get(), 0);
    assert_eq!(
        runtime
            .block_on_until(Instant::now() + Duration::from_secs(2), async { 7 })
            .unwrap(),
        7
    );
}

#[test]
fn worker_stop_closes_pending_task_admission_without_polling_tasks() {
    let mut runtime = Runtime::new().unwrap();
    let handle = runtime.handle();
    let retained = Arc::new(());
    let task_owner = Arc::clone(&retained);
    let polled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task_polled = Arc::clone(&polled);
    let task = handle.spawn_task(async move {
        drop(task_owner);
        task_polled.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    assert_eq!(Arc::strong_count(&retained), 2);
    let (stop, stopped) = async_lattice_core::runtime::oneshot::channel();
    drop(stop);
    runtime.run_worker(stopped).unwrap();
    assert_eq!(Arc::strong_count(&retained), 1);
    assert!(!polled.load(std::sync::atomic::Ordering::Relaxed));
    assert!(task.is_finished());
    assert_eq!(runtime.task_count(), 0);
}
