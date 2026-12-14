# Async Lattice architecture

Modelled on Net Lattice:

- async-lattice-core: dependency-free portable primitives, I/O and executor contracts.
- async-lattice-platform: readiness provider traits.
- async-lattice-backend-linux: native epoll/eventfd driver.
- async-lattice: facade composing the core, platform and optional native backend.

Linux, macOS and Windows share the cooperative task scheduler in
async-lattice-core. The native Runtime owns the scheduler and reactor, while
RuntimeHandle implements Clock, TaskSpawner and BackgroundExecutor. Task
admission and wakes are thread-safe; each scheduler has exactly one driver.

The native ThreadPool starts a fixed number of drivers explicitly. Every
worker has its own Runtime and native I/O registrations. A shared, non-owning
handle selects a worker round-robin; a task stays on that worker. This retains
the existing one-poller rule, avoids shared readiness ownership, and gives
actual parallel polls. It does not provide work stealing or blocking jobs.
Startup rolls back partial workers on failure, and shutdown signals all
workers before joining any of them. The caller-driven Runtime and the
dependency-free core do not start a worker implicitly.

## First release platform gate

The first published native Async and Transport packages require Linux,
Windows and macOS support with the same public provider contracts.
A platform selector alone is not evidence of support. Each platform
must run real loopback TCP and UDP, readiness cancellation, independent
read/write waiters, monotonic deadlines, scheduler wakeups, and teardown
tests on that operating system. No implicit executor or blocking socket
fallback is accepted.

Linux uses epoll/eventfd. macOS uses kqueue/EVFILT_USER. Both share the
Unix readiness bookkeeping, waiter lifecycle, timer queue and runtime.
Windows uses native Winsock WSAPoll for initial readiness, with a private
nonblocking wake socket and owned socket snapshots. The common backend
shares waiters, timers and the scheduler, not platform syscall bindings.
WSAPoll scans active sockets; a completion-based IOCP backend is a future
performance extension. Windows and macOS Transport remain release gates.
