# async-lattice

**Runtime-agnostic async primitives and optional native readiness**

[![crates.io](https://img.shields.io/crates/v/async-lattice.svg)](https://crates.io/crates/async-lattice)
[![docs.rs](https://img.shields.io/docsrs/async-lattice)](https://docs.rs/async-lattice)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

The facade re-exports executor, I/O, synchronization and scheduling primitives from Async Lattice Core, and readiness contracts from Async Lattice Platform. Core uses the canonical Mem Materia 0.3.0 memory types. Default features are empty; the `native` feature enables the matching backend on Linux, macOS or Windows. Applications explicitly construct and drive a `Runtime` or create a `ThreadPool` with a nonzero worker count. No runtime is started implicitly.

## Installation

Version 0.3.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice = "0.3.0"
# To enable the native backend instead:
# async-lattice = { version = "0.3.0", features = ["native"] }
```

## Documentation

- [API reference](https://docs.rs/async-lattice/0.3.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).

### Asynchronous memory leases (unreleased)

Enable `materia-pool` to use `async_lattice::memory::AsyncSlabPool` with
an explicitly sized Mem Materia slab. `borrow().await` retains a borrowed
slot without a per-lease reference-count increment; `acquire().await`
returns an independently movable owner. Both use the same FIFO admission
and release storage before waking a waiter. There is no timer, worker,
fallback allocation or packet copy. Materia initializes slot bytes at
checkout; contention and initialization costs have not been benchmarked.
