//! Runtime bootstrap checks and setup helpers.

use std::io::Write;
use std::path::{Path, PathBuf};

use futures::StreamExt;
use sha2::{Digest, Sha256};
use zip::read::ZipArchive;

const MAX_ASSET_PACK_FILES: usize = 1_000;
const MAX_ASSET_PACK_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ASSET_PACK_EXPANDED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[cfg(target_os = "windows")]
pub const SETUP_ASSETS_HINT: &str =
    "powershell -ExecutionPolicy Bypass -File scripts\\setup_assets.ps1";

#[cfg(not(target_os = "windows"))]
pub const SETUP_ASSETS_HINT: &str = "./scripts/setup_assets.sh";

pub const ASSET_PACK_URL_DEFAULT: &str = concat!(
    "https://github.com/ChivukulaVirinchi/photovault/releases/download/v",
    env!("CARGO_PKG_VERSION"),
    "/Smriti-Assets.zip"
);
const ASSET_PACK_LATEST_URL: &str =
    "https://github.com/ChivukulaVirinchi/photovault/releases/latest/download/Smriti-Assets.zip";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetFeature {
    #[default]
    All,
    Faces,
    Visual,
    Places,
    /// The on-device Assistant: llama.cpp's server and the planner model.
    /// Optional and large, so never part of "All".
    Assistant,
}

impl AssetFeature {
    pub fn needs_pack(self, health: &AssetHealth) -> bool {
        match self {
            Self::Assistant => !assistant_installed(),
            Self::All => health.missing_any(),
            Self::Faces => health.missing_face_models || health.missing_onnx_runtime,
            Self::Visual => health.missing_onnx_runtime,
            Self::Places => health.missing_geonames_db,
        }
    }

    fn archive_name(self) -> &'static str {
        match self {
            Self::All => "Smriti-Assets.zip",
            Self::Faces => "Smriti-Faces.zip",
            Self::Visual => "Smriti-Runtime.zip",
            Self::Places => "Smriti-Places.zip",
            Self::Assistant => ASSISTANT_ARCHIVE,
        }
    }
}

#[cfg(target_os = "windows")]
const ASSISTANT_ARCHIVE: &str = "Smriti-Assistant-Windows.zip";
#[cfg(target_os = "macos")]
const ASSISTANT_ARCHIVE: &str = "Smriti-Assistant-macOS.zip";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const ASSISTANT_ARCHIVE: &str = "Smriti-Assistant-Linux.zip";

#[cfg(windows)]
const ASSISTANT_SERVER: &str = "llama-server.exe";
#[cfg(not(windows))]
const ASSISTANT_SERVER: &str = "llama-server";

/// The Assistant's server and model in `<root>/assistant`.
fn assistant_installed_in_root(root: &Path) -> bool {
    let dir = root.join("assistant");
    dir.join(ASSISTANT_SERVER).is_file() && usable_binary_asset(&dir.join("model.gguf"))
}

/// Whether the on-device Assistant is installed in any asset root.
pub fn assistant_installed() -> bool {
    asset_roots()
        .iter()
        .any(|root| assistant_installed_in_root(root))
}

/// Probe only on an explicit setup surface, never on the startup path.
/// Older releases have only the combined archive; disclose its real size.
pub async fn asset_download_source(feature: AssetFeature) -> Result<(String, u64), String> {
    // A pack on disk (SMRITI_ASSET_PACK_PATH) is what setup installs, so
    // quote its size rather than asking the internet.
    if let Ok(local) = std::env::var("SMRITI_ASSET_PACK_PATH")
        .or_else(|_| std::env::var("PHOTOVAULT_ASSET_PACK_PATH"))
    {
        let size = std::fs::metadata(&local)
            .map(|m| m.len())
            .map_err(|e| format!("Failed to read SMRITI_ASSET_PACK_PATH {local}: {e}"))?;
        return Ok((local, size));
    }
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let mut urls = Vec::new();
    if feature != AssetFeature::All {
        urls.push(ASSET_PACK_URL_DEFAULT.replace("Smriti-Assets.zip", feature.archive_name()));
        urls.push(ASSET_PACK_LATEST_URL.replace("Smriti-Assets.zip", feature.archive_name()));
    }
    // The combined pack never holds the Assistant: don't quote its size,
    // or download it, for the Assistant.
    if feature != AssetFeature::Assistant {
        urls.push(asset_pack_url());
        urls.push(ASSET_PACK_LATEST_URL.to_string());
    }
    for url in urls {
        if let Ok(response) = client.head(&url).send().await {
            if response.status().is_success() {
                if let Some(size) = response
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|n| *n > 0 && *n <= MAX_ASSET_PACK_DOWNLOAD_BYTES)
                {
                    return Ok((url, size));
                }
            }
        }
    }
    if feature == AssetFeature::Assistant {
        return Err(
            "The on-device Assistant isn't available to download yet. Check again after the next update."
                .into(),
        );
    }
    Err("Couldn't check the download size. Check your internet connection and retry.".into())
}

