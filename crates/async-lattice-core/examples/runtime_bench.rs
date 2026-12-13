//! Dependency-free microbenchmarks of the public runtime primitives.
//! Run: cargo run --release -p async-lattice --example runtime_bench

use std::{
    alloc::{GlobalAlloc, Layout, System},
    future::Future,
    hint::black_box,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    task::{Context, Poll, Waker},
    time::Instant,
};

use async_lattice_core::runtime::{
    channel::bounded_resync,
    completion::Completion,
    fifo,
    semaphore::Semaphore,
    signal::ChangeSignal,
    waiters::{WaiterRegistry, wake_drained},
    waker::WakerSlot,
};

struct CountingAllocator;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static REALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static DEALLOCS: AtomicUsize = AtomicUsize::new(0);
static RELEASED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: all operations delegate to System with the original arguments.
// Instrumentation uses atomics only and never performs allocations.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies the layout.
        let result = unsafe { System.alloc(layout) };
        if COUNTING.load(Relaxed) && !result.is_null() {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
        }
        result
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies the layout.
        let result = unsafe { System.alloc_zeroed(layout) };
        if COUNTING.load(Relaxed) && !result.is_null() {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
        }
        result
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: forward the allocation and layout supplied by the caller.
        let result = unsafe { System.realloc(ptr, layout, size) };
        if COUNTING.load(Relaxed) && !result.is_null() {
            REALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(size, Relaxed);
            RELEASED.fetch_add(layout.size(), Relaxed);
        }
        result
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING.load(Relaxed) {
            DEALLOCS.fetch_add(1, Relaxed);
            RELEASED.fetch_add(layout.size(), Relaxed);
        }
        // SAFETY: forward the allocation and layout supplied by the caller.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

const OPERATIONS: usize = 262_144;
const SAMPLES: usize = 5;

fn measure(name: &str, operations: usize, mut work: impl FnMut()) {
    // Warm up reusable state and time without incrementing counters.
    work();
    work();
    let mut samples = [0.0; SAMPLES];
    for sample in &mut samples {
        let start = Instant::now();
        work();
        *sample = start.elapsed().as_secs_f64() * 1e9 / operations as f64;
    }
    samples.sort_by(f64::total_cmp);

    // Independent allocation pass; setup and reporting are excluded.
    ALLOCS.store(0, Relaxed);
    REALLOCS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    DEALLOCS.store(0, Relaxed);
    RELEASED.store(0, Relaxed);
    COUNTING.store(true, Relaxed);
    work();
    COUNTING.store(false, Relaxed);

    let median = samples[SAMPLES / 2];
    let throughput = 1e9 / median;
    let allocated = BYTES.load(Relaxed);
    let released = RELEASED.load(Relaxed);
    let net = allocated as i128 - released as i128;
    println!(
        "{name},{operations},{median:.3},{:.3},{throughput:.0},{},{},{},{allocated},{released},{net}",
        samples[0],
        ALLOCS.load(Relaxed),
        REALLOCS.load(Relaxed),
        DEALLOCS.load(Relaxed),
    );
}

fn registry_case(name: &str, width: usize, cancel_half: bool) {
    let mut registry = WaiterRegistry::new();
    let mut keys = vec![None; width];
    let rounds = OPERATIONS / width;
    measure(name, rounds * width, || {
        for _ in 0..rounds {
            for key in &mut keys {
                assert!(registry.register(key, Waker::noop().clone()).is_none());
            }
            if cancel_half {
                for key in keys.iter_mut().step_by(2) {
                    assert!(registry.remove(key).is_some());
                }
            }
            let mut batch = registry.start_drain().unwrap();
            wake_drained(&mut batch);
            assert!(!registry.finish_drain(&mut batch));
        }
    });
}

