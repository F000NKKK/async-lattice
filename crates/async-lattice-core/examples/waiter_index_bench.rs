//! Identical waiter workloads with a separate allocation-counting pass.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    task::Waker,
    time::Instant,
};

use async_lattice_core::runtime::waiters::{WaiterRegistry, wake_drained};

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
    measure_prepared(name, operations, || (), |_| work());
}

fn measure_prepared<T>(
    name: &str,
    operations: usize,
    mut prepare: impl FnMut() -> T,
    mut work: impl FnMut(&mut T),
) {
    // Each timed pass starts with prepared state, outside the timer.
    // Existing steady-state workloads retain their captured state.
    work(&mut prepare());
    work(&mut prepare());
    let mut samples = [0.0; SAMPLES];
    for sample in &mut samples {
        let mut prepared = prepare();
        let start = Instant::now();
        work(&mut prepared);
        *sample = start.elapsed().as_secs_f64() * 1e9 / operations as f64;
    }
    samples.sort_by(f64::total_cmp);

    // Independent allocation pass; setup and reporting are excluded.
    ALLOCS.store(0, Relaxed);
    REALLOCS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    DEALLOCS.store(0, Relaxed);
    RELEASED.store(0, Relaxed);
    let mut prepared = prepare();
    COUNTING.store(true, Relaxed);
    work(&mut prepared);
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

fn dense(width: usize, cancel: bool) {
    let mut registry = WaiterRegistry::new();
    let mut keys = vec![None; width];
    let rounds = (OPERATIONS / width).max(1);
    let name = if cancel { "cancel_half" } else { "dense" };
    measure(&format!("{name}_{width}"), rounds * width, || {
        for _ in 0..rounds {
            for key in &mut keys {
                assert!(registry.register(key, Waker::noop().clone()).is_none());
            }
            if cancel {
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

fn cold(width: usize, cancel: bool) {
    let rounds = (OPERATIONS / width).max(1);
    let name = if cancel { "cold_cancel" } else { "cold_fill" };
    measure(&format!("{name}_{width}"), rounds, || {
        for _ in 0..rounds {
            let mut registry = WaiterRegistry::new();
            let mut keys = vec![None; width];
            for key in &mut keys {
                assert!(registry.register(key, Waker::noop().clone()).is_none());
            }
            if cancel {
                assert!(registry.remove(&mut keys[width - 1]).is_some());
            }
            black_box(registry);
        }
    });
}

fn cold_register_only(width: usize) {
    // Match the cold registry lifetime but exclude the caller's key array and
    // destruction. Report time per filled registry, as in cold_fill.
    let batches = (OPERATIONS / width).max(1);
    measure_prepared(
        &format!("cold_register_only_{width}"),
        batches,
        || {
            (0..batches)
                .map(|_| WaiterRegistry::new())
                .collect::<Vec<_>>()
        },
        |registries| {
            for registry in registries {
                for _ in 0..width {
                    let mut key = None;
                    assert!(registry.register(&mut key, Waker::noop().clone()).is_none());
                }
                black_box(registry);
            }
        },
    );
}

fn first_cancel_reuse(width: usize) {
    // Bound the total number of prefilled slots while keeping enough
    // independent registries to amortize the clock read.
    let batches = (2_097_152 / width).clamp(8, 256);
    measure_prepared(
        &format!("first_cancel_reuse_{width}"),
        batches,
        || {
            (0..batches)
                .map(|_| {
                    let mut registry = WaiterRegistry::new();
                    let mut last = None;
                    for _ in 0..width {
                        last = None;
                        assert!(
                            registry
                                .register(&mut last, Waker::noop().clone())
                                .is_none()
                        );
                    }
                    (registry, last)
                })
                .collect::<Vec<_>>()
        },
        |registries| {
            for (registry, key) in registries {
                assert!(registry.remove(key).is_some());
                assert!(registry.register(key, Waker::noop().clone()).is_none());
                assert_eq!(key.unwrap().1, width - 1);
            }
        },
    );
}

fn sparse(width: usize) {
    let mut registry = WaiterRegistry::new();
    let mut keys = vec![None; width];
    for key in &mut keys {
        assert!(registry.register(key, Waker::noop().clone()).is_none());
    }
    let rounds = (8_388_608 / width).clamp(32, 8192);
    measure(&format!("sparse_reuse_{width}"), rounds * 2, || {
        for _ in 0..rounds {
            for index in [0, width - 1] {
                assert!(registry.remove(&mut keys[index]).is_some());
            }
            for index in [0, width - 1] {
                assert!(
                    registry
                        .register(&mut keys[index], Waker::noop().clone())
                        .is_none()
                );
                assert_eq!(keys[index].unwrap().1, index);
            }
        }
    });
    let mut batch = registry.start_drain().unwrap();
    wake_drained(&mut batch);
    assert!(!registry.finish_drain(&mut batch));
}

fn refill_half(width: usize, interleaved: bool) {
    let mut registry = WaiterRegistry::new();
    let mut keys = vec![None; width];
    for key in &mut keys {
        assert!(registry.register(key, Waker::noop().clone()).is_none());
    }
    let bits = usize::BITS as usize;
    let rounds = (OPERATIONS / width).max(1);
    let name = if interleaved {
        "refill_interleaved"
    } else {
        "refill_ordered"
    };
    measure(&format!("{name}_{width}"), rounds * width, || {
        for _ in 0..rounds {
            if interleaved {
                for bit in (0..bits).step_by(2) {
                    for key in keys.iter_mut().skip(bit).step_by(bits) {
                        assert!(registry.remove(key).is_some());
                    }
                }
            } else {
                for key in keys.iter_mut().step_by(2) {
                    assert!(registry.remove(key).is_some());
                }
            }
            for (index, key) in keys.iter_mut().enumerate().step_by(2) {
                assert!(registry.register(key, Waker::noop().clone()).is_none());
                assert_eq!(key.unwrap().1, index);
            }
        }
    });
    let mut batch = registry.start_drain().unwrap();
    wake_drained(&mut batch);
    assert!(!registry.finish_drain(&mut batch));
}

fn main() {
    println!(
        "case,operations,median_ns_per_op,min_ns_per_op,median_ops_per_sec,alloc_calls,realloc_calls,dealloc_calls,requested_bytes,released_bytes,net_bytes"
    );
    for width in [1, 64, 4096, 16384, 262144] {
        dense(width, false);
        if width > 1 {
            dense(width, true);
            cold(width, false);
            cold(width, true);
            cold_register_only(width);
            first_cancel_reuse(width);
            sparse(width);
            if width <= 16384 {
                refill_half(width, false);
                refill_half(width, true);
            }
        }
    }
}
