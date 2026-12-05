//! Notice when the open library's drive goes away, and when it's back.
//!
//! External drives get unplugged, sleep, or drop off on a flaky cable. When
//! the library folder disappears Smriti stops its background work (a scan
//! or thumbnail pass can only fail, and failed photos would be counted as
//! attempted), tells the window, and keeps looking. When the folder is back
//! the window reopens the library and carries on.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::events::{EV_LIBRARY_DISCONNECTED, EV_LIBRARY_RECONNECTED};
use crate::state::AppState;

const EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Serialize)]
struct DrivePayload {
    drive_root: String,
}

/// Watch `drive_root` for as long as library session `session` is open.
pub fn watch(app: AppHandle, drive_root: PathBuf, session: u64) {
    tauri::async_runtime::spawn(async move {
        let mut present = true;
        loop {
            tokio::time::sleep(EVERY).await;
            let state = app.state::<AppState>();
            if state.active_session.load(Ordering::Acquire) != session {
                return; // another library, or none, is open now
            }
            let root = drive_root.clone();
            // A vanished drive can make the check itself slow; never let
            // it block the async runtime.
            let now = tauri::async_runtime::spawn_blocking(move || root.is_dir())
                .await
                .unwrap_or(false);
            if now == present {
                continue;
            }
            present = now;
            let payload = DrivePayload {
                drive_root: drive_root.display().to_string(),
            };
            if present {
                tracing::info!("Library drive is back: {}", drive_root.display());
                let _ = app.emit(EV_LIBRARY_RECONNECTED, payload);
            } else {
                tracing::warn!("Library drive disconnected: {}", drive_root.display());
                state.jobs.lock().await.cancel_library_scoped();
                let _ = app.emit(EV_LIBRARY_DISCONNECTED, payload);
            }
        }
    });
}
