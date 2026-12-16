#!/usr/bin/env bash
# One GitHub release for a synchronized Async Lattice workspace version.
# Run from the exact published checkout; never retag an existing release.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR/.."

die() { printf '[gh-release] %s\n' "$*" >&2; exit 1; }
dry_run=false
case "${1:-}" in
    "") ;;
    --dry-run) dry_run=true ;;
    *) die "Usage: $0 [--dry-run]" ;;
esac
[[ $# -le 1 ]] || die "Usage: $0 [--dry-run]"
command -v gh >/dev/null || die "GitHub CLI is required"
command -v curl >/dev/null || die "curl is required"

read_field() {
    sed -nE "s/^$1[[:space:]]*=[[:space:]]*\"([^\"]+)\".*/\1/p" | sed -n '1p'
}

version="$(read_field version < crates/async-lattice/Cargo.toml)"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "Invalid facade version"
tag="v.$version"
manifests=(crates/*/Cargo.toml)
for manifest in "${manifests[@]}"; do
    crate="$(read_field name < "$manifest")"
    [[ -n "$crate" ]] || die "Missing crate name: $manifest"
    [[ "$(read_field version < "$manifest")" == "$version" ]] ||
        die "Workspace versions differ; one release requires synchronized versions"
    status="$(curl -sS -o /dev/null -w '%{http_code}' \
        -A 'async-lattice release (https://github.com/F000NKKK/async-lattice)' \
        "https://crates.io/api/v1/crates/$crate/$version")" ||
        die "Registry request failed: $crate"
    case "$status" in
        200) ;;
        404) die "$crate $version is not published; no release created" ;;
        *) die "Registry returned HTTP $status for $crate" ;;
    esac
done

[[ -z "$(git status --porcelain)" ]] || die "Release checkout must be clean"
if ! $dry_run; then
    git fetch origin --tags
fi

if git rev-parse --verify --quiet "refs/tags/$tag" >/dev/null; then
    for manifest in "${manifests[@]}"; do
        tagged_version="$(git show "$tag:$manifest" | read_field version)"
        [[ "$tagged_version" == "$version" ]] ||
            die "Existing tag $tag does not describe this workspace version"
    done
    [[ "$(git rev-parse "$tag^{commit}")" == "$(git rev-parse HEAD)" ]] ||
        die "Existing tag $tag points to a different commit; never retag"
    source_ref="$tag"
else
    source_ref=HEAD
fi

notes="$(git show "$source_ref:CHANGELOG.md" | awk -v heading="## [$version]" '
    index($0, heading) == 1 { found = 1; next }
    found && /^## / { exit }
    found && /^\[[^]]+\]: / { exit }
    found { print }
')"
[[ -n "${notes//[[:space:]]/}" ]] || die "Missing CHANGELOG entry for $version"

if [[ "$source_ref" == HEAD ]]; then
    if $dry_run; then
        printf 'Would tag HEAD as %s and push it\n' "$tag"
    else
        git tag -a "$tag" -m "Async Lattice $version"
    fi
fi

if $dry_run; then
    printf 'Would ensure one GitHub release for %s and mark it Latest\n' "$tag"
    exit 0
fi

# Push also repairs a local tag left by a failed previous run. Never force.
git push origin "refs/tags/$tag"
if gh release view "$tag" >/dev/null 2>&1; then
    gh release edit "$tag" --latest
else
    gh release create "$tag" --verify-tag --latest \
        --title "Async Lattice v$version" --notes "$notes"
fi
printf '[gh-release] %s\n' "$tag"
