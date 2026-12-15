# Async Lattice architecture

[Русский](ARCHITECTURE.ru.md) · [Overview](README.md) · [Shared rules](RULES.md)

## Crate boundaries

Modelled on Net Lattice, with core and platform as independent foundations:

- async-lattice-core: portable primitives, I/O and executor contracts; depends only on Materia Core.
- async-lattice-platform: dependency-free readiness provider traits.
- async-lattice-backend-native: shared runtime/reactor implementation over core and platform.
- async-lattice-backend-linux, -darwin, -windows: OS-specific entry points into the native backend.
- async-lattice: facade composing the core, platform and optional target backend.

Core and platform never depend on the facade or native adapters. No empty model
crate is required: the portable async abstractions already have clear owners.
Backend splits reflect actual provider and dependency boundaries, not one crate
per primitive.

Generic memory ownership belongs to Mem Materia; scheduling, readiness and
I/O contracts belong to Async Lattice. The I/O module directly re-exports Materia memory types under existing Async
names. Do not introduce parallel generic memory primitives.

Inspection of task, queue and buffer state borrows the owner wherever the
invariants permit. Consuming traversal is reserved for actual task/lease
transfer or reclamation. Preserve cancellation and exactly-once release.

Linux, macOS and Windows share the cooperative task scheduler in
async-lattice-core. The native Runtime owns the scheduler and reactor, while
RuntimeHandle implements Clock, TaskSpawner and BackgroundExecutor. Task
admission and wakes are thread-safe; each scheduler has exactly one driver.
The scheduler isolates unwinding from each task's destructor outside its
queue lock. Cancellation, rejected admission and shutdown still release
other tasks even when one destructor panics.

The native ThreadPool starts a fixed number of drivers explicitly. Every
worker has its own Runtime and native I/O registrations. A shared, non-owning
handle selects a worker round-robin; a task stays on that worker. This retains
the existing one-poller rule, avoids shared readiness ownership, and gives
actual parallel polls. It does not provide work stealing or blocking jobs.
Startup rolls back partial workers on failure, and shutdown signals all
workers before joining any of them. The caller-driven Runtime and the
portable core do not start a worker implicitly.

## Executable dependency boundaries

The independent architecture CI job runs [scripts/check_architecture.py](scripts/check_architecture.py)
with the workspace MSRV. It checks Cargo metadata without resolving external
dependencies: the seven workspace members, required normal and test-only
edges, absence of build dependencies, internal package identity, target-specific
backend and libc declarations, empty default features, and exact native and
test-support forwarding. Core has exactly one normal dependency, Materia Core; Platform has none.
Neither has dev/build dependencies. Resolved core-tree checks remain in CI.

Run locally with Python 3 and Cargo:

```sh
python3 scripts/check_architecture.py --self-test
python3 scripts/check_architecture.py
```

This policy guards declarations, not the full transitive dependency graph,
thread lifecycle, cancellation, or memory safety. New dependencies, members
and feature contracts require architecture review; native behavior still
requires platform tests.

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

## Cross-layer buffer ownership

Lattice targets end-to-end ownership transfer of byte storage across native
I/O, Ethernet/VLAN, IP, TCP/UDP, QUIC, TLS, HTTP and DNS. A protocol layer
must not materialize an owned copy merely to pass unchanged bytes onward.
This is a user-space architectural target, not a claim that every OS or
cryptographic implementation already provides zero-copy I/O.

- Storage owners (vectors, slab leases, or native receive allocations)
  move across asynchronous boundaries. Ownership retains the underlying
  storage until the last consumer or outstanding I/O has finished.
- `async_lattice::io::OwnedBuffer<B>` is a re-export of Materia's
  move-only range adapter. It accepts existing owners and narrows a view
  without copying. It is not a new allocator or a mandatory refcount.
- `Registered::read_owned` moves an initialized storage owner into a native
  receive operation. It returns the original owner narrowed to the received
  prefix, plus adapter metadata. Cancellation and errors drop the owner and
  release the underlying lease. Async does not choose or allocate a pool.
- Pure wire codecs continue accepting borrowed slices. They do not need
  to depend on a particular pool, executor or storage owner.
- Socket providers must evolve toward bounded receive destinations and
  explicit ownership return on completion, error and cancellation.
  Transmit paths should support borrowed or owned segments and native
  scatter/gather where available, without flattening unchanged payloads.
- TCP is a stream: one receive buffer may contain multiple messages and
  one message may span multiple buffers. The eventual ownership contract
  must support segmented messages and shared immutable leases when
  necessary, while keeping the exclusive single-owner fast path.
- TLS and QUIC transform bytes. Prefer in-place authenticated encryption
  and decryption when the selected provider permits it; otherwise use
  bounded reusable destination storage. HPACK, compression, reassembly
  and kernel/user-space transfer may require separate storage or copies.
  These boundaries must be explicit, not disguised as zero-copy.
- Limits and backpressure follow storage ownership, including cancellation
  and partial I/O. No borrowed view may outlive its allocation.

A full nonempty `SegmentedBuffer::split_to` transfers the existing descriptor
queue and original storage owners rather than rebuilding the queue. A zero
request leaves the source unchanged. Borrowed `chunks` retains its exact
remaining segment count without materializing payload bytes.

Migration is incremental: unify revision pins across dependent repositories,
then introduce owned-buffer I/O and pooled receive paths, integrate stream
and packet codecs, and migrate HTTP/DNS/QUIC message ownership. Keep existing
APIs as compatibility adapters until the new path is verified. Measure
allocation counts, copied bytes, throughput and latency; pointer-identity
and lease-release tests guard the unchanged-byte handoff.

## Canonical memory types

Async Core uses the pinned `mem-materia-core` dependency with defaults disabled.
The six former Async definitions are removed; existing I/O names are direct
re-exports, not wrappers. Core has no executor dependency. Platform remains
independent. Verify the ordinary CI matrix and package availability before
publishing; dependent repositories must coordinate Git revisions. The changed
canonical type identity and error/Debug representations require downstream
verification.

## Domain-local capability providers

Async Platform defines only runtime and bitmap-kernel capabilities. The
native adapter inherits BMI1, BMI2 and POPCNT by named mapping from the
cached Materia provider; it does not probe CPU instructions independently.
A successfully constructed Reactor reports its actual epoll, kqueue or
WSAPoll backend. RuntimeHandle delegates to its reactor. No AVX, crypto
or unrelated memory flags are imported. These flags describe available
capabilities, not a claim that every optimized kernel is implemented.
Core retains only its canonical Materia Core edge; Platform has no
external dependencies. Only the native backend adds the pinned Materia
native provider with runtime-dispatch enabled. Both Materia crates use
the identical revision. SDK is the sole composition root for all domains.
