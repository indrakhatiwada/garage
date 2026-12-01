# NOTICE — isnet-general-use.onnx

`isnet-general-use.onnx` is the general-use IS-Net background-removal model
published by rembg as a release asset of **rembg v0.0.0**.

- **Source URL:** https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-general-use.onnx
- **Upstream model:** IS-Net by Xuebin Qin et al. — https://github.com/xuebinqin/DIS
- **Upstream code license:** Apache-2.0 (https://github.com/xuebinqin/DIS/blob/master/LICENSE)
- **rembg conversion / packaging license:** MIT (https://github.com/danielgatis/rembg/blob/main/LICENSE.txt)

## Integrity

- **MD5 (verified against the value published by rembg's `DisSession`):**
  `fc16ebd8b0c10d971d3513d564d01e29`
- **SHA-256 (computed locally):**
  `60920e99c45464f2ba57bee2ad08c919a52bbf852739e96947fbb4358c0d964a`

The downloaded file's MD5 was checked and matched the published value before it was
accepted.

## Why this file is vendored

This model is bundled with the application so that background removal runs entirely
offline. The app makes **no automatic network calls** to fetch it: only if a build
ships without the bundled file can the user explicitly choose to download this same
pinned asset, which is verified against the SHA-256 above before use.
