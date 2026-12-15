//! Per-install-method update download + install logic.
//!
//! The update checker hands us a `LatestRelease` and the detected
//! `InstallMethod`; this module picks the right artifact, downloads
//! it, verifies its SHA256 against the published `SHA256SUMS`, and
//! either self-replaces the running binary or triggers the platform
//! installer.
//!
//! Critical invariant: for package-manager installs we **never**
//! download or replace anything. The package manager owns the
//! binary; stomping on it would confuse the system. Callers should
//! check `InstallMethod` before calling `install_update`, but the
//! function defensively short-circuits on those variants anyway.

use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::install_method::InstallMethod;
use super::update_checker::{LatestRelease, ReleaseAsset};

/// What happened when the user clicked "Download update".
#[derive(Debug, Clone)]
// arms; Rust's dead-code pass can't see through.
pub enum InstallOutcome {
    /// The running binary was replaced in place. The UI should prompt
    /// the user to relaunch.
    ReplacedRestartRequired,

    /// A platform installer was spawned (msiexec, `open dmg`). The app
    /// should exit so the installer can complete. The UI prompts.
    InstallerLaunched { installer: String },

    /// The user's install method is managed externally (apt, brew, ...).
    /// Banner should have shown the upgrade command; we refused to
    /// touch the install.
    HandedOffToPackageManager { name: String, upgrade_cmd: String },

    /// The install method is unknown; open the release page in the
    /// user's default browser as a fallback.
    OpenedReleasePage { url: String },
}

/// Errors from the install pipeline. Distinguished so the UI can
/// decide whether to show a retry affordance.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("no matching release asset for this platform")]
    NoAssetForPlatform,

    #[error("SHA256SUMS file missing from the release")]
    NoChecksumFile,

    #[error("downloaded {got} bytes, expected {expected}")]
    SizeMismatch { got: u64, expected: u64 },

    #[error("SHA256 checksum mismatch for {asset}")]
    ChecksumMismatch { asset: String },

    #[error("SHA256SUMS does not list an entry for {asset}")]
    ChecksumEntryMissing { asset: String },

    #[error("network error while downloading: {0}")]
    Network(String),

    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to replace running binary: {0}")]
    Replace(String),

    #[error("failed to launch platform installer: {0}")]
    SpawnInstaller(String),

    #[error("failed to open the release page: {0}")]
    OpenBrowser(String),
}

/// Full install flow. Dispatches to the right strategy based on the
/// detected install method.
///
/// `progress` is an optional callback invoked with
/// `(downloaded_bytes, total_bytes)` as bytes stream in, so the UI
/// can render a progress bar. Called at most every ~256 KB.
pub type ProgressCallback = Box<dyn FnMut(u64, u64) + Send>;

pub async fn install_update(
    method: InstallMethod,
    latest: LatestRelease,
    progress: Option<ProgressCallback>,
) -> Result<InstallOutcome, UpdateError> {
    match method {
        // Managed externally — never download.
        InstallMethod::PackageManager { name, upgrade_cmd } => {
            Ok(InstallOutcome::HandedOffToPackageManager { name, upgrade_cmd })
        }

        // Unknown install → open the release page instead of guessing.
        InstallMethod::Unknown | InstallMethod::SourceBuild => {
            open_in_browser(&latest.html_url)?;
            Ok(InstallOutcome::OpenedReleasePage {
                url: latest.html_url,
            })
        }

        // AppImage on Linux or portable zip on Windows: atomic swap.
        InstallMethod::Portable => {
            // Archives are not executables. Until archive extraction and bundle
            // installation are supported, use the release page on those systems.
            if !cfg!(target_os = "linux") || std::env::var_os("APPIMAGE").is_none() {
                open_in_browser(&latest.html_url)?;
                return Ok(InstallOutcome::OpenedReleasePage {
                    url: latest.html_url,
                });
            }
            let asset = pick_portable_asset(&latest.assets)?.clone();
            let downloaded = download_and_verify(&asset, &latest.assets, progress).await?;
            replace_running_binary(&downloaded).await?;
            Ok(InstallOutcome::ReplacedRestartRequired)
        }

        // .deb/.rpm from the release: nothing to upgrade through, and
        // installing a system package needs the user's own package tool.
        InstallMethod::LinuxPackage { .. } => {
            open_in_browser(&latest.html_url)?;
            Ok(InstallOutcome::OpenedReleasePage {
                url: latest.html_url,
            })
        }

        // Windows NSIS: download the new setup and run it in passive mode.
        // The installer closes the running app, updates and relaunches it.
        InstallMethod::NsisInstaller => {
            let asset = pick_nsis_asset(&latest.assets)?.clone();
            let downloaded = download_and_verify(&asset, &latest.assets, progress).await?;
            launch_nsis(&downloaded)?;
            downloaded
                .keep()
                .map_err(|error| UpdateError::Io(error.error))?;
            Ok(InstallOutcome::InstallerLaunched {
                installer: asset.name,
            })
        }

        // Windows MSI: download + invoke msiexec with UAC.
        InstallMethod::MsiInstaller => {
            let asset = pick_msi_asset(&latest.assets)?.clone();
            let downloaded = download_and_verify(&asset, &latest.assets, progress).await?;
            launch_msi(&downloaded)?;
            downloaded
                .keep()
                .map_err(|error| UpdateError::Io(error.error))?;
            Ok(InstallOutcome::InstallerLaunched {
                installer: asset.name,
            })
        }

        // macOS .dmg: download + open so the user drags into /Applications.
        InstallMethod::MacOsApp => {
            let asset = pick_dmg_asset(&latest.assets)?.clone();
            let downloaded = download_and_verify(&asset, &latest.assets, progress).await?;
            open_dmg(&downloaded)?;
            downloaded
                .keep()
                .map_err(|error| UpdateError::Io(error.error))?;
            Ok(InstallOutcome::InstallerLaunched {
                installer: asset.name,
            })
        }
    }
}

