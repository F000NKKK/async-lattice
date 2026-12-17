"""Run the public quick starts in an independent source or archive consumer."""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
FACADE = "async-lattice"
RUST_EXAMPLE = re.compile(r"^\x60{3}rust\s*\n(.*?)^\x60{3}$", re.MULTILINE | re.DOTALL)
LOOPBACK_TEST = "native_materia_readiness"
LOOPBACK_CASE = "portable_readiness_receives_directly_into_a_reusable_materia_slot"
ALL_BACKENDS = {"linux": "linux", "macos": "darwin", "windows": "windows"}
BASE_CRATE_EXAMPLES = (FACADE, f"{FACADE}-core", f"{FACADE}-platform", f"{FACADE}-backend-native")


def crate_examples(target=None):
    if target is None:
        target = {"linux": "linux", "darwin": "macos", "win32": "windows"}.get(sys.platform)
    if target not in ALL_BACKENDS:
        raise SystemExit(f"No native README examples for {target!r}.")
    return (*BASE_CRATE_EXAMPLES, f"{FACADE}-backend-{ALL_BACKENDS[target]}")



def cargo_graph(directory, *args):
    return json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--offline", "--format-version", "1", *args],
            cwd=directory,
            timeout=120,
        )
    )


def unpack_workspace(directory):
    graph = cargo_graph(ROOT, "--locked", "--no-deps")
    target = Path(graph["target_directory"]) / "package"
    packages = {
        pkg["name"]: pkg["version"]
        for pkg in graph["packages"]
        if pkg["id"] in graph["workspace_members"]
    }
    version = packages[FACADE]
    if set(packages.values()) != {version}:
        raise SystemExit("Package smoke test requires synchronized workspace versions.")
    manifest_paths = {}
    for name in sorted(packages):
        folder = f"{name}-{version}"
        archive = target / f"{folder}.crate"
        if not archive.is_file():
            raise SystemExit(f"Missing package archive {archive}; run cargo package --workspace.")
        with tarfile.open(archive, "r:gz") as packed:
            packed.extractall(directory, filter="data")
        manifest_path = directory / folder / "Cargo.toml"
        with manifest_path.open("rb") as source:
            package = tomllib.load(source)["package"]
        if (package["name"], package["version"]) != (name, version):
            raise SystemExit(f"Package identity does not match {archive}.")
        manifest_paths[name] = manifest_path
    return version, manifest_paths


def configure_archive_consumer(crate):
    archives = crate / "archives"
    version, manifests = unpack_workspace(archives)
    patch = "\n".join(
        f"{name} = {{ path = {json.dumps(str(path.parent), ensure_ascii=False)} }}"
        for name, path in manifests.items()
    )
    features = """
[features]
default = ["linux", "macos", "windows", "materia-pool"]
linux = ["async-lattice/linux"]
macos = ["async-lattice/macos"]
windows = ["async-lattice/windows"]
materia-pool = ["async-lattice/materia-pool"]
"""
    dependency = f'async-lattice = {{ version = "={version}" }}'
    dependency += "".join(
        f'\n{name} = "={version}"' for name in crate_examples() if name != FACADE
    )
    return dependency + f"\n{features}\n[patch.crates-io]\n{patch}\n", manifests


def verify_archive_resolution(crate, manifests):
    graph = cargo_graph(crate)
    actual = [
        (pkg["name"], Path(pkg["manifest_path"]).resolve())
        for pkg in graph["packages"]
        if pkg["name"] in manifests
    ]
    expected = {name: path.resolve() for name, path in manifests.items()}
    if len(actual) != len(expected) or dict(actual) != expected:
        raise SystemExit(f"Consumer did not resolve exactly the staged Async archives: {actual}")


def run_examples(crate, packaged, manifests=None):
    bins = crate / "src" / "bin"
    bins.mkdir(parents=True)
    sources = [("quick_start_en", ROOT / "README.md"), ("quick_start_ru", ROOT / "README.ru.md")]
    for name in crate_examples():
        directory = manifests[name].parent if manifests else ROOT / "crates" / name
        sources.append((name.replace("-", "_") + "_quick_start", directory / "README.md"))
    for name, readme in sources:
        examples = RUST_EXAMPLE.findall(readme.read_text(encoding="utf-8"))
        if len(examples) != 1:
            raise SystemExit(f"{readme}: expected exactly one runnable Rust quick start")
        (bins / f"{name}.rs").write_text(examples[0], encoding="utf-8")
        args = ["--locked", "--offline"] if packaged else []
        subprocess.run(
            ["cargo", "run", "--quiet", *args, "--bin", name],
            cwd=crate,
            check=True,
            timeout=120,
        )
        print(f"{name}: quick start compiled and ran", flush=True)


def run_archive_loopback(crate, manifest):
    tests = crate / "tests"
    tests.mkdir()
    relative = Path("tests") / f"{LOOPBACK_TEST}.rs"
    shutil.copyfile(manifest.parent / relative, crate / relative)
    result = subprocess.run(
        [
            "cargo", "test", "--quiet", "--locked", "--offline", "--test",
            LOOPBACK_TEST, "--", "--exact", LOOPBACK_CASE,
        ],
        cwd=crate,
        check=True,
        timeout=120,
        stdout=subprocess.PIPE,
        text=True,
    )
    if "1 passed;" not in result.stdout:
        raise SystemExit(f"Packaged UDP/Materia smoke test did not run:\n{result.stdout}")
    print("Archive consumer: native UDP readiness and aligned slab reuse passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--packaged", action="store_true", help="use built .crate archives only")
    packaged = parser.parse_args().packaged
    with tempfile.TemporaryDirectory(prefix="async-readme-") as directory:
        crate = Path(directory)
        if packaged:
            dependency, manifests = configure_archive_consumer(crate)
            shutil.copyfile(ROOT / "Cargo.lock", crate / "Cargo.lock")
        else:
            path = json.dumps(str(ROOT / "crates" / FACADE), ensure_ascii=False)
            dependency = f'async-lattice = {{ path = {path}, features = ["native"] }}'
            dependency += "".join(
                f"\n{name} = {{ path = {json.dumps(str(ROOT / 'crates' / name), ensure_ascii=False)} }}"
                for name in crate_examples() if name != FACADE
            )
        (crate / "Cargo.toml").write_text(
            '[package]\nname = "async-readme-examples"\nversion = "0.0.0"\n'
            'edition = "2024"\nrust-version = "1.100"\npublish = false\n'
            f'[dependencies]\n{dependency}\n',
            encoding="utf-8",
        )
        # Cargo needs a declared target before it can resolve the consumer.
        (crate / "src").mkdir()
        (crate / "src" / "lib.rs").touch()
        if packaged:
            verify_archive_resolution(crate, manifests)
            print(f"Consumer resolved all {len(manifests)} staged Async archives", flush=True)
        run_examples(crate, packaged, manifests if packaged else None)
        if packaged:
            run_archive_loopback(crate, manifests[FACADE])


if __name__ == "__main__":
    main()
