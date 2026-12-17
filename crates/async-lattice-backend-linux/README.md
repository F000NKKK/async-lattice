# async-lattice-backend-linux

**Native Linux epoll/eventfd backend**

[![crates.io](https://img.shields.io/crates/v/async-lattice-backend-linux.svg)](https://crates.io/crates/async-lattice-backend-linux)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-backend-linux)](https://docs.rs/async-lattice-backend-linux)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

Linux-specific provider exposing `Reactor`, `Registered`, `Runtime`, `RuntimeHandle`, `SleepUntil`, `ThreadPool` and `ThreadPoolHandle` from the shared native backend. Uses epoll/eventfd; compiled only for Linux. Execution and shutdown are explicit.

## Installation

Version 0.4.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-backend-linux = "0.4.0"
```

## Quick start

On **Linux**, paste this into `src/main.rs` and run `cargo run`. Run the single-thread runtime directly on Linux. For sockets, pass an already nonblocking socket to the runtime's reactor.

```rust
use std::{
    io,
    time::{Duration, Instant},
};

use async_lattice_backend_linux::Runtime;

fn main() -> io::Result<()> {
    let mut runtime = Runtime::new()?;
    let handle = runtime.handle();
    let start = Instant::now();
    let wake = start + Duration::from_millis(1);
    let deadline = start + Duration::from_secs(5);
    runtime.block_on_until(deadline, handle.reactor().sleep_until(wake))?;
    assert!(Instant::now() >= wake);
    Ok(())
}
```

## Documentation

- [API reference](https://docs.rs/async-lattice-backend-linux/0.4.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
