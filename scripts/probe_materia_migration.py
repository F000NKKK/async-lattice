#!/usr/bin/env python3
"""Compile a disposable Async workspace against canonical Materia buffers.

Never change the production manifest, lockfile, source, or architecture gate.
This is a migration experiment, not a package or release check.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MATERIA_REV = "1871960c5238944a2a28a46198cf4cb0ad631530"
IO_PATH = Path("crates/async-lattice-core/src/io.rs")
MANIFEST = Path("crates/async-lattice-core/Cargo.toml")
BOUNDARY = "/// An asynchronous byte reader which can append to existing owned storage."
HEADER = """//! Runtime-independent stream I/O with borrowed buffers and concrete futures.

use std::{future::Future, io};

pub use mem_materia_core::{
    Buffer as OwnedBuffer, BufferChain as SegmentedBuffer, Cursor as BufferCursor,
    RangeError as BufferRangeError, Segment as BufferSegment, SharedBuffer,
};

"""
# The existing regression test inspects Async's private VecDeque directly.
# Materia has a different inline-head/deque layout. Preserve every public
# assertion; its own tests must verify the private allocation invariants.
PRIVATE_ASSERTIONS = (
    "        let descriptors = input.segments.as_slices().0.as_ptr();\n",
    "        let capacity = input.segments.capacity();\n",
    "        assert_eq!(input.segments.as_slices().0.as_ptr(), descriptors);\n",
    "        assert_eq!(all.segments.as_slices().0.as_ptr(), descriptors);\n",
    "        assert_eq!(all.segments.capacity(), capacity);\n",
    "        assert_eq!(input.segments.capacity(), 0);\n",
)
IDENTITY_TEST = """use async_lattice_core::io::{
    BufferRangeError, BufferSegment, OwnedBuffer, SegmentedBuffer, SharedBuffer,
};

#[test]
fn legacy_paths_are_canonical_types() {
    fn owned(value: mem_materia_core::Buffer<Vec<u8>>) -> OwnedBuffer<Vec<u8>> {
        value
    }
    fn shared(value: mem_materia_core::SharedBuffer<Vec<u8>>) -> SharedBuffer<Vec<u8>> {
        value
    }
    fn segment(value: mem_materia_core::Segment<Vec<u8>>) -> BufferSegment<Vec<u8>> {
        value
    }
    fn chain(value: mem_materia_core::BufferChain<Vec<u8>>) -> SegmentedBuffer<Vec<u8>> {
        value
    }
    fn error(value: mem_materia_core::RangeError) -> BufferRangeError {
        value
    }
    fn send_sync<T: Send + Sync>() {}
    send_sync::<OwnedBuffer<Vec<u8>>>();
    send_sync::<SharedBuffer<Vec<u8>>>();
    send_sync::<SegmentedBuffer<Vec<u8>>>();
    let original = vec![1, 2, 3];
    let pointer = original.as_ptr();
    let buffer = owned(mem_materia_core::Buffer::new(original));
    let shared = shared(buffer.share());
    let mut input = chain(mem_materia_core::BufferChain::new(8, 2));
    input.push(segment(mem_materia_core::Segment::Shared(shared))).unwrap();
    let cursor: async_lattice_core::io::BufferCursor<'_, Vec<u8>> = input.cursor();
    let canonical: mem_materia_core::Cursor<'_, Vec<u8>> = cursor;
    assert_eq!(canonical.remaining(), 3);
    assert_eq!(canonical.chunk().as_ptr(), pointer);
    assert_eq!(input.discard_prefix(4), Err(error(mem_materia_core::RangeError)));
}
"""


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"migration probe source drift: {old.strip()!r}")
    return text.replace(old, new, 1)


def candidate_io(source):
    if source.count(BOUNDARY) != 1:
        raise ValueError("migration probe I/O boundary changed")
    old, remaining = source.split(BOUNDARY, 1)
    for declaration in ("struct BufferRangeError", "struct OwnedBuffer",
                        "struct SharedBuffer", "enum BufferSegment",
                        "struct SegmentedBuffer", "struct BufferCursor"):
        if old.count("pub " + declaration) != 1:
            raise ValueError(f"migration probe missing {declaration}")
    result = HEADER + BOUNDARY + remaining
    for line in PRIVATE_ASSERTIONS:
        result = replace_once(result, line, "")
    result = replace_once(
        result, "fn full_segmented_transfer_reuses_descriptor_allocation()",
        "fn full_segmented_transfer_preserves_public_ownership_contract()",
    )
    result = replace_once(
        result, "    use std::collections::VecDeque;",
        "    use std::{collections::VecDeque, ops::Range};",
    )
    # No test is removed: only the six named private-layout lines are omitted.
    if source.count("#[test]") != result.count("#[test]"):
        raise ValueError("migration probe changed the number of I/O tests")
    return result


def run(command, cwd):
    print(f"+ {' '.join(command)}", flush=True)
    subprocess.run(command, cwd=cwd, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--materia", type=Path, required=True,
                        help="checkout of the exact Materia revision")
    parser.add_argument("--prepare-only", action="store_true",
                        help="validate and generate candidate without Cargo")
    args = parser.parse_args()
    materia = args.materia.resolve()
    revision = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=materia, text=True,
    ).strip()
    if revision != MATERIA_REV:
        raise ValueError(f"expected Materia {MATERIA_REV}, got {revision}")
    if subprocess.check_output(
        ["git", "status", "--porcelain"], cwd=materia, text=True,
    ).strip():
        raise ValueError("Materia checkout must be clean")
    dependency = materia / "crates/mem-materia-core"
    if not (dependency / "Cargo.toml").is_file():
        raise ValueError("missing canonical Materia core")

    with tempfile.TemporaryDirectory(prefix="async-materia-probe-") as directory:
        candidate = Path(directory) / "async"
        shutil.copytree(ROOT, candidate, ignore=shutil.ignore_patterns(
            ".git", "target", "__pycache__", ".ai",
        ))
        io_path = candidate / IO_PATH
        source = io_path.read_text(encoding="utf-8")
        io_path.write_text(candidate_io(source), encoding="utf-8")
        manifest = candidate / MANIFEST
        declaration = (
            "mem-materia-core = { path = "
            + json.dumps(dependency.as_posix(), ensure_ascii=False)
            + ", default-features = false }\n"
        )
        manifest.write_text(replace_once(
            manifest.read_text(encoding="utf-8"), "[dependencies]\n",
            "[dependencies]\n" + declaration,
        ), encoding="utf-8")
        test = candidate / "crates/async-lattice-core/tests/materia_identity.rs"
        test.parent.mkdir(parents=True, exist_ok=True)
        if test.exists():
            raise ValueError("migration probe would overwrite an existing test")
        test.write_text(IDENTITY_TEST, encoding="utf-8")
        print(f"Prepared disposable candidate against Materia {revision}.", flush=True)
        if not args.prepare_only:
            run(["cargo", "check", "--workspace"], candidate)
            run(["cargo", "test", "--workspace", "--all-features"], candidate)
            print("Candidate workspace checks and tests passed.", flush=True)


if __name__ == "__main__":
    main()
