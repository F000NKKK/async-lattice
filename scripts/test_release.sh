#!/usr/bin/env bash
# Offline release-plan regression. No Cargo build, network or publication.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
repo="$tmp/repo"
mkdir -p "$repo/scripts" "$tmp/bin"
cp "$SCRIPT_DIR/release.sh" "$repo/scripts/"
for manifest in "$SCRIPT_DIR/../crates/"*/Cargo.toml; do
    crate="$(basename "$(dirname "$manifest")")"
    mkdir -p "$repo/crates/$crate"
    cp "$manifest" "$repo/crates/$crate/Cargo.toml"
done
cp "$SCRIPT_DIR/../Cargo.toml" "$repo/"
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
        [[ " $* " == *" --locked "* ]]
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
echo "workspace publication plan regression passed"
