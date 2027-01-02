#!/usr/bin/env python3
"""Extract a compact, reviewable recipe audit from a Kaipai draft and Concat project."""

from __future__ import annotations

import argparse
import collections
import json
from pathlib import Path


# Native file timebase, shared by all frame rates (concat-doc/src/time.rs).
TICKS_PER_SECOND = 705_600_000


def keyframes(value) -> int:
    if isinstance(value, dict):
        total = len(value.get("keys", []))
        return total + sum(keyframes(v) for k, v in value.items() if k != "keys")
    if isinstance(value, list):
        return sum(keyframes(v) for v in value)
    return 0


def kaipai_text(bubble: dict) -> str:
    pieces = bubble.get("bubbleFormula", {}).get("textPieceFormulas", [])
    return "".join(str(piece.get("text", "")) for piece in pieces)


def audit_kaipai(path: Path) -> dict:
    root = json.loads(path.read_text(encoding="utf-8"))
    timeline = root["timeline"]
    bubbles = []
    type_counts = collections.Counter()
    material_counts = collections.Counter()
    for bubble in timeline.get("bubbles", []):
        text = kaipai_text(bubble)
        formula = bubble.get("bubbleFormula", {})
        pieces = formula.get("textPieceFormulas", [])
        animations = [piece.get("animation", {}) for piece in pieces]
        opening = [a.get("openingAnimation", {}) for a in animations]
        ending = [a.get("endingAnimation", {}) for a in animations]
        type_value = bubble.get("type")
        material = str(bubble.get("materialID", ""))
        type_counts[str(type_value)] += 1
        material_counts[material] += 1
        subtitle_formula = bubble.get("subtitleFormula") or {}
        bubbles.append(
            {
                "startMs": bubble.get("startTime", 0),
                "endMs": bubble.get("endTime", 0),
                "type": type_value,
                "text": text,
                "materialId": material,
                "relativeCenter": [formula.get("relativeCenterX"), formula.get("relativeCenterY")],
                "fontNames": sorted({str(piece.get("fontName", "")) for piece in pieces if piece.get("fontName")}),
                "textColors": sorted({str(piece.get("textColor", "")) for piece in pieces if piece.get("textColor")}),
                "strokeColors": sorted({str(piece.get("strokeColor", "")) for piece in pieces if piece.get("strokeColor")}),
                "subtitleFormulaIds": [str(subtitle_formula["formulaID"])] if subtitle_formula.get("formulaID") else [],
                "highlightCount": len(bubble.get("highlightRangeItems", [])),
                "openingAnimationIds": sorted(
                    {str(a.get("materialId")) for a in opening if a.get("materialId") not in (None, 0, -1, "-1")}
                ),
                "openingAnimationDurations": sorted({int(a.get("duration", 0)) for a in opening}),
                "endingAnimationIds": sorted(
                    {str(a.get("materialId")) for a in ending if a.get("materialId") not in (None, 0, -1, "-1")}
                ),
            }
        )
    scenes = [
        {
            "startMs": scene.get("startTime", 0),
            "endMs": scene.get("endTime", 0),
            "sceneId": str(scene.get("sceneId", "")),
            "effectId": str(scene.get("effectID", "")),
            "mediaIndex": scene.get("mediaIndex"),
            "mediaIndexEnd": scene.get("mediaIndexOfEndPos"),
            "actionRange": scene.get("actionRange"),
        }
        for scene in timeline.get("scenes", [])
    ]
    return {
        "draft": str(path),
        "identifier": timeline.get("formulaModel", {}).get("identifier"),
        "canvas": timeline.get("size"),
        "baseCanvas": timeline.get("baseCanvasSize"),
        "durationMs": max((m.get("endTime", 0) for m in timeline.get("medias", [])), default=0),
        "typeCounts": dict(type_counts),
        "materialCounts": dict(material_counts),
        "bubbles": bubbles,
        "scenes": scenes,
    }


def audit_concat(path: Path) -> dict:
    root = json.loads(path.read_text(encoding="utf-8"))
    sequences = root["sequences"]
    current = root.get("view", {}).get("showing")
    if current is None and len(sequences) == 1:
        current = next(iter(sequences))
    if current not in sequences:
        raise ValueError("Select a timeline before auditing the project")
    sequence = sequences[current]
    items = []
    lanes = root.get("lanes", {})
    for item_id, item in root.get("items", {}).items():
        lane = lanes.get(item.get("lane"), {})
        if lane.get("sequence") != current:
            continue
        content = item.get("content", {})
        title = content.get("title")
        effects = item.get("effects", [])
        cut_in = item.get("cut_in")
        picture = item.get("picture", {})
        items.append(
            {
                "id": item_id,
                "name": item.get("name"),
                "lane": item.get("lane"),
                "laneOrder": lane.get("order"),
                "startSeconds": item.get("start", 0) / TICKS_PER_SECOND,
                "endSeconds": (item.get("start", 0) + item.get("len", 0)) / TICKS_PER_SECOND,
                "text": title.get("content") if title else None,
                "font": title.get("font_family") if title else None,
                "offset": [picture.get("offset_x"), picture.get("offset_y")],
                "keyframes": keyframes(picture),
                "effects": [effect.get("id") for effect in effects],
                "effectPackages": [effect.get("package") for effect in effects],
                "transitionPackage": (cut_in or {}).get("effect", {}).get("package"),
                "transition": (cut_in or {}).get("effect", {}).get("id"),
            }
        )
    return {
        "project": str(path),
        "sequence": current,
        "template": sequence.get("concat_kaipai_pack_v1", {}).get("style"),
        "canvas": sequence.get("frame"),
        "items": items,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--draft", type=Path, required=True)
    parser.add_argument("--project", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = {"kaipai": audit_kaipai(args.draft), "concat": audit_concat(args.project)}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps({"kaipaiBubbles": len(result["kaipai"]["bubbles"]), "concatItems": len(result["concat"]["items"]), "output": str(args.output)}, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
