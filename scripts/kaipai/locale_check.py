# SPDX-License-Identifier: AGPL-3.0-or-later
"""Read-only checks for the paired Rust strings used by the KaiPai shelf."""
import re
from pathlib import Path


STRING = r'"((?:[^"\\]|\\.)*)"'
ENTRY = re.compile(rf'{STRING}\s*=>\s*\(\s*{STRING}\s*,\s*{STRING}\s*,?\s*\)')
PLACE = re.compile(r'\{(0|[1-9][0-9]*)\}')


def _source(text: str) -> str:
    # Keep quoted URLs intact when removing comments.
    return re.sub(STRING + r'|//[^\n]*|/\*.*?\*/', lambda m: m.group(0) if m[1] is not None else "",
                  text, flags=re.DOTALL)


def _references(text: str) -> set[str]:
    keys = set(re.findall(r'"(kaipai\.[^"]*)"', text))
    keys.discard("kaipai.slint")  # Slint import
    keys.update(re.findall(r'(?:KaiPai\.tr|asset_text)\(\s*' + STRING, text))
    # The two format! calls take names from the page and built-in effect tables.
    # If a table changes shape, leave the unexpanded reference to fail the check.
    if "kaipai.{group}" in keys:
        rows = re.findall(r'\(\s*\d+\s*,\s*&\[(.*?)\]\[\.\.\]', text, re.DOTALL)
        groups = [group for row in rows for group in re.findall(STRING, row)]
        if groups:
            keys.remove("kaipai.{group}")
            keys.update("kaipai." + group for group in groups)
    if "kaipai.{key}" in keys:
        effects = re.findall(r'\(\s*"\d+"\s*,\s*"([^"]+)"\s*,\s*"[^"]+"\s*,\s*Action::', text)
        if effects:
            keys.remove("kaipai.{key}")
            keys.update("kaipai." + effect for effect in effects)
    return keys


def check_catalog(crate: Path) -> list[str]:
    table = crate / "src/studio/kaipai/locale.rs"
    source = _source(table.read_text(encoding="utf-8"))
    errors = []
    keys = set()
    for key, en, zh in ENTRY.findall(source):
        if not re.fullmatch(r"kaipai\.[a-z][a-zA-Z0-9]*", key):
            errors.append(f"invalid key {key!r}")
        if key in keys:
            errors.append(f"duplicate key {key}")
        keys.add(key)
        for lang, text in (("en", en), ("zh", zh)):
            if not text.strip():
                errors.append(f"{key}: empty {lang}")
            if re.search(r'[{}]', PLACE.sub("", text)):
                errors.append(f"{key}: invalid placeholder in {lang}")
        if sorted(PLACE.findall(en)) != sorted(PLACE.findall(zh)):
            errors.append(f"{key}: different placeholders in en and zh")
    if not keys:
        errors.append("no bilingual entries in locale.rs")
    for key in re.findall(STRING + r'\s*=>', ENTRY.sub("", source)):
        errors.append(f"{key}: expected an en/zh pair")

    used = set()
    for root, pattern in (("src", "*.rs"), ("ui", "*.slint")):
        for path in (crate / root).rglob(pattern):
            if path == table or path.name == "tests.rs" or "demo" in path.parts:
                continue
            text = path.read_text(encoding="utf-8")
            if "kaipai." in text or "KaiPai.tr" in text or "asset_text(" in text:
                used.update(_references(_source(text)))
    errors.extend(f"missing translation for {key}" for key in sorted(used - keys))
    return errors
