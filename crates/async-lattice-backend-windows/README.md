# async-lattice-backend-windows

**Native Windows socket readiness and event waits**

[![crates.io](https://img.shields.io/crates/v/async-lattice-backend-windows.svg)](https://crates.io/crates/async-lattice-backend-windows)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-backend-windows)](https://docs.rs/async-lattice-backend-windows)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

Windows-specific provider exposing Winsock WSAPoll readiness, `EventWait`, `Reactor`, `Registered`, `Runtime`, `RuntimeHandle`, `SleepUntil`, `ThreadPool` and `ThreadPoolHandle`. Compiled only for Windows; IOCP is not implemented. Execution and shutdown are explicit.

## Installation

Version 0.3.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-backend-windows = "0.3.0"
```

## Documentation

- [API reference](https://docs.rs/async-lattice-backend-windows/0.3.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
