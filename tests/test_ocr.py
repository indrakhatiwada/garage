"""Offline OCR checks: PYTHONPATH=engine .venv/bin/python -m unittest discover -s tests -p test_ocr.py"""
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import patch

from PIL import Image, ImageDraw, ImageFont

from garage_engine import ocr
from garage_engine.ops import Ctx


def ctx():
    return Ctx("ocr-test", lambda *_: None, lambda *_: None, threading.Event())


class OfflineOcrTests(unittest.TestCase):
    def test_bundled_language_data_is_detected_without_a_system_tesseract(self):
        with patch.object(ocr.shutil, "which", return_value=None):
            self.assertTrue(ocr.available())
            languages = ocr.languages()
        self.assertIn("eng", languages)
        self.assertIn("nep", languages)
        self.assertEqual(languages, sorted(languages))

    def test_builtin_ocr_reads_an_image_without_a_system_tesseract(self):
        with tempfile.TemporaryDirectory() as directory:
            src = Path(directory) / "scan.png"
            image = Image.new("RGB", (800, 200), "white")
            draw = ImageDraw.Draw(image)
            draw.text(
                (40, 50), "INVOICE 2082-08-06", fill="black",
                font=ImageFont.load_default(size=64),
            )
            image.save(src)
            with patch.object(ocr.shutil, "which", return_value=None):
                result = ocr.text(ctx(), {"src": str(src), "lang": "eng"})
        self.assertEqual(result["source"], "ocr")
        self.assertIn("INVOICE", result["text"])


if __name__ == "__main__":
    unittest.main()
