# SPDX-License-Identifier: AGPL-3.0-or-later
"""Build a local, editable sampler using the same native importer as the desktop.

Only local files are referenced. No package scripts are run. The inventory is
separate from the timeline: a package in the inventory may have no renderer.
"""
import argparse
import json
import plistlib
import subprocess
import sys
import tempfile
from pathlib import Path

from fontTools.ttLib import TTFont


def font_names(path):
    with TTFont(path, lazy=True) as font:
        return {name for idx in (1, 4, 6, 16) if (name := font["name"].getDebugName(idx))}


def rgba(value, default="#ffffffff"):
    try:
        opacity, r, g, b, a = map(int, value.split(","))
        return "#" + bytes([r, g, b, round(a * opacity / 100)]).hex()
    except (ValueError, AttributeError):
        return default


def text_lines(path, fonts):
    if path.stat().st_size > 2_000_000:
        return []
    document = plistlib.loads(path.read_bytes())
    parts = []
    for face in document[0].get("FacePart", []):
        for line in face.get("TextCommonStruct", {}).get("Lines", []):
            text = line.get("TextString") or "今天一起剪视频"
            part = dict(text=text[:64], fontID=fonts.get(line.get("FontLibrary"), "0"),
                        textColor=rgba(line.get("ORGBA")), isVertical=line.get("Horizontal") == 0,
                        isBold=bool(line.get("Bold")), isItalic=bool(line.get("Italic")))
            for layer in line.get("LayerStyleConfigs", []):
                for key in ("BackgroundColor", "Shadow", "Glow", "Stroke"):
                    style = layer.get(key + "Config", {})
                    if not style.get("Enable"):
                        continue
                    if key == "BackgroundColor":
                        part.update(showTextColorBackground=True,
                                    textBackgroundColor=rgba(style.get("ORGBA"), "#00000088"))
                    else:
                        part["show" + key] = True
                        part[key.lower() + "Color"] = rgba(style.get("ORGBA"), "#000000ff")
            parts.append(part)
    return parts[:16]


def inventory(root):
    packages = root / "Packages"
    fonts, names = {}, {}
    for file in sorted((root / "Fonts").glob("*/*/*")):
        if file.suffix.lower() not in (".otf", ".ttf") or not file.resolve().is_relative_to(root):
            continue
        key = file.parent.parent.name
        if key.isdecimal() and key not in fonts:
            aliases = font_names(file)
            fonts[key] = sorted(aliases)
            names.update(dict.fromkeys(aliases, key))

    records, styles, media = [], {}, []
    for base in sorted(packages.iterdir()):
        if not base.name.isdecimal() or not base.is_dir() or not base.resolve().is_relative_to(root):
            continue
        key = base.name
        files = [p for p in sorted(base.rglob("*")) if p.is_file() and p.resolve().is_relative_to(base)]
        sounds = [p for p in files if p.suffix.lower() in (".mp3", ".wav", ".aac", ".m4a")]
        kind = "audio" if sounds else {
            "603": "transition", "604": "scene", "605": "text", "606": "sticker",
            "610": "motion", "613": "canvas"
        }.get(key[:3], "other")
        record = dict(package=key, kind=kind, files=len(files), state="inventory-only")
        records.append(record)
        if kind == "text":
            config = next((p for p in files if p.parent.name == "ar" and p.name == "configuration.plist"), None)
            if config:
                try:
                    pieces = text_lines(config, names)
                except (ValueError, IndexError, TypeError, KeyError, plistlib.InvalidFileException):
                    pieces = []
                if pieces:
                    record["state"] = "editable-sample"
                    record["unresolvedFonts"] = sum(p["fontID"] == "0" for p in pieces)
                    styles[key] = pieces
        pictures = []
        if kind == "canvas":
            pictures = [p for p in files if p.name in ("169_00000.png", "916_00000.png")]
        elif kind == "sticker":
            pictures = [p for p in files if p.stem.endswith(("_00000", "_00006"))]
        elif kind == "scene":
            pictures = [p for p in files if p.suffix == ".png" and p.stem.endswith("_00000")]
        if sounds or pictures:
            record.update(state="media-references", references=len(sounds + pictures))
        for path in sounds + pictures:
            media.append(dict(id=str(len(media)), filePath=str(path), mediaType=1 if path in pictures else 3))
    return records, styles, fonts, media


