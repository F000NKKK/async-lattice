<div align="center">

<a id="top"></a>

# ⚡ Async Lattice

### Runtime-Agnostic Async Primitives for the Lattice Ecosystem

[![crates.io](https://img.shields.io/crates/v/async-lattice.svg?cacheSeconds=86400)](https://crates.io/crates/async-lattice)
[![docs.rs](https://img.shields.io/docsrs/async-lattice?cacheSeconds=86400)](https://docs.rs/async-lattice)
[![Downloads](https://img.shields.io/crates/d/async-lattice.svg?cacheSeconds=86400)](https://crates.io/crates/async-lattice)
[![CI](https://github.com/F000NKKK/async-lattice/actions/workflows/ci.yml/badge.svg)](https://github.com/F000NKKK/async-lattice/actions/workflows/ci.yml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](Cargo.toml)

![Linux](https://img.shields.io/badge/Linux-supported-success)
![Windows](https://img.shields.io/badge/Windows-supported-success)
![macOS](https://img.shields.io/badge/macOS-supported-success)

🇺🇸 **English** | 🇷🇺 [Русский](README.ru.md)

[Features](#-key-features) • [Platforms](#-supported-platforms) • [Installation](#-installation) • [Quick Start](#-quick-start) • [API](#-api-surface)

</div>

---

## 📖 Overview

**Async Lattice** is the shared, runtime-agnostic async primitives crate for
the Lattice networking stack. It ships the application-owned executor
contract, deadline helpers, a bounded fair semaphore, event channels and
single-consumer waker registration, one-shot completion and repeatable change
notifications.

Libraries accept a `BackgroundExecutor` supplied by the application instead of
starting their own runtime. Lattice applications can use the native
`RuntimeHandle` for this contract; Async Lattice has no Tokio or async-io dependency.

The core crate depends only on **Mem Materia Core** for memory ownership and
never spawns a thread, task, or reactor. The public facade optionally exposes
native readiness.

The native backends provide epoll/eventfd on Linux, kqueue/EVFILT_USER on
macOS and Winsock WSAPoll on Windows, explicitly driven by the application. No
hidden worker or third-party executor is started. The platform `readiness`
module defines the shared retry contract. The reactor also provides monotonic deadline timers.

## Workspace architecture

| Crate | Responsibility |
| --- | --- |
| `async-lattice-core` | Portable futures, queues, I/O and scheduling primitives |
| `async-lattice-platform` | Readiness provider contracts |
| `async-lattice-backend-linux` | Native epoll/eventfd driver |
| `async-lattice-backend-darwin` | Native kqueue driver |
| `async-lattice-backend-windows` | Native Winsock readiness |
| `async-lattice-backend-native` | Shared reactor, waiters and timers |
| `async-lattice` | Public facade, optional `native` feature |

The native backends provide two explicit execution modes. Use the caller-driven
single-thread Runtime for local work, or construct a ThreadPool with a nonzero
worker count. Each pool worker owns its native reactor, FIFO scheduler and timer
queue. The pool handle distributes tasks round-robin without migrating them.
Use the worker-specific runtime handle when registering sockets. Shutdown
cancels pending tasks and joins the workers. No work stealing or blocking-job
pool is provided. A Windows IOCP completion backend remains a future extension.

### 🎯 Why Async Lattice?

- **🚫 No runtime chosen for you**: no public item names a scheduler crate;
  timers are supplied by the application, either via `BackgroundExecutor::sleep`
  or directly.
- **🧱 Canonical memory in the core**: CI permits only Materia Core as a normal
  dependency. The native backend is separately opt-in.
- **⚖️ Fair by construction**: the semaphore grants permits in FIFO order;
  a caller arriving while others wait can never overtake the queue.
- **🛡️ Reviewed concurrency**: waker registration, release/cancel/close
  handoffs, and multi-release cascades are covered by deterministic
  interleaving tests — no wall-clock sleeps, no flaky timing.
- **🧩 Family-integrated**: Lattice crates consume these primitives through
  canonical re-exports, so the whole ecosystem shares one reviewed contract
  instead of duplicating subtle async plumbing.

The workspace uses published Mem Materia 0.5.0 and Cap Potentia 0.1.0. The scheduler reuses Materia Core's generation-checked task slots; public spawning and cancellation APIs stay the same.

> **Release 0.5.0:** Rust 1.100+, edition 2024.
> See [CHANGELOG.md](CHANGELOG.md) for the release history.

To verify the core and platform archives, run
`python3 scripts/check_packages.py` (Python 3.11+). The check verifies the
archives against the published Materia and Cap Potentia crates using the locked
crates.io source, without a local patch.

## 🌟 Key Features

### Executor Contract
- ✅ **`BackgroundExecutor`**: the application provides `spawn` and `sleep`;
  the library never starts a runtime
- ✅ **`BackgroundTask`**: cancellation handle with `is_finished` and
  `cancel`; repeat-safe by contract
- ✅ **`BoxTask`**: ready-made boxed task alias for adapter authors

### Deadlines
- ✅ **`Sleep`**: single-shot deadline backed by the executor's timer;
  await it directly
- ✅ **`timeout`**: race any future against a deadline and get
  `Ok(value)` or `Err(TimeoutError::Elapsed)`
- ✅ **Deterministic teardown**: the loser of the race is dropped, and its
  resources are released

### Semaphore
- ✅ **Bounded, FIFO-fair permits** with `acquire`, `acquire_owned`, and
  `try_acquire`
- ✅ **Cancel/drop safe**: dropping an acquisition removes its queue entry;
  dropping a permit hands it to the next waiter
- ✅ **`close`** wakes every waiter with a typed error; issued permits stay
  valid

## 💻 Supported Platforms

| Primitive | Linux | Windows | macOS |
|---|:---:|:---:|:---:|
| **Executor contract** (`BackgroundExecutor`, `BackgroundTask`, `BoxTask`) | ✅ | ✅ | ✅ |
| **Deadlines** (`Sleep`, `timeout`, `TimeoutError`) | ✅ | ✅ | ✅ |
| **Semaphore** (`Semaphore`, `Permit`, `OwnedPermit`, ...) | ✅ | ✅ | ✅ |

Core uses `std` and Mem Materia Core. Native I/O lives in separate backends.
For 0.4.0, native CI passed on Linux and Windows; macOS was cross-checked,
but its native runner was unavailable during release preparation. Cross-checking
is not a native runtime test. See the [changelog](CHANGELOG.md) for release-specific verification.

## 📦 Installation

```toml
[dependencies]
async-lattice = "0.5.0"
# Optional native runtime and readiness providers:
# async-lattice = { version = "0.5.0", features = ["native"] }
```

The default facade starts no runtime and selects no native backend.
All seven crates share version 0.5.0.

| Crate | Registry | API reference |
| --- | --- | --- |
| `async-lattice` | [crates.io](https://crates.io/crates/async-lattice) | [docs.rs](https://docs.rs/async-lattice) |
| `async-lattice-core` | [crates.io](https://crates.io/crates/async-lattice-core) | [docs.rs](https://docs.rs/async-lattice-core) |
| `async-lattice-platform` | [crates.io](https://crates.io/crates/async-lattice-platform) | [docs.rs](https://docs.rs/async-lattice-platform) |
| `async-lattice-backend-native` | [crates.io](https://crates.io/crates/async-lattice-backend-native) | [docs.rs](https://docs.rs/async-lattice-backend-native) |
| `async-lattice-backend-linux` | [crates.io](https://crates.io/crates/async-lattice-backend-linux) | [docs.rs](https://docs.rs/async-lattice-backend-linux) |
| `async-lattice-backend-darwin` | [crates.io](https://crates.io/crates/async-lattice-backend-darwin) | [docs.rs](https://docs.rs/async-lattice-backend-darwin) |
| `async-lattice-backend-windows` | [crates.io](https://crates.io/crates/async-lattice-backend-windows) | [docs.rs](https://docs.rs/async-lattice-backend-windows) |

## 🎓 Quick Start

Create a binary crate, enable the native backend, and put the example in
`src/main.rs`:

```sh
cargo new async-demo
cd async-demo
cargo add async-lattice@0.5.0 --features native
```

Run `cargo run`. The example acquires and releases a permit and runs a timer
on the calling thread. For parallel execution, see the
[ThreadPool quick start](crates/async-lattice/README.md#quick-start).

```rust
use std::{
    io,
    time::{Duration, Instant},
};

use async_lattice::{
    native::Runtime,
    runtime::{semaphore::Semaphore, timer::timeout_at},
};

fn main() -> io::Result<()> {
    let mut runtime = Runtime::new()?;
    let handle = runtime.handle();
    let deadline = Instant::now() + Duration::from_secs(5);

    let result = runtime.block_on_until(deadline, async {
        let semaphore = Semaphore::new(4);
        let permit = semaphore.acquire().await.expect("semaphore open");
        assert_eq!(semaphore.available_permits(), 3);

        let result = timeout_at(&handle, deadline, async {
            handle
                .reactor()
                .sleep_until(Instant::now() + Duration::from_millis(1))
                .await;
            "done"
        })
        .await;
        drop(permit);
        assert_eq!(semaphore.available_permits(), 4);
        result
    })?;
    assert_eq!(result.map_err(io::Error::other)?, "done");
    Ok(())
}
```

<a id="api-surface"></a>

## 🧩 API Surface

| Item | Path | Purpose |
|---|---|---|
| `BackgroundExecutor` | `async_lattice::executor` | App-provided `spawn` + `sleep` |
| `BackgroundTask` | `async_lattice::executor` | Cancellation handle (`is_finished`, `cancel`) |
| `BoxTask` | `async_lattice::executor` | `Pin<Box<dyn Future<Output = ()> + Send>>` |
| `Sleep` | `async_lattice::runtime::timer` | Single-shot deadline from the executor timer |
| `timeout`, `TimeoutError` | `async_lattice::runtime::timer` | Race a future against a deadline |
| `Semaphore`, `Permit`, `OwnedPermit`, `Acquire`, `AcquireOwned`, `TryAcquireError`, `AcquireError` | `async_lattice::runtime::semaphore` | Bounded, FIFO-fair async permit pool |
| `TaskSpawner`, `TaskSet` | `async_lattice::executor` | Typed task handles and grouped lifetime management |
| `Runtime`, `ThreadPool` | `async_lattice::native` | Caller-driven runtime and explicit worker pool |
| `Capability`, `CapabilityProvider` | `async_lattice::platform` | Portable readiness capability |
| `AsyncSlabPool` | `async_lattice::memory` | Optional reusable Materia buffers |

### Migrating from 0.3

- Timer races return standard `Result<T, TimeoutError>`. Await `Sleep` directly
  and pass boxed timers to the same generic helpers as concrete timers.
- Use `Capability::IO_READINESS` instead of OS flags. Implementors declare
  `type Set = Capability`; CPU detection belongs to Mem Materia.
- Use the canonical Materia names in `async_lattice::io`. The async pool
  and its admission error live under the optional `memory` module.

### Async macros

Use one import, `use async_lattice::prelude::*;`, for the shared async
macros. `pin!` and `ready!` are direct re-exports of the Rust standard
library; they retain exactly the same behavior and have no wrapper overhead.
`select!` uses the Lattice two-future biased race. No extra dependency,
heap allocation or payload clone is introduced by these macros.

## 🧪 Testing

The `test-support` feature exposes the deterministic test driver. Run the
workspace suite with all optional features enabled:

```bash
cargo test --workspace --all-features
```

## 📄 License

Licensed under the [Mozilla Public License 2.0](LICENSE).

## Runtime mode measurement

Run the same CPU and timer batches in serial sync mode, on one async worker,
and on the native pool:

```sh
cargo run --release -p async-lattice --features native --example native_modes_bench -- 4
```

The example rotates mode order, checks results, and reports medians and
p10–p90 across 11 samples without counting runtime startup. It does not
benchmark DNS resolvers or TUN/TAP throughput.

### Asynchronous memory leases

Enable `materia-pool` to use `async_lattice::memory::AsyncSlabPool` with
an explicitly sized Mem Materia slab. `borrow().await` retains a borrowed
slot without a per-lease reference-count increment; `acquire().await`
returns an independently movable owner. Both use the same FIFO admission
and release storage before waking a waiter. There is no timer, worker,
fallback allocation or packet copy. Materia initializes slot bytes at
checkout; results depend on slot size and contention.

### Workspace releases

Version 0.5.0 is already prepared. After CI passes, publish it with
`bash scripts/release.sh --publish-all --no-bump`; do not bump again.

Add the release notes under `## [Unreleased]` in `CHANGELOG.md` and commit
them first. On a clean `main`, use `bash scripts/release.sh --publish-all
--minor --dry-run` to preview a synchronized bump. Use `--no-publish` to
prepare only the local release commit. The publishing run requires Cargo
registry credentials and authenticated `gh`, verifies the locked build,
publishes dependencies first, and creates the tag and release only after all
workspace crates are visible in the registry. Resume an interrupted release
from the same commit with `bash scripts/release.sh --publish-all --no-bump`.
