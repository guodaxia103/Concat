# SPDX-License-Identifier: AGPL-3.0-or-later
"""Mirror installed data for Concat. No API, authentication, uploads or script execution.

Optional --log arguments are chronological files of ONE session. They supply
candidate material ids, never an authoritative recipe. The logs, draft text,
account identifiers and remote URLs are not copied to the manifest.
"""
import argparse
import csv
import hashlib
import json
import os
import re
import shutil
import tempfile
from collections import Counter, defaultdict
from datetime import datetime
from pathlib import Path


def write(path, obj):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=1), encoding="utf-8")
    tmp.replace(path)


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.digest()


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
            expected = digest(f)
            if not p.is_file() or size != p.stat().st_size or expected != digest(p):
                p.parent.mkdir(parents=True, exist_ok=True)
                with tempfile.NamedTemporaryFile(dir=p.parent, delete=False) as stage:
                    tmp = Path(stage.name)
                try:
                    shutil.copy2(f, tmp)
                    if tmp.stat().st_size != size or digest(tmp) != expected or digest(f) != expected:
                        raise IOError("Package changed during sync")
                    tmp.replace(p)
                finally:
                    tmp.unlink(missing_ok=True)
            files[str(rel)] = size
    return files


def candidates(logs):
    seen = set()
    evidence = defaultdict(Counter)
    code = ready = None
    observations = {}
    current = None
    for log in logs:
        with log.open(encoding="utf-8", errors="replace") as stream:
            for line in stream:
                if "[OneClickPackCache]" in line:
                    match = re.search(r"\bSEC[0-9]+", line)
                    if "event=preflight" in line:
                        code, ready = match[0] if match else None, None
                        current = {"beats": [], "effects": [], "behind": 0}
                    if "event=store result=succeeded" in line and match:
                        seen.add(match[0])
                        if code == match[0] and ready is None:
                            ready = datetime.fromisoformat(line[:23])
                            observations.setdefault(code, current)
                if code and current is not None and not ready:
                    if "executor-add-track-success" in line and "type=SOUND " in line:
                        cue = re.search(r" start=(\d+) duration=(\d+)", line)
                        if cue and len(current["beats"]) < 128:
                            current["beats"].append([int(cue[1]), int(cue[2])])
                    count = re.search(r"behindHuman counts bubble=(\d+)", line)
                    if count:
                        current["behind"] = max(current["behind"], int(count[1]))
                    for effect in re.findall(r"/Packages/((?:604|613)\d{6})/", line):
                        if effect not in current["effects"] and len(current["effects"]) < 32:
                            current["effects"].append(effect)
                if ready and ("EffectDataListener" in line or "TextCutHighlightStyleDiag" in line):
                    delay = (datetime.fromisoformat(line[:23]) - ready).total_seconds()
                    if 0 <= delay <= 1.6:
                        evidence[code].update(set(re.findall(r"\b605\d{6,}", line)))
    return seen, evidence, observations


def cached_covers(rows, directory, dest, manifest):
    """Restore verified desktop posters. Cache filenames and download order can change."""
    wanted = {entry["sha256"]: code for code, entry in manifest.items()
              if code in rows and (not rows[code].get("cover")
                                   or rows[code].get("coverSource") == "concat-preview")}
    if not wanted or not directory.is_dir() or directory.is_symlink():
        return
    sizes = {manifest[code]["size"] for code in wanted.values()}
    for source in directory.glob("*.img"):
        if source.is_symlink() or not source.is_file() or source.stat().st_size not in sizes:
            continue
        content = source.read_bytes()
        digest = hashlib.sha256(content).hexdigest()
        code = wanted.get(digest)
        if not code:
            continue
        animated = content[:4] == b"RIFF" and content[8:12] == b"WEBP"
        if not animated and not content.startswith(bytes.fromhex("89504e470d0a1a0a")):
            continue
        poster = dest / (digest + ".png")
        original = dest / (digest + ".webp") if animated else poster
        if any(p.is_symlink() or not p.resolve().is_relative_to(dest.resolve())
               for p in (poster, original)):
            raise ValueError("Unexpected link in covers")
        original.write_bytes(content)
        if animated:
            # Some desktop decoders cannot read animated WebP. Keep the source
            # and expose its unmodified first frame to the static image grid.
            try:
                from PIL import Image
            except ImportError:
                print(f"{code}: Pillow unavailable, keeping existing preview")
                continue
            with Image.open(original) as frames:
                frames.seek(0)
                frames.save(poster, format="PNG")
        rows[code].update(cover=poster.name, coverSource="kaipai-cache")
        del wanted[digest]
        if not wanted:
            break


