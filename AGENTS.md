# AGENTS.md

## Shared engineering standard

Read [RULES.md](RULES.md) before any change. It defines the common Lattice / Materia architecture, borrowing-first ownership, zero-copy memory paths, performance evidence, and documentation conventions. Retain the repository-specific workflow and resolve conflicts explicitly. The standard does not authorize an API break or a release.

Entry point for coding agents working in the `async-lattice` repository.

## What this repository is

`async-lattice` is the shared runtime-agnostic async primitives crate for the
Lattice networking ecosystem. Version 0.1.0 ships:

- `executor`: the `BackgroundExecutor`, `BackgroundTask`, and `BoxTask`
  contracts (`src/executor.rs`).
- `runtime::timer`: `Sleep`, `timeout`, `TimeoutResult`, `TimeoutError`
  (`src/runtime/timer.rs`).
- `runtime::semaphore`: `Semaphore` and its permit/acquire/error types
  (`src/runtime/semaphore.rs`).

Workspace layout: `crates/async-lattice` is the only member. Sources live in
`crates/async-lattice/src`; unit tests are sibling modules
(`runtime/*/tests.rs`) and the test driver/support helpers live in
`src/testsupport.rs` with its own driver tests in `src/testsupport/tests.rs`.
All of that test code is gated by the `test-support` feature
(`src/testsupport.rs` by `cfg(feature = "test-support")`, the test modules by
`cfg(all(test, feature = "test-support"))`), so the crate itself has no
dependencies and a normal build never contains test code.

## Hard constraints (0.1.0)

- **Zero dependencies.** No `[dependencies]`, no `[dev-dependencies]`; tests
  use only `std` (the `src/testsupport.rs` `block_on` driver and a fake timer
  executor). Do not add crates; this repo exists because upstream crates
  must not pull runtime or utility crates in transitively.
- **Public API is feature-free.** Every public item is available
  unconditionally; do not hide API behind a feature or `cfg(feature = ...)`.
- **One test-only feature, `test-support`.** It is empty (adds no
  dependencies) and gates all test code: the `testsupport` module stays under
  `#[cfg(feature = "test-support")]` and every unit-test module under
  `#[cfg(all(test, feature = "test-support"))]`. Nothing from a test file may
  reach the normal runtime or the default dependency graph. Do not add other
  features.
- **Runtime neutrality.** No public item may name a scheduler crate (Tokio,
  `async-io`, `futures`, etc.). The only source of time is
  `BackgroundExecutor::sleep`.
- **`#![warn(missing_docs)]`.** Every public item, field, and trait method
  needs rustdoc. Doctests are run and must pass.
- **Rust files ≤ 800 lines.**
- **No behavior redesigns** without an accepted ADR in YouTrack.

## Workflow

- Task tracking is the YouTrack project `DL` (project key `DL`). Read the
  active task and its linked ADR before changing code.
- Keep the shared checkout clean; stage/commit/push only on explicit request.
- Before reporting completion run: `cargo fmt --all -- --check`,
  `cargo test --workspace` (must run 0 tests),
  `cargo test --workspace --features test-support`,
  `cargo clippy --workspace --all-targets -- -D warnings` (default and with
  `--features test-support`),
  `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`,
  `cargo package --list -p async-lattice --allow-dirty`, and
  `cargo tree -e normal --workspace` (default and with
  `--features test-support`; must list only `async-lattice`).
- Tests must be deterministic: no real sleeps, no network, no wall-clock
  timing. Use the fake timer executor and `block_on` driver in
  `src/testsupport.rs`, and run the suite with `--features test-support`.

## Files

- `README.md` — the crate's public description (also the crates.io body);
  it must stand alone and use no relative links outside the crate.
- `CHANGELOG.md` — release history (Keep a Changelog format).
- `LICENSE` — MPL-2.0.
- `.github/workflows/ci.yml` — fmt/clippy/test/doc/package gates plus the
  hard zero-dependency check.
- `index.md` — repository map.

Do not reference YouTrack IDs in README, CHANGELOG, or rustdoc; restate facts
inline. This file and `index.md` may reference `DL-*` IDs.
