//! Trash (read-only — list & stats. Trash/restore/delete are M2).

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
use tauri::State;

use smriti::db::trash_repo::TrashRepo;
use smriti::services::trash::TrashService;

use crate::dto::{Page, TrashStatsDto, TrashedPhotoDto};
use crate::pagination;
use crate::state::AppState;
use crate::{CommandError, CommandResult};

const MAX_BULK_PHOTO_IDS: usize = 10_000;

// File journaling and recovery must be serialized for one process. SQLite
// serializes writers, but it cannot serialize the filesystem staging work
// that happens before and after the transaction.
pub(crate) static DELETE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn encode_trash_cursor(trashed_at: &str, photo_id: i64) -> String {
    URL_SAFE_NO_PAD.encode(format!("{trashed_at}|{photo_id}"))
}

fn decode_trash_cursor(raw: Option<&str>) -> CommandResult<Option<(String, i64)>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| CommandError::Validation {
            field: "cursor".into(),
            reason: "not base64".into(),
        })?;
    let decoded = std::str::from_utf8(&bytes).map_err(|_| CommandError::Validation {
        field: "cursor".into(),
        reason: "not utf8".into(),
    })?;
    let (trashed_at, id) = decoded.rsplit_once('|').ok_or(CommandError::Validation {
        field: "cursor".into(),
        reason: "malformed".into(),
    })?;
    let photo_id = id.parse().map_err(|_| CommandError::Validation {
        field: "cursor".into(),
        reason: "id not i64".into(),
    })?;
    if trashed_at.is_empty() {
        return Ok(None);
    }
    Ok(Some((trashed_at.to_string(), photo_id)))
}

fn normalize_bulk_photo_ids(ids: Vec<i64>) -> CommandResult<Vec<i64>> {
    if ids.len() > MAX_BULK_PHOTO_IDS {
        return Err(CommandError::Validation {
            field: "photo_ids".into(),
            reason: format!("too many ids; maximum is {MAX_BULK_PHOTO_IDS}"),
        });
    }
    let mut seen = std::collections::HashSet::new();
    Ok(ids
        .into_iter()
        .filter(|id| *id > 0 && seen.insert(*id))
        .collect())
}

#[derive(Debug, Default, Deserialize)]
pub struct TrashListArgs {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[tauri::command]
pub async fn trash_list(
    state: State<'_, AppState>,
    args: TrashListArgs,
) -> CommandResult<Page<TrashedPhotoDto>> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let repo = TrashRepo::new(&db.conn);

    let limit = pagination::clamp_limit(args.limit) as usize;
    let cursor = decode_trash_cursor(args.cursor.as_deref())?;
    let mut rows = repo.page_after(cursor.clone(), limit as i64 + 1)?;
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    let next_cursor = if has_more {
        rows.last()
            .map(|t| encode_trash_cursor(&t.trashed_at, t.photo_id))
    } else {
        None
    };
    let total = if cursor.is_none() {
        Some(repo.count_all()?.max(0) as u64)
    } else {
        None
    };
    Ok(Page {
        items: rows.into_iter().map(Into::into).collect(),
        next_cursor,
        has_more,
        total,
    })
}

#[tauri::command]
pub async fn trash_stats(state: State<'_, AppState>) -> CommandResult<TrashStatsDto> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    Ok(TrashService::get_stats(&db.conn)?.into())
}

// ---------- mutations ----------

