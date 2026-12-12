# Changelog

All notable changes to this project are documented in this file. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

- Isolate foreign waker panics across semaphores, FIFO/event channels,
  completion, waker slots and waiter drains. The fair semaphore now clones
  and destroys application wakers outside its state lock, preserving FIFO
  admission and cancellation even when callbacks re-enter the semaphore.

- Shared `WaiterRegistry` for allocation-recycling waiter registration,
  cancellation and overlapping wake passes under a caller-owned lock.

- `ChangeSignal` shares repeatable predicate-change notifications, with
  independent cancellation and no allocation when notifying an empty generation.

### Added

- Bounded FIFO for blocking producers and asynchronous consumers, with
  explicit receiver close, backpressure and ownership-preserving send errors.

- One-shot broadcast `Completion<T>` and strict absolute deadline helper
  `timeout_at_with_timer` for shared completion and timeout handling.

- `TaskSet` and `timeout_with_timer` for shared cancellation and deadlines.
- `runtime::channel` bounded resync channels and `runtime::waker::WakerSlot`
  for executor-neutral event and packet bridges.

## [0.1.0] - 2026-12-03

### Added

- Initial release: runtime-agnostic async primitives shared by the Lattice
  crates, with zero dependencies, no Cargo features on the public API, and
  edition 2024 / MSRV 1.100.
- `executor` module: `BackgroundExecutor`, `BackgroundTask`, and `BoxTask`
  contracts for application-owned scheduling and timers.
- `runtime::timer` module: `Sleep`, `timeout`, `TimeoutResult`, and
  `TimeoutError` for racing a future against an executor-backed deadline.
- `runtime::semaphore` module: bounded, FIFO-fair `Semaphore` with `Permit`,
  `OwnedPermit`, `Acquire`, `AcquireOwned`, `TryAcquireError`, and
  `AcquireError`.
- The `test-support` feature: unit tests and the test driver compile only
  under it; the default build contains no test code.
- Deterministic, Tokio-free unit tests driven by a self-contained `block_on`
  driver and a controllable fake timer executor.

[Unreleased]: https://github.com/F000NKKK/async-lattice/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/F000NKKK/async-lattice/commits/v0.1.0
