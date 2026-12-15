# Async Lattice architecture

[Русский](ARCHITECTURE.ru.md) · [Overview](README.md) · [Shared rules](RULES.md)

## Crate boundaries

Modelled on Net Lattice, with core and platform as independent foundations:

- async-lattice-core: dependency-free portable primitives, I/O and executor contracts.
- async-lattice-platform: dependency-free readiness provider traits.
- async-lattice-backend-native: shared runtime/reactor implementation over core and platform.
- async-lattice-backend-linux, -darwin, -windows: OS-specific entry points into the native backend.
- async-lattice: facade composing the core, platform and optional target backend.

Core and platform never depend on the facade or native adapters. No empty model
crate is required: the portable async abstractions already have clear owners.
Backend splits reflect actual provider and dependency boundaries, not one crate
per primitive.

Generic memory ownership belongs to Mem Materia; scheduling, readiness and
I/O contracts belong to Async Lattice. The existing owned-buffer adapter
described below remains a compatibility contract until migration is designed
and verified. Do not introduce parallel generic memory primitives.

Inspection of task, queue and buffer state borrows the owner wherever the
invariants permit. Consuming traversal is reserved for actual task/lease
transfer or reclamation. Preserve cancellation and exactly-once release.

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

## Executable dependency boundaries

The independent architecture CI job runs [scripts/check_architecture.py](scripts/check_architecture.py)
with the workspace MSRV. It checks Cargo metadata without resolving external
dependencies: the seven workspace members, required normal and test-only
edges, absence of build dependencies, internal package identity, target-specific
backend and libc declarations, empty default features, and exact native and
test-support forwarding. Core and platform remain dependency-free, including
test dependencies. The existing resolved core-tree checks remain in CI.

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
- `async_lattice::io::OwnedBuffer<B>` is the initial dependency-free
  move-only range adapter. It accepts existing owners and narrows a view
  without copying. It is not a new allocator or a mandatory refcount.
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

## Proposed canonical memory migration — not yet adopted

Materia owns generic byte storage and range algorithms. The intended mapping
is a direct re-export, not a second wrapper implementation:

| Existing Async name | Materia Core name |
| --- | --- |
| OwnedBuffer | Buffer |
| SharedBuffer | SharedBuffer |
| BufferSegment | Segment |
| SegmentedBuffer | BufferChain |
| BufferCursor | Cursor |
| BufferRangeError | RangeError |

Before adoption, verify Materia's compatibility tests, including exact chunk
counts, zero-length operations and owner recovery; compile actual downstream
uses and evaluate changed type identity, auto traits, opaque iterator traits,
Debug and Display text. Error messages and internal layout are not identical.
Review any compatibility impact rather than silently relabeling it.

The current Async core zero-dependency contract and package CI gate remain
in force. The proposed exception is one canonical dependency on
mem-materia-core, with no scheduler or platform dependency. An accepted
architecture decision, verified package availability/publication order,
updated declaration and resolved graph checks, and coordinated dependency
revisions are required before changing the core manifest or re-exporting
these types. Test the complete native feature matrix and downstream packages.
Do not publish or remove existing implementations as part of this proposal.

### Disposable migration compilation probe

The separate [Materia migration workflow](.github/workflows/materia-probe.yml)
checks out a fixed Materia revision and runs
`scripts/probe_materia_migration.py` against a temporary copy of Async.
It replaces the six memory definitions with direct re-exports, adds a path
dependency only in the temporary manifest, retains all existing I/O tests
(except six assertions/locals tied to the old private descriptor layout),
and adds a type-identity and Send/Sync probe. It runs workspace check and
all-feature tests on Linux at Rust 1.100, then Materia core tests. The
production checkout is checked for modifications. No production dependency,
lockfile, feature contract or release gate changes. This is not a registry
packaging or downstream compatibility test; macOS/Windows and coordinated
publication are still separate gates.
