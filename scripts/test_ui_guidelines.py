"""Regression checks for the incremental UI style guard."""
import runpy
import unittest
from pathlib import Path

checker = runpy.run_path(str(Path(__file__).with_name("check-ui-guidelines.py")))
violations = checker["violations"]


class StyleGuard(unittest.TestCase):
    def test_diff_uses_new_side_line_numbers_and_ignores_history(self):
        diff = """diff --git a/x.rs b/x.rs
--- a/x.rs
+++ b/x.rs
@@ -2 +2,2 @@
-Color32::BLACK
+let c = t.text_primary;
+let x = Color32::from_rgb(0,0,0);
@@ -20,0 +22 @@
+foo.size(12.);
diff --git a/y.rs b/y.rs
--- /dev/null
+++ b/y.rs
@@ -0,0 +1 @@
+let f = egui::FontId::monospace(12.);
"""
        found = [s.split(":")[:2] for entry in checker["added_lines"](diff) for s in violations(*entry)]
        self.assertEqual(found, [["x.rs", "3"], ["x.rs", "22"], ["y.rs", "1"]])

    def test_roles_transparency_comments_and_strings(self):
        for code in ["t.border", "Color32::TRANSPARENT", "Font::meta(d)", "rect.size()",
                     "// Color32::RED", 'let help = "Color32::WHITE";']:
            self.assertFalse(list(violations("page.rs", 12, code)))
        for path in checker["ROLE_FILES"]:
            self.assertFalse(list(violations(path, 3, "let c = Color32::WHITE;")))
        icon = "FontId::proportional(d.px(15.)),"
        self.assertFalse(list(violations(checker["ICON_FILE"], 5, icon)))
        self.assertTrue(list(violations("page.rs", 5, icon)))
        for literal in ["Color32::WHITE", "Color32::from_gray(60)", "FontId::new(size, font)",
                        "egui::Color32::from_rgba_unmultiplied(1, 2, 3, 4)", "label.size(d.px(10.))"]:
            self.assertTrue(list(violations("page.rs", 4, literal)))


if __name__ == "__main__":
    unittest.main()