// --- Asset selection --------------------------------------------------

fn pick_portable_asset(assets: &[ReleaseAsset]) -> Result<&ReleaseAsset, UpdateError> {
    #[cfg(target_os = "linux")]
    let patterns: &[&str] = &[".AppImage"];
    #[cfg(target_os = "windows")]
    let patterns: &[&str] = &["pc-windows-msvc.zip", "windows-x64.zip"];
    #[cfg(target_os = "macos")]
    let patterns: &[&str] = &["apple-darwin.tar.gz"];

    assets
        .iter()
        .find(|a| {
            patterns.iter().any(|p| a.name.ends_with(p))
                && asset_matches_arch(&a.name, std::env::consts::ARCH)
        })
        .ok_or(UpdateError::NoAssetForPlatform)
}

fn pick_msi_asset(assets: &[ReleaseAsset]) -> Result<&ReleaseAsset, UpdateError> {
    assets
        .iter()
        .find(|a| {
            a.name.to_ascii_lowercase().ends_with(".msi")
                && asset_matches_arch(&a.name, std::env::consts::ARCH)
        })
        .ok_or(UpdateError::NoAssetForPlatform)
}

fn pick_nsis_asset(assets: &[ReleaseAsset]) -> Result<&ReleaseAsset, UpdateError> {
    assets
        .iter()
        .find(|a| {
            a.name.to_ascii_lowercase().ends_with("-setup.exe")
                && asset_matches_arch(&a.name, std::env::consts::ARCH)
        })
        .ok_or(UpdateError::NoAssetForPlatform)
}

fn pick_dmg_asset(assets: &[ReleaseAsset]) -> Result<&ReleaseAsset, UpdateError> {
    assets
        .iter()
        .find(|a| {
            a.name.to_ascii_lowercase().ends_with(".dmg")
                && asset_matches_arch(&a.name, std::env::consts::ARCH)
        })
        .ok_or(UpdateError::NoAssetForPlatform)
}

fn asset_matches_arch(name: &str, arch: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let aliases: &[&str] = match arch {
        "x86_64" => &["x86_64", "amd64", "x64"],
        "aarch64" => &["aarch64", "arm64", "apple-silicon"],
        _ => return false,
    };
    aliases.iter().any(|alias| name.contains(alias)) || name.contains("universal")
}

// --- Download + verify -------------------------------------------------

