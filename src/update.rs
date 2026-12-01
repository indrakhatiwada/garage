//! Opt-in update checker and downloader.
//!
//! Together with `model`, this is one of the two opt-in network paths.
//! Nothing here runs unless `check()` or `download_and_install()` is called
//! explicitly, so a normal (offline) launch never opens a socket. The shared
//! HTTPS/redirect helpers below are also used by the model downloader.
//!
//! Security rules enforced here:
//! * HTTPS only, and redirects are handled manually against a small GitHub
//!   allowlist rather than followed by the HTTP client.
//! * The downloaded asset is verified against `SHA256SUMS` from the *same*
//!   release before any file is installed.
//! * Installers only overwrite the known Garage files; they never delete
//!   unrelated user data and never use `robocopy /MIR` or similar mirroring.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::process::Command;

use sha2::{Digest, Sha256};
use ureq::Agent;

/// The only URL contacted by a manual update check. Exposed so the UI can show
/// it before the request is made.
pub const CHECK_URL: &str =
    "https://api.github.com/repos/indrakhatiwada/garage/releases/latest";
const LATEST_URL: &str = CHECK_URL;
const USER_AGENT: &str = "garage-updater/1.0 (+https://github.com/indrakhatiwada/garage)";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const READ_CHUNK: usize = 64 * 1024;

static UNIQUE: AtomicU64 = AtomicU64::new(0);

/// A release that is newer than the running version and has a usable asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Version with any leading `v` removed, e.g. `0.2.5`.
    pub version: String,
    /// Full upstream tag, e.g. `v0.2.5`.
    pub tag: String,
    /// Name of the platform asset to download.
    pub asset_name: String,
    /// `browser_download_url` of that asset.
    pub asset_url: String,
    /// `browser_download_url` of the release's `SHA256SUMS` file.
    pub checksum_url: String,
}

/// What happened after a verified download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// The running process can exit; the update is already in place and will
    /// (on Windows) relaunch itself.
    Installed,
    /// No safe automatic install was possible; the verified asset is kept here
    /// so the UI can offer "Open folder".
    DownloadedAt(PathBuf),
    /// Files were replaced, but the current process is still using the old
    /// ones. The UI should show a restart affordance.
    NeedsRestart,
}

/// Asset name for the version this binary was built with.
///
/// `check()` formats the same pattern with the *latest* release version, since
/// that version is only known at runtime.
#[cfg(target_os = "windows")]
pub fn asset_name() -> &'static str {
    concat!("Garage-", env!("CARGO_PKG_VERSION"), "-windows-x86_64.zip")
}

/// Asset name for the version this binary was built with.
#[cfg(target_os = "linux")]
pub fn asset_name() -> &'static str {
    concat!("Garage-", env!("CARGO_PKG_VERSION"), "-x86_64.tar.gz")
}

/// Fallback asset name on platforms without a published update package.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn asset_name() -> &'static str {
    concat!("Garage-", env!("CARGO_PKG_VERSION"), "-x86_64.tar.gz")
}

/// Linux asset names for a version, in detection order: AppImage, then tarball.
pub fn linux_asset_names(version: &str) -> [String; 2] {
    [
        format!("Garage-{version}-x86_64.AppImage"),
        format!("Garage-{version}-x86_64.tar.gz"),
    ]
}

/// Numeric dotted-version comparison. Leading `v`/`V` and a trailing
/// `-prerelease`/`+build` suffix are ignored; missing segments count as zero.
pub fn newer(current: &str, latest: &str) -> bool {
    let a = version_parts(current);
    let b = version_parts(latest);
    for i in 0..a.len().max(b.len()) {
        let left = a.get(i).copied().unwrap_or(0);
        let right = b.get(i).copied().unwrap_or(0);
        if left != right {
            return left < right;
        }
    }
    false
}

