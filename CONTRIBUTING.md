# Contributing to async-lattice

Read [AGENTS.md](AGENTS.md), [RULES.md](RULES.md) and
[ARCHITECTURE.md](ARCHITECTURE.md) before proposing a change.

## Development

Use Rust 1.100.0 or newer (edition 2024, Cargo resolver 3). Keep the locked
registry graph on published Mem Materia and Cap Potentia; the current
requirements are declared in the workspace manifest.

- Keep domain contracts independent of platform and runtime. Preserve canonical
  types, explicit capabilities, ownership and compatibility.
- Prefer borrowing and small changes. Explain unavoidable allocations and
  copies; benchmark performance claims with a reproducible baseline.
- Include regression tests, public rustdoc and synchronized English/Russian
  documentation. Check manifest features and crate-local package contents.
- Run the applicable format, clippy, test, rustdoc and package checks from CI.
  Verify native platforms separately; privileged tests must be isolated and
  restore original state. Do not claim unrun checks succeeded.

Open a focused pull request with the rationale, affected contracts,
verification commands and remaining limitations. Do not publish releases or
change public API compatibility without authorization.

Contributions are licensed under [MPL-2.0](LICENSE).

## Prepared workspace releases

After reviewing candidate CI and documenting any explicit platform exception, use `bash scripts/release.sh --publish-all --no-bump`
from a clean checkout of that commit. It verifies the locked graph, publishes only
missing crate versions in dependency order, and delegates to `gh_release.sh` for
one `v.X.Y.Z` tag. Use `--dry-run` to inspect the plan; a registry request error
must stop the operation rather than be treated as an unpublished version.
The preflight also rebuilds a separate consumer from the workspace package
archives and runs both repository README examples, all crate examples applicable
to the host, and the native UDP/Materia test. Check the source examples with `python3 scripts/check_readme_examples.py`;
after building workspace archives, use `python3 scripts/check_readme_examples.py --packaged`.
The archive consumer stages Async locally; its published foundation dependencies
still resolve from the registry.
