#!/usr/bin/env bash
# Offline release-plan regression. No Cargo build, network or publication.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
repo="$tmp/repo"
mkdir -p "$repo/scripts" "$tmp/bin"
cp "$SCRIPT_DIR/"{release.sh,release_docs.py} "$repo/scripts/"
for manifest in "$SCRIPT_DIR/../crates/"*/Cargo.toml; do
    crate="$(basename "$(dirname "$manifest")")"
    mkdir -p "$repo/crates/$crate"
    cp "$manifest" "$repo/crates/$crate/Cargo.toml"
    cp "$(dirname "$manifest")/README.md" "$repo/crates/$crate/README.md"
done
cp "$SCRIPT_DIR/../"{Cargo.toml,Cargo.lock,README.md,README.ru.md} "$repo/"
printf '# Changelog\n\n## [Unreleased]\n\n- Planned fixture update.\n' > "$repo/CHANGELOG.md"
git -C "$repo" init -q
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
git -C "$repo" add .
git -C "$repo" commit -qm fixture
export RELEASE_LOG="$tmp/publish.log"
cat > "$tmp/bin/curl" <<'STUB'
#!/usr/bin/env bash
url="${!#}"
if [[ "${REGISTRY_ERROR:-0}" == 1 ]]; then
    printf 503
elif [[ "${ALREADY_CORE:-0}" == 1 && "$url" == */async-lattice-core/* ]]; then
    printf 200
else
    printf 404
fi
STUB
cat > "$tmp/bin/cargo" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
    check)
        if [[ "${BUMP_CASE:-0}" == 1 ]]; then
            [[ " $* " != *" --locked "* ]]
            while [[ "$1" != --manifest-path ]]; do shift; done
            printf '# lock refreshed by Cargo\n' >> "$(dirname "$2")/Cargo.lock"
        else
            [[ " $* " == *" --locked "* ]]
        fi
        ;;
    publish)
        [[ " $* " == *" --locked "* && " $* " == *" --registry crates-io "* ]]
        while [[ "$1" != -p ]]; do shift; done
        printf '%s\n' "$2" >> "$RELEASE_LOG"
        ;;
    *) exit 99 ;;
esac
STUB
chmod +x "$tmp/bin/"*
export PATH="$tmp/bin:$PATH"
run() {
    bash "$repo/scripts/release.sh" --publish-all --no-bump --skip-checks --no-gh-release "$@"
}
run --dry-run > "$tmp/dry.log"
[[ ! -e "$RELEASE_LOG" ]]
if REGISTRY_ERROR=1 run > "$tmp/error.log" 2>&1; then
    echo "registry failure must stop release" >&2
    exit 1
fi
[[ ! -e "$RELEASE_LOG" ]]
ALREADY_CORE=1 run > "$tmp/partial.log"
python3 - "$RELEASE_LOG" <<'PY'
import sys
from pathlib import Path
order = Path(sys.argv[1]).read_text().splitlines()
expected = {
    "async-lattice-platform",
    "async-lattice-backend-native",
    "async-lattice-backend-linux",
    "async-lattice-backend-darwin",
    "async-lattice-backend-windows",
    "async-lattice",
}
assert len(order) == len(expected) and set(order) == expected, order
assert order.index("async-lattice-platform") < order.index("async-lattice-backend-native")
for suffix in ("linux", "darwin", "windows"):
    backend = f"async-lattice-backend-{suffix}"
    assert order.index("async-lattice-backend-native") < order.index(backend)
    assert order.index(backend) < order.index("async-lattice")
PY
rm "$RELEASE_LOG"
touch "$repo/untracked"
if run > "$tmp/dirty.log" 2>&1; then
    echo "dirty workspace must stop release" >&2
    exit 1
fi
[[ ! -e "$RELEASE_LOG" ]]
rm "$repo/untracked"
version="$(sed -nE 's/^version = "([^"]+)".*/\1/p' "$repo/crates/async-lattice/Cargo.toml" | head -n1)"
next="$(python3 - "$version" <<'PYCODE'
import sys
a, b, c = map(int, sys.argv[1].split("."))
print(f"{a}.{b}.{c + 1}")
PYCODE
)"
bump() {
    BUMP_CASE=1 bash "$repo/scripts/release.sh" --publish-all --patch \
        --no-check-ver --no-publish --skip-checks "$@"
}
before="$(git -C "$repo" rev-parse HEAD)"
materia_example="$(grep -oE 'Mem Materia [0-9]+\.[0-9]+\.[0-9]+' "$repo/README.md" | head -n1)"
bump --dry-run > "$tmp/bump-dry.log"
[[ "$(git -C "$repo" rev-parse HEAD)" == "$before" && -z "$(git -C "$repo" status --porcelain)" ]]
bump > "$tmp/bump.log"
[[ "$(git -C "$repo" rev-parse HEAD)" != "$before" && -z "$(git -C "$repo" status --porcelain)" ]]
[[ ! -e "$RELEASE_LOG" ]]
grep -Fq "## [$next] - " "$repo/CHANGELOG.md"
grep -Fq "async-lattice = \"$next\"" "$repo/README.md"
for readme in README.md README.ru.md; do
    grep -Fq "cargo add async-lattice@$next --features native" "$repo/$readme"
done
grep -Fq "Все семь крейтов имеют версию $next." "$repo/README.ru.md"
for manifest in "$repo/crates/"*/Cargo.toml; do
    grep -Fq "version = \"$next\"" "$manifest"
    grep -Fq "Version $next requires Rust" "$(dirname "$manifest")/README.md"
done
grep -Fq "$materia_example" "$repo/README.md"
grep -Fq '/async-lattice-core/'"$next" "$repo/crates/async-lattice-core/README.md"
grep -Fq "version = \"$next\"" "$repo/Cargo.toml"
grep -Fq '# lock refreshed by Cargo' "$repo/Cargo.lock"
echo "workspace publication plan regression passed"