def preview_covers(rows, directory, dest):
    """Use local Concat frame exports only when the original poster is absent."""
    directory = directory.resolve(strict=True)
    for code, row in rows.items():
        if row.get("cover") or not re.fullmatch(r"SEC[0-9]+", code):
            continue
        frame = directory / (code + ".png")
        if not frame.is_file() or frame.is_symlink() or not frame.resolve().is_relative_to(directory):
            continue
        if not 8 < frame.stat().st_size <= 12_000_000:
            continue
        with frame.open("rb") as stream:
            if stream.read(8) != bytes.fromhex("89504e470d0a1a0a"):
                continue
        name = "concat-preview-" + code + ".png"
        target = dest / name
        if target.is_symlink() or not target.resolve().is_relative_to(dest.resolve()):
            raise ValueError("Unexpected link in covers")
        shutil.copyfile(frame, target)
        row["cover"] = name
        row["coverSource"] = "concat-preview"


def apply_sections(rows, sections):
    """Merge local UI observations without guessing an entitlement or creating cards."""
    for code, name in sections.get("inferredNames", {}).items():
        if code in rows and rows[code]["name"] == code and isinstance(name, str) and 0 < len(name) <= 80:
            rows[code].update(name=name, nameSource="switch-order")
    for code, row in rows.items():
        tags = []
        row.pop("hot_rank", None)
        row["category_ranks"] = {}
        for label, codes in sections["groups"].items():
            if (isinstance(codes, list) and code in codes and 0 < len(label) <= 24
                    and label not in ("收藏", "全部", "我的", "更多", "网感模板")):
                tags.append(label)
                row["category_ranks"][label] = codes.index(code)
                if label == "热门":
                    row["hot_rank"] = codes.index(code)
        row["categories"] = tags


def apply_observations(rows, folder):
    """A missing measurement must not be interpreted as a measured zero."""
    for file in ("模板对照.csv", "字幕布局.csv"):
        path = folder / file
        if not path.is_file() or path.is_symlink() or path.stat().st_size > 2_000_000:
            continue
        roles = defaultdict(list)
        with path.open(encoding="utf-8-sig", newline="") as stream:
            for row in csv.DictReader(stream):
                code = row.get("模板编号")
                if code not in rows:
                    continue
                try:
                    if file == "模板对照.csv":
                        stats = {key: int(row[column]) for key, column in (
                            ("scenes", "场景数"), ("behind", "人像后气泡数"),
                            ("highlights", "含高亮范围的气泡数"))}
                        if all(0 <= n <= 100000 for n in stats.values()):
                            rows[code].update(stats)
                        continue
                    x, y, zoom = (float(row[k].split()[0]) for k in (
                        "中心X前三项 (次数)", "中心Y前三项 (次数)", "缩放前三项 (次数)"))
                    count, scene = int(row["可见块数"]), int(row["场景内"])
                    stm = row["字幕样式"]
                    if (0 <= x <= 1 and 0 <= y <= 1 and 0 < zoom <= 10
                            and 0 <= scene <= count and count > 0 and re.fullmatch(r"STM[0-9]+", stm)):
                        roles[code].append(dict(stm=stm, count=count, scene=scene, x=x, y=y, zoom=zoom))
                except (KeyError, IndexError, TypeError, ValueError, AttributeError):
                    continue
        for code, values in roles.items():
            rows[code]["roles"] = values


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--observations", type=Path, default=Path.home() /
                        "Videos/Concat/P5 · 开拍包装分析")
    parser.add_argument("--sections", type=Path, help="Local category and SEC mapping")
    parser.add_argument("--previews", type=Path, help="Local SECxxxx.png frame exports")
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
            if not re.fullmatch(r"SEC[0-9]+", key):
                continue
            row = rows.setdefault(key, {"code": key, "name": t["name"]})
            if row.get("nameSource") == "switch-order" and t.get("name"):
                row.update(name=t["name"], nameSource="catalog")
            cover = args.catalog.parent / "covers" / Path(t.get("cover") or "").name
            if cover.is_file() and not cover.is_symlink() and cover.stat().st_size <= 12_000_000:
                shutil.copy2(cover, out / "covers" / cover.name)
                if not row.get("cover") or row.get("coverSource") in ("concat-preview", "kaipai-cache"):
                    row["cover"] = cover.name
                    row.pop("coverSource", None)
    seen, evidence, observations = candidates(args.log)
    for code in sorted(seen):
        row = rows.setdefault(code, {"code": code, "name": code})
        row["stored"] = True
        row.update(observations.get(code, {}))
        matches = [k for k, _ in evidence[code].most_common()
                   if any((out / "Materials/Packages" / k).glob("*/ar/configuration.plist"))]
        if matches:
            row["candidate"] = matches
    apply_observations(rows, args.observations)
    sections = args.sections or out / "sections.json"
    if sections.is_file():
        if sections.is_symlink() or sections.stat().st_size > 2_000_000:
            parser.error("Invalid category mapping")
        apply_sections(rows, json.loads(sections.read_bytes()))
    manifest = Path(__file__).with_name("cover-digests.json")
    cached_covers(rows, base.parent / "Thumbnails/MaterialList", out / "covers",
                  json.loads(manifest.read_bytes()))
    if args.previews:
        preview_covers(rows, args.previews, out / "covers")
    write(path, sorted(rows.values(), key=lambda r: r["code"]))
    print(len(files), "files checked,", len(rows), "templates,", len(seen), "observed")


if __name__ == "__main__":
    main()
