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

/// The packs behind the optional features. They have a release of their own,
/// shared by app releases, because they change far less often: built by
/// .github/workflows/assets.yml.
const ASSET_PACKS_URL: &str =
    "https://github.com/ChivukulaVirinchi/photovault/releases/download/assets-v1";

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
        !self.missing_packs(health).is_empty()
    }

    /// The packs this feature still needs. No file is in two of them.
    fn missing_packs(self, health: &AssetHealth) -> Vec<String> {
        let mut packs = Vec::new();
        if matches!(self, Self::All | Self::Faces) && health.missing_face_models {
            packs.push("Smriti-Faces.zip".to_string());
        }
        if matches!(self, Self::All | Self::Faces | Self::Visual) && health.missing_onnx_runtime {
            packs.push(format!("Smriti-Runtime-{PACK_OS}.zip"));
        }
        if matches!(self, Self::All | Self::Places) && health.missing_geonames_db {
            packs.push("Smriti-Places.zip".to_string());
        }
        if self == Self::Assistant && !assistant_installed() {
            packs.push("Smriti-Assistant-Model.zip".to_string());
            packs.push(format!("Smriti-Assistant-{PACK_OS}.zip"));
        }
        packs
    }
}

#[cfg(target_os = "windows")]
const PACK_OS: &str = "Windows";
#[cfg(target_os = "macos")]
const PACK_OS: &str = "macOS";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const PACK_OS: &str = "Linux";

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

/// `SMRITI_<name>`, or its name from before the rename.
fn asset_env(name: &str) -> Option<String> {
    std::env::var(format!("SMRITI_{name}"))
        .or_else(|_| std::env::var(format!("PHOTOVAULT_{name}")))
        .ok()
}

/// Where to get what `feature` still needs. SMRITI_ASSET_PACK_URL replaces
/// the published packs with one holding everything.
fn pack_urls(feature: AssetFeature) -> Vec<String> {
    if let Some(url) = asset_env("ASSET_PACK_URL") {
        return vec![url];
    }
    feature
        .missing_packs(&asset_health())
        .into_iter()
        .map(|name| format!("{ASSET_PACKS_URL}/{name}"))
        .collect()
}

/// How much setting up `feature` downloads, in bytes. Asks the internet, so
/// only on an explicit setup surface, never on the startup path.
pub async fn asset_download_size(feature: AssetFeature) -> Result<u64, String> {
    // A pack on disk is what setup installs: quote its size.
    if let Some(local) = asset_env("ASSET_PACK_PATH") {
        return std::fs::metadata(&local)
            .map(|m| m.len())
            .map_err(|e| format!("Failed to read SMRITI_ASSET_PACK_PATH {local}: {e}"));
    }
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let mut total = 0;
    for url in pack_urls(feature) {
        let size = client
            .head(&url)
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .ok()
            .and_then(|response| {
                response
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)?
                    .to_str()
                    .ok()?
                    .parse::<u64>()
                    .ok()
            })
            .filter(|n| *n > 0 && *n <= MAX_ASSET_PACK_DOWNLOAD_BYTES)
            .ok_or("Couldn't check the download size. Check your internet connection and retry.")?;
        total += size;
    }
    Ok(total)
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

    let local = asset_env("ASSET_PACK_PATH");
    let remove_archives_after = local.is_none();
    let mut archives = Vec::new();
    if let Some(local) = local {
        let metadata = std::fs::metadata(&local)
            .map_err(|e| format!("Failed to read SMRITI_ASSET_PACK_PATH {local}: {e}"))?;
        if !metadata.is_file() || metadata.len() > MAX_ASSET_PACK_DOWNLOAD_BYTES {
            return Err("Local asset pack is not a file or exceeds the 1 GiB limit".to_string());
        }
        archives.push(PathBuf::from(local));
    } else {
        let total = asset_download_size(feature).await?;
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .timeout(std::time::Duration::from_secs(30 * 60))
            .build()
            .map_err(|error| format!("Failed creating asset download client: {error}"))?;
        let mut before = 0;
        for (n, url) in pack_urls(feature).into_iter().enumerate() {
            let path = install_parent.join(format!(
                ".smriti-assets-download-{}-{n}.zip",
                std::process::id()
            ));
            archives.push(path.clone());
            let mut on_bytes = |written| progress(before + written, Some(total));
            match download_pack(&client, &url, &path, &mut on_bytes, cancel).await {
                Ok(written) => before += written,
                Err(error) => {
                    for archive in &archives {
                        let _ = std::fs::remove_file(archive);
                    }
                    if is_cancelled(cancel) {
                        return Err(CANCELLED.into());
                    }
                    tracing::warn!("Asset pack download failed: {error}");
                    return Err(
                        "Couldn't download or verify feature files. Check your internet connection and retry.".into(),
                    );
                }
            }
        }
    }

    let install_root_for_worker = install_root.clone();
    let install_parent_for_worker = install_parent.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let installed = install_downloaded_asset_packs(
            &archives,
            &install_root_for_worker,
            &install_parent_for_worker,
            feature,
        );
        if remove_archives_after {
            for archive in &archives {
                let _ = std::fs::remove_file(archive);
            }
        }
        installed
    })
    .await
    .map_err(|error| format!("Asset installation worker failed: {error}"))??;

    Ok(format!("Assets installed to {}", install_root.display()))
}

