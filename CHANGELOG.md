# Changelog

All notable changes to this project are documented in this file. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Runtime

- Register a new native readiness waiter with one reactor lock and skip cleanup
  locking after readiness delivery. Preserve exclusive waiter ownership,
  cancellation and waker replacement without changing kernel interest semantics.

## [0.5.0] - 2026-12-18

### Runtime

- Restore a pending task and select the next ready entry under one queue
  lock. Keep polling and task destruction outside that lock, preserving
  the FIFO order and the poll budget.
- Replace the scheduler's private task slots with Materia Core's
  `GenerationalSlab` and `GenerationKey`. A stale ready entry or retained waker
  cannot reach a replacement task. Public spawning and cancellation
  contracts are unchanged.

### Dependencies

- Use Mem Materia 0.5.0 for canonical buffer types, scheduler storage and the
  optional aligned slab. Keep Cap Potentia 0.1.0; no Tokio or async-io dependency.

### Documentation and verification

- Update repository and crate installation instructions, quick starts and
  architecture references for 0.5.0.
- Exercise cancelled owned UDP reads and empty datagrams with a reusable
  Materia lease; the next read can reuse the same storage.

## [0.4.0] - 2026-12-17

### Breaking changes

- Re-export Materia buffer types under their canonical names only.
  The combined slab-admission error lives in the optional facade memory
  module, not in Async Core.

- Task sets retain concrete cancellation handles and schedule through `TaskSpawner`.
  Dynamic handles must be selected explicitly; no default boxed handle type.

- Return ordinary `Result<T, TimeoutError>` from timer races and poll or await
  `Sleep` as a standard future. Pass boxed timers to the same generic
  `timeout_with_future` or `timeout_with_deadline` used for concrete timers;
  the former boxed-only wrappers and duplicate result enum are removed.

- Use published Mem Materia 0.4.0 across the workspace, preserving canonical
  ownership and aligned slab leases. Async Platform uses published Cap Potentia
  0.1.0 for the shared provider trait and typed capability sets. Implementors
  now declare `type Set = Capability`. Initialized drivers report portable
  `IO_READINESS`; the former OS/CPU flags, provider wrapper and selector are
  removed. Discover CPU features directly through Materia.

### Runtime and memory

- Share the native driver loop between the bare reactor, runtime and workers.
  A root with an expired deadline is not polled; its timer registration is
  removed without touching other timers.
- Avoid redundant epoll updates when Linux socket interests do not change.
  Replacing a waker preserves delivery of the pending readiness signal.
- Avoid retaining a fallback spawner for a stopped thread pool. Use the same
  panic-isolated cancellation behavior when task admission is closed.
- The scheduler keeps its existing internal task-slot storage. No new
  generational pool or slab dependency is introduced in 0.4.0.

### Documentation and verification

- Updated both repository quick starts, all seven crate READMEs and the
  architecture guides for the 0.4 API and feature layout.
- Release preflight builds all seven archives and runs a separate consumer
  with both repository quick starts, examples from every applicable crate
  README, and a UDP receive into a reusable
  Materia buffer; the foundations resolve from published registry crates.
- Native Linux and Windows CI, package verification, Rust 1.100 and Miri
  passed on the runtime candidate. macOS was cross-checked for Apple Silicon;
  its native job was not run during release preparation because the runner
  was unavailable.

## [0.3.0] - 2026-12-17

- Migrate to the published Mem Materia 0.3.0 registry packages and their
  canonical typed error contracts. Remove the development Git exception and
  verify the locked registry checksums and package manifests.

- Isolate panicking readiness callbacks during failed native registration
  updates and cancellation; release both detached wakers independently
  during deregistration and guard redundant waker destruction.

- Preserve native worker panics and unexpected Windows event wait results as
  typed inner I/O errors. Shutdown joins all workers even if a panic payload
  has a panicking destructor; Windows event notification dispatch isolates
  panicking consumer wakers and uses shared panic-safe waker registration.

- Bump the workspace and its installation examples together, close the release
  notes, and tag only after the registry confirms every published crate.

## [0.2.0] - 2026-12-15

- Use published Mem Materia 0.2.0 from crates.io in the core and native
  backend, with locked checksums and no development Git or package patch.
- Retain the integrated generation-checked task slots, coalesced wake path,
  and bounded slab ownership tests; fix scheduler formatting for Rust 1.100.
- Update CI to validate the locked dependency graph and foundation archives
  against the registry, and allow repeatable scheduler baseline comparisons.
- Synchronize all seven workspace crates to 0.2.0 and document the Linux,
  macOS and Windows providers, registry installation and optional features.
- Compare ordered and interleaved waiter cancellation/refill workloads.
- Store the waiter bitmap summary and data in one reusable allocation, with
  an inline isolated-word path and direct cursor-word lookup.
