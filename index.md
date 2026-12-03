# async-lattice project index

Runtime-agnostic async primitives for the Lattice networking stack: the
application-owned `BackgroundExecutor` contract, deadline helpers, and a
bounded, fair semaphore. Zero dependencies, a feature-free public API and a
single empty test-only `test-support` feature that gates all test code, edition
2024, MSRV 1.100.

Development version `0.1.0` (unreleased). See `CHANGELOG.md` for history.

## Repository map

```text
async-lattice/
├── crates/
│   └── async-lattice/          The single published crate
│       ├── src/
│       │   ├── lib.rs          Crate root and module map
│       │   ├── executor.rs     BackgroundExecutor / BackgroundTask / BoxTask
│       │   ├── testsupport.rs  Test driver/support helpers (test-support)
│       │   ├── testsupport/
│       │   │   └── tests.rs    Tests for the block_on driver (test-support)
│       │   └── runtime/
│       │       ├── mod.rs      runtime module map
│       │       ├── timer.rs    Sleep / timeout / TimeoutResult / TimeoutError
│       │       ├── timer/tests.rs          Timer test suite (test-support)
│       │       ├── semaphore.rs            Bounded FIFO semaphore
│       │       └── semaphore/tests.rs      Semaphore test suite (test-support)
│       └── Cargo.toml
├── .github/workflows/ci.yml    fmt / clippy / test / rustdoc / package / zero-dep
├── AGENTS.md                   Agent entry point
├── CHANGELOG.md                Release history
├── LICENSE                     MPL-2.0
├── README.md                   Crate description (crates.io body)
└── index.md                    This project map
```

## Lattice ecosystem

```text
async-lattice    Runtime-agnostic async primitives (this crate)
net-lattice      OS networking configuration
tunnel-lattice   TUN/TAP tunnel interfaces
dns-lattice      Programmable DNS control plane
flow-lattice     Policy compiler
sdk-lattice      Application-facing SDK
```

`async-lattice` owns no runtime and no I/O. Downstream crates provide a
`BackgroundExecutor` adapter and consume the semaphore/timer primitives.

Task tracking: YouTrack project `DL` (task `DL-202` created this repository;
decision record `DL-A-36` / ADR-0034).

Test code (the `testsupport` module and all unit tests) compiles only under
the empty, test-only `test-support` feature, so a default `cargo test` runs no
tests and the normal dependency graph never contains test code.

## Useful commands

```text
cargo fmt --all -- --check
cargo test --workspace                                  # 0 tests by design
cargo test --workspace --features test-support          # the real suite
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features test-support -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo package --list -p async-lattice --allow-dirty
cargo tree -e normal --workspace                        # feature on and off
```