#[derive(Debug, Clone, Default)]
pub struct AssetHealth {
    pub missing_face_models: bool,
    pub missing_onnx_runtime: bool,
    pub missing_geonames_db: bool,
}

impl AssetHealth {
    pub fn missing_any(&self) -> bool {
        self.missing_face_models || self.missing_onnx_runtime || self.missing_geonames_db
    }

    pub fn summary(&self) -> String {
        let mut missing = Vec::new();
        if self.missing_face_models {
            missing.push("face models");
        }
        if self.missing_onnx_runtime {
            missing.push("ONNX runtime");
        }
        if self.missing_geonames_db {
            missing.push("GeoNames database");
        }
        if missing.is_empty() {
            "All optional assets are installed.".to_string()
        } else {
            format!("Missing: {}", missing.join(", "))
        }
    }
}

#[cfg(target_os = "windows")]
const ORT_LIB_NAME: &str = "onnxruntime.dll";
#[cfg(target_os = "macos")]
const ORT_LIB_NAME: &str = "libonnxruntime.dylib";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const ORT_LIB_NAME: &str = "libonnxruntime.so";
fn ort_platform_dir() -> Option<&'static str> {
    #[cfg(target_os = "windows")]
    return Some("windows");
    #[cfg(target_os = "linux")]
    return Some("linux");
    #[cfg(target_os = "macos")]
    return Some("macos");
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    return None;
}

const MIN_BINARY_ASSET_BYTES: u64 = 1024 * 1024;

fn usable_binary_asset(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() >= MIN_BINARY_ASSET_BYTES)
}

fn runtime_file_name_matches(name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        name.starts_with("libonnxruntime") && name.ends_with(".dylib")
    }
    #[cfg(not(target_os = "macos"))]
    {
        name.starts_with(ORT_LIB_NAME)
    }
}

pub fn project_root() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn default_asset_install_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("smriti")
        .join("assets")
}

/// Pre-rename install dir, kept as a secondary lookup so users who
/// installed assets under the old "photovault" path keep working
/// after the upgrade. Removed in a future release.
fn legacy_asset_install_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("photovault")
        .join("assets")
}

pub fn asset_pack_url() -> String {
    // Read SMRITI_* first, fall back to the legacy PHOTOVAULT_*
    // env name for one release worth of grace.
    std::env::var("SMRITI_ASSET_PACK_URL")
        .or_else(|_| std::env::var("PHOTOVAULT_ASSET_PACK_URL"))
        .unwrap_or_else(|_| ASSET_PACK_URL_DEFAULT.to_string())
}

fn find_runtime_in_dir(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join(ORT_LIB_NAME);
    if usable_binary_asset(&direct) {
        return Some(direct);
    }

    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if runtime_file_name_matches(name) && usable_binary_asset(&path) {
                return Some(path);
            }
        }
    }

    None
}

pub fn onnx_runtime_path() -> Option<PathBuf> {
    for root in candidate_asset_roots() {
        if let Some(path) = onnx_runtime_path_in_root(&root) {
            return Some(path);
        }
    }
    None
}

