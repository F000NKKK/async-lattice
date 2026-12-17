# async-lattice-core

**Portable asynchronous primitives**

[![crates.io](https://img.shields.io/crates/v/async-lattice-core.svg)](https://crates.io/crates/async-lattice-core)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-core)](https://docs.rs/async-lattice-core)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

Executor-neutral futures, owned-buffer I/O, fair semaphores, timers, event channels, reusable waiter registration and explicit scheduling primitives. Its sole normal dependency is `mem-materia-core` 0.5.0; memory ownership types are re-exported rather than duplicated. No runtime is started implicitly. The `test-support` feature is for deterministic tests.

Scheduler task slots use the generation-checked slab from Mem Materia Core 0.5.0.

## Installation

Version 0.5.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-core = "0.5.0"
```

## Quick start

This example uses the permit fast path without a runtime. Paste it into
`src/main.rs` and run `cargo run`. For async code, replace `try_acquire()`
with `acquire().await` inside a future driven by your application.

```rust
use async_lattice_core::runtime::semaphore::Semaphore;

fn main() {
    let semaphore = Semaphore::new(1);
    let permit = semaphore.try_acquire().expect("a free permit");
    assert!(semaphore.try_acquire().is_err());
    drop(permit);
    assert_eq!(semaphore.available_permits(), 1);
}
```

## Documentation

- [API reference](https://docs.rs/async-lattice-core/0.5.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
