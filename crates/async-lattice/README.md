# async-lattice

**Runtime-agnostic async primitives and optional native readiness**

[![crates.io](https://img.shields.io/crates/v/async-lattice.svg)](https://crates.io/crates/async-lattice)
[![docs.rs](https://img.shields.io/docsrs/async-lattice)](https://docs.rs/async-lattice)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

The facade re-exports executor, I/O, synchronization and scheduling primitives from Async Lattice Core, and readiness contracts from Async Lattice Platform. Core uses the canonical Mem Materia 0.5.0 memory types. Default features are empty; the `native` feature enables the matching backend on Linux, macOS or Windows. Applications explicitly construct and drive a `Runtime` or create a `ThreadPool` with a nonzero worker count. No runtime is started implicitly.

## Installation

Version 0.5.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice = "0.5.0"
# To enable the native backend instead:
# async-lattice = { version = "0.5.0", features = ["native"] }
```

## Quick start

Enable `native` in the installation entry, put the example in `src/main.rs`,
and run `cargo run`. The pool starts two native workers explicitly. It
shuts down cleanly after both tasks report completion; no separate executor
is required.

```rust
use std::{io, num::NonZeroUsize, sync::mpsc, time::Duration};

use async_lattice::{executor::TaskSpawner, native::ThreadPool};

fn main() -> io::Result<()> {
    let pool = ThreadPool::new(NonZeroUsize::new(2).unwrap())?;
    let handle = pool.handle();
    let (send, receive) = mpsc::channel();
    for value in [1_u32, 2] {
        let send = send.clone();
        let _task = handle.spawn_task(async move {
            let _ = send.send(value);
        });
    }
    let first = receive
        .recv_timeout(Duration::from_secs(5))
        .map_err(io::Error::other)?;
    let second = receive
        .recv_timeout(Duration::from_secs(5))
        .map_err(io::Error::other)?;
    assert_eq!(first + second, 3);
    pool.shutdown()
}
```

The individual `linux`, `macos` and `windows` features select only their
matching backend. Use the default facade without any of them for portable
primitives. `materia-pool` is separate from native readiness.

## Documentation

- [API reference](https://docs.rs/async-lattice/0.5.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).

### Asynchronous memory leases

Enable `materia-pool` to use `async_lattice::memory::AsyncSlabPool` with
an explicitly sized Mem Materia slab. `borrow().await` retains a borrowed
slot without a per-lease reference-count increment; `acquire().await`
returns an independently movable owner. Both use the same FIFO admission
and release storage before waking a waiter. There is no timer, worker,
fallback allocation or packet copy. Materia 0.5.0 initializes slot bytes at checkout; results depend on slot size
and contention. The pool is separate from the scheduler's task slots.
