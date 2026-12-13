#!/usr/bin/env python3
"""Generate Tauri v2 updater latest.json from built Windows/Linux release artifacts."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import sys
import urllib.parse


def find_single(directory: Path, pattern: str) -> Path:
    matches = sorted(directory.rglob(pattern))
    if not matches:
        raise FileNotFoundError(f"No file matching {pattern!r} under {directory}")
    if len(matches) > 1:
        names = ", ".join(m.name for m in matches)
        raise RuntimeError(f"Expected 1 file matching {pattern!r}, found {len(matches)}: {names}")
    return matches[0]


def normalize_version(tag: str) -> tuple[str, str]:
    clean = tag.strip()
    if not clean:
        raise ValueError("Version tag cannot be empty")
    tag_name = clean if clean.startswith(("v", "V")) else f"v{clean}"
    semver = clean[1:] if clean.startswith(("v", "V")) else clean
    return tag_name, semver


def format_size(path: Path) -> str:
    size = path.stat().st_size
    if size >= 1024 * 1024:
        return f"{size / (1024 * 1024):.1f} MB"
    return f"{max(1, round(size / 1024))} KB"


def build_release_body(
    *,
    tag_name: str,
    repo: str,
    notes: str,
    win_exe: Path,
    linux_appimage: Path,
    deb_files: list[Path],
    prev_tag: str = "",
) -> str:
    clean_repo = repo.strip("/")
    base_download = f"https://github.com/{clean_repo}/releases/download/{tag_name}"

    def md_link(path: Path) -> str:
        url = f"{base_download}/{urllib.parse.quote(path.name)}"
        return f"[{path.name}]({url}) ({format_size(path)})"

    linux_links = [md_link(linux_appimage), *(md_link(deb) for deb in deb_files)]
    body_notes = notes.strip() or f"Oto {tag_name} 稳定版发布。"

    lines = [
        "## 下载安装",
        "",
        "| 平台 | 安装包 | 说明 |",
        "| --- | --- | --- |",
        f"| **Windows (x64)** | {md_link(win_exe)} | NSIS 安装包（内置 `yt-dlp`），支持应用内自动更新 |",
        f"| **Linux (x64)** | {' · '.join(linux_links)} | AppImage 支持应用内自动更新 |",
        "",
        "> 附件中的 `*.sig` 与 `latest.json` 为内置更新器签名与清单文件，无需手动下载。",
        "",
        "## 更新内容",
        "",
        body_notes,
    ]

    clean_prev = prev_tag.strip()
    if clean_prev and clean_prev != tag_name:
        lines.extend([
            "",
            f"**完整变更记录**：https://github.com/{clean_repo}/compare/{clean_prev}...{tag_name}",
        ])

    return "\n".join(lines) + "\n"


def build_manifest(
    *,
    tag: str,
    repo: str,
    notes: str,
    artifacts_dir: Path,
    pub_date: str | None = None,
    prev_tag: str = "",
) -> tuple[dict, list[Path], str]:
    tag_name, semver = normalize_version(tag)
    base_download = f"https://github.com/{repo.strip('/')}/releases/download/{tag_name}"

    win_exe = find_single(artifacts_dir, "*.exe")
    win_sig = Path(f"{win_exe}.sig")
    if not win_sig.is_file():
        raise FileNotFoundError(f"Missing Windows signature file: {win_sig}")

    linux_appimage = find_single(artifacts_dir, "*.AppImage")
    linux_sig = Path(f"{linux_appimage}.sig")
    if not linux_sig.is_file():
        raise FileNotFoundError(f"Missing Linux AppImage signature file: {linux_sig}")

    deb_files = sorted(artifacts_dir.rglob("*.deb"))

    timestamp = pub_date or datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    manifest = {
        "version": semver,
        "notes": notes.strip() or f"Oto {tag_name} stable release.",
        "pub_date": timestamp,
        "platforms": {
            "windows-x86_64": {
                "signature": win_sig.read_text(encoding="utf-8").strip(),
                "url": f"{base_download}/{urllib.parse.quote(win_exe.name)}",
            },
            "linux-x86_64": {
                "signature": linux_sig.read_text(encoding="utf-8").strip(),
                "url": f"{base_download}/{urllib.parse.quote(linux_appimage.name)}",
            },
        },
    }

    release_body = build_release_body(
        tag_name=tag_name,
        repo=repo,
        notes=notes,
        win_exe=win_exe,
        linux_appimage=linux_appimage,
        deb_files=deb_files,
        prev_tag=prev_tag,
    )

    upload_files = [win_exe, win_sig, linux_appimage, linux_sig, *deb_files]
    return manifest, upload_files, release_body


def main() -> None:
    parser = argparse.ArgumentParser(description="Build Tauri v2 latest.json for Oto release")
    parser.add_argument("--tag", required=True, help="Release tag, e.g. v2.1.0")
    parser.add_argument("--repo", default="EjuneG/oto", help="GitHub owner/repo")
    parser.add_argument("--artifacts-dir", required=True, help="Directory containing downloaded CI artifacts")
    parser.add_argument("--notes-file", default="", help="Optional path to release notes text file")
    parser.add_argument("--notes", default="", help="Inline release notes")
    parser.add_argument("--prev-tag", default="", help="Optional previous release tag for changelog diff link")
    parser.add_argument("--output", required=True, help="Output path for latest.json")
    parser.add_argument("--release-body-out", default="", help="Optional output path for formatted GitHub Release body")
    parser.add_argument("--list-uploads-out", default="", help="Optional file listing all release asset paths")
    args = parser.parse_args()

    notes = args.notes
    if args.notes_file:
        notes_path = Path(args.notes_file)
        if notes_path.is_file():
            notes = notes_path.read_text(encoding="utf-8")

    manifest, upload_files, release_body = build_manifest(
        tag=args.tag,
        repo=args.repo,
        notes=notes,
        artifacts_dir=Path(args.artifacts_dir),
        prev_tag=args.prev_tag,
    )

    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if args.release_body_out:
        body_path = Path(args.release_body_out)
        body_path.parent.mkdir(parents=True, exist_ok=True)
        body_path.write_text(release_body, encoding="utf-8")

    if args.list_uploads_out:
        list_path = Path(args.list_uploads_out)
        list_path.parent.mkdir(parents=True, exist_ok=True)
        all_assets = [*upload_files, out_path]
        list_path.write_text("\n".join(str(p.resolve()) for p in all_assets) + "\n", encoding="utf-8")

    print(f"Generated {out_path} for {args.tag} ({len(upload_files)} binary/signature assets)")


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        sys.exit(1)