fn onnx_runtime_path_in_root(root: &Path) -> Option<PathBuf> {
    let candidate = root.join("libs").join("onnxruntime");
    if let Some(path) = find_runtime_in_dir(&candidate) {
        return Some(path);
    }
    if let Some(platform_dir) = ort_platform_dir() {
        return find_runtime_in_dir(&candidate.join(platform_dir));
    }
    None
}

pub fn onnx_runtime_install_path() -> PathBuf {
    let base = default_asset_install_dir().join("libs").join("onnxruntime");
    if let Some(platform_dir) = ort_platform_dir() {
        base.join(platform_dir).join(ORT_LIB_NAME)
    } else {
        base.join(ORT_LIB_NAME)
    }
}

pub fn onnx_runtime_exists() -> bool {
    onnx_runtime_path().is_some()
}

pub fn geonames_db_exists() -> bool {
    crate::db::geonames::geonames_db_exists()
}

pub fn asset_health() -> AssetHealth {
    AssetHealth {
        missing_face_models: !has_face_models(),
        missing_onnx_runtime: !onnx_runtime_exists(),
        missing_geonames_db: !geonames_db_exists(),
    }
}

fn asset_health_in_root(root: &Path) -> AssetHealth {
    let model_dir = root.join("models");
    let detector = model_dir.join("scrfd_10g_bnkps.onnx");
    let embedder = model_dir.join(crate::config::AppConfig::load().face_embedder_model);
    AssetHealth {
        missing_face_models: !usable_binary_asset(&detector) || !usable_binary_asset(&embedder),
        missing_onnx_runtime: onnx_runtime_path_in_root(root).is_none(),
        missing_geonames_db: !crate::db::geonames::geonames_db_is_current(
            &root.join("data").join("geonames.db"),
        ),
    }
}

fn candidate_asset_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    roots.push(default_asset_install_dir());
    // Legacy fallback so users with assets installed under the old
    // PhotoVault path keep working through the rename.
    roots.push(legacy_asset_install_dir());

    if let Ok(from_env) = std::env::var("SMRITI_ASSET_DIR") {
        roots.push(PathBuf::from(from_env));
    }
    if let Ok(from_env) = std::env::var("PHOTOVAULT_ASSET_DIR") {
        roots.push(PathBuf::from(from_env));
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            // Portable/AppImage layout
            roots.push(exe_dir.to_path_buf());
            // Debian install layout: /usr/bin/<name> -> /usr/lib/<name>
            roots.push(exe_dir.join("..").join("lib").join("smriti"));
            // Legacy install path under the old name.
            roots.push(exe_dir.join("..").join("lib").join("photovault"));
            // `cargo tauri dev` runs the binary from target/debug/.
            // Walk up two levels to land on the workspace root, where
            // the dev tree's `libs/` and `models/` actually live.
            roots.push(exe_dir.join("..").join(".."));
        }
    }
    // `cargo tauri dev` sets CWD to src-tauri/. Walk up so the
    // workspace root's libs/ + models/ are reachable.
    if let Some(parent) = std::env::current_dir()
        .ok()
        .as_deref()
        .and_then(|p| p.parent())
    {
        roots.push(parent.to_path_buf());
    }

    roots.push(project_root());
    roots.push(PathBuf::from("/usr/lib/smriti"));
    roots.push(PathBuf::from("/usr/lib/photovault")); // legacy

    roots
}

pub fn asset_roots() -> Vec<PathBuf> {
    candidate_asset_roots()
}

pub fn model_dir() -> PathBuf {
    select_face_model_dir(
        &candidate_asset_roots(),
        &crate::config::AppConfig::load().face_embedder_model,
    )
    .unwrap_or_else(|| project_root().join("models"))
}

fn select_face_model_dir(roots: &[PathBuf], embedder: &str) -> Option<PathBuf> {
    let find = |require_embedder: bool| {
        roots
            .iter()
            .map(|root| root.join("models"))
            .find(|directory| {
                usable_binary_asset(&directory.join("scrfd_10g_bnkps.onnx"))
                    && (!require_embedder || usable_binary_asset(&directory.join(embedder)))
            })
    };
    find(true).or_else(|| find(false))
}

