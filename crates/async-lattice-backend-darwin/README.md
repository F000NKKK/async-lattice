# async-lattice-backend-darwin

**Native macOS kqueue/EVFILT_USER backend**

[![crates.io](https://img.shields.io/crates/v/async-lattice-backend-darwin.svg)](https://crates.io/crates/async-lattice-backend-darwin)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-backend-darwin)](https://docs.rs/async-lattice-backend-darwin)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

macOS-specific provider exposing `Reactor`, `Registered`, `Runtime`, `RuntimeHandle`, `SleepUntil`, `ThreadPool` and `ThreadPoolHandle` from the shared native backend. Uses kqueue/EVFILT_USER; compiled only for macOS. Execution and shutdown are explicit.

## Installation

Version 0.4.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-backend-darwin = "0.4.0"
```

## Quick start

On **macOS**, paste this into `src/main.rs` and run `cargo run`. Run the single-thread runtime directly on macOS. Moving socket registration to another worker requires using that worker's reactor.

```rust
use std::{
    io,
    time::{Duration, Instant},
};

use async_lattice_backend_darwin::Runtime;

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

- [API reference](https://docs.rs/async-lattice-backend-darwin/0.4.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
