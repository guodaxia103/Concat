# SPDX-License-Identifier: AGPL-3.0-or-later
"""Mirror installed data for Concat. No API, authentication, uploads or script execution.

Optional --log arguments are chronological files of ONE session. They supply
candidate material ids, never an authoritative recipe. The logs, draft text,
account identifiers and remote URLs are not copied to the manifest.
"""
import argparse
import json
import os
import re
import shutil
from collections import Counter, defaultdict
from datetime import datetime
from pathlib import Path


def write(path, obj):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=1), encoding="utf-8")
    tmp.replace(path)


def mirror(src, dst):
    """Never remove a package just because the editor cleared its cache."""
    files = {}
    suffixes = {
        ".otf", ".ttf", ".ttc", ".plist", ".png", ".jpg", ".jpeg", ".webp",
        ".json", ".zip", ".mp3", ".wav", ".ogg", ".aac", ".m4a", ".flac",
        ".mp4", ".svg", ".material", ".resources", ".project", ".obj",
        ".frag", ".vert", ".fs", ".vs", ".glsl", ".txt",
    }
    for folder in ("Fonts", "Packages"):
        for f in (src / folder).rglob("*"):
            if f.suffix.lower() not in suffixes or f.name == ".material-ready-v1.json":
                continue
            if f.is_symlink() or not f.is_file() or not f.resolve().is_relative_to(src):
                continue
            rel = f.relative_to(src)
            if not rel.parts[1].isdigit():
                continue
            p = dst / rel
            if not p.resolve().is_relative_to(dst):
                raise ValueError("Unexpected link in archive")
            size = f.stat().st_size
            if not p.is_file() or size != p.stat().st_size or f.stat().st_mtime_ns > p.stat().st_mtime_ns:
                p.parent.mkdir(parents=True, exist_ok=True)
                tmp = p.with_name(p.name + ".partial")
                shutil.copy2(f, tmp)
                if tmp.stat().st_size != size:
                    raise IOError("Package changed during sync")
                tmp.replace(p)
            files[str(rel)] = size
    return files


def candidates(logs):
    seen = set()
    evidence = defaultdict(Counter)
    code = ready = None
    for log in logs:
        with log.open(encoding="utf-8", errors="replace") as stream:
            for line in stream:
                if "[OneClickPackCache]" in line:
                    match = re.search(r"\bSEC\d+", line)
                    if "event=preflight" in line:
                        code, ready = match[0] if match else None, None
                    if "event=store result=succeeded" in line and match:
                        seen.add(match[0])
                        if code == match[0] and ready is None:
                            ready = datetime.fromisoformat(line[:23])
                if ready and ("EffectDataListener" in line or "TextCutHighlightStyleDiag" in line):
                    delay = (datetime.fromisoformat(line[:23]) - ready).total_seconds()
                    if 0 <= delay <= 1.6:
                        evidence[code].update(set(re.findall(r"\b605\d{6,}", line)))
    return seen, evidence


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--log", type=Path, action="append", default=[])
    parser.add_argument("--catalog", type=Path, default=Path.home() /
                        "Videos/Concat/开拍素材库 · P4/在线模板对照/catalog.json")
    args = parser.parse_args()
    base = Path(os.environ["LOCALAPPDATA"]) / "Meitu/Kaipai/UserData/Cache/Materials"
    if not base.is_dir():
        parser.error("Local KaiPai materials not found")
    private = Path(__file__).resolve().parents[2] / ".concat-local"
    out = Path(os.environ.get("CONCAT_KAIPAI_LIBRARY", private / "kaipai")).resolve()
    if out.is_relative_to(private):
        private.mkdir(exist_ok=True)
        (private / ".gitignore").write_text("*\n", encoding="ascii")
    if out.is_relative_to(base.resolve()):
        parser.error("Choose a destination outside the source cache")
    (out / "covers").mkdir(exist_ok=True, parents=True)
    files = mirror(base.resolve(), out / "Materials")
    path = out / "inventory.json"
    previous = json.loads(path.read_bytes()) if path.is_file() else []
    rows = {r["code"]: r for r in previous}
    if args.catalog.is_file():
        for t in json.loads(args.catalog.read_bytes())["templates"]:
            key = t["id"]
            if not re.fullmatch(r"SEC\d+", key):
                continue
            row = rows.setdefault(key, {"code": key, "name": t["name"]})
            cover = args.catalog.parent / "covers" / Path(t.get("cover") or "").name
            if cover.is_file() and not cover.is_symlink() and cover.stat().st_size <= 12_000_000:
                shutil.copy2(cover, out / "covers" / cover.name)
                row.setdefault("cover", cover.name)
    seen, evidence = candidates(args.log)
    for code in sorted(seen):
        row = rows.setdefault(code, {"code": code, "name": code})
        row["stored"] = True
        matches = [k for k, _ in evidence[code].most_common()
                   if any((out / "Materials/Packages" / k).glob("*/ar/configuration.plist"))]
        if matches:
            row["candidate"] = matches
    write(path, sorted(rows.values(), key=lambda r: r["code"]))
    print(len(files), "files checked,", len(rows), "templates,", len(seen), "observed")


if __name__ == "__main__":
    main()