pub fn detector_model_path() -> PathBuf {
    model_dir().join("scrfd_10g_bnkps.onnx")
}

pub fn embedder_model_path() -> PathBuf {
    model_dir().join(crate::config::AppConfig::load().face_embedder_model)
}

pub fn has_face_models() -> bool {
    usable_binary_asset(&detector_model_path()) && usable_binary_asset(&embedder_model_path())
}

pub fn face_processing_assets_available() -> bool {
    let config = crate::config::AppConfig::load();
    onnx_runtime_exists()
        && usable_binary_asset(&detector_model_path())
        && (usable_binary_asset(&embedder_model_path())
            || (config.face_gpu_bridge_enabled && config.face_gpu_bridge_url.is_some()))
}

pub async fn install_feature_assets<F>(
    feature: AssetFeature,
    mut progress: F,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<String, String>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let install_root = default_asset_install_dir();
    let install_parent = install_root
        .parent()
        .ok_or_else(|| "Asset install path has no parent directory".to_string())?;
    std::fs::create_dir_all(install_parent).map_err(|e| {
        format!(
            "Failed creating asset parent dir {}: {}",
            install_parent.display(),
            e
        )
    })?;

    // Honour SMRITI_* env vars first, fall back to legacy PHOTOVAULT_*
    // for one release worth of grace.
    let local_path = std::env::var("SMRITI_ASSET_PACK_PATH")
        .or_else(|_| std::env::var("PHOTOVAULT_ASSET_PACK_PATH"))
        .ok();
    let (archive_path, remove_archive_after) = if let Some(local_path) = local_path {
        let path = PathBuf::from(&local_path);
        let metadata = std::fs::metadata(&path).map_err(|e| {
            format!(
                "Failed to read SMRITI_ASSET_PACK_PATH {}: {}",
                local_path, e
            )
        })?;
        if !metadata.is_file() || metadata.len() > MAX_ASSET_PACK_DOWNLOAD_BYTES {
            return Err("Local asset pack is not a file or exceeds the 1 GiB limit".to_string());
        }
        (path, false)
    } else {
        let primary_url = if feature == AssetFeature::All {
            asset_pack_url()
        } else {
            asset_download_source(feature).await?.0
        };
        let fallback_url = if feature == AssetFeature::Assistant {
            ASSET_PACK_LATEST_URL.replace("Smriti-Assets.zip", feature.archive_name())
        } else {
            std::env::var("SMRITI_ASSET_PACK_FALLBACK_URL")
                .or_else(|_| std::env::var("PHOTOVAULT_ASSET_PACK_FALLBACK_URL"))
                .unwrap_or_else(|_| ASSET_PACK_LATEST_URL.to_string())
        };

        let download_path = install_parent.join(format!(
            ".smriti-assets-download-{}.zip",
            std::process::id()
        ));
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .timeout(std::time::Duration::from_secs(30 * 60))
            .build()
            .map_err(|error| format!("Failed creating asset download client: {error}"))?;
        let mut last_error = None;
        let mut downloaded = false;
        for url in [primary_url.as_str(), fallback_url.as_str()] {
            let response = match client.get(url).send().await {
                Ok(r) => r,
                Err(e) => {
                    last_error = Some(format!("request error from {}: {}", url, e));
                    continue;
                }
            };

            if !response.status().is_success() {
                last_error = Some(format!("HTTP {} from {}", response.status(), url));
                continue;
            }

            if response
                .content_length()
                .is_some_and(|length| length > MAX_ASSET_PACK_DOWNLOAD_BYTES)
            {
                last_error = Some(format!("asset pack from {} exceeds 1 GiB", url));
                continue;
            }

            let mut output = match std::fs::File::create(&download_path) {
                Ok(file) => file,
                Err(error) => {
                    last_error = Some(format!("cannot create download file: {}", error));
                    break;
                }
            };
            let total = response.content_length();
            let mut stream = response.bytes_stream();
            let mut hasher = Sha256::new();
            let mut written = 0_u64;
            let mut last_progress = std::time::Instant::now();
            let mut stream_error = None;
            while let Some(chunk) = stream.next().await {
                if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                    drop(output);
                    let _ = std::fs::remove_file(&download_path);
                    return Err("Setup cancelled. You can retry when ready.".into());
                }
                let chunk = match chunk {
                    Ok(chunk) => chunk,
                    Err(error) => {
                        stream_error = Some(format!("body read error from {}: {}", url, error));
                        break;
                    }
                };
                written = written.saturating_add(chunk.len() as u64);
                if written > MAX_ASSET_PACK_DOWNLOAD_BYTES {
                    stream_error = Some(format!("asset pack from {} exceeds 1 GiB", url));
                    break;
                }
                if let Err(error) = output.write_all(&chunk) {
                    stream_error = Some(format!("download write failed: {}", error));
                    break;
                }
                hasher.update(&chunk);
                if last_progress.elapsed() >= std::time::Duration::from_millis(150) {
                    progress(written, total);
                    last_progress = std::time::Instant::now();
                }
            }
            drop(output);
            if let Some(error) = stream_error {
                last_error = Some(error);
                let _ = std::fs::remove_file(&download_path);
                continue;
            }
            if written == 0 {
                last_error = Some(format!("empty response from {}", url));
                let _ = std::fs::remove_file(&download_path);
                continue;
            }
            // The pack carries a native library and ML models that will be
            // loaded into the process: never install one that doesn't match
            // the SHA256SUMS published with the same release.
            let actual = format!("{:x}", hasher.finalize());
            if let Err(error) = verify_release_checksum(&client, url, &actual).await {
                last_error = Some(error);
                let _ = std::fs::remove_file(&download_path);
                continue;
            }
            progress(written, total);
            downloaded = true;
            break;
        }

        if !downloaded {
            tracing::warn!(
                "Asset pack download failed: {}",
                last_error.unwrap_or_default()
            );
            return Err(
                "Couldn't download or verify feature files. Check your internet connection and retry.".into(),
            );
        }
        (download_path, true)
    };

    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
        if remove_archive_after {
            let _ = std::fs::remove_file(&archive_path);
        }
        return Err("Setup cancelled. You can retry when ready.".into());
    }

    let install_root_for_worker = install_root.clone();
    let install_parent_for_worker = install_parent.to_path_buf();
    tokio::task::spawn_blocking(move || {
        install_downloaded_asset_pack(
            &archive_path,
            remove_archive_after,
            &install_root_for_worker,
            &install_parent_for_worker,
            feature,
        )
    })
    .await
    .map_err(|error| format!("Asset installation worker failed: {error}"))??;

    Ok(format!("Assets installed to {}", install_root.display()))
}