fn version_parts(value: &str) -> Vec<u64> {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let trimmed = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    trimmed
        .split('.')
        .map(|part| part.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

fn version_from_tag(tag: &str) -> String {
    let tag = tag.trim();
    tag.strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag)
        .to_string()
}

/// Check GitHub for a newer release. Returns `Ok(None)` when the latest tag is
/// equal to or older than `current_version`. Network and parse failures are
/// returned as `Err` so the UI can decide whether to show a warning.
pub fn check(current_version: &str) -> Result<Option<Release>, String> {
    let body = http_get_text(
        LATEST_URL,
        "application/vnd.github+json, application/json;q=0.9",
    )?;
    let json: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| format!("Could not parse the GitHub release response: {e}"))?;

    let tag = json
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| "GitHub release response has no tag name".to_string())?
        .to_string();
    let version = version_from_tag(&tag);
    if !newer(current_version, &version) {
        return Ok(None);
    }

    let wanted = platform_asset_name(&version)?;
    let assets = json
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "GitHub release response has no asset list".to_string())?;

    let find_url = |name: &str| -> Option<String> {
        assets
            .iter()
            .find(|asset| {
                asset
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(|n| n == name)
                    .unwrap_or(false)
            })
            .and_then(|asset| {
                asset
                    .get("browser_download_url")
                    .and_then(serde_json::Value::as_str)
            })
            .map(str::to_string)
    };

    let asset_url = find_url(&wanted)
        .ok_or_else(|| format!("Release {tag} does not contain {wanted}"))?;
    let checksum_url = find_url("SHA256SUMS")
        .ok_or_else(|| format!("Release {tag} does not contain SHA256SUMS"))?;
    if !is_allowed_github_url(&asset_url) || !is_allowed_github_url(&checksum_url) {
        return Err("Release points at a non-GitHub download URL".to_string());
    }

    Ok(Some(Release {
        version,
        tag,
        asset_name: wanted,
        asset_url,
        checksum_url,
    }))
}

#[cfg(target_os = "windows")]
fn platform_asset_name(version: &str) -> Result<String, String> {
    Ok(format!("Garage-{version}-windows-x86_64.zip"))
}

#[cfg(target_os = "linux")]
fn platform_asset_name(version: &str) -> Result<String, String> {
    Ok(linux_asset_names(version)[1].clone())
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn platform_asset_name(_version: &str) -> Result<String, String> {
    Err("Automatic updates are only available for Linux x86_64 and Windows x86_64".to_string())
}

/// Extract a checksum from a `SHA256SUMS` line in coreutils format.
///
/// Lines for directories (ending in `/`) and lines with a different filename
/// are ignored. Both the text (`hash␠␠name`) and binary (`hash␠*name`)
/// separators are accepted.
pub fn checksum_for(checksums_text: &str, asset_name: &str) -> Option<String> {
    let mut found = None;
    for raw in checksums_text.lines() {
        let line = raw.trim();
        let (hash, name) = match split_checksum_line(line) {
            Some(parts) => parts,
            None => continue,
        };
        if name.ends_with('/') || name != asset_name {
            continue; // directory hashes and filename mismatches are not ours
        }
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None; // a malformed entry for our asset is not a checksum
        }
        found = Some(hash.to_ascii_lowercase());
    }
    found
}

fn split_checksum_line(line: &str) -> Option<(&str, &str)> {
    if let Some(index) = line.find("  ") {
        return Some((&line[..index], line[index + 2..].trim_start()));
    }
    if let Some(index) = line.find(" *") {
        return Some((&line[..index], line[index + 2..].trim_start()));
    }
    let bytes = line.as_bytes();
    if bytes.len() > 65 && bytes[64] == b' ' && line[..64].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some((&line[..64], &line[65..]));
    }
    None
}

