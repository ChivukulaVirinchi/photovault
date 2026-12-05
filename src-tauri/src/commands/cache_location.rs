//! Keep a library's thumbnails and face crops on this computer (#41).
//!
//! See `smriti::services::cache_location` for the model. These commands
//! report where the caches are, and move them with a background job that
//! copies first and switches only once everything is across, so nothing
//! is ever missing while the job runs.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use smriti::config::AppConfig;
use smriti::db::LIBRARY_METADATA_DIR;
use smriti::services::cache_location;

use crate::dto::JobIdDto;
use crate::jobs::{self, emit};
use crate::state::{AppState, JobKind};
use crate::{CommandError, CommandResult};

const EV_PROGRESS: &str = "cache_move:progress";
const EV_COMPLETE: &str = "cache_move:complete";

/// Apply this computer's choice for a library being opened. Returns the
/// folder its caches are kept in, when they are on this computer.
pub fn apply_on_open(app: &AppHandle, root: &Path, conn: &rusqlite::Connection) -> Option<PathBuf> {
    let chosen = cache_location::library_id(conn)
        .ok()
        .and_then(|id| AppConfig::load().local_caches.get(&id).cloned())
        .filter(|base| std::fs::create_dir_all(base).is_ok())
        .filter(|base| allow_media(app, base).is_ok());
    cache_location::place(root, chosen.clone());
    chosen
}

fn allow_media(app: &AppHandle, base: &Path) -> CommandResult<()> {
    app.asset_protocol_scope()
        .allow_directory(base.canonicalize()?, true)
        .map_err(|e| CommandError::Io {
            message: e.to_string(),
        })
}

/// Where this library's thumbnails and face crops are kept.
#[derive(Debug, Serialize)]
pub struct CacheLocationDto {
    /// Kept on this computer rather than in the library.
    pub on_this_computer: bool,
    /// The folder on this computer, when they are there.
    pub folder: Option<String>,
    /// Where they would go by default.
    pub default_folder: Option<String>,
    /// The library is on a removable drive, where this helps most.
    pub library_on_removable_drive: bool,
}

#[tauri::command]
pub async fn library_cache_location(state: State<'_, AppState>) -> CommandResult<CacheLocationDto> {
    let (root, db) = {
        let guard = state.library.read().await;
        let lib = guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.drive_root.clone(), lib.db.clone())
    };
    let id = {
        let db = db.lock().await;
        cache_location::library_id(&db.conn)?
    };
    let folder = cache_location::local_base(&root);
    let removable = cache_location::on_external_drive(&root);
    Ok(CacheLocationDto {
        on_this_computer: folder.is_some(),
        folder: folder.map(|f| f.display().to_string()),
        default_folder: cache_location::default_base(&id).map(|f| f.display().to_string()),
        library_on_removable_drive: removable,
    })
}