/// Check `actual_sha256` against the `SHA256SUMS` file that sits next to
/// `url` in the same GitHub release.
async fn verify_release_checksum(
    client: &reqwest::Client,
    url: &str,
    actual_sha256: &str,
) -> Result<(), String> {
    let (base, file_name) = url
        .rsplit_once('/')
        .ok_or_else(|| format!("cannot derive checksum location from {url}"))?;
    let sums_url = format!("{base}/SHA256SUMS");
    let body = client
        .get(&sums_url)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|error| format!("checksum list unavailable at {sums_url}: {error}"))?
        .text()
        .await
        .map_err(|error| format!("checksum list unreadable at {sums_url}: {error}"))?;
    let expected = crate::services::self_replace::parse_sha256sums(&body, file_name)
        .ok_or_else(|| format!("{sums_url} has no entry for {file_name}"))?;
    if expected.eq_ignore_ascii_case(actual_sha256) {
        Ok(())
    } else {
        Err(format!(
            "checksum mismatch for {url}: expected {expected}, got {actual_sha256}"
        ))
    }
}

fn install_downloaded_asset_pack(
    archive_path: &Path,
    remove_archive_after: bool,
    install_root: &Path,
    install_parent: &Path,
    feature: AssetFeature,
) -> Result<(), String> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let staging = install_parent.join(format!(
        ".smriti-assets-installing-{}-{nonce}",
        std::process::id()
    ));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)
            .map_err(|e| format!("Failed clearing stale asset staging directory: {e}"))?;
    }
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("Failed creating asset staging directory: {e}"))?;

    let install_result: Result<(), String> = (|| {
        extract_asset_archive(archive_path, &staging)?;
        prepare_staged_feature_pack(&staging, feature)?;
        // A legacy combined archive may contain other features. Install only
        // what was requested and missing; never replace a runtime DLL in use.
        let health = asset_health();
        for (directory, needed) in [
            (
                "libs",
                matches!(
                    feature,
                    AssetFeature::All | AssetFeature::Faces | AssetFeature::Visual
                ) && health.missing_onnx_runtime,
            ),
            (
                "models",
                matches!(feature, AssetFeature::All | AssetFeature::Faces)
                    && health.missing_face_models,
            ),
            (
                "data",
                matches!(feature, AssetFeature::All | AssetFeature::Places)
                    && health.missing_geonames_db,
            ),
            (
                "assistant",
                feature == AssetFeature::Assistant && !assistant_installed(),
            ),
        ] {
            if needed {
                merge_asset_tree(&staging.join(directory), &install_root.join(directory))?;
            }
        }
        Ok(())
    })();

    let cleanup_result = std::fs::remove_dir_all(&staging);
    if remove_archive_after {
        let _ = std::fs::remove_file(archive_path);
    }
    install_result?;
    if let Err(error) = cleanup_result {
        tracing::warn!(
            "Assets installed, but staging cleanup failed at {}: {}",
            staging.display(),
            error
        );
    }

    Ok(())
}

