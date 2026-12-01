//! Opt-in download of the segmentation model for builds that shipped without it.
//!
//! Nothing here runs unless the user clicks the download button. Like the
//! updater, requests are HTTPS-only with manual GitHub redirects, and the file
//! is verified (size and SHA-256) before it is put in place. No image data is
//! uploaded; this is a one-way download of a public model file.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// The same pinned asset and checksum used by `scripts/fetch-model.py` at build time.
pub const MODEL_URL: &str = "https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-general-use.onnx";
pub const MODEL_SHA256: &str = "60920e99c45464f2ba57bee2ad08c919a52bbf852739e96947fbb4358c0d964a";
pub const MODEL_BYTES: u64 = 178_648_008;
pub const MODEL_NAME: &str = "isnet-general-use.onnx";

const MAX_REDIRECTS: usize = 5;
const READ_CHUNK: usize = 128 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Writable, per-user location that survives app updates and needs no admin rights.
fn data_root(is_windows: bool, get: impl Fn(&str) -> Option<String>) -> PathBuf {
    if is_windows {
        get("LOCALAPPDATA")
            .or_else(|| {
                get("USERPROFILE").map(|home| {
                    PathBuf::from(home).join("AppData").join("Local").to_string_lossy().into_owned()
                })
            })
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("AppData").join("Local"))
            .join("Garage")
    } else {
        get("XDG_DATA_HOME")
            .or_else(|| {
                get("HOME").map(|home| {
                    PathBuf::from(home).join(".local").join("share").to_string_lossy().into_owned()
                })
            })
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".local").join("share"))
            .join("garage")
    }
}

pub fn model_dir() -> PathBuf {
    // Same override the engine honours, so users can point both at one folder.
    if let Some(dir) = std::env::var_os("GARAGE_MODEL_DIR") {
        return PathBuf::from(dir);
    }
    data_root(cfg!(target_os = "windows"), |key| std::env::var(key).ok()).join("models")
}

pub fn model_path() -> PathBuf {
    model_dir().join(MODEL_NAME)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Could not read the model file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; READ_CHUNK];
    loop {
        let read = file.read(&mut buffer).map_err(|e| format!("Could not read the model file: {e}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn fetch(temp: &Path, on_progress: &impl Fn(f32, &str)) -> Result<(), String> {
    let mut current = MODEL_URL.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let response = crate::update::http_request_with_timeout(
            &current,
            "application/octet-stream, */*;q=0.1",
            DOWNLOAD_TIMEOUT,
        )?;
        if let Some(next) = crate::update::redirect_target(&response)? {
            current = next;
            continue;
        }
        let status = response.status();
        if status != 200 {
            return Err(format!("Model download returned HTTP {status}"));
        }
        let length = response
            .header("Content-Length")
            .and_then(|value| value.parse::<u64>().ok());
        if length.map(|n| n > MODEL_BYTES).unwrap_or(false) {
            return Err("The model download is larger than expected; nothing was installed".into());
        }

        on_progress(0.0, MODEL_DOWNLOAD_NOTE);
        let mut file = File::create(temp).map_err(|e| format!("Could not create the model file: {e}"))?;
        let mut reader = response.into_reader().take(MODEL_BYTES + 1);
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; READ_CHUNK];
        let mut total = 0u64;
        loop {
            let read = reader.read(&mut buffer).map_err(|e| format!("Download failed while reading: {e}"))?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > MODEL_BYTES {
                return Err("The model download is larger than expected; nothing was installed".into());
            }
            file.write_all(&buffer[..read])
                .map_err(|e| format!("Could not write the model file: {e}"))?;
            hasher.update(&buffer[..read]);
            let percent = match length.filter(|n| *n > 0) {
                Some(expected) => (total as f32 * 100.0 / expected as f32).min(100.0),
                None => (total as f32 * 100.0 / MODEL_BYTES as f32).min(99.0),
            };
            on_progress(percent, MODEL_DOWNLOAD_NOTE);
        }
        if total != MODEL_BYTES {
            return Err(format!("Unexpected model size ({total} bytes); nothing was installed"));
        }
        if format!("{:x}", hasher.finalize()) != MODEL_SHA256 {
            return Err("SHA-256 checksum mismatch; the model was not installed".into());
        }
        file.flush().map_err(|e| format!("Could not write the model file: {e}"))?;
        return Ok(());
    }
    Err("Too many redirects while downloading the model".into())
}

const MODEL_DOWNLOAD_NOTE: &str = "Downloading segmentation model";

/// Download the pinned model into the user data folder, then hand it to the
/// engine via `GARAGE_MODEL_DIR` on the next `ping`. Returns its final path.
pub fn download(on_progress: impl Fn(f32, &str)) -> Result<PathBuf, String> {
    download_to(&model_dir(), on_progress)
}

fn download_to(dir: &Path, on_progress: impl Fn(f32, &str)) -> Result<PathBuf, String> {
    let destination = dir.join(MODEL_NAME);
    if destination.is_file() && sha256_file(&destination).as_deref() == Ok(MODEL_SHA256) {
        return Ok(destination);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create the model folder: {e}"))?;
    let temp = dir.join(format!("{MODEL_NAME}.download"));
    match fetch(&temp, &on_progress) {
        Ok(()) => {
            // Replace only a fully verified file.
            if destination.exists() {
                std::fs::remove_file(&destination)
                    .map_err(|e| format!("Could not replace the old model file: {e}"))?;
            }
            std::fs::rename(&temp, &destination)
                .map_err(|e| format!("Could not install the model file: {e}"))?;
            Ok(destination)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&temp);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn vars<'a>(map: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let map: HashMap<&str, &str> = map.iter().copied().collect();
        move |key| map.get(key).map(|value| value.to_string())
    }

    #[test]
    fn windows_uses_local_app_data() {
        let root = data_root(true, vars(&[("LOCALAPPDATA", r"C:\Users\me\AppData\Local")]));
        assert_eq!(root, PathBuf::from(r"C:\Users\me\AppData\Local").join("Garage"));
    }

    #[test]
    fn linux_uses_xdg_then_home() {
        assert_eq!(
            data_root(false, vars(&[("XDG_DATA_HOME", "/data"), ("HOME", "/home/me")])),
            PathBuf::from("/data/garage")
        );
        assert_eq!(
            data_root(false, vars(&[("HOME", "/home/me")])),
            PathBuf::from("/home/me/.local/share/garage")
        );
    }

    #[test]
    fn pinned_url_is_on_the_github_allowlist() {
        assert!(crate::update::is_allowed_github_url(MODEL_URL));
        assert_eq!(MODEL_SHA256.len(), 64);
    }

    #[test]
    #[ignore = "downloads the pinned 171 MiB model; requires internet"]
    fn downloads_and_verifies_the_pinned_model() {
        let dir = std::env::temp_dir().join(format!("garage-model-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = download_to(&dir, |_, _| {}).expect("pinned model download should succeed");
        assert_eq!(path, dir.join(MODEL_NAME));
        assert_eq!(sha256_file(&path).unwrap(), MODEL_SHA256);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