#[derive(Debug, Deserialize)]
pub struct CacheLocationSetArgs {
    pub on_this_computer: bool,
    /// A folder of the user's choosing; the default when absent.
    pub folder: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
struct CacheMoveProgressDto {
    job_id: String,
    stage: String,
    processed: u64,
    total: Option<u64>,
    message: Option<String>,
}

/// Move this library's thumbnails and face crops to this computer, or back
/// into the library. Copies in the background, then switches.
#[tauri::command]
pub async fn library_cache_location_set(
    app: AppHandle,
    state: State<'_, AppState>,
    args: CacheLocationSetArgs,
) -> CommandResult<JobIdDto> {
    start_move(&app, &state, args).await
}

/// Thumbnails on a spinning external drive make every scroll wait on the
/// disk. When a library there has no choice recorded on this computer,
/// move its caches here once, in the background. Choosing "keep in the
/// library" in Settings is remembered and respected.
pub async fn keep_local_if_external(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (root, db) = {
        let guard = state.library.read().await;
        let Some(lib) = guard.as_ref() else { return };
        (lib.drive_root.clone(), lib.db.clone())
    };
    if !cache_location::on_external_drive(&root) || cache_location::local_base(&root).is_some() {
        return;
    }
    let id = {
        let db = db.lock().await;
        match cache_location::library_id(&db.conn) {
            Ok(id) => id,
            Err(_) => return,
        }
    };
    if AppConfig::load().caches_kept_in_library.contains(&id) {
        return;
    }
    let args = CacheLocationSetArgs {
        on_this_computer: true,
        folder: None,
    };
    match start_move(app, &state, args).await {
        Ok(_) => tracing::info!("Moving thumbnails of an external-drive library to this computer"),
        Err(e) => tracing::info!("Thumbnails stay in the library: {e}"),
    }
}

async fn start_move(
    app: &AppHandle,
    state: &AppState,
    args: CacheLocationSetArgs,
) -> CommandResult<JobIdDto> {
    let app = app.clone();
    let _lifecycle = state.library_lifecycle.lock().await;
    let (root, db, thumbnails) = {
        let guard = state.library.read().await;
        let lib = guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (
            lib.drive_root.clone(),
            lib.db.clone(),
            lib.thumbnails.clone(),
        )
    };
    let id = {
        let db = db.lock().await;
        cache_location::library_id(&db.conn)?
    };
    let current = cache_location::local_base(&root);
    let in_library = root.join(LIBRARY_METADATA_DIR);

    let (from, to) = if args.on_this_computer {
        let to = match args
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
        {
            // Always a folder of Smriti's own inside the one picked, so
            // moving back never touches anything else that was there.
            Some(folder) => {
                PathBuf::from(folder).join(format!("Smriti cache {}", &id[..8.min(id.len())]))
            }
            None => cache_location::default_base(&id).ok_or_else(|| CommandError::Io {
                message: "this computer has no folder for app data".into(),
            })?,
        };
        if to.starts_with(&root) {
            return Err(CommandError::Validation {
                field: "folder".into(),
                reason: "pick a folder outside the library".into(),
            });
        }
        if current.as_deref() == Some(to.as_path()) {
            return Err(CommandError::Conflict {
                reason: "they are already kept there".into(),
            });
        }
        std::fs::create_dir_all(&to)?;
        allow_media(&app, &to)?;
        remember_kept_in_library(&id, false);
        (current.clone().unwrap_or_else(|| in_library.clone()), to)
    } else {
        remember_kept_in_library(&id, true);
        let Some(from) = current.clone() else {
            return Err(CommandError::Conflict {
                reason: "they are already kept in the library".into(),
            });
        };
        (from, in_library.clone())
    };

    let job = jobs::start_job(state, JobKind::CacheMove).await?;
    let job_id = job.id.clone();
    let cancel = job.cancel.clone();
    let app_task = app.clone();
    let job_task = job_id.clone();
    let on_this_computer = args.on_this_computer;
    tokio::spawn(async move {
        let progress_app = app_task.clone();
        let progress_job = job_task.clone();
        let copy_from = from.clone();
        let copy_to = to.clone();
        let copy_cancel = cancel.clone();
        let copied = tokio::task::spawn_blocking(move || {
            cache_location::copy_caches(&copy_from, &copy_to, &copy_cancel, &mut |done, total| {
                emit(
                    &progress_app,
                    EV_PROGRESS,
                    CacheMoveProgressDto {
                        job_id: progress_job.clone(),
                        stage: "copying".into(),
                        processed: done,
                        total: Some(total),
                        message: Some(format!("{done} of {total} files")),
                    },
                );
            })
        })
        .await;

        let outcome: Result<String, String> = match copied {
            Ok(Ok(_)) if cancel.load(Ordering::Relaxed) => {
                Err("Stopped. Nothing was moved.".into())
            }
            Ok(Ok(_)) => switch(&root, &id, &from, &to, on_this_computer, &thumbnails)
                .await
                .map_err(|e| format!("Couldn't switch: {e}")),
            Ok(Err(e)) => Err(format!("Couldn't copy: {e}. Nothing was moved.")),
            Err(e) => Err(format!("Couldn't copy: {e}. Nothing was moved.")),
        };
        let (stage, message) = match outcome {
            Ok(message) => ("done", message),
            Err(message) => ("error", message),
        };
        emit(
            &app_task,
            EV_COMPLETE,
            CacheMoveProgressDto {
                job_id: job_task.clone(),
                stage: stage.into(),
                processed: 0,
                total: None,
                message: Some(message),
            },
        );
        let state = app_task.state::<AppState>();
        jobs::finish_job(&state, &job_task).await;
    });
    Ok(JobIdDto { job_id })
}

fn remember_kept_in_library(id: &str, kept: bool) {
    let mut cfg = AppConfig::load();
    let changed = if kept {
        cfg.caches_kept_in_library.insert(id.to_string())
    } else {
        cfg.caches_kept_in_library.remove(id)
    };
    if changed {
        if let Err(e) = cfg.save() {
            tracing::warn!("Couldn't remember where caches are kept: {e}");
        }
    }
}

/// Everything is copied: remember the choice, switch, catch files written
/// meanwhile, and tidy up the copy no longer used.
async fn switch(
    root: &Path,
    id: &str,
    from: &Path,
    to: &Path,
    on_this_computer: bool,
    thumbnails: &Arc<smriti::services::thumbnail::ThumbnailService>,
) -> Result<String, String> {
    let mut cfg = AppConfig::load();
    if on_this_computer {
        cfg.local_caches.insert(id.to_string(), to.to_path_buf());
    } else {
        cfg.local_caches.remove(id);
    }
    cfg.save().map_err(|e| e.to_string())?;
    cache_location::place(root, on_this_computer.then(|| to.to_path_buf()));
    thumbnails.forget_cached_paths();

    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || {
        // Thumbnails made while copying went to the old place.
        let never = std::sync::atomic::AtomicBool::new(false);
        let _ = cache_location::copy_caches(&from, &to, &never, &mut |_, _| {});
        // The library keeps its own copy for other computers; a folder on
        // this computer that is no longer used is removed.
        if !on_this_computer || from.file_name().is_some_and(|n| n != LIBRARY_METADATA_DIR) {
            for which in cache_location::MOVABLE {
                let _ = std::fs::remove_dir_all(from.join(which));
            }
            let _ = std::fs::remove_dir(&from);
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(if on_this_computer {
        "Thumbnails are now kept on this computer.".into()
    } else {
        "Thumbnails are kept in the library again.".into()
    })
}
