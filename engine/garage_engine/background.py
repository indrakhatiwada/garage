"""Local background removal using a bundled ONNX segmentation model.

No downloader lives here: the weight file ships with the engine, so inference
never opens a socket. The pipeline follows rembg's IS-Net general-use session,
reimplemented directly on onnxruntime so the app does not import rembg (which
fetches models at runtime).
"""

from __future__ import annotations

import io
import os
import sys
import threading
from functools import lru_cache
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image

from .img import _open, _out_path
from .ops import Ctx

_SIZE = (1024, 1024)
_MEAN = (0.5, 0.5, 0.5)
_STD = (1.0, 1.0, 1.0)
_MODEL = "isnet-general-use.onnx"
_SESSION_LOCK = threading.Lock()


def _candidates() -> list[Path]:
    """Every place a source checkout or a frozen bundle may keep the model."""
    here = Path(__file__).resolve().parent
    paths = [here.parent / "models" / _MODEL]
    override = os.environ.get("GARAGE_MODEL_DIR")
    if override:
        paths.insert(0, Path(override) / _MODEL)
    bundle = getattr(sys, "_MEIPASS", None)
    if bundle:
        root = Path(bundle)
        paths += [
            root / "models" / _MODEL,
            root / "garage_engine" / "models" / _MODEL,
            # PyInstaller 6 makes _MEIPASS the _internal folder, but some
            # versions/layouts point it at the bundle root instead.
            root / "_internal" / "models" / _MODEL,
        ]
    exe = Path(sys.executable).resolve().parent
    paths += [
        exe / "_internal" / "models" / _MODEL,
        exe / "models" / _MODEL,
        exe.parent / "models" / _MODEL,
    ]
    return paths


def model_path() -> Path | None:
    """Find the vendored model in a source checkout or a frozen one-dir bundle."""
    for path in _candidates():
        if path.is_file():
            return path
    return None


def _windows_dlls() -> str:
    """Load the bundled x64 DLLs before onnxruntime's extension module.

    A frozen one-dir bundle carries its own python312/VC runtime DLLs, but
    Windows may otherwise resolve a different (wrong-architecture) copy from
    the system search path. Preloading by absolute path pins the loaded
    modules; the returned notes also make CI failures diagnosable.
    """
    if os.name != "nt":
        return ""
    import ctypes

    roots: list[Path] = []
    bundle = getattr(sys, "_MEIPASS", None)
    if bundle:
        roots += [
            Path(bundle),
            Path(bundle) / "onnxruntime" / "capi",
            Path(bundle) / "_internal",
            Path(bundle) / "_internal" / "onnxruntime" / "capi",
        ]
    exe = Path(sys.executable).resolve().parent
    roots += [exe, exe / "_internal", exe / "_internal" / "onnxruntime" / "capi"]
    names = (
        "python312.dll",
        "msvcp140.dll",
        "MSVCP140_1.dll",
        "vcruntime140.dll",
        "vcruntime140_1.dll",
        "dbghelp.dll",
        "onnxruntime.dll",
        "onnxruntime_providers_shared.dll",
    )
    notes: list[str] = []
    for root in dict.fromkeys(roots):
        if not root.is_dir():
            continue
        try:
            os.add_dll_directory(str(root))
        except Exception:  # noqa: BLE001 - older Windows or odd paths
            pass
        for name in names:
            path = root / name
            if not path.is_file():
                continue
            try:
                ctypes.WinDLL(str(path))
                notes.append(f"loaded {name}")
            except Exception as exc:  # noqa: BLE001 - record the failing DLL
                notes.append(f"{name}: {type(exc).__name__}: {exc}")
    return "; ".join(dict.fromkeys(notes))


@lru_cache(maxsize=1)
def _runtime() -> tuple[bool, str]:
    """Importing onnxruntime is what proves the native provider DLLs loaded."""
    try:
        try:
            dll_notes = _windows_dlls()
        except Exception as exc:  # noqa: BLE001 - diagnostics must not hide the real error
            dll_notes = f"DLL diagnostics failed: {exc}"
        import onnxruntime  # noqa: F401
    except Exception as exc:  # noqa: BLE001 - a missing DLL is not always ImportError
        return False, f"ONNX runtime failed to load: {type(exc).__name__}: {exc}. DLLs: {dll_notes or 'none'}"
    return True, ""


def runtime_available() -> bool:
    return _runtime()[0]


@lru_cache(maxsize=1)
def available() -> bool:
    runtime_ok, _ = _runtime()
    return runtime_ok and model_path() is not None


def status() -> dict[str, object]:
    """Report capability and the reason it is unavailable, for ping and CI."""
    runtime_ok, detail = _runtime()
    path = model_path()
    model_ok = path is not None
    if not runtime_ok:
        reason = detail
    elif not model_ok:
        reason = "segmentation model file not found"
        print(
            "[background] model not found; looked in: "
            + ", ".join(str(candidate) for candidate in _candidates()),
            file=sys.stderr,
        )
    else:
        reason = "ok"
    return {
        "background": runtime_ok and model_ok,
        "background_runtime": runtime_ok,
        "background_model": model_ok,
        "background_detail": reason,
    }


