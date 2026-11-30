# NOTICE — Tesseract traineddata

The `eng.traineddata` and `nep.traineddata` language model files bundled here are
sourced from the official `tesseract-ocr/tessdata` repository:

- **English (`eng.traineddata`):**
  https://raw.githubusercontent.com/tesseract-ocr/tessdata/main/eng.traineddata
- **Nepali (`nep.traineddata`):**
  https://raw.githubusercontent.com/tesseract-ocr/tessdata/main/nep.traineddata
- **Repository:** https://github.com/tesseract-ocr/tessdata
- **License:** Apache-2.0 (https://github.com/tesseract-ocr/tessdata/blob/main/LICENSE)

## Integrity (SHA-256, computed locally)

| File | SHA-256 |
| --- | --- |
| `eng.traineddata` | `daa0c97d651c19fba3b25e81317cd697e9908c8208090c94c3905381c23fc047` |
| `nep.traineddata` | `c3146ef0259961d5a65339bdb91dccb51991acee3c8ae456e4cf750345051eb6` |

## Why these files are bundled

These traineddata files are packaged with the application so OCR works fully offline,
with no runtime network calls to fetch language data.
