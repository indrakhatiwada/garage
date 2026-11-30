"""Background removal checks: PYTHONPATH=engine .venv/bin/python -m unittest discover -s tests -p test_background.py"""
import tempfile
import threading
import unittest
from pathlib import Path

from PIL import Image, ImageDraw

from garage_engine import background
from garage_engine.main import build_ops
from garage_engine.ops import Ctx


def ctx():
    return Ctx("background-test", lambda *_: None, lambda *_: None, threading.Event())


class BackgroundTests(unittest.TestCase):
    def _fixture(self, root: Path) -> Path:
        src = root / "subject.png"
        image = Image.new("RGB", (400, 300), (240, 240, 240))
        ImageDraw.Draw(image).ellipse((120, 60, 280, 240), fill=(200, 30, 30))
        image.save(src)
        return src

    @unittest.skipUnless(background.available(), "bundled segmentation model missing")
    def test_cutout_is_transparent_outside_the_subject(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            src = self._fixture(root)
            original = src.read_bytes()
            result = build_ops().lookup("image.background")(ctx(), {
                "paths": [str(src)], "out_dir": str(root / "out")
            })
            dst = Path(result["files"][0]["dst"])
            with Image.open(dst) as cut:
                self.assertEqual(cut.mode, "RGBA")
                self.assertEqual(cut.getpixel((200, 150))[:3], (200, 30, 30))
                self.assertGreater(cut.getpixel((200, 150))[3], 240)
                self.assertLess(cut.getpixel((5, 5))[3], 15)
            self.assertEqual(src.read_bytes(), original)

    @unittest.skipUnless(background.available(), "bundled segmentation model missing")
    def test_batch_continues_after_a_broken_file(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            good = self._fixture(root)
            broken = root / "broken.png"
            broken.write_bytes(b"not an image")
            result = background.remove_background(ctx(), {
                "paths": [str(broken), str(good)], "out_dir": str(root / "out")
            })
            self.assertEqual(result["count"], 2)
            self.assertEqual(result["failed"], 1)
            self.assertIn("error", result["files"][0])
            self.assertTrue(Path(result["files"][1]["dst"]).is_file())

    def test_output_name_never_overwrites_an_existing_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dst = root / "subject.cutout.png"
            dst.write_bytes(b"existing")
            chosen = background._out_path(str(root / "subject.png"), "", ".cutout", ".png")
            self.assertEqual(Path(chosen).name, "subject.cutout-1.png")


if __name__ == "__main__":
    unittest.main()
