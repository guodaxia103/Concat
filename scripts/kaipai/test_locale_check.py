# SPDX-License-Identifier: AGPL-3.0-or-later
"""Run with python -B -m unittest discover -s scripts/kaipai."""
import tempfile
import unittest
from pathlib import Path

if __package__:
    from .locale_check import check_catalog
else:
    from locale_check import check_catalog


class CatalogTests(unittest.TestCase):
    def check(self, entries, rust="", slint=""):
        with tempfile.TemporaryDirectory() as folder:
            crate = Path(folder)
            module = crate / "src/studio/kaipai"
            module.mkdir(parents=True)
            (module / "locale.rs").write_text(entries, encoding="utf-8")
            (module / "mod.rs").write_text(rust, encoding="utf-8")
            (crate / "ui").mkdir()
            (crate / "ui/page.slint").write_text(slint, encoding="utf-8")
            return check_catalog(crate)

    def test_multiline_escaped_quotes_and_reordered_arguments(self):
        self.assertEqual([], self.check(r'''
            "kaipai.item" => (
                "See \"{0}\" at https://example.org/{1}",
                "在 {1} 查看 {0}",
            ),
        ''', slint='KaiPai.tr("kaipai.item"); // KaiPai.tr("kaipai.comment")'))

    def test_empty_duplicate_missing_and_malformed_placeholders(self):
        errors = self.check('''
            "kaipai.item" => ("Item {0}", "项目 {1}"),
            "kaipai.item" => ("Item", " "),
            "kaipai.single" => ("One",),
            "kaipai.bad" => ("See {name}", "查看 {name}"),
        ''')
        self.assertIn("kaipai.item: different placeholders in en and zh", errors)
        self.assertIn("kaipai.item: empty zh", errors)
        self.assertIn("duplicate key kaipai.item", errors)
        self.assertIn("kaipai.single: expected an en/zh pair", errors)
        self.assertIn("kaipai.bad: invalid placeholder in zh", errors)

    def test_missing_keys_in_rust_slint_and_dynamic_tables(self):
        errors = self.check('"kaipai.item" => ("Item", "项目"),', '''
            const FAILED: &str = "kaipai.failed";
            (1, &["item", "font"][..]),
            ("123", "push", "cut", Action::Push),
            asset_text(&format!("kaipai.{group}"));
            asset_text(&format!("kaipai.{key}"));
        ''', '''
            import { KaiPai } from "kaipai.slint";
            KaiPai.tr(show ? "kaipai.item" : "kaipai.empty");
        ''')
        self.assertEqual(errors, [f"missing translation for kaipai.{name}"
                                  for name in ("empty", "failed", "font", "push")])
