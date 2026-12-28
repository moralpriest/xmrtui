//! Self-updater for `xmrtui` (and sibling `xmrtui-mcp`) from GitHub releases.
//!
//! Runs in the background on launch unless disabled via:
//! - `/set auto-update off` (persisted in `~/.xmrtui/auto-update`)
//! - `--no-auto-update` CLI flag (this run only)
//! - `XMRTUI_NO_AUTO_UPDATE=1` environment variable
//!
//! Every download is routed through [`crate::tor::proxy_builder_result`] so Tor
//! mode is respected (failing closed when Tor is active and unreachable), and
//! the archive's SHA-256 is verified against the release's `.sha256` asset
//! before any binary is touched.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_REPO: &str = "moralpriest/xmrtui";
const MAX_META_BYTES: usize = 512 * 1024;
const MAX_SHA_BYTES: usize = 4 * 1024;
const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;
const META_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Result of an update check / install attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// Already running the latest (or newer) release.
    UpToDate { current: String, latest: String },
    /// Downloaded, verified, and replaced the binary on disk.
    Updated { from: String, to: String },
    /// A newer release exists, but the binary could not be replaced in place
    /// (e.g. non-writable install directory or unsupported platform).
    Available { latest: String, reason: String },
}

/// Path to the persisted auto-update preference (`~/.xmrtui/auto-update`).
pub fn pref_path() -> Option<PathBuf> {
    Some(crate::home_dir()?.join(".xmrtui").join("auto-update"))
}

/// Whether automatic updates on launch are enabled.
///
/// Defaults to `true`. Disabled when `XMRTUI_NO_AUTO_UPDATE` is truthy or
/// `~/.xmrtui/auto-update` contains `off`, `0`, or `false`.
pub fn auto_update_enabled() -> bool {
    if env_flag_disabled() {
        return false;
    }
    let Some(path) = pref_path() else {
        return true;
    };
    match std::fs::read_to_string(path) {
        Ok(raw) => !matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        ),
        Err(_) => true,
    }
}

/// Persist the auto-update preference to `~/.xmrtui/auto-update`.
pub fn set_auto_update(enabled: bool) -> Result<(), String> {
    let path = pref_path().ok_or_else(|| "cannot resolve home directory".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let body = if enabled { "on\n" } else { "off\n" };
    std::fs::write(&path, body).map_err(|e| format!("write {}: {e}", path.display()))
}

fn env_flag_disabled() -> bool {
    let Ok(val) = std::env::var("XMRTUI_NO_AUTO_UPDATE") else {
        return false;
    };
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Release target triple for this binary, matching `.github/workflows/release.yml`.
pub const fn current_target() -> Option<&'static str> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        Some("x86_64-unknown-linux-gnu")
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("aarch64-apple-darwin")
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        Some("x86_64-pc-windows-msvc")
    }
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        Some("aarch64-linux-android")
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"),
        all(target_os = "android", target_arch = "aarch64"),
    )))]
    {
        None
    }
}

const fn archive_ext() -> &'static str {
    if cfg!(windows) {
        "zip"
    } else {
        "tar.gz"
    }
}