/// Download, verify, and install a release. Progress values are in `0..=100`.
///
/// The asset is written into a unique temporary directory. If verification or
/// installation fails, that directory is removed; if automatic installation is
/// not possible, `InstallOutcome::DownloadedAt` keeps the verified file.
pub fn download_and_install(
    release: &Release,
    on_progress: impl Fn(f32, &str),
) -> Result<InstallOutcome, String> {
    let asset_name = preferred_asset_name(release);
    let asset_url = asset_url_for(&release.asset_url, &release.asset_name, &asset_name)?;

    on_progress(
        0.0,
        &format!("Fetching checksums from {}", release.checksum_url),
    );
    let checksums_text = http_get_text(&release.checksum_url, "text/plain, */*;q=0.1")?;
    let expected = checksum_for(&checksums_text, &asset_name).ok_or_else(|| {
        format!("No SHA-256 entry for {asset_name} in the release checksums")
    })?;

    let bytes = http_get_bytes(&asset_url, &format!("Downloading {asset_url}"), &on_progress)?;
    let digest = Sha256::digest(&bytes);
    let actual: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err("SHA-256 checksum mismatch; the update was not installed".to_string());
    }
    on_progress(100.0, "Checksum verified");

    let file_name = Path::new(&asset_name)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Release asset has an invalid file name".to_string())?;
    let temp = unique_temp_dir()?;
    let asset_path = temp.join(file_name);
    if let Err(e) = fs::write(&asset_path, &bytes) {
        let _ = fs::remove_dir_all(&temp);
        return Err(format!("Could not write the downloaded update: {e}"));
    }

    #[cfg(target_os = "windows")]
    let install_result = install_windows(&asset_path, &temp, &on_progress);

    #[cfg(target_os = "linux")]
    let install_result = install_linux(&asset_path, &temp, &asset_name, &on_progress);

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let install_result = Ok(InstallOutcome::DownloadedAt(asset_path.clone()));

    match install_result {
        Ok(outcome) => Ok(outcome),
        Err(e) => {
            let _ = fs::remove_dir_all(&temp);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP: HTTPS + manual redirect allowlist
// ---------------------------------------------------------------------------

fn agent() -> Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .https_only(true)
        .user_agent(USER_AGENT)
        .build()
}

pub(crate) fn http_request(url: &str, accept: &str) -> Result<ureq::Response, String> {
    http_request_with_timeout(url, accept, REQUEST_TIMEOUT)
}

/// A longer deadline for large, opt-in downloads (the 171 MiB model).
pub(crate) fn http_request_with_timeout(
    url: &str,
    accept: &str,
    timeout: Duration,
) -> Result<ureq::Response, String> {
    if !is_allowed_github_url(url) {
        return Err(format!("Refusing to request a non-GitHub URL: {url}"));
    }
    match agent()
        .get(url)
        .timeout(timeout)
        .set("User-Agent", USER_AGENT)
        .set("Accept", accept)
        .call()
    {
        Ok(response) => Ok(response),
        // With redirects(0), 3xx responses are normally returned as Ok. Handle
        // the Status variant too so a ureq version tweak cannot bypass us.
        Err(ureq::Error::Status(code, response)) if (300..400).contains(&code) => Ok(response),
        Err(e) => Err(format!("Network request failed: {e}")),
    }
}

pub(crate) fn redirect_target(response: &ureq::Response) -> Result<Option<String>, String> {
    if !(300..400).contains(&response.status()) {
        return Ok(None);
    }
    match response.header("Location") {
        Some(location) if is_allowed_github_url(location) => Ok(Some(location.to_string())),
        Some(location) => Err(format!("Refusing redirect to a non-GitHub URL: {location}")),
        None => Err("Redirect response had no Location header".to_string()),
    }
}

pub(crate) fn is_allowed_github_url(url: &str) -> bool {
    let rest = match url.strip_prefix("https://") {
        Some(rest) if !rest.is_empty() => rest,
        _ => return false,
    };
    if rest.contains('@') {
        return false; // no userinfo-style host spoofing
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    host == "github.com"
        || host == "api.github.com"
        || host == "objects.githubusercontent.com"
        || host.ends_with(".githubusercontent.com")
}

fn http_get_text(url: &str, accept: &str) -> Result<String, String> {
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let response = http_request(&current, accept)?;
        if let Some(next) = redirect_target(&response)? {
            current = next;
            continue;
        }
        let status = response.status();
        if status != 200 {
            return Err(format!("GitHub returned HTTP {status} for {current}"));
        }
        return response
            .into_string()
            .map_err(|e| format!("Could not read the response body: {e}"));
    }
    Err("Too many redirects while contacting GitHub".to_string())
}

fn http_get_bytes(
    url: &str,
    label: &str,
    on_progress: &impl Fn(f32, &str),
) -> Result<Vec<u8>, String> {
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let response = http_request(&current, "application/octet-stream, */*;q=0.1")?;
        if let Some(next) = redirect_target(&response)? {
            current = next;
            continue;
        }
        let status = response.status();
        if status != 200 {
            return Err(format!("Asset download returned HTTP {status}"));
        }
        let length = response
            .header("Content-Length")
            .and_then(|value| value.parse::<u64>().ok());
        if length.map(|n| n > MAX_DOWNLOAD).unwrap_or(false) {
            return Err("The release asset is too large to download safely".to_string());
        }

        on_progress(0.0, label);
        let mut reader = response.into_reader().take(MAX_DOWNLOAD);
        let mut bytes = Vec::with_capacity(length.unwrap_or(0) as usize);
        let mut buffer = [0u8; READ_CHUNK];
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|e| format!("Download failed while reading: {e}"))?;
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..read]);
            let percent = match length {
                Some(total) if total > 0 => (bytes.len() as f32 * 100.0 / total as f32).min(100.0),
                // No Content-Length: a slow, indicative progress only.
                _ => (bytes.len() as f32 / (1024.0 * 1024.0)).min(99.0),
            };
            on_progress(percent, label);
        }
        return Ok(bytes);
    }
    Err("Too many redirects while downloading the release asset".to_string())
}

