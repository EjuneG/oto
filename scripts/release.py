#!/usr/bin/env python3
"""
Oto release helper — bump version across package.json, Cargo.toml, and tauri.conf.json,
create an annotated tag with release notes, and push to trigger the dual-platform GitHub Release CI.

Examples:
  # Preview version bump locally (no commit, no tag, no push)
  python3 scripts/release.py --version v2.1.0 --notes "1. 支持双端应用内更新"

  # Commit, tag, and push to trigger Windows + Linux Release build
  python3 scripts/release.py --version v2.1.0 --notes "1. 支持双端应用内更新" --push
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
PACKAGE_JSON = ROOT / "package.json"
PACKAGE_LOCK = ROOT / "package-lock.json"
CARGO_TOML = ROOT / "src-tauri" / "Cargo.toml"
CARGO_LOCK = ROOT / "src-tauri" / "Cargo.lock"
TAURI_CONF = ROOT / "src-tauri" / "tauri.conf.json"

SEMVER_TAG_RE = re.compile(r"^v(\d+\.\d+\.\d+(?:-[0-9A-Za-z.\-]+)?)$")


def run(cmd: list[str], cwd: Path = ROOT, check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, cwd=str(cwd), text=True, capture_output=True, check=check)


def parse_version(raw: str) -> tuple[str, str]:
    clean = raw.strip()
    if not clean.startswith("v"):
        clean = f"v{clean}"
    m = SEMVER_TAG_RE.match(clean)
    if not m:
        raise ValueError(f"Version must follow vX.Y.Z format (e.g. v2.1.0), got: {raw!r}")
    return clean, m.group(1)


def update_json_version(path: Path, semver: str) -> None:
    data = json.loads(path.read_text(encoding="utf-8"))
    data["version"] = semver
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def update_package_lock_version(path: Path, semver: str) -> None:
    if not path.is_file():
        return
    data = json.loads(path.read_text(encoding="utf-8"))
    data["version"] = semver
    root_pkg = data.get("packages", {}).get("")
    if isinstance(root_pkg, dict):
        root_pkg["version"] = semver
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def update_cargo_toml_version(path: Path, semver: str) -> None:
    content = path.read_text(encoding="utf-8")
    updated, count = re.subn(
        r'(?m)^(\[package\][\s\S]*?^version\s*=\s*")([^"]+)(")',
        rf"\g<1>{semver}\g<3>",
        content,
        count=1,
    )
    if count != 1:
        raise RuntimeError(f"Could not update [package] version in {path}")
    path.write_text(updated, encoding="utf-8")


def update_cargo_lock_version(path: Path, semver: str) -> None:
    if not path.is_file():
        return
    content = path.read_text(encoding="utf-8")
    updated, count = re.subn(
        r'(?m)^(\[\[package\]\]\nname = "oto"\nversion = ")([^"]+)(")',
        rf"\g<1>{semver}\g<3>",
        content,
        count=1,
    )
    if count == 1:
        path.write_text(updated, encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description="Bump Oto version and publish a dual-platform GitHub Release")
    parser.add_argument("--version", required=True, help="Release version tag, e.g. v2.1.0")
    parser.add_argument("--notes", default="", help="Release notes shown in GitHub Release and in-app updater")
    parser.add_argument("--notes-file", default="", help="Read release notes from a text/markdown file")
    parser.add_argument("--push", action="store_true", help="Commit version bump, create tag, and push to origin")
    parser.add_argument("--skip-checks", action="store_true", help="Skip local npm run build & cargo test before push")
    args = parser.parse_args()

    tag, semver = parse_version(args.version)

    notes = args.notes.strip()
    if args.notes_file:
        notes = Path(args.notes_file).read_text(encoding="utf-8").strip()
    if not notes:
        notes = f"Oto {tag} stable release."

    existing = run(["git", "tag", "-l", tag]).stdout.strip()
    if existing:
        raise RuntimeError(f"Git tag {tag} already exists. Pick a new version number.")

    if args.push:
        dirty = run(["git", "status", "--porcelain"]).stdout.strip()
        if dirty:
            raise RuntimeError(
                "Working tree has uncommitted changes. Commit or stash your work before running --push:\n"
                + dirty
            )

    update_json_version(PACKAGE_JSON, semver)
    update_package_lock_version(PACKAGE_LOCK, semver)
    update_json_version(TAURI_CONF, semver)
    update_cargo_toml_version(CARGO_TOML, semver)
    update_cargo_lock_version(CARGO_LOCK, semver)

    print(f"Synced version -> {semver} (tag {tag})")
    print("  - package.json")
    if PACKAGE_LOCK.is_file():
        print("  - package-lock.json")
    print("  - src-tauri/Cargo.toml")
    print("  - src-tauri/tauri.conf.json")
    if CARGO_LOCK.is_file():
        print("  - src-tauri/Cargo.lock")

    if not args.push:
        print("\nPreview mode complete (no commit, tag, or push performed).")
        print("Inspect `git diff`, then revert or run with --push to publish:")
        print(f"  python3 scripts/release.py --version {tag} --notes {notes!r} --push")
        return

    if not args.skip_checks:
        print("\nRunning pre-release verification (npm run build + cargo test)...")
        subprocess.run(["npm", "run", "build"], cwd=str(ROOT), check=True)
        subprocess.run(["cargo", "test"], cwd=str(ROOT / "src-tauri"), check=True)

    files_to_stage = ["package.json", "src-tauri/Cargo.toml", "src-tauri/tauri.conf.json"]
    if PACKAGE_LOCK.is_file():
        files_to_stage.append("package-lock.json")
    if CARGO_LOCK.is_file():
        files_to_stage.append("src-tauri/Cargo.lock")

    run(["git", "add", *files_to_stage])
    staged = run(["git", "diff", "--cached", "--name-only"]).stdout.strip()
    if staged:
        run(["git", "commit", "-m", f"release: {tag}\n\n{notes}"])

    run(["git", "tag", "-a", tag, "-m", notes])
    branch = run(["git", "rev-parse", "--abbrev-ref", "HEAD"]).stdout.strip() or "main"
    run(["git", "push", "origin", branch])
    run(["git", "push", "origin", tag])

    print(f"\nPushed {branch} and tag {tag} to origin.")
    print("GitHub Actions will now build Windows (NSIS) + Linux (AppImage & DEB) and publish latest.json:")
    print("  https://github.com/EjuneG/oto/actions")
    print(f"  https://github.com/EjuneG/oto/releases/tag/{tag}")


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        sys.exit(1)