@lru_cache(maxsize=1)
def _session():  # type: ignore[no-untyped-def]
    import onnxruntime as ort

    path = model_path()
    if path is None:
        raise FileNotFoundError("bundled segmentation model is missing")
    options = ort.SessionOptions()
    options.intra_op_num_threads = max(1, min(4, os.cpu_count() or 1))
    with _SESSION_LOCK:
        return ort.InferenceSession(
            str(path), sess_options=options, providers=["CPUExecutionProvider"]
        )


def _alpha(im: Image.Image) -> Image.Image:
    """Return a full-size, single-channel cutout mask."""
    session = _session()
    small = im.convert("RGB").resize(_SIZE, Image.Resampling.LANCZOS)
    pixels = np.asarray(small, dtype=np.float32)
    pixels /= max(float(pixels.max()), 1e-6)
    tensor = np.zeros((_SIZE[1], _SIZE[0], 3), dtype=np.float32)
    for channel, (mean, std) in enumerate(zip(_MEAN, _STD)):
        tensor[:, :, channel] = (pixels[:, :, channel] - mean) / std
    tensor = tensor.transpose((2, 0, 1))
    feed = {session.get_inputs()[0].name: np.expand_dims(tensor, 0).astype(np.float32)}
    prediction = session.run(None, feed)[0][:, 0, :, :]
    high, low = float(prediction.max()), float(prediction.min())
    prediction = (prediction - low) / (high - low) if high > low else np.zeros_like(prediction)
    mask = Image.fromarray(
        (np.squeeze(prediction) * 255).astype(np.uint8), mode="L"
    ).resize(im.size, Image.Resampling.LANCZOS)

    # A fixed, gentle clamp removes faint halos without exposing edge controls.
    values = np.asarray(mask, dtype=np.float32) / 255.0
    values = np.clip((values - 0.06) / 0.88, 0.0, 1.0)
    return Image.fromarray((values * 255).astype(np.uint8), mode="L")


def _cutout(im: Image.Image) -> Image.Image:
    rgba = im.convert("RGBA")
    rgba.putalpha(_alpha(im))
    rgba.info.clear()
    return rgba


def _png(im: Image.Image) -> bytes:
    data = io.BytesIO()
    im.save(data, "PNG", optimize=False, compress_level=6)
    return data.getvalue()


def _write(im: Image.Image, dst: str, data: bytes) -> None:
    os.makedirs(os.path.dirname(os.path.abspath(dst)), exist_ok=True)
    with open(dst, "wb") as handle:
        handle.write(data)


def cutout(ctx: Ctx, args: dict[str, Any]) -> dict[str, Any]:
    """Remove the background from one image and write a transparent PNG copy."""
    src = str(args["src"])
    dst = str(
        args.get("dst")
        or _out_path(src, str(args.get("out_dir") or ""), ".cutout", ".png")
    )
    ctx.step(10, "opening")
    with _open(src) as source:
        ctx.step(35, "segmenting")
        result = _cutout(source)
    ctx.step(80, "encoding")
    data = _png(result)
    _write(result, dst, data)
    ctx.step(100, "done")
    return {
        "src": src,
        "dst": dst,
        "bytes": len(data),
        "width": result.width,
        "height": result.height,
    }


def remove_background(ctx: Ctx, args: dict[str, Any]) -> dict[str, Any]:
    """Batch cutouts with shared settings; one bad file never stops the rest."""
    paths: list[str] = list(args.get("paths") or [])
    if not paths:
        raise ValueError("no input files")
    out_dir = str(args.get("out_dir") or "")
    results: list[dict[str, Any]] = []
    failures = 0
    for index, src in enumerate(paths):
        ctx.step(index / len(paths) * 100, os.path.basename(src))
        try:
            entry = cutout(ctx, {**args, "src": src, "out_dir": out_dir})
            results.append(entry)
        except Exception as exc:  # noqa: BLE001 - batches continue after failures
            failures += 1
            results.append({"src": src, "error": f"{type(exc).__name__}: {exc}"})
    ctx.step(100, "done")
    return {"files": results, "count": len(results), "failed": failures}


def preview(ctx: Ctx, args: dict[str, Any]) -> dict[str, Any]:
    """A bounded transparent PNG the native preview can display."""
    src = str(args["src"])
    dst = str(args["dst"])
    ctx.step(10, "opening")
    with _open(src) as source:
        ctx.step(40, "segmenting")
        result = _cutout(source)
        result.thumbnail((1600, 1600), Image.Resampling.LANCZOS)
    ctx.step(80, "encoding")
    data = _png(result)
    _write(result, dst, data)
    ctx.step(100, "ready")
    return {"dst": dst, "width": result.width, "height": result.height}