const CANCELLED: &str = "Setup cancelled. You can retry when ready.";

fn is_cancelled(cancel: Option<&std::sync::atomic::AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
}

/// Download one pack to `path` and check it. Returns its size.
async fn download_pack(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    on_bytes: &mut (dyn FnMut(u64) + Send),
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<u64, String> {
    let response = client
        .get(url)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|e| format!("request error from {url}: {e}"))?;
    let mut output =
        std::fs::File::create(path).map_err(|e| format!("cannot create download file: {e}"))?;
    let mut stream = response.bytes_stream();
    let mut hasher = Sha256::new();
    let mut written = 0_u64;
    let mut last_progress = std::time::Instant::now();
    while let Some(chunk) = stream.next().await {
        if is_cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let chunk = chunk.map_err(|e| format!("body read error from {url}: {e}"))?;
        written += chunk.len() as u64;
        if written > MAX_ASSET_PACK_DOWNLOAD_BYTES {
            return Err(format!("asset pack from {url} exceeds 1 GiB"));
        }
        output
            .write_all(&chunk)
            .map_err(|e| format!("download write failed: {e}"))?;
        hasher.update(&chunk);
        if last_progress.elapsed() >= std::time::Duration::from_millis(150) {
            on_bytes(written);
            last_progress = std::time::Instant::now();
        }
    }
    drop(output);
    // The packs carry native libraries and ML models that will be loaded
    // into the process: never install one that doesn't match the SHA256SUMS
    // published with the same release.
    verify_release_checksum(client, url, &format!("{:x}", hasher.finalize())).await?;
    on_bytes(written);
    Ok(written)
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

fn install_downloaded_asset_packs(
    archives: &[PathBuf],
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
        for archive in archives {
            extract_asset_archive(archive, &staging)?;
        }
        let health = asset_health();
        prepare_staged_feature_pack(&staging, feature, &health)?;
        // A pack holding everything may contain other features. Install only
        // what was requested and missing; never replace a runtime DLL in use.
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

/// Check that the download holds everything `feature` is missing, given
/// what is already `installed`.
fn prepare_staged_feature_pack(
    staging: &Path,
    feature: AssetFeature,
    installed: &AssetHealth,
) -> Result<(), String> {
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
    let staged = asset_health_in_root(staging);
    let health = AssetHealth {
        missing_face_models: installed.missing_face_models && staged.missing_face_models,
        missing_onnx_runtime: installed.missing_onnx_runtime && staged.missing_onnx_runtime,
        missing_geonames_db: installed.missing_geonames_db && staged.missing_geonames_db,
    };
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

    const NOTHING: AssetHealth = AssetHealth {
        missing_face_models: true,
        missing_onnx_runtime: true,
        missing_geonames_db: true,
    };

    #[test]
    fn a_feature_downloads_only_the_packs_it_still_needs() {
        let runtime = format!("Smriti-Runtime-{PACK_OS}.zip");
        assert_eq!(
            AssetFeature::All.missing_packs(&NOTHING),
            ["Smriti-Faces.zip", &runtime, "Smriti-Places.zip"]
        );
        assert_eq!(AssetFeature::Visual.missing_packs(&NOTHING), [runtime]);
        let with_runtime = AssetHealth {
            missing_onnx_runtime: false,
            ..NOTHING
        };
        assert_eq!(
            AssetFeature::Faces.missing_packs(&with_runtime),
            ["Smriti-Faces.zip"]
        );
        assert!(AssetFeature::All
            .missing_packs(&AssetHealth::default())
            .is_empty());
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
        assert!(prepare_staged_feature_pack(temp.path(), AssetFeature::Places, &NOTHING).is_err());
        let data = temp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("country_codes.txt"), "ZZ\tTest Country\n").unwrap();
        let cities = (1..=1_001).map(|id| format!(
            "{id}\tCity {id}\tCity {id}\t\t1.0\t2.0\tP\tPPL\tZZ\t\t\t\t\t\t{id}\t\t\tUTC\t2026-01-01\n"
        )).collect::<String>();
        std::fs::write(data.join("cities1000.txt"), cities).unwrap();
        crate::db::geonames::build_geonames_db(temp.path()).unwrap();
        prepare_staged_feature_pack(temp.path(), AssetFeature::Places, &NOTHING).unwrap();
        assert!(prepare_staged_feature_pack(temp.path(), AssetFeature::All, &NOTHING).is_err());
        // What is already installed needn't be in the download.
        let rest = AssetHealth {
            missing_geonames_db: true,
            ..AssetHealth::default()
        };
        prepare_staged_feature_pack(temp.path(), AssetFeature::All, &rest).unwrap();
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
}