fn bin_name(stem: &'static str) -> &'static str {
    if cfg!(windows) {
        match stem {
            "xmrtui" => "xmrtui.exe",
            "xmrtui-mcp" => "xmrtui-mcp.exe",
            other => other,
        }
    } else {
        stem
    }
}

/// Parse a `vX.Y.Z` or `X.Y.Z` version string into `(major, minor, patch)`.
/// Returns `None` for non-numeric or pre-release tags so pre-releases are never
/// auto-installed.
pub fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let mut parts = s.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Returns `true` when `candidate` is strictly newer than `current`.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (parse_version(current), parse_version(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Parse the 64-character hex SHA-256 digest from a `.sha256` file.
pub fn parse_sha256_file(contents: &str) -> Result<String, String> {
    let token = contents
        .split_whitespace()
        .next()
        .ok_or_else(|| "empty checksum file".to_string())?
        .to_ascii_lowercase();
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("malformed SHA-256 checksum".to_string());
    }
    Ok(token)
}

/// Verify that `bytes` matches `expected_hex` (case-insensitive SHA-256).
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    let actual = hex::encode(Sha256::digest(bytes));
    if actual == expected_hex.to_ascii_lowercase() {
        Ok(())
    } else {
        Err(format!(
            "checksum mismatch (expected {expected_hex}, got {actual})"
        ))
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    url: String,
}

fn repo_slug() -> String {
    std::env::var("XMRTUI_REPO")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_string())
}

fn github_token() -> Option<String> {
    std::env::var("GITHUB_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
}

fn build_client(current_version: &str, timeout: Duration) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(format!("xmrtui/{current_version}"));
    crate::tor::proxy_builder_result(builder)?
        .build()
        .map_err(|e| format!("http client: {e}"))
}

async fn fetch_bytes_limited(
    client: &reqwest::Client,
    url: &str,
    accept: &str,
    token: Option<&str>,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let mut req = client.get(url).header(reqwest::header::ACCEPT, accept);
    if let Some(tok) = token {
        req = req.bearer_auth(tok);
    }
    let mut resp = req
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > limit {
            return Err(format!("response exceeds {} byte limit", limit));
        }
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("read body: {e}"))? {
        if out.len().saturating_add(chunk.len()) > limit {
            return Err(format!("response exceeds {} byte limit", limit));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Check GitHub for a newer release and, if found, verify and install it in place.
///
/// `current_version` should be `env!("CARGO_PKG_VERSION")`.
pub async fn check_and_update(current_version: &str) -> Result<UpdateOutcome, String> {
    let repo = repo_slug();
    let token = github_token();
    let meta_client = build_client(current_version, META_TIMEOUT)?;
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = fetch_bytes_limited(
        &meta_client,
        &api_url,
        "application/vnd.github+json",
        token.as_deref(),
        MAX_META_BYTES,
    )
    .await?;
    let release: Release =
        serde_json::from_slice(&body).map_err(|e| format!("parse release json: {e}"))?;

    if !is_newer(current_version, &release.tag_name) {
        return Ok(UpdateOutcome::UpToDate {
            current: current_version.to_string(),
            latest: release.tag_name,
        });
    }

    let Some(target) = current_target() else {
        return Ok(UpdateOutcome::Available {
            latest: release.tag_name,
            reason: "no prebuilt binary for this platform".to_string(),
        });
    };

    let ext = archive_ext();
    let archive_name = format!("xmrtui-{}-{target}.{ext}", release.tag_name);
    let sha_name = format!("{archive_name}.sha256");

    let archive_asset = release
        .assets
        .iter()
        .find(|a| a.name == archive_name)
        .ok_or_else(|| format!("release {} has no {archive_name} asset", release.tag_name))?;
    let sha_asset = release
        .assets
        .iter()
        .find(|a| a.name == sha_name)
        .ok_or_else(|| format!("release {} is missing {sha_name}", release.tag_name))?;

    let dl_client = build_client(current_version, DOWNLOAD_TIMEOUT)?;
    let sha_bytes = fetch_bytes_limited(
        &dl_client,
        &sha_asset.url,
        "application/octet-stream",
        token.as_deref(),
        MAX_SHA_BYTES,
    )
    .await?;
    let sha_text =
        std::str::from_utf8(&sha_bytes).map_err(|_| "checksum file is not UTF-8".to_string())?;
    let expected_sha = parse_sha256_file(sha_text)?;

    let archive_bytes = fetch_bytes_limited(
        &dl_client,
        &archive_asset.url,
        "application/octet-stream",
        token.as_deref(),
        MAX_ARCHIVE_BYTES,
    )
    .await?;
    verify_sha256(&archive_bytes, &expected_sha)?;

    let exe_path = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let tag = release.tag_name.clone();
    let current = current_version.to_string();

    // Extract and replace on a blocking thread so we never stall the tokio runtime.
    let res = tokio::task::spawn_blocking(move || install_from_archive(&archive_bytes, &exe_path))
        .await
        .map_err(|e| format!("update task failed: {e}"))?;

    match res {
        Ok(()) => Ok(UpdateOutcome::Updated {
            from: current,
            to: tag,
        }),
        Err(InstallError::NotWritable(reason)) => Ok(UpdateOutcome::Available {
            latest: tag,
            reason,
        }),
        Err(InstallError::Other(e)) => Err(e),
    }
}

#[derive(Debug)]
enum InstallError {
    NotWritable(String),
    Other(String),
}

struct ExtractedBinaries {
    tui: Option<Vec<u8>>,
    mcp: Option<Vec<u8>>,
}

fn install_from_archive(archive_bytes: &[u8], exe_path: &Path) -> Result<(), InstallError> {
    let dir = exe_path
        .parent()
        .ok_or_else(|| InstallError::Other("executable has no parent directory".to_string()))?;

    let tui_bin = bin_name("xmrtui");
    let mcp_bin = bin_name("xmrtui-mcp");

    let extracted =
        extract_binaries(archive_bytes, tui_bin, mcp_bin).map_err(InstallError::Other)?;
    let tui_bytes = extracted
        .tui
        .ok_or_else(|| InstallError::Other(format!("archive is missing {tui_bin}")))?;

    replace_binary(exe_path, &tui_bytes)?;

    // Also update sibling `xmrtui-mcp` if it is installed alongside `xmrtui`.
    let mcp_path = dir.join(mcp_bin);
    if mcp_path.is_file() {
        if let Some(bytes) = extracted.mcp {
            let _ = replace_binary(&mcp_path, &bytes);
        }
    }

    Ok(())
}

#[cfg(not(windows))]
fn extract_binaries(
    archive_bytes: &[u8],
    tui_bin: &str,
    mcp_bin: &str,
) -> Result<ExtractedBinaries, String> {
    use flate2::read::GzDecoder;
    use std::io::Read;

    let gz = GzDecoder::new(archive_bytes);
    let mut archive = tar::Archive::new(gz);
    let mut tui = None;
    let mut mcp = None;

    let entries = archive.entries().map_err(|e| format!("tar entries: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("tar entry: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(|e| format!("tar path: {e}"))?;
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == tui_bin && tui.is_none() {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("read {tui_bin}: {e}"))?;
            tui = Some(buf);
        } else if name == mcp_bin && mcp.is_none() {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("read {mcp_bin}: {e}"))?;
            mcp = Some(buf);
        }
    }
    Ok(ExtractedBinaries { tui, mcp })
}

#[cfg(windows)]
fn extract_binaries(
    archive_bytes: &[u8],
    tui_bin: &str,
    mcp_bin: &str,
) -> Result<ExtractedBinaries, String> {
    use std::io::{Cursor, Read};

    let mut archive =
        zip::ZipArchive::new(Cursor::new(archive_bytes)).map_err(|e| format!("zip open: {e}"))?;
    let mut tui = None;
    let mut mcp = None;

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i}: {e}"))?;
        if !file.is_file() {
            continue;
        }
        let Some(enclosed) = file.enclosed_name() else {
            continue;
        };
        let Some(name) = enclosed.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == tui_bin && tui.is_none() {
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)
                .map_err(|e| format!("read {tui_bin}: {e}"))?;
            tui = Some(buf);
        } else if name == mcp_bin && mcp.is_none() {
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)
                .map_err(|e| format!("read {mcp_bin}: {e}"))?;
            mcp = Some(buf);
        }
    }
    Ok(ExtractedBinaries { tui, mcp })
}

