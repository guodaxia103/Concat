# SPDX-License-Identifier: AGPL-3.0-or-later
"""Offline tests. Run with python -B -m unittest discover -s scripts/kaipai."""
import hashlib
import tempfile
import unittest
from pathlib import Path

from archive import apply_observations, apply_sections, cached_covers, candidates, preview_covers


class ArchiveTests(unittest.TestCase):
    def test_missing_and_zero_scene_counts_are_distinct(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            rows = {"SEC0001": {}, "SEC0002": {}}
            (root / "模板对照.csv").write_text(
                "模板编号,场景数,人像后气泡数,含高亮范围的气泡数\nSEC0001,0,0,1\nSEC0002,,1,0\n",
                encoding="utf-8-sig")
            (root / "字幕布局.csv").write_text(
                "模板编号,字幕样式,可见块数,场景内,中心X前三项 (次数),中心Y前三项 (次数),缩放前三项 (次数)\n"
                "SEC0001,STM0001,5,0,0.50 (5),0.79 (4) / 0.62 (1),1.20 (5)\n", encoding="utf8")
            apply_observations(rows, root)
            self.assertEqual(rows["SEC0001"]["scenes"], 0)
            self.assertEqual(rows["SEC0001"]["roles"][0]["y"], .79)
            self.assertNotIn("scenes", rows["SEC0002"])

    def test_switch_boundaries_and_previous_template_save(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "session.log"
            events = [
                "[OneClickPackCache] event=preflight key=SEC0001",
                "executor-add-track-success type=BACKGROUND start=0 duration=30000",
                "executor-add-track-success type=SOUND start=620 duration=320",
                "behindHuman counts bubble=4",
                "load /Packages/604000528/data",
                "[OneClickPackCache] event=store result=succeeded key=SEC0002",
                "[OneClickPackCache] event=store result=succeeded key=SEC0001",
                "EffectDataListener text=605095077",
                "executor-add-track-success type=SOUND start=4000 duration=100",
                "[OneClickPackCache] event=preflight key=SEC0003",
                "load /Packages/613000999/path",
            ]
            path.write_text("\n".join(
                f"2026-01-01 00:00:00.00{i} {event}" for i, event in enumerate(events)
            ), encoding="utf-8")
            _, styles, records = candidates([path])
            self.assertEqual(records, {"SEC0001": {
                "beats": [[620, 320]], "effects": ["604000528"], "behind": 4
            }})
            self.assertEqual(list(styles["SEC0001"]), ["605095077"])

    def test_native_poster_takes_precedence(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            dest = base / "covers"
            dest.mkdir()
            for code in ["SEC0001", "SEC0002"]:
                (base / f"{code}.png").write_bytes(bytes.fromhex("89504e470d0a1a0a") + b"test")
            rows = {"SEC0001": {"cover": "original.png"}, "SEC0002": {"cover": ""},
                    "SEC0003": {}, "../SEC0001": {}}
            preview_covers(rows, base, dest)
            self.assertEqual(rows["SEC0001"], {"cover": "original.png"})
            self.assertEqual(rows["SEC0002"]["coverSource"], "concat-preview")
            self.assertEqual([p.name for p in dest.iterdir()], ["concat-preview-SEC0002.png"])

    def test_sections_preserve_original_names_and_exclude_favorites(self):
        rows = {"SEC0001": {"name": "Native"}, "SEC0002": {"name": "SEC0002"}}
        apply_sections(rows, {
            "inferredNames": {"SEC0001": "Wrong", "SEC0002": "Matched"},
            "groups": {"收藏": ["SEC0001"], "热门": ["SEC0002", "SEC0001"], "双语": ["SEC0002"]},
        })
        self.assertEqual(rows["SEC0001"]["name"], "Native")
        self.assertEqual(rows["SEC0001"]["categories"], ["热门"])
        self.assertEqual(rows["SEC0002"]["name"], "Matched")
        self.assertEqual(rows["SEC0002"]["hot_rank"], 0)
        self.assertEqual(rows["SEC0002"]["categories"], ["热门", "双语"])
        self.assertEqual(rows["SEC0001"]["category_ranks"], {"热门": 1})
        self.assertEqual(rows["SEC0002"]["category_ranks"], {"热门": 0, "双语": 0})

    def test_cache_match_uses_bytes_and_only_replaces_fallbacks(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            dest = base / "covers"
            dest.mkdir()
            data = bytes.fromhex("89504e470d0a1a0a") + b"poster"
            (base / "other.img").write_bytes(data[:-1] + b"x")
            digest = hashlib.sha256(data).hexdigest()
            entry = {"size": len(data), "sha256": digest}
            rows = {"SEC0001": {"cover": "preview", "coverSource": "concat-preview"},
                    "SEC0002": {"cover": "catalog.png"}}
            manifest = dict.fromkeys(rows, entry)
            cached_covers(rows, base, dest, manifest)
            self.assertEqual(rows["SEC0001"]["cover"], "preview")
            (base / "renamed.img").write_bytes(data)
            cached_covers(rows, base, dest, manifest)
            self.assertEqual(rows["SEC0002"], {"cover": "catalog.png"})
            self.assertEqual(rows["SEC0001"]["coverSource"], "kaipai-cache")
            self.assertEqual((dest / rows["SEC0001"]["cover"]).read_bytes(), data)
