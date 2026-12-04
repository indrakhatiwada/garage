# -*- mode: python ; coding: utf-8 -*-
"""PyInstaller recipe for the Garage engine.

Produces a `garage-engine` folder containing the executable and its libraries.
OCR language data and the background-removal model are bundled and read from
disk; a system `tesseract` is still used when present, and `gs` remains an
optional system tool.
"""

from pathlib import Path
import sys

from PyInstaller.utils.hooks import collect_dynamic_libs

root = Path(SPECPATH).parent

# Stripping PE binaries can invalidate the bundled Python DLL on Windows
# ("Bad Image" at startup). Keep stripping enabled only on Unix builds.
strip_binaries = sys.platform != "win32"

# The official C2PA SDK loads a native library at runtime; PyInstaller does
# not discover it from the ctypes call, so stage it explicitly.
try:
    import c2pa as _c2pa

    _c2pa_libs = Path(_c2pa.__file__).parent / "libs"
    c2pa_binaries = [
        (str(p), str(Path("c2pa/libs") / p.parent.relative_to(_c2pa_libs)))
        for p in _c2pa_libs.rglob("*")
        if p.is_file() and p.suffix in (".so", ".dll", ".dylib")
    ]
except Exception:  # noqa: BLE001 - verification degrades to "unavailable"
    c2pa_binaries = []

# Offline model and OCR language data. Both are read from the bundle, never
# downloaded; keep the destination names in sync with background.py / ocr.py.
_models = root / "engine" / "models"
_model_file = _models / "isnet-general-use.onnx"
if not _model_file.is_file():
    raise FileNotFoundError(
        f"Background-removal model missing: {_model_file}. "
        "Run scripts/fetch-model.py before packaging."
    )
_tessdata = root / "engine" / "garage_engine" / "tessdata"
_datas = [(str(_models), "models")]
if _tessdata.is_dir():
    _datas.append((str(_tessdata), "tessdata"))

# onnxruntime's native provider DLLs / pyd files are loaded through ctypes;
# a bare hiddenimport is not enough on Windows, so stage them explicitly.
try:
    _onnxruntime_binaries = collect_dynamic_libs("onnxruntime")
except Exception:  # noqa: BLE001 - the upstream hook may already handle this
    _onnxruntime_binaries = []

a = Analysis(
    [str(root / "engine" / "run.py")],
    pathex=[str(root / "engine")],
    binaries=c2pa_binaries + _onnxruntime_binaries,
    datas=_datas,
    hiddenimports=[
        "c2pa",
        "pillow_heif",
        "pillow_avif",
        "PIL._tkinter_finder",
        "onnxruntime",
        "onnxruntime.capi.onnxruntime_pybind11_state",
    ],
    # Our hook trims PyMuPDF's unused layout models and development headers.
    hookspath=[str(root / "engine" / "hooks")],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[
        "tkinter",
        "matplotlib",
        "pytest",
        "setuptools",
        "pip",
        "IPython",
        "notebook",
    ],
    noarchive=False,
)

pyz = PYZ(a.pure)

# One-directory build: no ~75 MB archive is unpacked into /tmp on every
# launch, so the first job is not held up by PyInstaller's bootloader.
exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name="garage-engine",
    debug=False,
    bootloader_ignore_signals=False,
    strip=strip_binaries,
    upx=False,
    console=True,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=strip_binaries,
    upx=False,
    name="garage-engine",
)
