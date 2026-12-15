//! Place names for journeys: the GeoNames places (villages, passes, lakes,
//! temples) of each country the library has photos in, downloaded once in
//! the background. Each request names only the country.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, State};

use smriti::services::geocoding::GeocodingService;
use smriti::services::places::{self, DownloadError};

use crate::events::EV_PLACES_INSTALLED;
use crate::state::AppState;
use crate::{CommandError, CommandResult};

/// A country that failed to download isn't tried again before this.
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
struct Progress {
    running: bool,
    failed: HashMap<String, Instant>,
}

fn progress() -> MutexGuard<'static, Progress> {
    static PROGRESS: OnceLock<Mutex<Progress>> = OnceLock::new();
    PROGRESS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Download the places of every country the open library has photos in
/// that isn't installed yet, one at a time, in the background. Returns at
/// once; `places:installed` is emitted as each country arrives. Offline,
/// it stops and tries again on a later call; a country that failed waits
/// an hour.
#[tauri::command]
pub async fn places_ensure(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    let drive_root = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        lib.drive_root.clone()
    };
    let start = {
        let mut p = progress();
        !std::mem::replace(&mut p.running, true)
    };
    if start {
        let spawned = std::thread::Builder::new()
            .name("places-download".into())
            .spawn(move || {
                // However this ends, the next call may start again.
                struct Done;
                impl Drop for Done {
                    fn drop(&mut self) {
                        progress().running = false;
                    }
                }
                let _done = Done;
                ensure(&app, &drive_root);
            });
        if let Err(e) = spawned {
            progress().running = false;
            return Err(CommandError::internal(format!("places: {e}")));
        }
    }
    Ok(())
}

fn ensure(app: &AppHandle, drive_root: &std::path::Path) {
    let geonames = smriti::db::geonames::geonames_db_path();
    let Ok(geo) = GeocodingService::new(&geonames) else {
        // Without the bundled towns there's no telling which countries.
        return;
    };
    let wanted: Vec<String> = {
        let Ok(conn) = smriti::db::open_secondary(&smriti::db::db_path_for(drive_root)) else {
            return;
        };
        places::countries_with_photos(&conn, &geo)
            .into_iter()
            .map(|(code, _)| code)
            .collect()
    };
    drop(geo);

    let db = places::places_db_path();
    let have: Vec<String> = places::installed(&db).into_iter().map(|c| c.code).collect();
    for code in wanted.iter().filter(|c| !have.contains(c)) {
        if progress()
            .failed
            .get(code)
            .is_some_and(|t| t.elapsed() < RETRY_AFTER)
        {
            continue;
        }
        tracing::info!("places: downloading {code}");
        match places::fetch_country(&db, code) {
            Ok(n) => {
                progress().failed.remove(code);
                tracing::info!("places: {code} installed, {n} places");
                let _ = app.emit(EV_PLACES_INSTALLED, ());
            }
            Err(DownloadError::Offline(e)) => {
                progress().failed.insert(code.clone(), Instant::now());
                tracing::info!("places: offline, trying later: {e}");
                break;
            }
            Err(DownloadError::Failed(e)) => {
                progress().failed.insert(code.clone(), Instant::now());
                tracing::warn!("places: {code} failed: {e}");
            }
        }
    }
}
