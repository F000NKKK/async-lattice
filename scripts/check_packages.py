"""Verify foundation .crate archives before their registry dependencies are published."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
GIT_SOURCE = "git+https://github.com/F000NKKK/mem-materia"
CORE = "async-lattice-core"
PLATFORM = "async-lattice-platform"
MATERIA = "mem-materia-core"


def metadata():
    raw = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"], cwd=ROOT
    )
    return json.loads(raw)


def pinned_materia(graph, core):
    node = next(node for node in graph["resolve"]["nodes"] if node["id"] == core["id"])
    dependency = next(dep for dep in node["deps"] if dep["name"] == "mem_materia_core")
    crate = next(package for package in graph["packages"] if package["id"] == dependency["pkg"])
    source = crate["source"] or ""
    if not source.startswith(GIT_SOURCE + "?rev="):
        raise SystemExit(f"expected a locked Materia Git revision, got {source!r}")
    return Path(crate["manifest_path"]).parent


def check_registry_manifest(target, package):
    name, version = package["name"], package["version"]
    archive = target / "package" / f"{name}-{version}.crate"
    with tarfile.open(archive, "r:gz") as packed:
        manifest = packed.extractfile(f"{name}-{version}/Cargo.toml")
        normalized = tomllib.loads(manifest.read().decode())
    if name == CORE:
        dependency = normalized["dependencies"][MATERIA]
        source_keys = {"git", "path", "registry", "registry-index"}
        if "version" not in dependency or source_keys & dependency.keys():
            raise SystemExit(f"the packaged Materia dependency must use a registry version: {dependency}")


def stage_checkout(destination):
    # Cargo records the local patch in its input lockfile while packaging.
    # Copy tracked and non-ignored files so that the real worktree stays clean.
    paths = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT
    )
    for entry in set(paths.split(b"\0")) - {b""}:
        relative = Path(os.fsdecode(entry))
        source = ROOT / relative
        if source.is_file():
            target = destination / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)


def main():
    graph = metadata()
    packages = {
        pkg["name"]: pkg
        for pkg in graph["packages"]
        if pkg["id"] in graph["workspace_members"]
    }
    materia = pinned_materia(graph, packages[CORE])
    # Cargo strips the Git source when packaging. Patch only the temporary
    # development check, not the emitted manifest or the release preflight.
    patch = f"patch.crates-io.{MATERIA}.path={json.dumps(str(materia), ensure_ascii=False)}"
    with tempfile.TemporaryDirectory(prefix="async-package-") as directory:
        staged = Path(directory) / "workspace"
        target = Path(directory) / "target"
        stage_checkout(staged)
        subprocess.run(
            [
                "cargo", "package", "--offline", "--allow-dirty", "-p", CORE, "-p", PLATFORM,
                "--config", patch,
            ],
            cwd=staged, env=dict(os.environ, CARGO_TARGET_DIR=str(target)), check=True,
        )
        for name in (CORE, PLATFORM):
            check_registry_manifest(target, packages[name])
    print("Verified both archives; crates.io release readiness is a separate check.")


if __name__ == "__main__":
    main()
