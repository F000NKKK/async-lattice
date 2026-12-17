# async-lattice-platform

**Portable readiness contracts**

[![crates.io](https://img.shields.io/crates/v/async-lattice-platform.svg)](https://crates.io/crates/async-lattice-platform)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-platform)](https://docs.rs/async-lattice-platform)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

Readiness provider contracts, retry helpers and domain-local capability reporting built on portable Cap Potentia. An initialized driver reports `Capability::IO_READINESS`. Contains no OS-specific reactor implementation, executor or hardware detection.

## Installation

Version 0.3.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-platform = "0.3.0"
```

## Capability contract

`IO_READINESS` describes an initialized provider's ability to register I/O
sources and wake waiters on observed readiness. It does not identify an OS
API or guarantee readiness for every possible source.

```rust
use async_lattice_platform::{Capability, CapabilityProvider};

fn supports_readiness(provider: &impl CapabilityProvider<Set = Capability>) -> bool {
    provider.supports(Capability::IO_READINESS)
}
```

Use `require` for typed missing-capability diagnostics. CPU capabilities
belong to Mem Materia, not the Async readiness domain.

## Documentation

- [API reference](https://docs.rs/async-lattice-platform/0.3.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
