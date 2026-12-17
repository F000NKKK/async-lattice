# async-lattice-platform

**Portable readiness contracts**

[![crates.io](https://img.shields.io/crates/v/async-lattice-platform.svg)](https://crates.io/crates/async-lattice-platform)
[![docs.rs](https://img.shields.io/docsrs/async-lattice-platform)](https://docs.rs/async-lattice-platform)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/async-lattice/blob/main/Cargo.toml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE)

## Overview

Readiness provider contracts, retry helpers and domain-local capability reporting built on portable Cap Potentia. An initialized driver reports `Capability::IO_READINESS`. Contains no OS-specific reactor implementation, executor or hardware detection.

## Installation

Version 0.5.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
async-lattice-platform = "0.5.0"
```

## Quick start

`IO_READINESS` describes an initialized provider's ability to register I/O
sources and wake waiters on observed readiness. It does not identify an OS
API or guarantee readiness for every possible source.

```rust
use async_lattice_platform::{Capability, CapabilityProvider};

struct ProviderSnapshot(Capability);

impl CapabilityProvider for ProviderSnapshot {
    type Set = Capability;

    fn capabilities(&self) -> Self::Set {
        self.0
    }
}

fn main() {
    // A snapshot demonstrates the contract without starting a native backend.
    let unavailable = ProviderSnapshot(Capability::empty());
    let ready = ProviderSnapshot(Capability::IO_READINESS);
    assert!(!unavailable.supports(Capability::IO_READINESS));
    assert!(ready.require(Capability::IO_READINESS).is_ok());
}
```

Use `require` for typed missing-capability diagnostics. CPU capabilities
belong to Mem Materia, not the Async readiness domain.

## Documentation

- [API reference](https://docs.rs/async-lattice-platform/0.5.0)
- [Workspace overview](https://github.com/F000NKKK/async-lattice)
- [Architecture](https://github.com/F000NKKK/async-lattice/blob/main/ARCHITECTURE.md)
- [Changelog](https://github.com/F000NKKK/async-lattice/blob/main/CHANGELOG.md)

Licensed under [MPL-2.0](https://github.com/F000NKKK/async-lattice/blob/main/LICENSE).