#[cfg(test)]
fn prepare_staged_asset_pack(staging: &Path) -> Result<(), String> {
    prepare_staged_feature_pack(staging, AssetFeature::All)
}

fn prepare_staged_feature_pack(staging: &Path, feature: AssetFeature) -> Result<(), String> {
    // v0.3.1's published pack accidentally contained GeoNames source text
    // but no geonames.db. Repair that pack locally so one-click setup works
    // for existing releases as well as corrected future ones.
    let staged_geonames = staging.join("data").join("geonames.db");
    if matches!(feature, AssetFeature::All | AssetFeature::Places)
        && !crate::db::geonames::geonames_db_is_current(&staged_geonames)
    {
        let cities = staging.join("data").join("cities1000.txt");
        let countries = staging.join("data").join("country_codes.txt");
        if cities.is_file() && countries.is_file() {
            crate::db::geonames::build_geonames_db(staging)?;
        }
    }

    if feature == AssetFeature::Assistant {
        if !assistant_installed_in_root(staging) {
            return Err("Downloaded Assistant pack is incomplete.".to_string());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let server = staging.join("assistant").join(ASSISTANT_SERVER);
            std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("Failed marking the Assistant server executable: {e}"))?;
        }
        return Ok(());
    }

    // Validate this download itself. Looking across all candidate roots could
    // let an old development asset mask an incomplete release archive.
    let health = asset_health_in_root(staging);
    if feature.needs_pack(&health) {
        return Err(format!(
            "Downloaded asset pack is incomplete. {}",
            health.summary()
        ));
    }
    Ok(())
}

fn extract_asset_archive(archive_path: &Path, destination: &Path) -> Result<(), String> {
    let reader = std::fs::File::open(archive_path)
        .map_err(|e| format!("Failed opening downloaded asset zip: {}", e))?;
    let mut archive = ZipArchive::new(reader).map_err(|e| format!("Invalid asset zip: {}", e))?;
    if archive.len() > MAX_ASSET_PACK_FILES {
        return Err(format!(
            "Asset zip contains too many entries ({}; maximum {})",
            archive.len(),
            MAX_ASSET_PACK_FILES
        ));
    }

    let mut expanded_bytes = 0_u64;
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("Failed reading zip entry {}: {}", i, e))?;
        expanded_bytes = expanded_bytes
            .checked_add(file.size())
            .ok_or_else(|| "Asset zip expanded size overflow".to_string())?;
        if expanded_bytes > MAX_ASSET_PACK_EXPANDED_BYTES {
            return Err("Asset zip expands beyond the 2 GiB safety limit".to_string());
        }
        let enclosed = file.enclosed_name().ok_or_else(|| {
            format!(
                "Unsafe path in zip entry: {}",
                String::from_utf8_lossy(file.name_raw())
            )
        })?;

        let out_path = destination.join(enclosed);
        if file.is_dir() {
            std::fs::create_dir_all(&out_path)
                .map_err(|e| format!("Failed creating directory {}: {}", out_path.display(), e))?;
            continue;
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed creating parent directory {}: {}",
                    parent.display(),
                    e
                )
            })?;
        }

        let mut out = std::fs::File::create(&out_path)
            .map_err(|e| format!("Failed creating {}: {}", out_path.display(), e))?;
        std::io::copy(&mut file, &mut out)
            .map_err(|e| format!("Failed writing {}: {}", out_path.display(), e))?;
    }
    Ok(())
}