def build(root, drafts):
    records, styles, fonts, media = inventory(root)
    source = {}
    templates = {}
    for path in sorted(drafts):
        timeline = json.loads((path / "draft").read_bytes())["timeline"]
        template = (timeline.get("formulaModel") or {}).get("identifier", "")
        templates[template] = templates.get(template, 0) + 1
        for bubble in timeline.get("bubbles", []):
            key = str(bubble.get("materialID"))
            if key not in styles or bubble.get("type") not in (1, 5, 6, 9, 12):
                continue
            if bubble.get("clipEnabled") is False or bubble.get("isBubbleShow") is False:
                continue
            motion = (bubble.get("animation") or {}).get("openingAnimation") or {}
            if key not in source or motion.get("materialId"):
                source[key] = bubble
    bubbles = []
    chapters = []

    def sample(kind, key, pieces, example=None):
        at = len(chapters) * 3000
        label = f"{kind}   /   {key}"
        chapters.append(dict(startMs=at, category=kind, id=key))
        bubbles.append(dict(itemId=f"label-{at}", type=6, startTime=at, endTime=at+3000,
                            bubbleFormula=dict(relativeCenterX=0.5, relativeCenterY=0.15,
                                               zoomScale=0.55, textPieceFormulas=[
                                                   dict(text=label, textColor="#b7ebcdff")])))
        example = example or {}
        event = dict(itemId=f"sample-{at}", type=example.get("type", 6), materialID=int(key) if kind != "字体" else 0,
                     startTime=at, endTime=at+3000, animation=example.get("animation"),
                     bubbleFormula=dict(relativeCenterX=0.5, relativeCenterY=0.54, zoomScale=1.,
                                        textPieceFormulas=pieces))
        bubbles.append(event)

    for key, pieces in styles.items():
        example = source.get(key, {})
        if example:
            actual = example["bubbleFormula"]["textPieceFormulas"]
            for part, default in zip(actual, pieces):
                if part.get("fontID") not in fonts and default["fontID"] in fonts:
                    part["fontID"] = default["fontID"]
            pieces = actual
        sample("字幕" if example.get("type") == 9 else "文字", key, pieces, example)
    for key in fonts:
        sample("字体", key, [dict(text="山海之间  你好世界  Aa 123", fontID=key, textColor="#ffffffff")])
    # Give each local animation a separate sample. Resolve support from
    # the actual converter's report below, not a second list of supported IDs.
    for record in records:
        key = record["package"]
        if record["kind"] == "motion":
            stage = "endingAnimation" if key == "610112496" else "openingAnimation"
            animation = {stage: dict(materialId=int(key), duration=650)}
            sample("文字动画", key, [dict(text="看见每一次变化", textColor="#ffffff")],
                   dict(animation=animation))
        elif record["kind"] == "sticker" and record.get("references"):
            sample("贴纸", key, [], dict(type=2))
    if not chapters:
        raise ValueError("No local font or text packages")
    # One stable dark canvas under the samples. Audio stays in the media bin.
    bg = next((m for m in media if "613063572" in Path(m["filePath"]).parts and
               Path(m["filePath"]).name == "169_00000.png"), None)
    clips = [dict(startTime=0, endTime=len(chapters)*3000, materialLibraryID=bg["id"])] if bg else []
    draft = dict(format="actionstudio.kpfTimeline", type="kpfTimelineDraft", schemaVersion=2,
                 app=dict(projectMaterials=media), timeline=dict(timelineVersion=3, size=dict(width=1920, height=1080),
                 medias=clips, bubbles=bubbles))
    return draft, dict(packages=records, fonts=fonts, samples=chapters, templateSnapshots=templates)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("materials", type=Path)
    parser.add_argument("importer", type=Path)
    parser.add_argument("destination", type=Path)
    parser.add_argument("draft", type=Path, nargs="*")
    args = parser.parse_args()
    draft, catalog = build(args.materials.resolve(), args.draft)
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / "draft"
        source.write_text(json.dumps(draft, ensure_ascii=False), encoding="utf-8")
        trial = json.loads(subprocess.check_output([str(args.importer.resolve()), tmp]))
        states = {item["source"]: item["status"] for item in trial["objects"]}
        for label in draft["timeline"]["bubbles"]:
            if not label["itemId"].startswith("label-"):
                continue
            text = label["bubbleFormula"]["textPieceFormulas"][0]
            status = states.get(label["itemId"].replace("label-", "sample-"))
            if text["text"].startswith("文字动画") and status != "editable-animated":
                text["text"] = text["text"].replace("文字动画", "仅静态预览")
        source.write_text(json.dumps(draft, ensure_ascii=False), encoding="utf-8")
        result = subprocess.run([str(args.importer.resolve()), tmp, str(args.destination.resolve()),
                                 "开拍素材库 · P4"], stdout=subprocess.PIPE, stderr=sys.stderr, check=True)
        project = Path(result.stdout.decode("utf-8").strip()).resolve()
        if project.parent != args.destination.resolve():
            raise ValueError("Unexpected project destination")
        report = json.loads((project / "kaipai-import.json").read_bytes())
        objects = {item["source"]: item for item in report["objects"]}
        index = {item["package"]: item for item in catalog["packages"]}
        for chapter in catalog["samples"]:
            entry = objects.get(f"sample-{chapter['startMs']}", {})
            chapter["status"] = entry.get("status", "missing")
            if chapter["category"] == "文字动画":
                state = "native-approximation" if chapter["status"] == "editable-animated" else "static-fallback"
                index[chapter["id"]]["state"] = state
            if chapter["category"] == "贴纸":
                index[chapter["id"]]["state"] = chapter["status"]
        catalog["resolvedFonts"] = report["fonts"]
        catalog["offline"] = [f["name"] for f in report["files"] if not f["online"]]
        (project / "kaipai-library.json").write_text(json.dumps(catalog, ensure_ascii=False, indent=2), encoding="utf-8")
        print(project)


if __name__ == "__main__":
    main()