// ---------------------------------------------------------------------------
// Temporary files and URL helpers
// ---------------------------------------------------------------------------

fn unique_tag() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = UNIQUE.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{counter}", std::process::id())
}

fn unique_temp_dir() -> Result<PathBuf, String> {
    for _ in 0..32 {
        let dir = std::env::temp_dir().join(format!("garage-update-{}", unique_tag()));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not create a temporary directory: {e}")),
        }
    }
    Err("Could not create a unique temporary directory".to_string())
}

fn asset_url_for(url: &str, from: &str, to: &str) -> Result<String, String> {
    url.strip_suffix(from)
        .map(|prefix| format!("{prefix}{to}"))
        .ok_or_else(|| "Release asset URL does not end with the expected file name".to_string())
}

#[cfg(target_os = "linux")]
fn appimage_target() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("APPIMAGE")?);
    path.is_file().then_some(path)
}

#[cfg(target_os = "linux")]
fn preferred_asset_name(_release: &Release) -> String {
    let names = linux_asset_names(&_release.version);
    if appimage_target().is_some() {
        names[0].clone()
    } else {
        names[1].clone()
    }
}

#[cfg(not(target_os = "linux"))]
fn preferred_asset_name(release: &Release) -> String {
    release.asset_name.clone()
}

// ---------------------------------------------------------------------------
// Linux install
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn install_linux(
    asset_path: &Path,
    temp: &Path,
    asset_name: &str,
    on_progress: &impl Fn(f32, &str),
) -> Result<InstallOutcome, String> {
    let verified = || InstallOutcome::DownloadedAt(asset_path.to_path_buf());

    // 1) Running AppImage: it can be renamed over while still executing.
    if let Some(target) = appimage_target() {
        on_progress(100.0, "Replacing AppImage");
        if install_file(asset_path, &target).is_ok() && ensure_executable(&target).is_ok() {
            return Ok(InstallOutcome::Installed);
        }
        // An AppImage was downloaded, so there is no tarball to fall back to.
        return Ok(verified());
    }

    // 2) and 3) need the tarball extracted from the same verified asset.
    if !asset_name.ends_with(".tar.gz") {
        return Ok(verified());
    }
    let extract_dir = temp.join("extract");
    if let Err(e) = fs::create_dir_all(&extract_dir) {
        return Err(format!("Could not create the extraction directory: {e}"));
    }
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(asset_path)
        .arg("-C")
        .arg(&extract_dir)
        .status();
    match status {
        Ok(status) if status.success() => {}
        _ => return Ok(verified()),
    }

    let new_binary = match find_named_path(&extract_dir, &["usr", "bin", "garage"]) {
        Some(path) => path,
        None => return Ok(verified()),
    };
    let new_engine = match find_named_path(&extract_dir, &["usr", "bin", "garage-engine"]) {
        Some(path) => path,
        None => return Ok(verified()),
    };

    // 2) install.sh layout (~/.local/bin/garage + ~/.local/lib/garage-engine).
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let bin = home.join(".local/bin");
        if let (Ok(exe), Ok(canonical_bin)) = (
            std::env::current_exe().and_then(fs::canonicalize),
            fs::canonicalize(&bin),
        ) {
            if exe.parent() == Some(canonical_bin.as_path()) {
                let lib = home.join(".local/lib");
                on_progress(100.0, "Installing to ~/.local");
                let engine_ok = install_dir(&new_engine, &lib.join("garage-engine"));
                let binary_ok = install_file(&new_binary, &bin.join("garage"));
                if engine_ok.is_ok() && binary_ok.is_ok() {
                    let engine_executable = lib.join("garage-engine/garage-engine");
                    if engine_executable.is_file() {
                        let _ = ensure_executable(&engine_executable);
                    }
                    // The bin/garage-engine symlink is deliberately untouched.
                    return Ok(InstallOutcome::NeedsRestart);
                }
            }
        }
    }

    // 3) AppImage squashfs-root layout ($APPDIR/usr/bin).
    if let Some(appdir) = std::env::var_os("APPDIR") {
        let bin_dir = PathBuf::from(appdir).join("usr/bin");
        if bin_dir.is_dir() {
            on_progress(100.0, "Installing into AppDir");
            let engine_ok = install_dir(&new_engine, &bin_dir.join("garage-engine"));
            let binary_ok = install_file(&new_binary, &bin_dir.join("garage"));
            if engine_ok.is_ok() && binary_ok.is_ok() {
                return Ok(InstallOutcome::NeedsRestart);
            }
        }
    }

    // Unknown layout or insufficient permissions: keep the verified download.
    on_progress(100.0, "Automatic install unavailable; download kept");
    Ok(verified())
}