fn main() {
    println!(
        "case,operations,median_ns_per_op,min_ns_per_op,median_ops_per_sec,alloc_calls,realloc_calls,dealloc_calls,requested_bytes,released_bytes,net_bytes"
    );

    let slot = WakerSlot::new();
    measure("waker_register_wake", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            slot.register(Waker::noop());
            slot.wake();
        }
    });
    slot.register(Waker::noop());
    measure("waker_unchanged", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            slot.register(black_box(Waker::noop()));
        }
    });

    let sem = Semaphore::new(1);
    measure("semaphore_uncontended", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            let permit = sem.try_acquire().unwrap();
            black_box(&permit);
            drop(permit);
        }
    });
    let mut cx = Context::from_waker(Waker::noop());
    measure("semaphore_queued_handoff", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            let held = sem.try_acquire().unwrap();
            let mut wait = sem.acquire();
            assert!(Pin::new(&mut wait).poll(&mut cx).is_pending());
            drop(held);
            let Poll::Ready(Ok(permit)) = Pin::new(&mut wait).poll(&mut cx) else {
                panic!("permit not returned");
            };
            black_box(&permit);
            drop(permit);
        }
    });

    registry_case("registry_64", 64, false);
    registry_case("registry_4096", 4096, false);
    registry_case("registry_4096_cancel_half", 4096, true);

    measure("completion_64", OPERATIONS, || {
        for value in 0..OPERATIONS / 64 {
            let completion = Completion::new();
            let mut waits: [_; 64] = std::array::from_fn(|_| completion.wait());
            for wait in &mut waits {
                assert!(Pin::new(wait).poll(&mut cx).is_pending());
            }
            completion.complete(value).unwrap();
            for wait in &mut waits {
                assert_eq!(Pin::new(wait).poll(&mut cx), Poll::Ready(&value));
            }
        }
    });

    let completion = Completion::<()>::new();
    let mut wait = completion.wait();
    assert!(Pin::new(&mut wait).poll(&mut cx).is_pending());
    measure("completion_unchanged_poll", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            assert!(Pin::new(&mut wait).poll(&mut cx).is_pending());
        }
    });

    let signal = ChangeSignal::new();
    measure("signal_no_listeners", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            signal.notify();
        }
    });
    measure("signal_one_listener", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            let listener = signal.listen();
            let mut wait = std::pin::pin!(listener.wait());
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            signal.notify();
            assert!(wait.as_mut().poll(&mut cx).is_ready());
        }
    });

    let (sender, mut receiver) = fifo::bounded(64);
    measure("fifo_64", OPERATIONS, || {
        for _ in 0..OPERATIONS / 64 {
            for value in 0..64 {
                sender.try_send(black_box(value)).unwrap();
            }
            for value in 0..64 {
                assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(value)));
            }
        }
    });

    // Cold construction measures the shared state allocation separately
    // from the queue's steady-state storage and payload traffic.
    measure("event_channel_create_drop", OPERATIONS, || {
        for _ in 0..OPERATIONS {
            let channel = bounded_resync::<usize, ()>(64, || ());
            black_box(&channel);
            drop(channel);
        }
    });

    measure("event_channel_create_fill_drain", OPERATIONS, || {
        for _ in 0..OPERATIONS / 64 {
            let (sender, mut receiver) = bounded_resync(64, || ());
            for value in 0..64 {
                assert!(sender.send(black_box(value), || 99));
            }
            drop(sender);
            for value in 0..64 {
                assert_eq!(
                    Pin::new(&mut receiver).poll_recv(&mut cx),
                    Poll::Ready(Some(Ok(value)))
                );
            }
            assert_eq!(
                Pin::new(&mut receiver).poll_recv(&mut cx),
                Poll::Ready(None)
            );
        }
    });

    let (sender, mut receiver) = bounded_resync(64, || ());
    measure("event_channel_64", OPERATIONS, || {
        for _ in 0..OPERATIONS / 64 {
            for value in 0..64 {
                assert!(sender.send(black_box(value), || 99));
            }
            for value in 0..64 {
                assert_eq!(
                    Pin::new(&mut receiver).poll_recv(&mut cx),
                    Poll::Ready(Some(Ok(value)))
                );
            }
        }
    });
}
