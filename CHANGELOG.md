# Changelog

All notable changes to this project are documented in this file. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Initial `async-lattice` 0.1.0 development line: runtime-agnostic async
  primitives shared by the Lattice crates, with zero dependencies and edition
  2024 / MSRV 1.100. The public API is feature-free.
- `executor` module: `BackgroundExecutor`, `BackgroundTask`, and `BoxTask`
  contracts for application-owned scheduling and timers.
- `runtime::timer` module: `Sleep`, `timeout`, `TimeoutResult`, and
  `TimeoutError` for racing a future against an executor-backed deadline.
- `runtime::semaphore` module: bounded, FIFO-fair `Semaphore` with `Permit`,
  `OwnedPermit`, `Acquire`, `AcquireOwned`, `TryAcquireError`, and
  `AcquireError`.
- Deterministic, Tokio-free unit tests driven by a self-contained `block_on`
  driver and a controllable fake timer executor.
- Empty, test-only `test-support` Cargo feature that gates all test code (the
  `testsupport` driver and every unit-test module), so the default build and
  normal dependency graph contain no test code. It adds no dependency.
- Family-style English and Russian READMEs.

[Unreleased]: https://github.com/F000NKKK/async-lattice/commits/main
