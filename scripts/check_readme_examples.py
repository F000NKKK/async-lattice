"""Run the public quick-start code exactly as written, in a consumer crate."""
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RUST_EXAMPLE = re.compile(r"^\x60{3}rust\s*\n(.*?)^\x60{3}$", re.MULTILINE | re.DOTALL)


def main():
    with tempfile.TemporaryDirectory(prefix="async-readme-") as directory:
        crate = Path(directory)
        bins = crate / "src" / "bin"
        bins.mkdir(parents=True)
        dependency = json.dumps(str(ROOT / "crates" / "async-lattice"))
        (crate / "Cargo.toml").write_text(
            '[package]\nname = "async-readme-examples"\nversion = "0.0.0"\n'
            'edition = "2024"\nrust-version = "1.100"\npublish = false\n'
            f'[dependencies]\nasync-lattice = {{ path = {dependency}, features = ["native"] }}\n',
            encoding="utf-8",
        )
        for name, readme in (("quick_start_en", "README.md"), ("quick_start_ru", "README.ru.md")):
            examples = RUST_EXAMPLE.findall((ROOT / readme).read_text(encoding="utf-8"))
            if len(examples) != 1:
                raise SystemExit(f"{readme}: expected exactly one runnable Rust quick start")
            (bins / f"{name}.rs").write_text(examples[0], encoding="utf-8")
            subprocess.run(
                ["cargo", "run", "--quiet", "--bin", name],
                cwd=crate,
                check=True,
                timeout=120,
            )
            print(f"{readme}: quick start compiled and ran", flush=True)


if __name__ == "__main__":
    main()
