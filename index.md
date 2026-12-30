# Async Lattice project index

Portable async primitives and explicitly driven native readiness for Lattice.
Core depends only on Materia Core 0.5.0; Platform uses portable Cap Potentia 0.1.0. Native backends are opt-in
at the facade; no runtime is started implicitly. Edition 2024, MSRV 1.100.
See [CHANGELOG.md](CHANGELOG.md) for the current release and its verification notes.

## Workspace map

| Crate | Responsibility | Normal dependencies |
| --- | --- | --- |
| async-lattice-core | Executor, scheduler, I/O, timers, queues and synchronization primitives | mem-materia-core |
| async-lattice-platform | Readiness and domain capability provider contracts | cap-potentia |
| async-lattice-backend-native | Shared native reactor, runtime, waiter and timer machinery | core, platform, target-specific libc |
| async-lattice-backend-linux | epoll/eventfd provider | backend-native (Linux) |
| async-lattice-backend-darwin | kqueue/EVFILT_USER provider | backend-native (macOS) |
| async-lattice-backend-windows | Winsock WSAPoll provider | backend-native (Windows) |
| async-lattice | Public facade and feature selection | core, platform, optional target backend and Materia slab |

The native implementation may depend on target-specific system bindings.
Portable core/platform must not depend on providers, the facade or protocols.
The facade's default feature set is empty; `native` enables the platform
selectors, `materia-pool` enables shared async slab admission, and
`test-support` forwards to the core test helpers.

## Repository documents

- [RULES.md](RULES.md) — shared architecture, ownership and performance rules.
- [AGENTS.md](AGENTS.md) — repository workflow and specific constraints.
- [ARCHITECTURE.md](ARCHITECTURE.md) / [русская версия](ARCHITECTURE.ru.md) — runtime, readiness and ownership design.
- [README.md](README.md) / [README.ru.md](README.ru.md) — user documentation.
- [CHANGELOG.md](CHANGELOG.md) — release history and API migration.
- [CONTRIBUTING.md](CONTRIBUTING.md) — checks and release workflow.
- [Cargo.toml](Cargo.toml) — workspace dependencies and metadata.
- [.github/workflows/ci.yml](.github/workflows/ci.yml) — verification matrix.

## Ecosystem boundaries

Async owns scheduling, readiness, cancellation and I/O contracts. Materia
owns generic memory ownership and allocation primitives; Async buffer names
are direct re-exports of Materia types. The scheduler uses Materia Core’s
`GenerationalSlab` and `GenerationKey` internally, not the native atomic pool.
Protocol codecs, OS network configuration and SDK composition live in their
respective Lattice repositories. They may consume Async; Async must not
depend on them.

Task tracking: YouTrack project `DL` (task `DL-202` created this repository;
decision record `DL-A-36` / ADR-0034).

## Useful commands

```sh
python3 scripts/check_architecture.py --self-test
python3 scripts/check_architecture.py
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace --all-features
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo package --list --workspace --allow-dirty
cargo tree -e normal -p async-lattice-core
cargo tree -e normal -p async-lattice-core --features test-support
```

See the CI workflow for packaging and per-platform verification. The
core dependency assertion permits only the canonical Materia Core dependency.
The package check verifies published dependencies without a local registry patch.
See [CONTRIBUTING.md](CONTRIBUTING.md) for the separate archive-consumer check.

## Linux readiness research

Run `python3 scripts/probe_persistent_epoll.py` on Linux to compare the
registration lifecycles in a single-threaded loopback experiment. It checks
readiness before waiter registration, direct repeated readability via a
level probe, half-close/EOF and idle writable notifications. Counts exclude
reactor setup/wake descriptors and are successful epoll API calls, not
whole-process syscall traces or a runtime performance result. This script
is isolated from the Rust backend and publication graph.
