#!/usr/bin/env python3
"""Check Async Lattice's declared dependency and feature contracts."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from check_packages import MATERIA, MATERIA_NATIVE, MATERIA_PACKAGES, SOURCE, check_materia, read_materia_version

ROOT = Path(__file__).resolve().parents[1]
FACADE = "async-lattice"
CORE = FACADE + "-core"
PLATFORM = FACADE + "-platform"
MATERIA_SOURCE = SOURCE
MATERIA_REQUIREMENT = "^" + read_materia_version(ROOT)
CAP = "cap-potentia"
CAP_REQUIREMENT = "^0.1.0"
NATIVE = FACADE + "-backend-native"
BACKENDS = {
    "linux": FACADE + "-backend-linux",
    "macos": FACADE + "-backend-darwin",
    "windows": FACADE + "-backend-windows",
}


def target(os):
    return f'cfg(target_os = "{os}")'


def edge(name, cfg=None, optional=False, kind="normal"):
    return name, kind, cfg, optional


# Required declared edges, including test-only edges. No build dependencies.
POLICY = {
    CORE: {edge(MATERIA)},
    PLATFORM: {edge(CAP)},
    NATIVE: {
        edge(CORE), edge(PLATFORM),
        edge(MATERIA_NATIVE, kind="dev"),
        edge("libc", 'cfg(any(target_os = "linux", target_os = "macos"))'),
    },
    FACADE: {
        edge(CORE), edge(PLATFORM), edge(MATERIA_NATIVE, optional=True),
        *(edge(name, target(os), True) for os, name in BACKENDS.items()),
    },
    **{
        name: {edge(NATIVE, target(os)), edge(CORE, kind="dev"),
               edge(PLATFORM, kind="dev")}
        for os, name in BACKENDS.items()
    },
}
FEATURES = {
    CORE: {"test-support": set()},
    FACADE: {
        "test-support": {f"{CORE}/test-support"},
        "native": set(BACKENDS),
        "materia-pool": {f"dep:{MATERIA_NATIVE}"},
        **{os: {f"dep:{name}"} for os, name in BACKENDS.items()},
    },
}


def required_features(name, kind):
    if name != MATERIA_NATIVE:
        return set()
    return {"runtime-dispatch", "aligned-pool"} if kind == "dev" else {"runtime-dispatch"}


def violations(metadata):
    members = set(metadata["workspace_members"])
    packages = [p for p in metadata["packages"] if p["id"] in members]
    by_name = {p["name"]: p for p in packages}
    errors = []
    if len(by_name) != len(packages) or len(packages) != len(members):
        errors.append("workspace package identities are missing or ambiguous")
    for name in sorted(POLICY.keys() - by_name.keys()):
        errors.append(f"{name}: expected workspace member missing")
    for name in sorted(by_name.keys() - POLICY.keys()):
        errors.append(f"{name}: new workspace member needs boundary review")
    for name, package in sorted(by_name.items()):
        if name not in POLICY:
            continue
        seen = set()
        for dep in package["dependencies"]:
            other = dep["name"]
            key = edge(other, dep["target"], dep["optional"], dep["kind"] or "normal")
            if key not in POLICY[name]:
                errors.append(f"{name}: forbidden dependency {key!r}")
                continue
            if key in seen:
                errors.append(f"{name}: duplicate dependency {key!r}")
            seen.add(key)
            if other in POLICY:
                if other not in by_name:
                    errors.append(f"{name}: missing workspace target {other}")
                else:
                    expected = Path(by_name[other]["manifest_path"]).parent
                    actual = dep.get("path")
                    if actual is None or Path(actual).resolve() != expected.resolve():
                        errors.append(f"{name}: {other} must refer to its workspace member")
            if other in (MATERIA, MATERIA_NATIVE):
                if dep.get("uses_default_features") or dep.get("path") is not None:
                    errors.append(f"{name}: Materia must use its canonical dependency without defaults")
                if dep.get("source") != MATERIA_SOURCE or dep.get("registry") is not None:
                    errors.append(f"{name}: Materia must use the canonical crates.io source")
                if dep.get("req") != MATERIA_REQUIREMENT:
                    errors.append(f"{name}: Materia must use {MATERIA_REQUIREMENT}")
            if other == CAP and (dep.get("uses_default_features") or dep.get("path") is not None
                                 or dep.get("source") != MATERIA_SOURCE or dep.get("registry") is not None
                                 or dep.get("req") != CAP_REQUIREMENT):
                errors.append(f"{name}: Cap Potentia must use {CAP_REQUIREMENT} from crates.io without defaults")
            expected_features = required_features(other, dep.get("kind"))
            if set(dep["features"]) != expected_features:
                errors.append(f"{name}: unexpected feature requests on {other}")
        for key in sorted(POLICY[name] - seen, key=repr):
            errors.append(f"{name}: required dependency declaration missing: {key!r}")
        actual = {key: set(value) for key, value in package["features"].items()}
        if not actual.get("default"):
            actual.pop("default", None)
        expected = FEATURES.get(name, {})
        for feature in sorted(actual.keys() | expected.keys()):
            if actual.get(feature) != expected.get(feature):
                errors.append(f"{name}: feature {feature!r} differs from policy")
    materia_sources = {
        dep.get("source") for package in packages
        for dep in package.get("dependencies", [])
        if dep["name"] in (MATERIA, MATERIA_NATIVE)
    }
    if materia_sources != {MATERIA_SOURCE}:
        errors.append("all Materia declarations must share one canonical source")
    return errors


def layout_violations(root):
    errors = []
    for source in sorted(root.glob("crates/*/src")):
        for path in sorted(source.rglob("*.rs")):
            if path.name == "mod.rs":
                errors.append(f"{path.relative_to(root)}: use lib.rs for directory modules")
            elif path.with_suffix("").is_dir():
                entry = path.with_suffix("") / "lib.rs"
                errors.append(f"{path.relative_to(root)}: use {entry.relative_to(root)}")
    return errors


def fixture():
    packages = [
        {
            "id": name, "name": name,
            "manifest_path": str(ROOT / "crates" / name / "Cargo.toml"),
            "dependencies": [
                {"name": dep, "kind": None if kind == "normal" else kind,
                 "optional": opt, "target": cfg,
                 "features": sorted(required_features(dep, kind)),
                 "path": str(ROOT / "crates" / dep) if dep in POLICY else None,
                 "uses_default_features": dep not in (MATERIA, MATERIA_NATIVE, CAP),
                 "source": MATERIA_SOURCE if dep in (MATERIA, MATERIA_NATIVE, CAP) else None,
                 "req": MATERIA_REQUIREMENT if dep in (MATERIA, MATERIA_NATIVE) else CAP_REQUIREMENT if dep == CAP else "*"}
                for dep, kind, cfg, opt in sorted(edges, key=repr)
            ],
            "features": {key: sorted(value)
                         for key, value in FEATURES.get(name, {}).items()},
        }
        for name, edges in POLICY.items()
    ]
    return {"workspace_members": list(POLICY), "packages": packages}


class BoundaryTests(unittest.TestCase):
    def setUp(self):
        self.data = fixture()

    def package(self, name):
        return next(p for p in self.data["packages"] if p["name"] == name)

    def dependency(self, name, other):
        return next(d for d in self.package(name)["dependencies"] if d["name"] == other)

    def test_compound_modules_keep_their_entry_inside(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates" / "sample" / "src"
            nested = source / "scheduler"
            nested.mkdir(parents=True)
            flat = source / "scheduler.rs"
            flat.touch()
            (nested / "tests.rs").touch()
            self.assertTrue(any("scheduler/lib.rs" in e for e in layout_violations(root)))
            flat.rename(nested / "lib.rs")
            (source / "single.rs").touch()
            self.assertEqual(layout_violations(root), [])

    def test_mod_rs_is_not_a_directory_entry(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates" / "sample" / "src" / "scheduler"
            source.mkdir(parents=True)
            (source / "mod.rs").touch()
            self.assertTrue(any("use lib.rs" in e for e in layout_violations(root)))

    def test_allowed(self):
        self.package(FACADE)["features"]["default"] = []
        self.assertEqual(violations(self.data), [])

    def test_core_external_dependency(self):
        self.package(CORE)["dependencies"].append({
            "name": "tokio", "kind": None, "optional": True, "target": None,
            "features": [], "rename": "hidden",
        })
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_core_dev_dependency(self):
        self.package(CORE)["dependencies"].append({
            "name": "libc", "kind": "dev", "optional": False, "target": None,
            "features": [],
        })
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_cap_potentia_registry_and_defaults(self):
        for field, value in (("source", "git+https://example.invalid"), ("uses_default_features", True),
                             ("req", "^1.0.0")):
            with self.subTest(field=field):
                self.setUp()
                self.dependency(PLATFORM, CAP)[field] = value
                self.assertTrue(any("Cap Potentia must use" in e for e in violations(self.data)))

    def test_platform_reverse_edge(self):
        self.package(PLATFORM)["dependencies"].append({
            "name": NATIVE, "kind": None, "optional": False, "target": None,
            "features": [],
        })
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_materia_native_feature_required(self):
        self.dependency(NATIVE, MATERIA_NATIVE)["features"] = []
        self.assertTrue(any("feature requests" in e for e in violations(self.data)))

    def test_materia_native_does_not_leak_into_production_backend(self):
        normal = self.dependency(NATIVE, MATERIA_NATIVE).copy()
        normal["kind"] = None
        normal["features"] = ["runtime-dispatch"]
        self.package(NATIVE)["dependencies"].append(normal)
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_materia_git_source_rejected(self):
        self.dependency(NATIVE, MATERIA_NATIVE)["source"] = (
            "git+https://github.com/F000NKKK/mem-materia?rev=wrong")
        self.assertTrue(any("canonical crates.io source" in e for e in violations(self.data)))

    def test_materia_former_exact_pin_rejected_even_for_whole_workspace(self):
        for package in self.data["packages"]:
            for dep in package["dependencies"]:
                if dep["name"] in (MATERIA, MATERIA_NATIVE):
                    dep["source"] = (
                        "git+https://github.com/F000NKKK/mem-materia"
                        "?rev=25c91ff1b7e7843b7670d72c43590a0e9af6529d"
                    )
        self.assertTrue(any("canonical crates.io source" in e for e in violations(self.data)))

    def test_materia_mixed_registry_and_git_sources_rejected(self):
        self.dependency(CORE, MATERIA)["source"] = "git+https://github.com/F000NKKK/mem-materia"
        self.assertTrue(any("share one canonical source" in e for e in violations(self.data)))

    def test_materia_version_mismatch(self):
        self.dependency(CORE, MATERIA)["req"] = "^0.1.0"
        self.assertTrue(any("Materia must use" in e for e in violations(self.data)))

    def test_materia_alternate_registry_rejected(self):
        self.dependency(CORE, MATERIA)["registry"] = "https://example.invalid"
        self.assertTrue(any("canonical crates.io source" in e for e in violations(self.data)))

    def test_materia_native_not_in_platform(self):
        self.package(PLATFORM)["dependencies"].append(
            self.dependency(NATIVE, MATERIA_NATIVE).copy())
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_native_libc_is_target_specific(self):
        self.dependency(NATIVE, "libc")["target"] = None
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_backend_target_isolation(self):
        self.dependency(BACKENDS["linux"], NATIVE)["target"] = target("windows")
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_materia_facade_optional(self):
        self.dependency(FACADE, MATERIA_NATIVE)["optional"] = False
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_materia_pool_feature_is_explicit(self):
        self.package(FACADE)["features"]["materia-pool"].append("native")
        self.assertTrue(any("feature 'materia-pool'" in e for e in violations(self.data)))

    def test_native_facade_optional(self):
        self.dependency(FACADE, BACKENDS["linux"])["optional"] = False
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_backend_dev_not_production(self):
        self.dependency(BACKENDS["linux"], CORE)["kind"] = None
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_build_dependency(self):
        self.dependency(NATIVE, CORE)["kind"] = "build"
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_default_native_rejected(self):
        self.package(FACADE)["features"]["default"] = ["native"]
        self.assertTrue(any("feature 'default'" in e for e in violations(self.data)))

    def test_native_selector_missing(self):
        self.package(FACADE)["features"]["native"].remove("macos")
        self.assertTrue(any("feature 'native'" in e for e in violations(self.data)))

    def test_wrong_platform_feature(self):
        self.package(FACADE)["features"]["linux"] = [f"dep:{BACKENDS['windows']}"]
        self.assertTrue(any("feature 'linux'" in e for e in violations(self.data)))

    def test_test_support_remains_empty(self):
        self.package(CORE)["features"]["test-support"] = ["new"]
        self.assertTrue(any("feature 'test-support'" in e for e in violations(self.data)))

    def test_dependency_features(self):
        self.dependency(FACADE, CORE)["features"] = ["test-support"]
        self.assertTrue(any("feature requests" in e for e in violations(self.data)))

    def test_external_shadow(self):
        self.dependency(FACADE, CORE)["path"] = None
        self.assertTrue(any("workspace member" in e for e in violations(self.data)))

    def test_missing_edge(self):
        self.package(NATIVE)["dependencies"].clear()
        self.assertTrue(any("declaration missing" in e for e in violations(self.data)))

    def test_unknown_member(self):
        self.data["packages"].append({"id": "extra", "name": "extra"})
        self.data["workspace_members"].append("extra")
        self.assertTrue(any("boundary review" in e for e in violations(self.data)))


class MateriaPackageTests(unittest.TestCase):
    def manifest(self, core='version = "0.5.0"', native='version = "0.5.0"'):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text(
                f"[workspace.dependencies]\n{MATERIA} = {{ {core} }}\n"
                f"{MATERIA_NATIVE} = {{ {native} }}\n",
                encoding="utf-8",
            )
            return read_materia_version(root)

    def test_published_version_can_be_bumped_in_one_place(self):
        self.assertEqual(self.manifest(), "0.5.0")

    def test_manifest_cannot_mix_materia_versions(self):
        with self.assertRaisesRegex(SystemExit, "versions must match"):
            self.manifest(native='version = "0.4.0"')

    def test_development_pin_is_not_a_release_version(self):
        with self.assertRaisesRegex(SystemExit, "published crates.io version"):
            self.manifest(core='version = "0.5.0", path = "../materia"')

    def graph(self):
        return {"packages": [
            {"name": name, "version": "0.5.0", "source": SOURCE, "id": name}
            for name in sorted(MATERIA_PACKAGES)
        ]}

    def test_resolved_graph_accepts_one_registry_family(self):
        check_materia(self.graph(), "0.5.0")

    def test_resolved_graph_rejects_mixed_version_and_duplicate(self):
        graph = self.graph()
        graph["packages"][0]["version"] = "0.4.0"
        with self.assertRaisesRegex(SystemExit, "unexpected Materia package"):
            check_materia(graph, "0.5.0")
        graph["packages"].append(graph["packages"][0].copy())
        with self.assertRaisesRegex(SystemExit, "exactly one"):
            check_materia(graph, "0.5.0")

    def test_resolved_graph_rejects_local_patch(self):
        graph = self.graph()
        graph["packages"][0]["source"] = None
        with self.assertRaisesRegex(SystemExit, "unexpected Materia package"):
            check_materia(graph, "0.5.0")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        suite = unittest.TestSuite(
            unittest.defaultTestLoader.loadTestsFromTestCase(case)
            for case in (BoundaryTests, MateriaPackageTests)
        )
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT, text=True,
    ))
    errors = violations(metadata) + layout_violations(ROOT)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Architecture boundaries verified for {len(POLICY)} workspace crates.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
