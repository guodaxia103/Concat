# SPDX-License-Identifier: AGPL-3.0-or-later
import json
import tempfile
import unittest
from pathlib import Path

from recipe_audit import audit_concat, audit_kaipai


class RecipeTests(unittest.TestCase):
    def test_visible_sequence_and_video_duration(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "project.concat"
            project = {
                "view": {"showing": "b"},
                "sequences": {"a": {}, "b": {"frame": {"height": 720}}},
                "lanes": {"x": {"sequence": "a"}, "y": {"sequence": "b"}},
                "items": {
                    "first": {"lane": "x"},
                    "second": {"lane": "y", "name": "取景.mov", "len": 1058400000},
                },
            }
            path.write_text(json.dumps(project), encoding="utf-8")
            result = audit_concat(path)
            self.assertEqual(result["canvas"]["height"], 720)
            item, = result["items"]
            self.assertEqual(item["name"], "取景.mov")
            path.write_text('{"timeline":{"medias":[{"endTime":1500}]}}', encoding="utf-8")
            self.assertEqual(item["endSeconds"] * 1000, audit_kaipai(path)["durationMs"])
