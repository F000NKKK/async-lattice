"""Verify foundation packages against the published, locked Materia crates."""

import json
import os
import re
from pathlib import Path
import subprocess
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
CORE = "async-lattice-core"
PLATFORM = "async-lattice-platform"
MATERIA = "mem-materia-core"
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
MATERIA_NATIVE = "mem-materia-backend-native"
CAP = "cap-potentia"
CAP_VERSION = "0.1.0"
MATERIA_PACKAGES = {MATERIA, "mem-materia-platform", MATERIA_NATIVE}


def read_materia_version(root):
    '''Read one matching published dependency version from the workspace.'''
    config = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    deps = config.get("workspace", {}).get("dependencies", {})
    versions = {}
    for name in (MATERIA, MATERIA_NATIVE):
        dep = deps.get(name, {})
        version = dep.get("version") if isinstance(dep, dict) else None
        if (
            not isinstance(version, str)
            or re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", version) is None
            or {"git", "path", "registry", "registry-index"} & dep.keys()
        ):
            raise SystemExit(f"{name}: workspace must name a published crates.io version")
        versions[name] = version
    if len(set(versions.values())) != 1:
        raise SystemExit(f"Materia workspace versions must match: {versions}")
    return versions[MATERIA]


def metadata():
    raw = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"], cwd=ROOT
    )
    return json.loads(raw)


def check_materia(graph, expected):
    packages = [p for p in graph["packages"] if p["name"] in MATERIA_PACKAGES]
    if len(packages) != len(MATERIA_PACKAGES) or {
        p["name"] for p in packages
    } != MATERIA_PACKAGES:
        raise SystemExit("expected exactly one resolved package for each Materia crate")
    for package in packages:
        if (package["source"] or "").startswith("git+"):
            raise SystemExit(
                "Release verification requires published Materia. "
                f"Replace the development pin and regenerate Cargo.lock: {package['id']}"
            )
        if package["source"] != SOURCE or package["version"] != expected:
            raise SystemExit(f"unexpected Materia package: {package['id']}")


def check_registry_manifest(target, package, materia_version):
    name, version = package["name"], package["version"]
    archive = target / "package" / f"{name}-{version}.crate"
    with tarfile.open(archive, "r:gz") as packed:
        manifest = packed.extractfile(f"{name}-{version}/Cargo.toml")
        normalized = tomllib.loads(manifest.read().decode())
    dep_name, expected_version = (MATERIA, materia_version) if name == CORE else (CAP, CAP_VERSION)
    dependency = normalized["dependencies"][dep_name]
    source_keys = {"git", "path", "registry", "registry-index"}
    if (dependency.get("version") != expected_version or
            source_keys & dependency.keys() or
            dependency.get("default-features") is not False):
        raise SystemExit(f"unexpected packaged {dep_name} dependency: {dependency}")


def main():
    materia_version = read_materia_version(ROOT)
    graph = metadata()
    check_materia(graph, materia_version)
    for name in (CAP, CAP + "-core"):
        resolved = {(p["version"], p["source"]) for p in graph["packages"] if p["name"] == name}
        if resolved != {(CAP_VERSION, SOURCE)}:
            raise SystemExit(f"unexpected resolved {name} packages: {resolved}")
    packages = {
        pkg["name"]: pkg for pkg in graph["packages"]
        if pkg["id"] in graph["workspace_members"]
    }
    with tempfile.TemporaryDirectory(prefix="async-package-") as directory:
        target = Path(directory)
        for name in (CORE, PLATFORM):
            subprocess.run(
                ["cargo", "package", "--locked", "--allow-dirty", "-p", name],
                cwd=ROOT, env=dict(os.environ, CARGO_TARGET_DIR=str(target)), check=True,
            )
            check_registry_manifest(target, packages[name], materia_version)
    print("Verified both archives against published Materia and Cap Potentia; no local patch.")


if __name__ == "__main__":
    main()