fn replace_binary(target: &Path, new_bytes: &[u8]) -> Result<(), InstallError> {
    let dir = target
        .parent()
        .ok_or_else(|| InstallError::Other("target has no parent directory".to_string()))?;
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("xmrtui");
    let tmp = dir.join(format!(".{file_name}.update.{}", std::process::id()));

    let mut f = match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(InstallError::NotWritable(format!(
                "install dir {} is not writable",
                dir.display()
            )));
        }
        Err(e) => {
            return Err(InstallError::Other(format!(
                "create {}: {e}",
                tmp.display()
            )))
        }
    };

    if let Err(e) = f.write_all(new_bytes).and_then(|()| f.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(InstallError::Other(format!("write {}: {e}", tmp.display())));
    }
    drop(f);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }

    #[cfg(windows)]
    {
        let old = target.with_extension("exe.old");
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(target, &old) {
            let _ = std::fs::remove_file(&tmp);
            return Err(InstallError::Other(format!(
                "move old {}: {e}",
                target.display()
            )));
        }
    }

    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(InstallError::Other(format!(
            "replace {}: {e}",
            target.display()
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing_and_comparison() {
        assert_eq!(parse_version("0.1.2"), Some((0, 1, 2)));
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.2.3-rc1"), None);
        assert_eq!(parse_version("1.2"), None);

        assert!(is_newer("0.1.2", "v0.1.3"));
        assert!(is_newer("0.1.2", "v0.2.0"));
        assert!(is_newer("0.1.2", "v1.0.0"));
        assert!(!is_newer("0.1.2", "v0.1.2"));
        assert!(!is_newer("0.2.0", "v0.1.9"));
        assert!(!is_newer("0.1.2", "v0.1.3-beta.1"));
    }

    #[test]
    fn sha256_parsing_and_verification() {
        let data = b"hello xmrtui";
        let digest = hex::encode(Sha256::digest(data));
        let file = format!("{digest}  xmrtui-v0.2.0-x86_64-unknown-linux-gnu.tar.gz\n");
        let parsed = parse_sha256_file(&file).unwrap();
        assert_eq!(parsed, digest);
        assert!(verify_sha256(data, &parsed).is_ok());
        assert!(verify_sha256(b"tampered", &parsed).is_err());
        assert!(parse_sha256_file("not-a-hash  file").is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn tar_gz_extraction_and_replace() {
        use flate2::write::GzEncoder;
        use flate2::Compression;

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = tar::Builder::new(&mut enc);
            let payload = b"#!/bin/sh\necho new-xmrtui\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "xmrtui-v0.2.0/xmrtui", &payload[..])
                .unwrap();
            builder.finish().unwrap();
        }
        let archive = enc.finish().unwrap();

        let tmp = std::env::temp_dir().join(format!("xmrtui-upd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let exe = tmp.join("xmrtui");
        std::fs::write(&exe, b"old-binary").unwrap();

        install_from_archive(&archive, &exe).unwrap();
        let got = std::fs::read(&exe).unwrap();
        assert_eq!(got, b"#!/bin/sh\necho new-xmrtui\n");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