#[derive(Debug, Deserialize)]
pub struct TrashPhotoIdsArgs {
    pub photo_ids: Vec<i64>,
    /// Backend-issued session captured when the request was created. Older
    /// clients may omit it; new clients are rejected if the library changed.
    #[serde(default)]
    pub library_session_id: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct StackTrashArgs {
    pub id: i64,
    pub library_session_id: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
pub struct TrashSessionArgs {
    #[serde(default)]
    pub library_session_id: Option<u64>,
}

pub(super) fn validate_library_session(actual: u64, expected: Option<u64>) -> CommandResult<()> {
    if expected.is_some_and(|expected| expected != actual) {
        return Err(CommandError::Conflict {
            reason: "library changed; retry the operation on the current library".into(),
        });
    }
    Ok(())
}

#[derive(Debug, serde::Serialize)]
pub struct TrashCountDto {
    pub count: u64,
    pub changed_ids: Vec<i64>,
    pub photo_count: i64,
}

impl TrashCountDto {
    pub(super) fn from_changed(
        conn: &rusqlite::Connection,
        changed_ids: Vec<i64>,
    ) -> CommandResult<Self> {
        Ok(Self {
            count: changed_ids.len() as u64,
            changed_ids,
            photo_count: smriti::db::photo_repo::PhotoRepo::new(conn).count()?,
        })
    }
}

#[derive(Debug, serde::Serialize)]
pub struct TrashDeleteResultDto {
    pub files_deleted: u64,
    pub db_records_deleted: u64,
    pub errors: Vec<String>,
    pub committed_with_recovery_errors: bool,
}

#[tauri::command]
pub async fn trash_trash_photos(
    state: State<'_, AppState>,
    args: TrashPhotoIdsArgs,
) -> CommandResult<TrashCountDto> {
    let photo_ids = normalize_bulk_photo_ids(args.photo_ids)?;
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    validate_library_session(lib.session_id, args.library_session_id)?;
    let db = lib.db.lock().await;
    let changed_ids = TrashService::trash_photo_ids(&db.conn, &photo_ids)?;
    TrashCountDto::from_changed(&db.conn, changed_ids)
}

#[tauri::command]
pub async fn trash_restore(
    state: State<'_, AppState>,
    args: TrashPhotoIdsArgs,
) -> CommandResult<TrashCountDto> {
    let photo_ids = normalize_bulk_photo_ids(args.photo_ids)?;
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    validate_library_session(lib.session_id, args.library_session_id)?;
    let db = lib.db.lock().await;
    let changed_ids = TrashService::restore_photo_ids(&db.conn, &photo_ids)?;
    TrashCountDto::from_changed(&db.conn, changed_ids)
}

#[tauri::command]
pub async fn trash_permanent_delete(
    state: State<'_, AppState>,
    args: TrashPhotoIdsArgs,
) -> CommandResult<TrashDeleteResultDto> {
    // Hold the lifecycle guard before resolving the target. This prevents a
    // queued request from observing a different library after it waited for
    // another delete to finish, and blocks close/switch for the full journal
    // operation.
    let _lifecycle = state.library_lifecycle.lock().await;
    let _delete_lock = DELETE_LOCK.lock().await;
    let photo_ids = normalize_bulk_photo_ids(args.photo_ids)?;
    let drive_root = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        validate_library_session(lib.session_id, args.library_session_id)?;
        lib.drive_root.clone()
    };
    let db_path = smriti::db::db_path_for(&drive_root);
    let r = tauri::async_runtime::spawn_blocking(move || {
        let conn = smriti::db::open_secondary(&db_path)?;
        Ok::<_, CommandError>(TrashService::permanent_delete(
            &conn,
            &photo_ids,
            &drive_root,
        )?)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("trash delete worker failed: {e}"),
    })??;
    Ok(TrashDeleteResultDto {
        files_deleted: r.files_deleted as u64,
        db_records_deleted: r.db_records_deleted as u64,
        committed_with_recovery_errors: r.committed_with_recovery_errors,
        errors: r.errors,
    })
}

#[tauri::command]
pub async fn trash_empty(
    state: State<'_, AppState>,
    args: TrashSessionArgs,
) -> CommandResult<TrashDeleteResultDto> {
    let _lifecycle = state.library_lifecycle.lock().await;
    let _delete_lock = DELETE_LOCK.lock().await;
    // Empty-trash has no IDs, but it is still bound to the session that
    // initiated it so a queued request can never empty a newly opened drive.
    let drive_root = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        validate_library_session(lib.session_id, args.library_session_id)?;
        lib.drive_root.clone()
    };
    let db_path = smriti::db::db_path_for(&drive_root);
    let r = tauri::async_runtime::spawn_blocking(move || {
        let conn = smriti::db::open_secondary(&db_path)?;
        Ok::<_, CommandError>(TrashService::empty_trash(&conn, &drive_root)?)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("empty trash worker failed: {e}"),
    })??;
    Ok(TrashDeleteResultDto {
        files_deleted: r.files_deleted as u64,
        db_records_deleted: r.db_records_deleted as u64,
        committed_with_recovery_errors: r.committed_with_recovery_errors,
        errors: r.errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_photo_ids_are_positive_deduped_and_bounded() {
        assert_eq!(
            normalize_bulk_photo_ids(vec![7, 0, 7, -3, 8]).unwrap(),
            vec![7, 8]
        );
        assert!(normalize_bulk_photo_ids(vec![1; MAX_BULK_PHOTO_IDS + 1]).is_err());
    }

    #[test]
    fn trash_cursor_roundtrips_raw_trashed_at() {
        let cursor = encode_trash_cursor("2026-01-02 03:04:05", 42);
        assert_eq!(
            decode_trash_cursor(Some(&cursor)).unwrap(),
            Some(("2026-01-02 03:04:05".into(), 42))
        );
    }

    #[test]
    fn empty_trash_cursor_is_first_page() {
        let cursor = URL_SAFE_NO_PAD.encode("|42");
        assert_eq!(decode_trash_cursor(Some(&cursor)).unwrap(), None);
    }
}
