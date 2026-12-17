# async-lattice-backend-native

**Shared native readiness implementation**

[![crates.io](https://img.shields.io/crates/v/async-lattice-backend-native.svg)](https://crates.io/crates/async-lattice-backend-native)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-backend-native)](https://docs.rs/async-lattice-backend-native)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

Shared reactor, registered I/O, monotonic timers, explicit `Runtime` and `ThreadPool` for Linux, macOS and Windows. Reports portable I/O readiness through Async Lattice Platform. Integration tests verify canonical Mem Materia 0.5.0 ownership. Reactor construction does not start a worker; applications explicitly drive the runtime or construct a worker pool. Windows event waits use the OS thread pool solely to notify the driver.

## Installation

Version 0.5.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-backend-native = "0.5.0"
```

## Quick start

On **Linux, macOS or Windows**, paste this into `src/main.rs` and run `cargo run`. Drive the shared reactor directly when you only need readiness and deadlines.

```rust
use std::{
    io,
    time::{Duration, Instant},
};

use async_lattice_backend_native::Reactor;

fn main() -> io::Result<()> {
    let reactor = Reactor::new()?;
    let start = Instant::now();
    let wake = start + Duration::from_millis(1);
    let deadline = start + Duration::from_secs(5);
    reactor.block_on_until(deadline, reactor.sleep_until(wake))?;
    assert!(Instant::now() >= wake);
    Ok(())
}
```

## Documentation

- [API reference](https://docs.rs/async-lattice-backend-native/0.5.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
