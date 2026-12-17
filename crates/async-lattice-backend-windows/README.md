# async-lattice-backend-windows

**Native Windows socket readiness and event waits**

[![crates.io](https://img.shields.io/crates/v/async-lattice-backend-windows.svg)](https://crates.io/crates/async-lattice-backend-windows)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-backend-windows)](https://docs.rs/async-lattice-backend-windows)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

Windows-specific provider exposing Winsock WSAPoll readiness, `EventWait`, `Reactor`, `Registered`, `Runtime`, `RuntimeHandle`, `SleepUntil`, `ThreadPool` and `ThreadPoolHandle`. Compiled only for Windows; IOCP is not implemented. Execution and shutdown are explicit.

## Installation

Version 0.5.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-backend-windows = "0.5.0"
```

## Quick start

On **Windows**, paste this into `src/main.rs` and run `cargo run`. Run the WSAPoll-based runtime directly on Windows. Event waits are separate; `Reactor::wait_event` requires a real Windows event handle with SYNCHRONIZE access.

```rust
use std::{
    io,
    time::{Duration, Instant},
};

use async_lattice_backend_windows::Runtime;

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

- [API reference](https://docs.rs/async-lattice-backend-windows/0.5.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