/// Download `asset` to a temp file and verify its SHA256 matches the
/// entry in the release's `SHA256SUMS` asset. Returns the path to the
/// verified temp file; caller is responsible for moving it into place.
async fn download_and_verify(
    asset: &ReleaseAsset,
    all_assets: &[ReleaseAsset],
    mut progress: Option<ProgressCallback>,
) -> Result<tempfile::TempPath, UpdateError> {
    let expected_hash = fetch_expected_hash(all_assets, &asset.name).await?;

    let staged = tempfile::Builder::new()
        .prefix("smriti-update-")
        .suffix(&format!("-{}", safe_temp_file_name(&asset.name)))
        .tempfile()?;
    let (file, temp_path) = staged.into_parts();
    let client = build_client()?;

    let response = client
        .get(&asset.browser_download_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| UpdateError::Network(e.to_string()))?;

    let total = response.content_length().unwrap_or(asset.size_bytes);
    let mut file = tokio::fs::File::from_std(file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_progress_report: u64 = 0;

    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| UpdateError::Network(e.to_string()))?;
        if asset.size_bytes != 0 && downloaded.saturating_add(chunk.len() as u64) > asset.size_bytes
        {
            return Err(UpdateError::SizeMismatch {
                got: downloaded + chunk.len() as u64,
                expected: asset.size_bytes,
            });
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        downloaded += chunk.len() as u64;

        if let Some(cb) = progress.as_mut() {
            // Report at most once per ~256 KB to keep the UI event
            // stream from drowning in ticks.
            if downloaded - last_progress_report > 256 * 1024 || downloaded == total {
                cb(downloaded, total);
                last_progress_report = downloaded;
            }
        }
    }
    file.flush().await?;
    file.sync_all().await?;
    drop(file);

    if asset.size_bytes != 0 && downloaded != asset.size_bytes {
        return Err(UpdateError::SizeMismatch {
            got: downloaded,
            expected: asset.size_bytes,
        });
    }

    let actual_hash = format!("{:x}", hasher.finalize());
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        // Clean up the tainted file so we don't accidentally install
        // it on a retry.
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(UpdateError::ChecksumMismatch {
            asset: asset.name.clone(),
        });
    }

    Ok(temp_path)
}

/// Download and parse the `SHA256SUMS` file, returning the expected
/// hash for `asset_name`.
async fn fetch_expected_hash(
    assets: &[ReleaseAsset],
    asset_name: &str,
) -> Result<String, UpdateError> {
    let sums_asset = assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS"))
        .ok_or(UpdateError::NoChecksumFile)?;

    let client = build_client()?;
    let body = client
        .get(&sums_asset.browser_download_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| UpdateError::Network(e.to_string()))?
        .text()
        .await
        .map_err(|e| UpdateError::Network(e.to_string()))?;

    parse_sha256sums(&body, asset_name).ok_or_else(|| UpdateError::ChecksumEntryMissing {
        asset: asset_name.to_string(),
    })
}

fn safe_temp_file_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len().max(1));
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('.');
    if trimmed.is_empty() {
        "download".into()
    } else {
        trimmed.to_string()
    }
}

/// Parse a single entry out of a standard `sha256sum` file. Each line
/// looks like: `<64-hex-chars>  <filename>` or `<64-hex-chars> *<filename>`.
pub(crate) fn parse_sha256sums(body: &str, want: &str) -> Option<String> {
    for line in body.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        let name = name.trim_start_matches('*');
        if name == want {
            return Some(hash.to_lowercase());
        }
    }
    None
}

fn build_client() -> Result<reqwest::Client, UpdateError> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(format!("smriti/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| UpdateError::Network(e.to_string()))
}

// --- Binary swap / installer spawn ------------------------------------

#[cfg(target_os = "linux")]
async fn replace_running_binary(new_binary: &Path) -> Result<(), UpdateError> {
    let current = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or_else(|| UpdateError::Replace("AppImage installation path is unavailable".into()))?;
    let new_binary = new_binary.to_path_buf();
    let current_clone = current.clone();

    tokio::task::spawn_blocking(move || -> Result<(), UpdateError> {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;

        let parent = current_clone.parent().ok_or_else(|| {
            UpdateError::Replace("AppImage installation directory is unavailable".into())
        })?;
        // The download usually lives on another filesystem. Copy into the
        // destination directory first, fsync it, then atomically rename over
        // the running AppImage. Linux permits replacing an executing inode.
        let mut source = std::fs::File::open(&new_binary)?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        std::io::copy(&mut source, &mut staged)?;
        staged.flush()?;
        let mut permissions = staged.as_file().metadata()?.permissions();
        permissions.set_mode(permissions.mode() | 0o755);
        staged.as_file().set_permissions(permissions)?;
        staged.as_file().sync_all()?;
        staged
            .persist(&current_clone)
            .map_err(|error| UpdateError::Io(error.error))?;
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    })
    .await
    .map_err(|e| UpdateError::Replace(format!("spawn_blocking panicked: {}", e)))??;

    Ok(())
}

#[cfg(not(target_os = "linux"))]
async fn replace_running_binary(_new_binary: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::Replace(
        "in-place replacement is only supported for Linux AppImages".into(),
    ))
}

#[cfg(target_os = "windows")]
fn launch_msi(msi: &Path) -> Result<(), UpdateError> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("msiexec")
        .arg("/i")
        .arg(msi)
        .arg("/passive")
        .arg("/norestart")
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP so our exit
        // doesn't take msiexec down with us.
        .creation_flags(0x0000_0008 | 0x0000_0200)
        .spawn()
        .map(|_| ())
        .map_err(|e| UpdateError::SpawnInstaller(e.to_string()))
}

