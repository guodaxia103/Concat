# SPDX-License-Identifier: AGPL-3.0-or-later
"""Refresh the official read-only template list and match local Concat imports.

Only public preview images are cached. No upload, task submission or quota
consumption. Keep this report outside version control, next to the sampler.
"""
import argparse
import hashlib
import json
import re
from html import escape
from pathlib import Path
from urllib.parse import urlsplit

import requests
from action_api_sdk import SkillClient


def options(schema, path=""):
    if schema.get("options_source"):
        yield path
    for name, child in schema.get("properties", {}).items():
        yield from options(child, f"{path}/{name}")


def preview(item, cache):
    url = item.get("url", "")
    parsed = urlsplit(url)
    if (item.get("type") != "image" or parsed.scheme != "https" or
            parsed.netloc != "action-public.meitudata.com" or parsed.query or parsed.fragment):
        return None
    key = hashlib.sha256(url.encode()).hexdigest()
    for ext in ["png", "jpg", "webp"]:
        path = cache / f"{key}.{ext}"
        if path.is_file():
            return path
    with requests.get(url, stream=True, timeout=(5, 20), allow_redirects=False) as response:
        if response.status_code != 200:
            return None
        data = bytearray()
        for part in response.iter_content(65536):
            data.extend(part)
            if len(data) > 8 * 1024 * 1024:
                return None
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        ext = "png"
    elif data.startswith(b"\xff\xd8\xff"):
        ext = "jpg"
    elif data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        ext = "webp"
    else:
        return None
    path = cache / f"{key}.{ext}"
    tmp = path.with_suffix(".part")
    tmp.write_bytes(data)
    tmp.replace(path)
    return path


def projects(directory):
    result = {}
    for file in sorted(directory.glob("*/kaipai-import.json")):
        if not (file.parent / "project.concat").is_file():
            continue
        try:
            key = json.loads(file.read_bytes()).get("template")
        except (OSError, ValueError, AttributeError):
            continue
        if isinstance(key, str) and re.fullmatch(r"SEC[0-9]+", key):
            result.setdefault(key, []).append(file.parent.name)
    return result


def render(rows):
    cards = []
    for row in rows:
        label = escape(row["name"])
        local = "<br>".join(map(escape, row["projects"]))
        image = (f'<img loading="lazy" alt="" src="{escape(row["cover"])}">'
                 if row["cover"] else '<div>无预览图</div>')
        status = local or "无匹配工程"
        cards.append(f'<article>{image}<b>{label}</b><small>{row["id"]}</small>{status}</article>')
    count = sum(row["published"] for row in rows)
    matched = sum(row["published"] and bool(row["projects"]) for row in rows)
    return f"""<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>开拍模板与 Concat 工程对照</title>
<style>
body{{background:#17171a;color:#eee;font:15px/1.5 system-ui;margin:4vw}}
main{{display:grid;gap:16px;grid-template-columns:repeat(auto-fill,minmax(170px,1fr))}}
article{{background:#242428;border-radius:10px;overflow:hidden;font-size:13px;color:#bbb;padding:10px}}
img,div{{width:100%;aspect-ratio:3/4;object-fit:contain;background:#18181b;border-radius:6px}}
b,small{{display:block;color:white;font-size:16px;margin-top:8px}}small{{color:#cdf745;font-size:13px}}
</style><h1>开拍模板与 Concat 工程对照</h1>
<p>接口列出 {count} 款，其中 {matched} 款匹配本地工程。另有 {len(rows)-count} 款仅见于本地。</p>
<p>按工程导入时记录的编号匹配。封面仅供识别，工程可能已换字幕或修改样式，不能代表完整模板包。</p>
<main>{''.join(cards)}</main></html>"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("projects", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    client = SkillClient()
    tasks = []
    for entry in client.get_task_catalog(refresh=True)["entries"]:
        code = entry["material_id"]
        schema = client.resolve_task(code).get("params_schema") or {}
        tasks.append(dict(id=code, name=entry["name"], optionFields=list(options(schema))))
    items = client.get_params_field_options("SKM0011", "/parameter/material_id")["items"]
    local = projects(args.projects)
    cache = args.output / "covers"
    cache.mkdir(parents=True, exist_ok=True)
    rows = []
    for item in items:
        code = item["value"]
        if not re.fullmatch(r"SEC[0-9]+", code):
            raise ValueError("Unexpected template ID")
        try:
            cover = preview(item.get("preview") or {}, cache)
        except requests.RequestException:
            cover = None
        rows.append(dict(id=code, name=item["label"], published=True,
                         cover="covers/" + cover.name if cover else None, projects=local.pop(code, [])))
    for code, names in local.items():
        rows.append(dict(id=code, name="仅本地工程", published=False, cover=None, projects=names))
    rows.sort(key=lambda row: not row["projects"])
    report = dict(tasks=tasks, templates=rows)
    (args.output / "catalog.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    (args.output / "index.html").write_text(render(rows), encoding="utf-8")
    print(json.dumps(tasks, ensure_ascii=False))
    print("Online:", len(items), "Covers:", sum(bool(r["cover"]) for r in rows),
          "Matched IDs:", [r["id"] for r in rows if r["published"] and r["projects"]])


if __name__ == "__main__":
    main()