fn merge_asset_tree(source: &Path, destination: &Path) -> Result<(), String> {
    std::fs::create_dir_all(destination)
        .map_err(|e| format!("Failed creating {}: {}", destination.display(), e))?;
    for entry in std::fs::read_dir(source)
        .map_err(|e| format!("Failed reading {}: {}", source.display(), e))?
    {
        let entry = entry.map_err(|e| format!("Failed reading asset entry: {}", e))?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        if entry
            .file_type()
            .map_err(|e| format!("Failed reading asset file type: {}", e))?
            .is_dir()
        {
            merge_asset_tree(&source_path, &destination_path)?;
        } else {
            let temp_path = destination_path.with_extension("smriti-installing");
            std::fs::copy(&source_path, &temp_path).map_err(|e| {
                format!(
                    "Failed staging asset {} to {}: {}",
                    source_path.display(),
                    temp_path.display(),
                    e
                )
            })?;
            if destination_path.exists() {
                std::fs::remove_file(&destination_path).map_err(|e| {
                    format!(
                        "Failed replacing asset {}: {}",
                        destination_path.display(),
                        e
                    )
                })?;
            }
            std::fs::rename(&temp_path, &destination_path).map_err(|e| {
                format!(
                    "Failed installing asset {}: {}",
                    destination_path.display(),
                    e
                )
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_runtime_from_asset_pack_platform_subdir() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime_dir = if let Some(platform_dir) = ort_platform_dir() {
            temp.path()
                .join("libs")
                .join("onnxruntime")
                .join(platform_dir)
        } else {
            temp.path().join("libs").join("onnxruntime")
        };
        std::fs::create_dir_all(&runtime_dir).expect("runtime dir");
        let runtime = runtime_dir.join(ORT_LIB_NAME);
        std::fs::write(&runtime, vec![0_u8; MIN_BINARY_ASSET_BYTES as usize])
            .expect("runtime marker");

        assert_eq!(onnx_runtime_path_in_root(temp.path()), Some(runtime));
    }

    #[test]
    fn runtime_install_path_matches_asset_pack_layout() {
        let path = onnx_runtime_install_path();
        let suffix = if let Some(platform_dir) = ort_platform_dir() {
            PathBuf::from("libs")
                .join("onnxruntime")
                .join(platform_dir)
                .join(ORT_LIB_NAME)
        } else {
            PathBuf::from("libs").join("onnxruntime").join(ORT_LIB_NAME)
        };

        assert!(path.ends_with(suffix));
    }

    #[test]
    fn default_asset_pack_matches_running_app_version() {
        assert!(ASSET_PACK_URL_DEFAULT.contains(&format!(
            "/v{}/Smriti-Assets.zip",
            env!("CARGO_PKG_VERSION")
        )));
    }

    #[test]
    fn feature_setup_checks_only_required_assets() {
        let mut health = AssetHealth {
            missing_face_models: true,
            missing_onnx_runtime: false,
            missing_geonames_db: true,
        };
        assert!(AssetFeature::All.needs_pack(&health));
        assert!(AssetFeature::Faces.needs_pack(&health));
        assert!(AssetFeature::Places.needs_pack(&health));
        assert!(!AssetFeature::Visual.needs_pack(&health));
        health.missing_face_models = false;
        assert!(!AssetFeature::Faces.needs_pack(&health));
        health.missing_onnx_runtime = true;
        assert!(AssetFeature::Faces.needs_pack(&health));
        assert!(AssetFeature::Visual.needs_pack(&health));
    }

    #[test]
    fn incomplete_model_directory_does_not_mask_installed_faces() {
        let temp = tempfile::tempdir().unwrap();
        let incomplete = temp.path().join("incomplete");
        let installed = temp.path().join("installed");
        std::fs::create_dir_all(incomplete.join("models/semantic")).unwrap();
        std::fs::create_dir_all(installed.join("models")).unwrap();
        let marker = vec![0_u8; MIN_BINARY_ASSET_BYTES as usize];
        std::fs::write(installed.join("models/scrfd_10g_bnkps.onnx"), &marker).unwrap();
        std::fs::write(installed.join("models/embedder.onnx"), marker).unwrap();
        assert_eq!(
            select_face_model_dir(&[incomplete, installed.clone()], "embedder.onnx"),
            Some(installed.join("models"))
        );
    }

    #[test]
    fn places_pack_does_not_require_models_or_runtime() {
        let temp = tempfile::tempdir().expect("tempdir");
        assert!(prepare_staged_feature_pack(temp.path(), AssetFeature::Places).is_err());
        let data = temp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("country_codes.txt"), "ZZ\tTest Country\n").unwrap();
        let cities = (1..=1_001).map(|id| format!(
            "{id}\tCity {id}\tCity {id}\t\t1.0\t2.0\tP\tPPL\tZZ\t\t\t\t\t\t{id}\t\t\tUTC\t2026-01-01\n"
        )).collect::<String>();
        std::fs::write(data.join("cities1000.txt"), cities).unwrap();
        prepare_staged_feature_pack(temp.path(), AssetFeature::Places).unwrap();
        assert!(prepare_staged_feature_pack(temp.path(), AssetFeature::Faces).is_err());
    }

    #[test]
    fn rejects_truncated_runtime_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime_dir = temp.path().join("libs").join("onnxruntime");
        std::fs::create_dir_all(&runtime_dir).expect("runtime dir");
        std::fs::write(runtime_dir.join(ORT_LIB_NAME), b"download error page")
            .expect("runtime marker");

        assert_eq!(onnx_runtime_path_in_root(temp.path()), None);
    }

    #[test]
    fn repairs_published_pack_with_geonames_sources_but_no_database() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let data = root.join("data");
        let models = root.join("models");
        let runtime_dir = if let Some(platform_dir) = ort_platform_dir() {
            root.join("libs").join("onnxruntime").join(platform_dir)
        } else {
            root.join("libs").join("onnxruntime")
        };
        std::fs::create_dir_all(&data).expect("data");
        std::fs::create_dir_all(&models).expect("models");
        std::fs::create_dir_all(&runtime_dir).expect("runtime");
        std::fs::write(data.join("country_codes.txt"), "ZZ\tTest Country\n").expect("countries");
        let mut cities = String::new();
        for id in 1..=1_001 {
            cities.push_str(&format!(
                "{id}\tCity {id}\tCity {id}\t\t1.0\t2.0\tP\tPPL\tZZ\t\t\t\t\t\t{id}\t\t\tUTC\t2026-01-01\n"
            ));
        }
        std::fs::write(data.join("cities1000.txt"), cities).expect("cities");
        let marker = vec![0_u8; MIN_BINARY_ASSET_BYTES as usize];
        std::fs::write(models.join("scrfd_10g_bnkps.onnx"), &marker).expect("detector");
        std::fs::write(models.join("adaface_ir101_webface12m.onnx"), &marker).expect("embedder");
        std::fs::write(runtime_dir.join(ORT_LIB_NAME), marker).expect("runtime");

        prepare_staged_asset_pack(root).expect("repair and validate pack");

        assert!(crate::db::geonames::geonames_db_is_current(
            &data.join("geonames.db")
        ));
    }
}
