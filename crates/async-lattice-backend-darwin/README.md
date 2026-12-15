# async-lattice-backend-darwin

**Native macOS kqueue/EVFILT_USER backend**

[![crates.io](https://img.shields.io/crates/v/async-lattice-backend-darwin.svg)](https://crates.io/crates/async-lattice-backend-darwin)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-backend-darwin)](https://docs.rs/async-lattice-backend-darwin)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

macOS-specific provider exposing `Reactor`, `Registered`, `Runtime`, `RuntimeHandle`, `SleepUntil`, `ThreadPool` and `ThreadPoolHandle` from the shared native backend. Uses kqueue/EVFILT_USER; compiled only for macOS. Execution and shutdown are explicit.

## Installation

Version 0.2.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-backend-darwin = "0.2.0"
```

## Documentation

- [API reference](https://docs.rs/async-lattice-backend-darwin/0.2.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
