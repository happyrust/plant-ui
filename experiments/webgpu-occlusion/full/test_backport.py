"""Exercise the real Git patch parser on Windows-style source checkouts."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from backport import apply_patch


class Checkout(unittest.TestCase):
    def test_private_copy_applies_lf_and_crlf_and_preserves_input(self):
        for newline in [b"\n", b"\r\n"]:
            with self.subTest(newline=newline), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                target = root / "overlay"
                target.mkdir()
                source = target / "source.rs"
                source.write_bytes(b"old\n")
                patch = root / "input.patch"
                raw = newline.join([
                    b"diff --git a/source.rs b/source.rs",
                    b"--- a/source.rs", b"+++ b/source.rs",
                    b"@@ -1 +1 @@", b"-old", b"+new", b"",
                ])
                patch.write_bytes(raw)
                apply_patch(target, patch)
                self.assertEqual(source.read_bytes(), b"new\n")
                self.assertEqual(patch.read_bytes(), raw)
                with self.assertRaises(subprocess.CalledProcessError):
                    apply_patch(target, patch)
                self.assertEqual(source.read_bytes(), b"new\n")