- Measure first cancellation and reuse independently of queue construction;
  report allocation, reallocation and deallocation counts in paired runs.
- Use one canonical `v.X.Y.Z` GitHub release tag for the synchronized workspace.

- A panicking timer wake callback no longer interrupts dispatch of other
  due timers on the native reactor. A panicking socket readiness callback
  also no longer interrupts dispatch to other waiters. Native timer and
  socket cancellation and waker replacement no longer propagate panics
  from discarded wakers.

- Add an explicit native ThreadPool with independent workers, round-robin
  task submission and cancellation on shutdown.

- Added a typed monotonic `Clock` contract and strict `timeout_at` helper
  pairing clock and timer in one time domain. Expired operations do not
  register timers; concrete timer futures need no mandatory boxing.

- Added statically dispatched asynchronous stream I/O contracts and shared
  partial-write handling. Readers can append directly into caller-owned
  buffer storage; writers borrow the input and preserve its ownership.

- Added concrete timer-future composition and strict caller-clock deadlines.
  Existing boxed timer helpers delegate to the same implementation; concrete
  adapters can preserve virtual clocks without additional timer boxing.

- Added `TaskSpawner` for statically dispatched scheduling and guarded
  task ownership without mandatory future boxing or handle erasure. The
  existing dynamic `BackgroundExecutor` can use the same guarded API.

- Added generic `TaskGuard` ownership for cancellation on drop, accepting
  concrete task handles without allocation and boxed executor handles
  without cloning. Runtime-specific adapters remain responsible for actual
  scheduling and cancellation.

- Added two-future `join!` and fail-fast `try_join!` macros and their
  underlying generic functions. Results are moved from stack-local slots;
  completed futures are never polled again. No scheduler, heap allocation,
  or payload cloning is introduced by the combinators.

- Re-exported Rust's original `pin!` and `ready!` macros at the crate root
  and added a macro prelude with `select!`. Standard macro semantics remain
  unchanged; the runtime also uses the shared pinning export internally.

- Added `select!` as a two-branch biased race macro. Expressions are
  evaluated once; the losing future is dropped before the selected handler.
  The macro reuses the race primitive and requires no procedural macro crate.

- FIFO supports cancellation-safe asynchronous receive and nonblocking
  batch draining through `recv` and `try_recv`. Shared borrowed producers
  move items into the existing bounded queue without endpoint clones.

- Added a move-only oneshot channel for request/response delivery and an
  allocation-free biased race for competing futures. Neither requires a
  runtime, clones payloads, or waits on a blocking worker.

- ChangeSignal shares one generation counter and recycling waiter registry
  across notifications, preserving owned listeners without allocating
  another completion per change. Overlapping drains can wake later
  listeners spuriously; their generation check preserves readiness.
- FIFO stores consumer registration in the queue mutex, avoids condition
  variable notifications when no producer is blocked, and releases queue
  storage after terminal drain. Waker callbacks remain outside the lock.

- Event channels now keep queue, terminal error and wake registration under
  one shared owner and mutex. Closing releases drained queue storage; resync
  completion racing receiver shutdown discards its marker outside the lock.
- Added cold construction and complete event-channel lifecycle benchmarks.

- Unchanged waker registration and completion repolls borrow the existing
  registration rather than cloning it. Owned wakers may be transferred into
  `WakerSlot`, and obsolete registrations can be cleared explicitly.
- Added clone-callback and retained-owner lifecycle tests and a reproducible
  timing/allocation benchmark example, with ownership rules in the README.

- `Completion` now uses the shared `WaiterRegistry` and releases its detached
  registration storage on publication; its public API is unchanged.
- Added concurrent completion publication, fair semaphore capacity and FIFO
  backpressure stress tests, plus bounded test-driver waits and CI job timeouts.

- Event-channel receiver shutdown promptly releases buffered events, resync
  markers and terminal errors outside both locks, even with a live sender.
  A resync failure racing with shutdown no longer retains an orphaned error.
- Dense waiter registration advances a vacancy cursor instead of repeatedly
  scanning the occupied prefix; cancelled slots and drain buffers remain reusable.
- FIFO and event receivers clear obsolete wake registrations on ready polls.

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

[0.5.0]: https://github.com/F000NKKK/async-lattice/releases/tag/v.0.5.0
[0.4.0]: https://github.com/F000NKKK/async-lattice/releases/tag/v.0.4.0
[0.3.0]: https://github.com/F000NKKK/async-lattice/releases/tag/v.0.3.0
[0.2.0]: https://github.com/F000NKKK/async-lattice/releases/tag/v.0.2.0
[0.1.0]: https://github.com/F000NKKK/async-lattice/releases/tag/v.0.1.0
