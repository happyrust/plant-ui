"""Validate full-workbench package inputs and actual loopback responses."""

import json
from pathlib import Path
import tempfile
import unittest

from run import check_mesh_requests, verify_snapshot
from snapshot import snapshot


class SnapshotTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.meshes = self.root / "in"
        self.meshes.mkdir()
        self.site = self.root / "site"
        self.rows = [{"insts": [{"geo_hash": "A"}, {"geo_hash": "B"}]}]
        for key in ("A", "B"):
            (self.meshes / (key + ".mesh")).write_bytes(key.encode())

    def page(self, number, **params):
        f = self.root / f"page-{number}.json"
        f.write_text(json.dumps(dict(items=self.rows, generation_root="g1", **params)))
        return f

    def test_paged_snapshot_counts_repeated_instances_and_preserves_mesh_identity(self):
        pages = [self.page(1, next_cursor="two"), self.page(2, next_cursor=None)]
        counts = snapshot(self.site, "dense", pages, self.meshes)
        self.assertEqual(counts, {"instances": 4, "unique": 2, "rows": 2})
        info = verify_snapshot(self.site, "dense")
        self.assertEqual(info["summary"], counts)
        (self.site / "assets/meshes/A.mesh").write_bytes(b"wrong")
        with self.assertRaises(ValueError):
            verify_snapshot(self.site, "dense")

    def test_reject_missing_repeated_or_inconsistent_pages(self):
        pages = [self.page(1, next_cursor="two", snapshot_epoch=1)]
        for values in (
            [],
            [self.page(2, complete=False)],
            [self.page(2, snapshot_epoch=2)],
            [pages[0], self.page(3)],
        ):
            with self.subTest(values=values), self.assertRaises(ValueError):
                snapshot(self.site, "bad", pages + values, self.meshes)

    def test_only_optional_coarse_meshes_may_be_missing(self):
        info = {"meshHash": {"A.mesh": "a", "B.mesh": "b"}}
        lines = [
            '"GET /assets/meshes/A.mesh HTTP/1.1" 200 -',
            '"GET /assets/meshes/B.mesh HTTP/1.1" 200 -',
            '"GET /api/v1/meshes/A.mesh?lod=1 HTTP/1.1" 404 -',
        ]
        log = self.root / "http.log"
        log.write_text("\n".join(lines))
        self.assertEqual(check_mesh_requests(self.root, info, 3), 1)
        for bad in (
            lines[1:],
            lines[:2] + [lines[2].replace("lod=1", "lod=0")],
            lines[:2] + [lines[2].replace("404", "500")],
            lines[:2] + [lines[2].replace("A.mesh", "C.mesh")],
            [lines[0], lines[0], lines[2]],
        ):
            log.write_text("\n".join(bad))
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                check_mesh_requests(self.root, info, 3)


if __name__ == "__main__":
    unittest.main()
