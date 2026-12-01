# Garage

A local-first desktop toolkit for PDFs, images, OCR, and Bikram Sambat dates. Files stay on your machine; no account or connection is needed.

![Garage](assets/screenshots/garage-app.png)

Compress, edit, and remove backgrounds from images, organize and convert PDFs, add watermarks or page numbers, protect or unlock PDFs, redact documents, clean up scans, and extract text with local OCR. Exports create new files.

## Setup

Requires Rust 1.85+, Python 3.11+, and GPUI system dependencies: Vulkan, Wayland/X11, and fontconfig on Linux. Windows builds require the MSVC Rust toolchain, Python 3.12+, and Visual Studio C++ Build Tools with the Windows SDK.

Install on Linux:

```bash
./scripts/install.sh
```

Build a portable Windows application from a developer PowerShell:

```powershell
./scripts/build-windows.ps1
```

Keep `Garage.exe` and the `garage-engine` folder together in the extracted output. Garage is a portable zip, not an installer — there is nothing to reinstall; if a feature is missing, use a complete release package or rebuild.

OCR language data (English and Nepali) and the IS-Net general-use background-removal model are bundled inside the `garage-engine` folder, so neither needs a download or a system install. If an unofficial or damaged build lacks the model, the Remove background page offers an opt-in download of the same pinned file from `https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-general-use.onnx`; it needs internet, is saved to your user data folder, and is verified with SHA-256 before use. Nothing is uploaded. A system `tesseract` is still used when available; `gs` remains optional for additional PDF compression.

Updates: Garage never contacts the network on its own. Click **Check for updates** in the title bar to request `https://api.github.com/repos/indrakhatiwada/garage/releases/latest` — the exact URL is shown in the button's tooltip and in the status text while the request runs. If a newer version exists, the button shows the asset and checksum URLs it will download before you click again. Downloads are verified with SHA-256 before install. Documents, images, OCR, and background removal never leave the machine.

## Development

```bash
python3 -m venv .venv
.venv/bin/pip install -e engine
.venv/bin/python scripts/fetch-model.py
cargo run
```

On Windows, use `.venv\Scripts\python.exe` and `.venv\Scripts\pip.exe` instead of the `.venv/bin/` paths.

## Tests

```bash
cargo test
PYTHONPATH=engine .venv/bin/python tests/smoke.py
PYTHONPATH=engine .venv/bin/python -m unittest discover -s tests -p 'test_*.py'

The offline assets are vendored in `engine/models/` and `engine/garage_engine/tessdata/`; their provenance and checksums are recorded in the adjacent `NOTICE.md` files.
```

## License

AGPL-3.0-or-later. The PDF engine uses PyMuPDF under the same license. See [LICENSE](LICENSE).
