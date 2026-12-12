<div align="center">

# ⚡ async-lattice

### Runtime-Agnostic Async Primitives for the Lattice Ecosystem

[![crates.io](https://img.shields.io/crates/v/async-lattice.svg?cacheSeconds=86400)](https://crates.io/crates/async-lattice)
[![docs.rs](https://img.shields.io/docsrs/async-lattice?cacheSeconds=86400)](https://docs.rs/async-lattice)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice)

[Overview](#-overview) • [Features](#-key-features) • [Installation](#-installation)
• [Quick Start](#-quick-start) • [Runtime Behavior](#-runtime-behavior)

</div>

---

## 📖 Overview

Runtime-agnostic async primitives for the
[Lattice](https://github.com/F000NKKK/async-lattice) networking stack: the
application-owned executor contract, deadline helpers, and a bounded, fair
semaphore, bounded event channels and single-consumer wake registration.
Zero dependencies, no threads, no I/O — pure `std`.

> Lattice crates consume these primitives through stable re-exports of their
> facades. Depend on `async-lattice` directly when building a library or
> adapter that needs the same reviewed async plumbing.

## 🌟 Key Features

- ✅ **`BackgroundExecutor`**: the application provides `spawn` and `sleep`;
  the library never starts a runtime. `BackgroundTask` is the cancellation
  handle, `BoxTask` the boxed task alias.
- ✅ **`Sleep` / `timeout`**: single-shot deadlines backed by the executor's
  timer; `timeout` races a future against a deadline into
  `TimeoutResult::Value` or `TimeoutError::Elapsed` and drops the loser.
- ✅ **`Semaphore`**: bounded, FIFO-fair permits (`Permit`, `OwnedPermit`,
  `Acquire`, `AcquireOwned`) with cancellation/drop safety and typed `close`.
- **`TaskSet` / `timeout_with_timer`**: shared task ownership and caller-provided timers.
- **`Completion<T>` / `ChangeSignal`**: one-shot results and repeatable
  predicate-change notifications with independent cancellation.
- **`WaiterRegistry`**: caller-locked waiter registration and allocation-recycling
  wake passes for resource pools with custom readiness predicates.
- **`runtime::fifo`**: bounded FIFO for existing blocking workers and async
  consumers; close wakes blocked producers without spawning a thread.
- **`bounded_resync` / `WakerSlot`**: shared event queue and wake registration,
  without a runtime or worker thread.
- ✅ **Zero dependencies**: `cargo tree -e normal` lists exactly this crate —
  enforced by CI.

## 📦 Installation

```toml
[dependencies]
async-lattice = "0.1"
```

## 🎓 Quick Start

```rust
use std::time::Duration;

use async_lattice::{
    executor::{BackgroundExecutor, BackgroundTask, BoxTask},
    runtime::{
        semaphore::Semaphore,
        timer::{TimeoutResult, timeout},
    },
};

struct BlockingSleep;
impl BackgroundExecutor for BlockingSleep {
    fn spawn(&self, _task: BoxTask) -> Box<dyn BackgroundTask> {
        struct Finished;
        impl BackgroundTask for Finished {
            fn is_finished(&self) -> bool {
                true
            }
            fn cancel(&self) {}
        }
        Box::new(Finished)
    }
    fn sleep(&self, duration: Duration) -> BoxTask {
        Box::pin(async move { std::thread::sleep(duration) })
    }
}

# async fn run() {
let executor = BlockingSleep;
let sem = Semaphore::new(4);
let permit = sem.acquire().await.expect("open");
assert_eq!(sem.available_permits(), 3);
drop(permit);

let raced = timeout(&executor, Duration::from_millis(1), async { "done" }).await;
assert!(matches!(raced, TimeoutResult::Value("done")));
# }
```

<a id="runtime-behavior"></a>

## ⚙️ Runtime Behavior

No public item names a scheduler crate; the application supplies timers
through `BackgroundExecutor::sleep` or a caller-provided timer future. The semaphore
grants in FIFO order — a fresh caller never overtakes queued waiters — and
dropping an acquisition, permit, or `Sleep` releases resources deterministically.

The public API is feature-free. Unit tests and the test-support driver
compile only under the `test-support` feature, so the default build contains
no test code:

```bash
cargo test --features test-support
```

## Ownership and performance rules

- Borrow inputs with `&T`, `&mut T` or slices when their lifetimes fit the
  operation. Move values into queues, tasks and buffers when ownership is
  transferred. Do not copy payloads merely to satisfy the borrow checker.
- Use `Arc` only at a genuine shared-ownership boundary (for example a task
  that outlives its caller). Use `Weak` for non-owning back references where
  a strong reference would create an ownership cycle.
- Compare a stored waker by reference with `will_wake` before cloning.
  `WakerSlot::register_owned` transfers an existing owner; caller-locked
  registries use `WaiterRegistry::matches` before acquiring a new owner.
- Keep foreign clone, wake and drop callbacks outside internal locks.
  Recheck the readiness predicate after acquiring ownership outside a lock.
- Bound queues and release retained values on cancellation or disconnection;
  reuse buffers when their owner can actually use them again.
- Preserve API contracts, portability and runtime independence. Confirm
  performance with measurements rather than weakening ownership guarantees.

## Runtime benchmarks

Run `cargo run --release -p async-lattice --example runtime_bench` to print
CSV measurements for registration, handoff, completion, notification and
bounded channels. Timing uses five samples after warm-up; allocation counters
are collected in a separate pass. Requested and released bytes are cumulative
within that pass; net bytes show their difference, not process RSS or a proof
of leak freedom. Compare identical workloads on the same host and compiler.

## 📖 Documentation

- **API reference**: [docs.rs/async-lattice](https://docs.rs/async-lattice)
- **Project**: [github.com/F000NKKK/async-lattice](https://github.com/F000NKKK/async-lattice)
- **Status**: `0.1` is the initial development line and is not yet published;
  see the repository [CHANGELOG](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

## 📄 License

Licensed under the
[Mozilla Public License 2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
