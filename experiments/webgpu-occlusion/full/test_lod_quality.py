import importlib.util
import unittest

AVAILABLE = all(importlib.util.find_spec(m) for m in ("numpy", "cv2"))
if AVAILABLE:
    import numpy as np
    from lod_quality import green, metrics, missing


@unittest.skipUnless(AVAILABLE, "Install NumPy and OpenCV for LOD image checks")
class Quality(unittest.TestCase):
    def test_small_disconnected_detail_is_counted_even_when_the_canvas_is_large(self):
        image = np.empty((702, 1258, 3), dtype=np.uint8)
        image[:] = (219, 230, 247)
        image[400:415, 502:610] = 100
        after = image.copy()
        image[482:484, 363:368] = 130
        r = metrics(image, after, "e3d")
        self.assertEqual((r["largestLost"], r["lostBeyond1"], r["above32"]), (10, 10, 10))
        self.assertAlmostEqual(r["worst32"], 1170 / 1024)
        self.assertEqual(r["addedBeyond1"], 0)

    def test_one_pixel_tolerance_does_not_hide_changes_in_color(self):
        mask = np.zeros((5, 5), dtype=bool)
        mask[2, 2] = True
        self.assertEqual(missing(mask, np.roll(mask, 1, axis=0)), (0, 0))
        self.assertEqual(missing(mask, np.roll(mask, 2, axis=0)), (1, 1))
        self.assertEqual(green(np.array([[[255, 0, 0], [0, 80, 40]]], np.uint8)), 40)

    def test_unusable_views_are_rejected(self):
        for shape in [(100, 100, 3), (702, 1258, 3)]:
            image = np.zeros(shape, dtype=np.uint8)
            with self.assertRaises(ValueError):
                metrics(image, image, "e3d")