/// `/P` is Tauri's passive mode (progress only, no questions) and `/R`
/// relaunches Smriti once the files are replaced.
#[cfg(target_os = "windows")]
fn launch_nsis(setup: &Path) -> Result<(), UpdateError> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(setup)
        .args(["/P", "/R"])
        .creation_flags(0x0000_0008 | 0x0000_0200)
        .spawn()
        .map(|_| ())
        .map_err(|e| UpdateError::SpawnInstaller(e.to_string()))
}

#[cfg(not(target_os = "windows"))]
fn launch_nsis(_setup: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::SpawnInstaller(
        "NSIS setup is only supported on Windows".into(),
    ))
}

#[cfg(not(target_os = "windows"))]
fn launch_msi(_msi: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::SpawnInstaller(
        "MSI launch is only supported on Windows".into(),
    ))
}

#[cfg(target_os = "macos")]
fn open_dmg(dmg: &Path) -> Result<(), UpdateError> {
    std::process::Command::new("open")
        .arg("-g")
        .arg(dmg)
        .spawn()
        .map(|_| ())
        .map_err(|e| UpdateError::SpawnInstaller(e.to_string()))
}

#[cfg(not(target_os = "macos"))]
fn open_dmg(_dmg: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::SpawnInstaller(
        "DMG launch is only supported on macOS".into(),
    ))
}

fn open_in_browser(url: &str) -> Result<(), UpdateError> {
    open::that(url).map_err(|e| UpdateError::OpenBrowser(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_assets_must_match_the_running_architecture() {
        assert!(asset_matches_arch("Smriti-Linux-x64.AppImage", "x86_64"));
        assert!(!asset_matches_arch("Smriti-Linux-x64.AppImage", "aarch64"));
        assert!(asset_matches_arch(
            "Smriti-macOS-Apple-Silicon.dmg",
            "aarch64"
        ));
        assert!(!asset_matches_arch(
            "Smriti-macOS-Apple-Silicon.dmg",
            "x86_64"
        ));
        assert!(!asset_matches_arch("Smriti.dmg", "x86_64"));
        // The name release.yml gives the Windows installer.
        assert!(asset_matches_arch("Smriti-Windows-x64-Setup.exe", "x86_64"));
    }

    #[test]
    fn installer_assets_follow_tauri_release_names() {
        let asset = |name: &str| ReleaseAsset {
            name: name.into(),
            browser_download_url: String::new(),
            size_bytes: 0,
        };
        let assets = vec![
            asset("Smriti_0.5.0_x64_en-US.msi"),
            asset("Smriti_0.5.0_x64-setup.exe"),
            asset("Smriti_0.5.0_aarch64.dmg"),
        ];
        if std::env::consts::ARCH == "x86_64" {
            assert_eq!(
                pick_nsis_asset(&assets).unwrap().name,
                "Smriti_0.5.0_x64-setup.exe"
            );
            assert_eq!(
                pick_msi_asset(&assets).unwrap().name,
                "Smriti_0.5.0_x64_en-US.msi"
            );
        }
    }

    #[test]
    fn sha256sums_parse_plain_format() {
        let body = "\
abc123  Smriti-x86_64.AppImage
def456  Smriti-Setup-x64.msi
";
        assert_eq!(
            parse_sha256sums(body, "Smriti-x86_64.AppImage"),
            Some("abc123".to_string())
        );
        assert_eq!(
            parse_sha256sums(body, "Smriti-Setup-x64.msi"),
            Some("def456".to_string())
        );
    }

    #[test]
    fn sha256sums_parse_binary_star_format() {
        // Some sha256sum implementations use `*` to mark binary mode.
        let body = "abc123 *Smriti-x86_64.AppImage\n";
        assert_eq!(
            parse_sha256sums(body, "Smriti-x86_64.AppImage"),
            Some("abc123".to_string())
        );
    }

    #[test]
    fn sha256sums_returns_none_when_missing() {
        let body = "abc123  other-file\n";
        assert!(parse_sha256sums(body, "Smriti-x86_64.AppImage").is_none());
    }

    #[test]
    fn sha256sums_skips_blank_lines() {
        let body = "\n\nabc123  Smriti-x86_64.AppImage\n\n";
        assert_eq!(
            parse_sha256sums(body, "Smriti-x86_64.AppImage"),
            Some("abc123".to_string())
        );
    }

    #[test]
    fn temp_file_name_removes_path_separators() {
        assert_eq!(
            safe_temp_file_name("../Smriti Setup/x64.msi"),
            "_Smriti_Setup_x64.msi"
        );
        assert_eq!(safe_temp_file_name("..."), "download");
    }
}
