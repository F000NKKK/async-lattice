#!/usr/bin/env bash
# Offline regression: real temporary Git repositories, stubbed registry and gh.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/repo/scripts" "$work/bin"
cp "$SCRIPT_DIR/gh_release.sh" "$work/repo/scripts/"
chmod +x "$work/repo/scripts/gh_release.sh"
cd "$work/repo"
git init -q -b main
git config user.name Test
git config user.email test@example.invalid
git init -q --bare "$work/remote.git"
git remote add origin "$work/remote.git"
for crate in async-lattice async-lattice-core; do
    mkdir -p "crates/$crate"
    printf '[package]\nname = "%s"\nversion = "1.2.3"\n' "$crate" > "crates/$crate/Cargo.toml"
done
printf '## [1.2.3] - 2026-12-15\n\n- Release notes.\n' > CHANGELOG.md
git add .
git commit -qm initial
git tag v.1.2.2
git push -q origin main refs/tags/v.1.2.2

cat > "$work/bin/curl" <<'EOF'
#!/usr/bin/env bash
case "${*: -1}" in
    */async-lattice-core/*) printf '%s' "${CORE_HTTP:-200}" ;;
    *) printf 200 ;;
esac
EOF
cat > "$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$GH_LOG"
case "$1 $2" in
    "release view") [[ -f "$GH_STATE" ]] ;;
    "release create") touch "$GH_STATE" ;;
    "release edit") exit 0 ;;
    *) exit 99 ;;
esac
EOF
chmod +x "$work/bin/"*
export PATH="$work/bin:$PATH" GH_LOG="$work/gh.log" GH_STATE="$work/gh.state"

output="$(scripts/gh_release.sh --dry-run)"
[[ "$output" == *"Would tag HEAD as v.1.2.3"* ]]
[[ ! -e "$GH_LOG" ]]
if git rev-parse --verify --quiet refs/tags/v.1.2.3; then
    echo "unexpected release tag" >&2
    exit 1
fi
if CORE_HTTP=404 scripts/gh_release.sh; then
    echo "partial publication must fail" >&2
    exit 1
fi
if git rev-parse --verify --quiet refs/tags/v.1.2.3; then
    echo "unexpected release tag" >&2
    exit 1
fi
git tag -a v.1.2.3 -m "Local tag from a previous interrupted run"
scripts/gh_release.sh
[[ "$(git rev-list -n1 v.1.2.3)" == "$(git rev-parse HEAD)" ]]
git --git-dir="$work/remote.git" rev-parse --verify refs/tags/v.1.2.3 >/dev/null
grep -Fq 'release create v.1.2.3 --verify-tag --latest' "$GH_LOG"
grep -Fq 'Release notes.' "$GH_LOG"
scripts/gh_release.sh
grep -Fxq 'release edit v.1.2.3 --latest' "$GH_LOG"
[[ "$(grep -c '^release create ' "$GH_LOG")" == 1 ]]
[[ "$(git tag -l | sort)" == $'v.1.2.2\nv.1.2.3' ]]
printf '\n- Subsequent unrelated change.\n' >> CHANGELOG.md
git add CHANGELOG.md
git commit -qm subsequent
if scripts/gh_release.sh; then
    echo "a different commit at the same version must not publish the tag" >&2
    exit 1
fi
echo "workspace release tag regression: PASS"
