#!/usr/bin/env python3
"""Move current workspace versions and its Unreleased notes to one release."""
import argparse
from datetime import datetime, timezone
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]
SEMVER = re.compile(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)")
UNRELEASED = re.compile(r"(?m)^## \[Unreleased\][ \t]*$")
HEADINGS = re.compile(r"(?m)^## |^\[[^]]+\]:")


def replace(text, expression, new):
    return re.sub(expression, lambda match: match[1] + new, text, flags=re.MULTILINE)


def readme(text, names, old, new):
    packages = "|".join(re.escape(name) for name in sorted(names, key=len, reverse=True))
    version = re.escape(old) + r"(?!\d|\.\d)"
    for prefix in (
        rf'^((?:# )?(?:{packages})\s*=\s*(?:\{{[^\n}}]*?\bversion\s*=\s*)?")',
        rf'((?:docs\.rs|crates\.io/crates)/(?:{packages})/)',
        rf'^(cargo add (?:{packages})@)',
        r'^((?:Version|Версия) )',
        r'^(> \*\*(?:Release|Релиз) )',
        r'^((?:All seven crates share version|Все семь крейтов имеют версию) )',
    ):
        text = replace(text, prefix + version, new)
    return text


def plan(root, old, new, date):
    paths = sorted(root.glob("crates/*/Cargo.toml"))
    packages = {tomllib.loads(p.read_text(encoding="utf-8"))["package"]["name"]: p.parent
                for p in paths}
    if not packages or len(packages) != len(paths):
        raise ValueError("Missing or repeated workspace crate")
    out = {}
    for p in [root / "README.md", root / "README.ru.md", *(d / "README.md" for d in packages.values())]:
        text = p.read_text(encoding="utf-8")
        revised = readme(text, packages, old, new)
        if revised == text:
            raise ValueError(f"{p.relative_to(root)} has no current {old} release reference")
        out[p] = revised

    log = root / "CHANGELOG.md"
    text = log.read_text(encoding="utf-8")
    headings = list(UNRELEASED.finditer(text))
    if len(headings) != 1 or re.search(rf'(?m)^## \[{re.escape(new)}\](?:\s|$)', text):
        raise ValueError("Expected one [Unreleased] and no duplicate release heading")
    section = headings[0]
    following = text[section.end():]
    next_heading = HEADINGS.search(following)
    body = following[:next_heading.start()] if next_heading else following
    if not re.search(r'(?m)^[-*] \S', body):
        raise ValueError("Write at least one Unreleased changelog entry before bumping")
    out[log] = text[:section.start()] + f"## [Unreleased]\n\n## [{new}] - {date}" + following
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old")
    parser.add_argument("new")
    parser.add_argument("--check", action="store_true", help="validate and show files without editing")
    args = parser.parse_args()
    if args.old == args.new or not all(SEMVER.fullmatch(v) for v in (args.old, args.new)):
        parser.error("old and new must be distinct stable semantic versions")
    try:
        changes = plan(ROOT, args.old, args.new, datetime.now(timezone.utc).date())
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"release docs: {error}\n")
    for path, content in changes.items():
        print(path.relative_to(ROOT))
        if not args.check:
            path.write_text(content, encoding="utf-8")


if __name__ == "__main__":
    main()
