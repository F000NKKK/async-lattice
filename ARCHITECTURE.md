# Async Lattice architecture

Modelled on Net Lattice:

- async-lattice-core: dependency-free portable primitives, I/O and executor contracts.
- async-lattice-platform: readiness provider traits.
- async-lattice-backend-linux: native epoll/eventfd driver.
- async-lattice: facade composing the core, platform and optional native backend.

Windows and Darwin will be separate native backends. The initial Linux driver
supports a single explicitly polled root future and a shared monotonic timer
queue, not background tasks. No implicit thread, scheduler or async-io dependency is permitted.

The portable scheduler lives in `async-lattice-core`. The Linux `Runtime`
owns the scheduler and reactor, while `RuntimeHandle` implements `Clock`,
`TaskSpawner` and `BackgroundExecutor`. Task admission and wakes are
thread-safe, polling remains single-threaded, and shutdown drops pending
futures. A bounded FIFO polling budget interleaves tasks with native I/O.
