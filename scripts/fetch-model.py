#!/usr/bin/env python3
"""Fetch the pinned background-removal model for a build, once.

The app never downloads anything at runtime. This script is called by the
build scripts and CI so a fresh checkout can package the model offline.
"""
from __future__ import annotations

import hashlib
import shutil
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEST = ROOT / "engine" / "models" / "isnet-general-use.onnx"
URL = (
    "https://github.com/danielgatis/rembg/releases/download/"
    "v0.0.0/isnet-general-use.onnx"
)
EXPECTED_SHA256 = "60920e99c45464f2ba57bee2ad08c919a52bbf852739e96947fbb4358c0d964a"


def digest(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def main() -> int:
    if DEST.is_file():
        actual = digest(DEST)
        if actual == EXPECTED_SHA256:
            print(f"Model already present: {DEST}")
            return 0
        print(f"Existing model checksum mismatch ({actual}); refetching", file=sys.stderr)
        DEST.unlink()

    DEST.parent.mkdir(parents=True, exist_ok=True)
    staged = DEST.with_suffix(".download")
    print(f"Fetching {URL}")
    request = urllib.request.Request(URL, headers={"User-Agent": "garage-build/1.0"})
    try:
        with urllib.request.urlopen(request, timeout=180) as response, staged.open("wb") as handle:
            shutil.copyfileobj(response, handle)
    except Exception as exc:  # noqa: BLE001 - surface a clear build failure
        staged.unlink(missing_ok=True)
        print(f"Could not fetch the model: {exc}", file=sys.stderr)
        return 1

    actual = digest(staged)
    if actual != EXPECTED_SHA256:
        staged.unlink(missing_ok=True)
        print(f"Model checksum mismatch: expected {EXPECTED_SHA256}, got {actual}", file=sys.stderr)
        return 1
    staged.replace(DEST)
    print(f"Model ready: {DEST}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
