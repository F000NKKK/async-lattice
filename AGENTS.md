# AGENTS.md

## Shared engineering standard

Read [RULES.md](RULES.md) before any change. It defines the common Lattice / Materia architecture, borrowing-first ownership, zero-copy memory paths, performance evidence, and documentation conventions. Retain the repository-specific workflow and resolve conflicts explicitly. The standard does not authorize an API break or a release.

Entry point for coding agents working in the `async-lattice` repository.

## Workspace roles and dependency direction

Read [ARCHITECTURE.md](ARCHITECTURE.md) and [index.md](index.md).
The workspace follows the Net Lattice pattern without an artificial model crate.

- `async-lattice-core`: portable executor, I/O, synchronization and scheduler
  primitives; canonical Materia memory dependency only, no native provider or implicit runtime.
- `async-lattice-platform`: readiness provider ports and domain capability declarations on portable Cap Potentia.
- `async-lattice-backend-native`: shared native runtime/reactor machinery;
  depends on core and platform; target-specific syscall dependencies stay here.
- `async-lattice-backend-linux`, `-darwin`, `-windows`: target-specific
  provider entry points over the shared native backend.
- `async-lattice`: public facade, no default native backend; re-exports
  core/platform and selects native providers using explicit Cargo features.

Core and platform are siblings. Neither may depend on the facade or backends.
No networking protocol belongs here. Generic memory ownership belongs to
Materia; Async re-exports its memory types rather than defining duplicates.

## Hard constraints

- **Core dependency boundary.** Only canonical `mem-materia-core` is allowed
  as a normal core dependency. Platform may only depend on portable Cap Potentia; core has no
  dev/build dependencies and `test-support` introduces no dependencies.
- **Portable API.** Core public production items remain feature-independent;
  test helpers use `test-support`. Native capabilities are opt-in through the
  facade's `native`, `linux`, `windows`, and `macos` features.
- **Runtime neutrality.** Portable contracts never name a third-party
  scheduler. Runtime and ThreadPool execution are explicit; no hidden worker.
- **Ownership.** Prefer borrowed iteration over task/queue/buffer inspection.
  Consume only for actual transfer, draining or release; do not clone leases
  to avoid consumption. Preserve ordering, cancellation and exactly-once
  resource reclamation.
- **Rustdoc and structure.** Public items need rustdoc; Rust files ≤ 800 lines.
  A split module lives entirely in its directory: put its entry point in
  `name/lib.rs` and declare it with `#[path = "name/lib.rs"]`. Do not keep
  `name.rs` beside `name/`, or use `mod.rs`. Flat modules may use `name.rs`.
- **No behavior redesigns** without an accepted ADR in YouTrack.

## Workflow

- Task tracking is the YouTrack project `DL`. Read the active task and its
  linked ADR before changing code.
- Keep the shared checkout clean; stage/commit/push only when authorized.
- For a crate split, record the independent reuse or isolation rationale,
  actual dependency graph, feature/MSRV implications and public type ownership.
  For new traversal APIs, record receiver and Item ownership, invariants,
  materialization and release behavior. Review these against RULES.md.
- Run the applicable CI matrix: fmt, workspace check, default/all-features
  clippy, all-features tests, rustdoc with warnings denied, package checks,
  and core dependency-tree checks with and without test-support. See
  `.github/workflows/ci.yml` for the exact commands.
- Portable tests must be deterministic and use injected time/test drivers
  rather than real sleeps or networking. Native readiness and loopback tests
  run separately on the actual operating systems; passing one is not evidence
  for the other two. Record unrun checks and do not claim a release gate passed.

## Files

- `README.md` — the crate's public description (also the crates.io body);
  workspace overview; each published crate's own README must stand alone.
- `CHANGELOG.md` — release history (Keep a Changelog format).
- `LICENSE` — MPL-2.0.
- `.github/workflows/ci.yml` — fmt/clippy/test/doc/package gates plus the
  canonical core dependency check.
- `index.md` — repository map.

Do not reference YouTrack IDs in README, CHANGELOG, or rustdoc; restate facts
inline. This file and `index.md` may reference `DL-*` IDs.