#[cfg(target_os = "linux")]
fn install_file(src: &Path, dst: &Path) -> Result<(), String> {
    let parent = dst.parent().ok_or_else(|| "Invalid install path".to_string())?;
    let name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid install file name".to_string())?;
    let staged = parent.join(format!(".{name}.new-{}", unique_tag()));
    fs::copy(src, &staged).map_err(|e| format!("Could not stage {name}: {e}"))?;
    ensure_executable(&staged)?;
    fs::rename(&staged, dst).map_err(|e| format!("Could not replace {name}: {e}"))?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn install_dir(src: &Path, dst: &Path) -> Result<(), String> {
    let parent = dst.parent().ok_or_else(|| "Invalid install path".to_string())?;
    let name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid install directory name".to_string())?;
    let staged = parent.join(format!(".{name}.new-{}", unique_tag()));
    copy_dir_recursive(src, &staged)
        .map_err(|e| format!("Could not stage {name}: {e}"))?;

    let backup = if dst.exists() {
        let backup = parent.join(format!(".{name}.old-{}", unique_tag()));
        fs::rename(dst, &backup)
            .map_err(|e| format!("Could not move the old {name} aside: {e}"))?;
        Some(backup)
    } else {
        None
    };

    match fs::rename(&staged, dst) {
        Ok(()) => {
            if let Some(backup) = backup {
                let _ = fs::remove_dir_all(backup);
            }
            Ok(())
        }
        Err(e) => {
            if let Some(backup) = backup {
                let _ = fs::rename(backup, dst); // restore the previous install
            }
            Err(format!("Could not install the new {name}: {e}"))
        }
    }
}

#[cfg(target_os = "linux")]
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if kind.is_symlink() {
            use std::os::unix::fs::symlink;
            let link = fs::read_link(entry.path())?;
            if target.exists() || fs::symlink_metadata(&target).is_ok() {
                fs::remove_file(&target)?;
            }
            symlink(link, &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn ensure_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path)
        .map_err(|e| format!("Could not inspect {}: {e}", path.display()))?
        .permissions();
    permissions.set_mode(permissions.mode() | 0o111);
    fs::set_permissions(path, permissions)
        .map_err(|e| format!("Could not set executable permission on {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// Windows install (PowerShell only; all of this is cfg-gated)
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
fn install_windows(
    asset_path: &Path,
    temp: &Path,
    on_progress: &impl Fn(f32, &str),
) -> Result<InstallOutcome, String> {
    let target_dir = std::env::current_exe()
        .map_err(|e| format!("Could not find the install directory: {e}"))?
        .parent()
        .ok_or_else(|| "Could not find the install directory".to_string())?
        .to_path_buf();

    let extract_dir = temp.join("extract");
    fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Could not create the extraction directory: {e}"))?;
    let expand_script = temp.join("expand.ps1");
    fs::write(
        &expand_script,
        format!(
            "$ErrorActionPreference = 'Stop'\nExpand-Archive -LiteralPath {} -DestinationPath {} -Force\n",
            ps_quote(asset_path),
            ps_quote(&extract_dir)
        ),
    )
    .map_err(|e| format!("Could not write the extraction script: {e}"))?;

    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&expand_script)
        .status();
    match status {
        Ok(status) if status.success() => {}
        _ => return Ok(InstallOutcome::DownloadedAt(asset_path.to_path_buf())),
    }

    let new_exe = match find_named_path(&extract_dir, &["Garage.exe"]) {
        Some(path) => path,
        None => return Ok(InstallOutcome::DownloadedAt(asset_path.to_path_buf())),
    };
    let new_engine = match find_named_path(&extract_dir, &["garage-engine"]) {
        Some(path) => path,
        None => return Ok(InstallOutcome::DownloadedAt(asset_path.to_path_buf())),
    };

    // A separate, detached helper waits for this process to exit, then copies
    // only the two known items (no mirroring, so extra files survive) and
    // relaunches the app.
    let pid = std::process::id();
    let helper = temp.join("apply.ps1");
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         while ($null -ne (Get-Process -Id {pid} -ErrorAction SilentlyContinue)) {{\n\
         \x20   Start-Sleep -Milliseconds 250\n\
         }}\n\
         $target = {target}\n\
         $newExe = {new_exe}\n\
         $newEngine = {new_engine}\n\
         Copy-Item -LiteralPath $newExe -Destination (Join-Path $target 'Garage.exe') -Force\n\
         $engineDst = Join-Path $target 'garage-engine'\n\
         New-Item -ItemType Directory -Force -Path $engineDst | Out-Null\n\
         Get-ChildItem -LiteralPath $newEngine -Force | ForEach-Object {{\n\
         \x20   Copy-Item -LiteralPath $_.FullName -Destination $engineDst -Recurse -Force\n\
         }}\n\
         Start-Process -FilePath (Join-Path $target 'Garage.exe') -WorkingDirectory $target\n",
        target = ps_quote(&target_dir),
        new_exe = ps_quote(&new_exe),
        new_engine = ps_quote(&new_engine),
    );
    fs::write(&helper, script)
        .map_err(|e| format!("Could not write the update helper: {e}"))?;

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&helper)
        .spawn()
        .map_err(|e| format!("Could not start the update helper: {e}"))?;

    on_progress(100.0, "Installing; the app will restart");
    Ok(InstallOutcome::Installed)
}

#[cfg(target_os = "windows")]
fn ps_quote(value: &Path) -> String {
    format!("'{}'", value.display().to_string().replace('\'', "''"))
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn find_named_path(root: &Path, chain: &[&str]) -> Option<PathBuf> {
    fn walk(dir: &Path, chain: &[&str]) -> Option<PathBuf> {
        for entry in fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(_) => continue,
            };
            if name.eq_ignore_ascii_case(chain[0]) {
                if chain.len() == 1 {
                    return Some(path);
                }
                if kind.is_dir() {
                    if let Some(found) = walk(&path, &chain[1..]) {
                        return Some(found);
                    }
                }
            } else if kind.is_dir() {
                if let Some(found) = walk(&path, chain) {
                    return Some(found);
                }
            }
        }
        None
    }

    if chain.is_empty() {
        return None;
    }
    walk(root, chain)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_compares_numeric_segments() {
        assert!(newer("0.2.4", "v0.2.5"));
        assert!(newer("v0.2.4", "0.3.0"));
        assert!(newer("1.9", "1.10"));
        assert!(newer("1.2", "1.2.1"));
        assert!(newer("1", "1.0.1"));
        assert!(!newer("0.2.5", "v0.2.5"));
        assert!(!newer("v0.3.0", "0.2.9"));
        assert!(!newer("1.10", "1.9"));
        assert!(!newer("2.0", "2")); // differing segment counts, equal value
    }

    #[test]
    fn checksum_for_skips_directories_and_other_files() {
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let third = "c".repeat(64);
        let sums = format!(
            "{first}  Garage-1.2.3-x86_64.tar.gz\n\
             {second}  garage-engine/\n\
             {third}  Garage-1.2.3-x86_64.AppImage\n\
             {third} *Garage-1.2.3-windows-x86_64.zip\n"
        );

        assert_eq!(
            checksum_for(&sums, "Garage-1.2.3-x86_64.tar.gz").as_deref(),
            Some(first.as_str())
        );
        assert_eq!(
            checksum_for(&sums, "Garage-1.2.3-x86_64.AppImage").as_deref(),
            Some(third.as_str())
        );
        assert_eq!(checksum_for(&sums, "garage-engine/"), None);
        assert_eq!(checksum_for(&sums, "garage"), None);
        assert_eq!(checksum_for(&sums, "missing.zip"), None);
    }

    #[test]
    fn asset_name_matches_the_platform_pattern() {
        #[cfg(target_os = "windows")]
        assert_eq!(
            asset_name(),
            concat!("Garage-", env!("CARGO_PKG_VERSION"), "-windows-x86_64.zip")
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            asset_name(),
            concat!("Garage-", env!("CARGO_PKG_VERSION"), "-x86_64.tar.gz")
        );
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        assert!(asset_name().starts_with("Garage-"));

        assert_eq!(
            linux_asset_names("9.9.9"),
            [
                "Garage-9.9.9-x86_64.AppImage".to_string(),
                "Garage-9.9.9-x86_64.tar.gz".to_string(),
            ]
        );
    }
}
