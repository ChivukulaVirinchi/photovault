//! Photos: listing, fetching, lookups.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tauri::State;

use smriti::db::album_repo::AlbumRepo;
use smriti::db::face_repo::FaceRepo;
use smriti::db::photo_repo::PhotoLite;
use smriti::db::PhotoRepo;
use smriti::db::{db_path_for, open_secondary};

use crate::dto::{AlbumDto, Page, PersonDto, PhotoDto, PhotoStackBadgeDto, PhotoSummaryDto};
use crate::pagination::{self, Cursor};
use crate::state::AppState;
use crate::{CommandError, CommandResult};

use super::cursor_for_lite;

fn normalize_limited_photo_ids(ids: Vec<i64>, limit: usize) -> Vec<i64> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| *id > 0 && seen.insert(*id))
        .take(limit)
        .collect()
}

fn clamp_timeline_limit(requested: Option<u32>) -> u32 {
    requested.unwrap_or(200).clamp(1, 2_000)
}

fn page_from_lite_rows(
    mut rows: Vec<PhotoLite>,
    limit: i64,
    total: Option<u64>,
) -> Page<PhotoSummaryDto> {
    let limit = limit.max(0) as usize;
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    let next_cursor = rows.last().map(|p| pagination::encode(cursor_for_lite(p)));
    let items = rows
        .into_iter()
        .map(|p| PhotoSummaryDto {
            id: p.id,
            thumbnail_path: p.thumbnail_path,
            date_taken: p
                .date_taken
                .map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string()),
            width: p.width,
            height: p.height,
            orientation: p.orientation,
            media_type: p.media_type.into(),
            duration_ms: p.duration_ms,
            is_favorite: p.is_favorite,
            is_trashed: p.is_trashed,
            stack: p.stack_id.map(|id| PhotoStackBadgeDto {
                id,
                kind: p.stack_kind.unwrap_or_else(|| "unknown".into()),
                member_count: p.stack_member_count.unwrap_or(1),
                cover_photo_id: p.stack_cover_photo_id.unwrap_or(p.id),
            }),
        })
        .collect();
    Page {
        items,
        next_cursor,
        has_more,
        total,
    }
}

fn offset_page_has_more(offset: i64, row_count: usize, total: u64) -> bool {
    let start = offset.max(0) as u64;
    start.saturating_add(row_count as u64) < total
}

#[derive(Debug, Deserialize)]
pub struct PhotosListArgs {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    #[serde(default)]
    pub include_trashed: bool,
}

#[derive(Debug, Deserialize)]
pub struct PhotosListAtArgs {
    pub offset: u32,
    pub limit: Option<u32>,
    #[serde(default)]
    pub include_trashed: bool,
}

#[tauri::command]
pub async fn photos_list(
    state: State<'_, AppState>,
    args: PhotosListArgs,
) -> CommandResult<Page<PhotoSummaryDto>> {
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let cursor_in = pagination::decode(args.cursor.as_deref())?;
    let limit = clamp_timeline_limit(args.limit) as i64;
    let probe_limit = limit + 1;
    let cfg = smriti::config::AppConfig::load();
    let show_stacks = cfg.show_timeline_stacks && !args.include_trashed;

    let first_page = cursor_in.is_none();
    let cursor_key = cursor_in.map(|c| (c.date_taken, c.id));
    let include_trashed = args.include_trashed;
    let (rows, total) = tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&db_path)?;
        let repo = PhotoRepo::new(&conn);
        let rows = repo.list_after(cursor_key, probe_limit, include_trashed, show_stacks)?;
        let total = if first_page {
            Some(repo.count_timeline_visible(show_stacks)? as u64)
        } else {
            None
        };
        Ok::<_, CommandError>((rows, total))
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("photo list worker failed: {e}"),
    })??;
    Ok(page_from_lite_rows(rows, limit, total))
}

#[tauri::command]
pub async fn photos_list_at(
    state: State<'_, AppState>,
    args: PhotosListAtArgs,
) -> CommandResult<Page<PhotoSummaryDto>> {
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let offset = i64::from(args.offset);
    let limit = clamp_timeline_limit(args.limit) as i64;
    let cfg = smriti::config::AppConfig::load();
    let show_stacks = cfg.show_timeline_stacks && !args.include_trashed;
    let include_trashed = args.include_trashed;
    let (rows, total) = tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&db_path)?;
        let repo = PhotoRepo::new(&conn);
        let rows = repo.list_at_offset(offset, limit, include_trashed, show_stacks)?;
        let total = repo.count_timeline_visible(show_stacks)? as u64;
        Ok::<_, CommandError>((rows, total))
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("photo offset list worker failed: {e}"),
    })??;
    let row_count = rows.len();
    let mut page = page_from_lite_rows(rows, limit, Some(total));
    page.has_more = offset_page_has_more(offset, row_count, total);
    Ok(page)
}

#[derive(Debug, Serialize)]
pub struct YearCountDto {
    /// `None` for photos without a capture date (listed last).
    pub year: Option<i32>,
    pub count: u64,
}

/// Photo counts per year in timeline order; drives the scrubber's year
/// markers across the whole library, not just the loaded window.
#[tauri::command]
pub async fn photos_year_counts(state: State<'_, AppState>) -> CommandResult<Vec<YearCountDto>> {
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let show_stacks = smriti::config::AppConfig::load().show_timeline_stacks;
    let rows = tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&db_path)?;
        Ok::<_, CommandError>(PhotoRepo::new(&conn).timeline_year_counts(show_stacks)?)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("year count worker failed: {e}"),
    })??;
    Ok(rows
        .into_iter()
        .map(|(year, count)| YearCountDto {
            year,
            count: count.max(0) as u64,
        })
        .collect())
}

#[derive(Debug, Deserialize)]
pub struct PhotosGetArgs {
    pub id: i64,
}

#[tauri::command]
pub async fn photos_get(
    state: State<'_, AppState>,
    args: PhotosGetArgs,
) -> CommandResult<PhotoDto> {
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let id = args.id;
    let photo = tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&db_path)?;
        PhotoRepo::new(&conn)
            .get_by_id(id)?
            .ok_or_else(|| CommandError::not_found("photo", id))
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("photo detail worker failed: {e}"),
    })??;
    Ok(photo.into())
}

#[derive(Debug, Deserialize)]
pub struct PhotosGetManyArgs {
    pub ids: Vec<i64>,
}

#[tauri::command]
pub async fn photos_get_many(
    state: State<'_, AppState>,
    args: PhotosGetManyArgs,
) -> CommandResult<Vec<PhotoDto>> {
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let ids = normalize_limited_photo_ids(args.ids, 500);
    let photos = tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&db_path)?;
        let order: HashMap<i64, usize> =
            ids.iter().enumerate().map(|(idx, id)| (*id, idx)).collect();
        let mut photos = PhotoRepo::new(&conn).get_by_ids(&ids)?;
        photos.sort_by_key(|p| order.get(&p.id).copied().unwrap_or(usize::MAX));
        Ok::<_, CommandError>(photos)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("photo detail batch worker failed: {e}"),
    })??;
    Ok(photos.into_iter().map(Into::into).collect())
}

#[derive(Debug, Deserialize)]
pub struct PhotosSetFavoriteArgs {
    pub id: i64,
    pub is_favorite: bool,
}

#[tauri::command]
pub async fn photos_set_favorite(
    state: State<'_, AppState>,
    args: PhotosSetFavoriteArgs,
) -> CommandResult<PhotoDto> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let repo = PhotoRepo::new(&db.conn);
    if repo.set_favorite(args.id, args.is_favorite)? == 0 {
        return Err(CommandError::not_found("photo", args.id));
    }
    let photo = repo
        .get_by_id(args.id)?
        .ok_or_else(|| CommandError::not_found("photo", args.id))?;
    Ok(photo.into())
}

#[derive(Debug, Deserialize)]
pub struct PhotosListByAlbumArgs {
    pub album_id: i64,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[tauri::command]
pub async fn photos_list_by_album(
    state: State<'_, AppState>,
    args: PhotosListByAlbumArgs,
) -> CommandResult<Page<PhotoSummaryDto>> {
    paged(state, args.cursor, args.limit, move |db, cur, limit| {
        let repo = PhotoRepo::new(db);
        if args.album_id == super::albums::FAVORITES_ALBUM_ID {
            repo.list_after_favorites(cur, limit).map_err(Into::into)
        } else {
            repo.list_after_by_album(args.album_id, cur, limit)
                .map_err(Into::into)
        }
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct PhotosListByPersonArgs {
    pub person_id: i64,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[tauri::command]
pub async fn photos_list_by_person(
    state: State<'_, AppState>,
    args: PhotosListByPersonArgs,
) -> CommandResult<Page<PhotoSummaryDto>> {
    paged(state, args.cursor, args.limit, move |db, cur, limit| {
        let repo = PhotoRepo::new(db);
        repo.list_after_by_person(args.person_id, cur, limit)
            .map_err(Into::into)
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct PhotosListByDateArgs {
    pub start: String,
    pub end: String,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[tauri::command]
pub async fn photos_list_by_date(
    state: State<'_, AppState>,
    args: PhotosListByDateArgs,
) -> CommandResult<Page<PhotoSummaryDto>> {
    let start = args.start.clone();
    let end = args.end.clone();
    paged(state, args.cursor, args.limit, move |db, cur, limit| {
        let repo = PhotoRepo::new(db);
        repo.list_after_by_date(&start, &end, cur, limit)
            .map_err(Into::into)
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct PhotosPeopleInPhotoArgs {
    pub photo_id: i64,
}

#[tauri::command]
pub async fn photos_people_in_photo(
    state: State<'_, AppState>,
    args: PhotosPeopleInPhotoArgs,
) -> CommandResult<Vec<PersonDto>> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let face_repo = FaceRepo::new(&db.conn);
    // get_people_for_photo returns Vec<(cluster_id, name)>. Build minimal PersonDtos
    // — a richer call (`people.get`) can fetch the rest if the UI needs it.
    let pairs = face_repo.get_people_for_photo(args.photo_id)?;
    // People set aside aren't listed; the photo itself is unchanged.
    let standings = smriti::services::circle::standings(&db.conn)?;
    Ok(pairs
        .into_iter()
        .map(|(id, name)| {
            PersonDto {
                id,
                name: if name.is_empty() { None } else { Some(name) },
                photo_count: 0,
                representative_face_id: None,
                representative_thumbnail_path: None,
                close: true,
                set_aside: false,
                is_you: false,
            }
            .with_standing(&standings)
        })
        .filter(|p| !p.set_aside)
        .collect())
}

#[derive(Debug, Deserialize)]
pub struct PhotosAlbumsForPhotoArgs {
    pub photo_id: i64,
}

#[tauri::command]
pub async fn photos_albums_for_photo(
    state: State<'_, AppState>,
    args: PhotosAlbumsForPhotoArgs,
) -> CommandResult<Vec<AlbumDto>> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let album_repo = AlbumRepo::new(&db.conn);
    let photo_repo = PhotoRepo::new(&db.conn);
    let photo = photo_repo.get_by_id(args.photo_id)?;
    let mut pairs = album_repo.get_albums_for_photo(args.photo_id)?;
    if photo.as_ref().map(|p| p.is_favorite).unwrap_or(false) {
        pairs.insert(
            0,
            (super::albums::FAVORITES_ALBUM_ID, "Favourites".to_string()),
        );
    }
    // Build minimal AlbumDtos (name + id only). For full info call `albums.get`.
    Ok(pairs
        .into_iter()
        .map(|(id, name)| AlbumDto {
            id,
            name,
            photo_count: 0,
            photos_added: None,
            cover_photo_id: None,
            cover_thumbnail_path: None,
            date_range_start: None,
            date_range_end: None,
            created_at: String::new(),
            updated_at: String::new(),
            is_virtual: id == super::albums::FAVORITES_ALBUM_ID,
            created_by: "user".into(),
        })
        .collect())
}

// ---------- shared paged helper ----------

async fn paged<F>(
    state: State<'_, AppState>,
    cursor: Option<String>,
    limit: Option<u32>,
    f: F,
) -> CommandResult<Page<PhotoSummaryDto>>
where
    F: FnOnce(
            &rusqlite::Connection,
            Option<(Option<chrono::DateTime<chrono::Utc>>, i64)>,
            i64,
        ) -> Result<Vec<smriti::db::photo_repo::PhotoLite>, CommandError>
        + Send
        + 'static,
{
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let cursor_in = pagination::decode(cursor.as_deref())?;
    let limit_n = pagination::clamp_limit(limit) as i64;
    let probe_limit = limit_n + 1;
    let cursor_key = cursor_in.map(|c| (c.date_taken, c.id));
    let rows = tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&db_path)?;
        f(&conn, cursor_key, probe_limit)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("photo page worker failed: {e}"),
    })??;

    let mut rows = rows;
    let limit_len = limit_n.max(0) as usize;
    let has_more = rows.len() > limit_len;
    if has_more {
        rows.truncate(limit_len);
    }
    let next_cursor: Option<String> = rows.last().map(|p| {
        pagination::encode(Cursor {
            date_taken: p.date_taken,
            id: p.id,
        })
    });
    let items = rows
        .into_iter()
        .map(|p| PhotoSummaryDto {
            id: p.id,
            thumbnail_path: p.thumbnail_path,
            date_taken: p
                .date_taken
                .map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string()),
            width: p.width,
            height: p.height,
            orientation: p.orientation,
            media_type: p.media_type.into(),
            duration_ms: p.duration_ms,
            is_favorite: p.is_favorite,
            is_trashed: p.is_trashed,
            stack: None,
        })
        .collect();
    Ok(Page {
        items,
        next_cursor,
        has_more,
        total: None,
    })
}

// ---------- on-demand thumbnail ----------
//
// The frontend calls this for cells whose `thumbnail_path` is null (not
// yet generated). It runs a synchronous generate on a blocking pool —
// the ThumbnailService limiter caps total concurrency across
// all in-flight requests.
//
// On success the relative path is returned AND written back to the DB,
// so subsequent list calls return it directly and we don't redo the
// generation work for photos already paged through.

#[derive(Debug, Serialize)]
pub struct ThumbnailResultDto {
    pub thumbnail_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PhotosRequestThumbnailsArgs {
    pub ids: Vec<i64>,
}

#[derive(Debug, Serialize)]
pub struct ThumbnailBatchItemDto {
    pub id: i64,
    pub thumbnail_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ThumbnailBatchResultDto {
    pub items: Vec<ThumbnailBatchItemDto>,
}

#[derive(Debug, Serialize)]
pub struct TimelineNeighborsDto {
    pub prev_id: Option<i64>,
    pub next_id: Option<i64>,
}

#[tauri::command]
pub async fn photos_timeline_neighbors(
    state: State<'_, AppState>,
    args: PhotosGetArgs,
) -> CommandResult<TimelineNeighborsDto> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let repo = PhotoRepo::new(&db.conn);
    let show_stacks = smriti::config::AppConfig::load().show_timeline_stacks;
    let neighbors = repo
        .timeline_neighbors(args.id, show_stacks)?
        .ok_or_else(|| CommandError::not_found("photo", args.id))?;

    Ok(TimelineNeighborsDto {
        prev_id: neighbors.prev_id,
        next_id: neighbors.next_id,
    })
}

#[tauri::command]
pub async fn photos_request_thumbnail(
    state: State<'_, AppState>,
    args: PhotosGetArgs,
) -> CommandResult<ThumbnailResultDto> {
    let (drive_root, db, svc) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (
            lib.drive_root.clone(),
            lib.db.clone(),
            lib.thumbnails.clone(),
        )
    };

    // Pull what we need to feed the generator without holding the DB lock.
    let (file_path, file_hash, orientation, media_type, existing) = {
        let db = db.lock().await;
        let repo = PhotoRepo::new(&db.conn);
        let p = repo
            .get_by_id(args.id)?
            .ok_or_else(|| CommandError::not_found("photo", args.id))?;
        (
            p.file_path,
            p.file_hash,
            p.orientation,
            p.media_type,
            p.thumbnail_path,
        )
    };

    // Already generated — short-circuit.
    if let Some(rel) = existing {
        if smriti::services::path_util::safe_existing_path_under_root(&drive_root, &rel)
            .is_ok_and(|path| path.is_file())
        {
            return Ok(ThumbnailResultDto {
                thumbnail_path: Some(rel),
            });
        }
    }

    if media_type == smriti::models::MediaType::Video {
        return Ok(ThumbnailResultDto {
            thumbnail_path: None,
        });
    }

    let abs =
        smriti::services::path_util::safe_join_relative(&drive_root, &file_path).map_err(|e| {
            CommandError::Validation {
                field: "photo.file_path".into(),
                reason: e,
            }
        })?;
    let hash_for_thread = file_hash.clone();

    let result = tauri::async_runtime::spawn_blocking(move || {
        svc.generate_thumbnail(
            &abs,
            &hash_for_thread,
            orientation,
            smriti::services::thumbnail::ThumbnailSize::Medium,
        )
        .map(|_| ())
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: e.to_string(),
    })?;

    let rel = match result {
        Ok(_) => relative_thumbnail_path(&file_hash),
        Err(e) => {
            tracing::debug!("thumbnail gen failed for photo_id={}: {}", args.id, e);
            return Ok(ThumbnailResultDto {
                thumbnail_path: None,
            });
        }
    };

    // Write the relative path back into the DB so future list calls
    // return it. Failures here are non-fatal — we still return the path.
    {
        let db = db.lock().await;
        if let Err(e) = db.conn.execute(
            "UPDATE photos SET thumbnail_path = ?1, thumbnailed = TRUE WHERE id = ?2 AND file_hash = ?3",
            rusqlite::params![&rel, args.id, &file_hash],
        ) {
            tracing::warn!(
                "UPDATE thumbnail_path failed for photo_id={}: {}",
                args.id,
                e
            );
        }
    }

    Ok(ThumbnailResultDto {
        thumbnail_path: Some(rel),
    })
}

#[tauri::command]
pub async fn photos_request_thumbnails(
    state: State<'_, AppState>,
    args: PhotosRequestThumbnailsArgs,
) -> CommandResult<ThumbnailBatchResultDto> {
    let ids = normalize_limited_photo_ids(args.ids, 200);
    if ids.is_empty() {
        return Ok(ThumbnailBatchResultDto { items: Vec::new() });
    }

    let (drive_root, db, svc) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (
            lib.drive_root.clone(),
            lib.db.clone(),
            lib.thumbnails.clone(),
        )
    };

    let photos = {
        let db = db.lock().await;
        PhotoRepo::new(&db.conn).get_by_ids(&ids)?
    };

    let mut ready = Vec::new();
    let mut work = Vec::new();
    for p in photos {
        if let Some(rel) = p.thumbnail_path {
            if smriti::services::path_util::safe_existing_path_under_root(&drive_root, &rel)
                .is_ok_and(|path| path.is_file())
            {
                ready.push(ThumbnailBatchItemDto {
                    id: p.id,
                    thumbnail_path: Some(rel),
                });
                continue;
            }
        }
        if p.media_type != smriti::models::MediaType::Photo {
            continue;
        }
        work.push((p.id, p.file_path, p.file_hash, p.orientation));
    }

    let generated = if work.is_empty() {
        Vec::new()
    } else {
        let worker_count = work.len().min(4);
        let mut buckets: Vec<Vec<_>> = (0..worker_count).map(|_| Vec::new()).collect();
        for (idx, item) in work.into_iter().enumerate() {
            buckets[idx % worker_count].push(item);
        }

        let mut handles = Vec::with_capacity(worker_count);
        for bucket in buckets {
            let drive = drive_root.clone();
            let svc_for_thread = svc.clone();
            handles.push(tauri::async_runtime::spawn_blocking(move || {
                bucket
                    .into_iter()
                    .filter_map(|(id, file_path, file_hash, orientation)| {
                        let abs =
                            smriti::services::path_util::safe_join_relative(&drive, &file_path)
                                .ok()?;
                        match svc_for_thread.generate_thumbnail_background(
                            &abs,
                            &file_hash,
                            orientation,
                            smriti::services::thumbnail::ThumbnailSize::Medium,
                        ) {
                            Ok(_) => {
                                let rel = relative_thumbnail_path(&file_hash);
                                Some((id, file_hash, rel))
                            }
                            Err(e) => {
                                tracing::debug!("thumbnail batch failed for photo_id={id}: {e}");
                                None
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            }));
        }

        let mut out = Vec::new();
        for handle in handles {
            let mut chunk = handle.await.map_err(|e| CommandError::Internal {
                message: e.to_string(),
            })?;
            out.append(&mut chunk);
        }
        out
    };

    if !generated.is_empty() {
        let db = db.lock().await;
        let tx = db.conn.unchecked_transaction()?;
        for (id, file_hash, rel) in &generated {
            tx.execute(
                "UPDATE photos SET thumbnail_path = ?1, thumbnailed = TRUE WHERE id = ?2 AND file_hash = ?3",
                rusqlite::params![rel, id, file_hash],
            )?;
        }
        tx.commit()?;
    }

    ready.extend(
        generated
            .into_iter()
            .map(|(id, _, rel)| ThumbnailBatchItemDto {
                id,
                thumbnail_path: Some(rel),
            }),
    );

    let requested_order: HashMap<i64, usize> = ids
        .into_iter()
        .enumerate()
        .map(|(idx, id)| (id, idx))
        .collect();
    ready.sort_by_key(|item| requested_order.get(&item.id).copied().unwrap_or(usize::MAX));

    Ok(ThumbnailBatchResultDto { items: ready })
}

/// Compute the relative thumbnail path for a given file hash. Mirrors
/// the layout used by ThumbnailService::thumbnail_path so the path can
/// be resolved by the frontend's thumbUrl helper without an extra round
/// trip.
fn relative_thumbnail_path(file_hash: &str) -> String {
    let subdir = &file_hash[..2.min(file_hash.len())];
    format!(
        ".photovault/thumbnails/medium/v2/{}/{}.jpg",
        subdir, file_hash
    )
}

fn relative_video_thumbnail_path(file_hash: &str) -> String {
    let subdir = &file_hash[..2.min(file_hash.len())];
    format!(
        ".photovault/thumbnails/video/v1/{}/{}.jpg",
        subdir, file_hash
    )
}

#[derive(Debug, Deserialize)]
pub struct SaveVideoProbeArgs {
    pub id: i64,
    pub library_session_id: u64,
    pub file_hash: String,
    pub duration_ms: Option<i64>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub poster_jpeg_base64: Option<String>,
}

const MAX_VIDEO_POSTER_BYTES: usize = 4 * 1024 * 1024;

#[tauri::command]
pub async fn photos_save_video_probe(
    state: State<'_, AppState>,
    args: SaveVideoProbeArgs,
) -> CommandResult<ThumbnailResultDto> {
    use base64::Engine as _;

    // Keep the session stable through validation and persistence.
    let _lifecycle = state.library_lifecycle.lock().await;
    let (drive_root, db) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        if lib.session_id != args.library_session_id {
            return Err(CommandError::LibraryClosed);
        }
        (lib.drive_root.clone(), lib.db.clone())
    };
    let (file_hash, media_type) = {
        let db = db.lock().await;
        let repo = PhotoRepo::new(&db.conn);
        let p = repo
            .get_by_id(args.id)?
            .ok_or_else(|| CommandError::not_found("photo", args.id))?;
        if p.file_hash != args.file_hash {
            return Err(CommandError::Validation {
                field: "file_hash".into(),
                reason: "video changed during probing".into(),
            });
        }
        (p.file_hash, p.media_type)
    };
    if media_type != smriti::models::MediaType::Video {
        return Err(CommandError::Validation {
            field: "media_type".into(),
            reason: "video probe can only be saved for video items".into(),
        });
    }

    let rel = if let Some(encoded) = args.poster_jpeg_base64.as_deref() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|e| CommandError::Validation {
                field: "poster_jpeg_base64".into(),
                reason: e.to_string(),
            })?;
        if bytes.len() > MAX_VIDEO_POSTER_BYTES {
            return Err(CommandError::Validation {
                field: "poster_jpeg_base64".into(),
                reason: "poster image is too large".into(),
            });
        }
        let rel = relative_video_thumbnail_path(&file_hash);
        let abs =
            smriti::services::path_util::safe_join_relative(&drive_root, &rel).map_err(|e| {
                CommandError::Validation {
                    field: "thumbnail_path".into(),
                    reason: e,
                }
            })?;
        tauri::async_runtime::spawn_blocking(move || -> CommandResult<()> {
            if let Some(parent) = abs.parent() {
                std::fs::create_dir_all(parent).map_err(|e| CommandError::Io {
                    message: e.to_string(),
                })?;
            }
            std::fs::write(&abs, bytes).map_err(|e| CommandError::Io {
                message: e.to_string(),
            })?;
            Ok(())
        })
        .await
        .map_err(|e| CommandError::Internal {
            message: format!("video poster write worker failed: {e}"),
        })??;
        Some(rel)
    } else {
        None
    };

    {
        let db = db.lock().await;
        db.conn.execute(
            "UPDATE photos SET
                duration_ms = COALESCE(?1, duration_ms),
                width = COALESCE(?2, width),
                height = COALESCE(?3, height),
                thumbnail_path = COALESCE(?4, thumbnail_path),
                thumbnailed = CASE WHEN ?4 IS NULL THEN thumbnailed ELSE TRUE END,
                updated_at = CURRENT_TIMESTAMP
             WHERE id = ?5 AND file_hash = ?6",
            rusqlite::params![
                args.duration_ms,
                args.width,
                args.height,
                rel,
                args.id,
                file_hash
            ],
        )?;
    }

    Ok(ThumbnailResultDto {
        thumbnail_path: rel,
    })
}

// ---------- EXIF extras (tier 2) ----------
//
// Pulled at request time off the actual file rather than stored in DB.
// These fields are surfaced only in the photo-detail panel, so re-reading
// the EXIF on each open is acceptable — JPEG header parse is sub-1ms.

#[derive(Debug, Serialize)]
pub struct ExifExtrasDto {
    pub software: Option<String>,
    pub exposure_bias: Option<String>,
    pub modified_at: Option<String>,
    pub created_at: Option<String>,
}

#[tauri::command]
pub async fn photos_exif_extras(
    state: State<'_, AppState>,
    args: PhotosGetArgs,
) -> CommandResult<ExifExtrasDto> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let abs_path = {
        let db = lib.db.lock().await;
        let repo = PhotoRepo::new(&db.conn);
        let photo = repo
            .get_by_id(args.id)?
            .ok_or_else(|| CommandError::not_found("photo", args.id))?;
        smriti::services::path_util::safe_join_relative(&lib.drive_root, &photo.file_path).map_err(
            |e| CommandError::Validation {
                field: "photo.file_path".into(),
                reason: e,
            },
        )?
    };

    // Run the file IO + EXIF parse on a blocking pool to avoid blocking
    // the Tauri command dispatcher.
    let result = tauri::async_runtime::spawn_blocking(move || read_extras(&abs_path))
        .await
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })?;
    Ok(result)
}

/// The Software tag as people would write it. Phones often store several
/// text values, most of them empty (`"mediatek", "", ""`): keep the real ones.
fn software_name(value: &exif::Value) -> Option<String> {
    let exif::Value::Ascii(parts) = value else {
        return None;
    };
    let mut names: Vec<String> = Vec::new();
    for part in parts {
        let text = String::from_utf8_lossy(part);
        let text = text.trim_matches(|c: char| c == ' ' || c.is_whitespace());
        if !text.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(text)) {
            names.push(text.to_string());
        }
    }
    (!names.is_empty()).then(|| names.join(", "))
}

fn read_extras(path: &std::path::Path) -> ExifExtrasDto {
    let mut software: Option<String> = None;
    let mut exposure_bias: Option<String> = None;

    if let Ok(file) = std::fs::File::open(path) {
        let mut reader = std::io::BufReader::new(&file);
        if let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) {
            if let Some(field) = exif.get_field(exif::Tag::Software, exif::In::PRIMARY) {
                software = software_name(&field.value);
            }
            // ExposureBiasValue — signed rational, format "+0.3 EV" / "-1.0 EV".
            if let Some(field) = exif.get_field(exif::Tag::ExposureBiasValue, exif::In::PRIMARY) {
                if let exif::Value::SRational(ref v) = field.value {
                    if let Some(r) = v.first() {
                        let f = r.to_f64();
                        let sign = if f > 0.0 { "+" } else { "" };
                        exposure_bias = Some(format!("{}{:.1} EV", sign, f));
                    }
                }
            }
        }
    }

    let (modified_at, created_at) = match std::fs::metadata(path) {
        Ok(m) => {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| chrono::DateTime::from_timestamp(d.as_secs() as i64, 0))
                .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S").to_string());
            let created = m
                .created()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| chrono::DateTime::from_timestamp(d.as_secs() as i64, 0))
                .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S").to_string());
            (modified, created)
        }
        Err(_) => (None, None),
    };

    ExifExtrasDto {
        software,
        exposure_bias,
        modified_at,
        created_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_photo_ids_are_positive_deduped_and_capped() {
        assert_eq!(
            normalize_limited_photo_ids(vec![2, -1, 2, 0, 3, 4], 2),
            vec![2, 3]
        );
    }

    #[test]
    fn timeline_limit_allows_large_scroll_runway() {
        assert_eq!(clamp_timeline_limit(None), 200);
        assert_eq!(clamp_timeline_limit(Some(2_000)), 2_000);
        assert_eq!(clamp_timeline_limit(Some(10_000)), 2_000);
    }

    #[test]
    fn offset_page_has_more_uses_total_count() {
        assert!(offset_page_has_more(0, 200, 201));
        assert!(!offset_page_has_more(200, 200, 400));
        assert!(!offset_page_has_more(400, 0, 400));
    }
}

#[derive(Debug, Deserialize)]
pub struct PhotoViewedArgs {
    pub photo_id: i64,
}

/// Someone looked at this photo in the viewer for a while. Photos people
/// come back to teach taste (`smriti::services::taste`).
#[tauri::command]
pub async fn photos_viewed(state: State<'_, AppState>, args: PhotoViewedArgs) -> CommandResult<()> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    smriti::services::taste::record_view(&db.conn, args.photo_id, chrono::Utc::now().timestamp())?;
    Ok(())
}

#[cfg(test)]
mod software_tests {
    use super::software_name;

    #[test]
    fn empty_software_values_are_dropped() {
        let v = exif::Value::Ascii(vec![b"mediatek".to_vec(), Vec::new(), b" ".to_vec()]);
        assert_eq!(software_name(&v).as_deref(), Some("mediatek"));
        let v = exif::Value::Ascii(vec![b"".to_vec()]);
        assert_eq!(software_name(&v), None);
        let v = exif::Value::Ascii(vec![b"Adobe Lightroom 13.1 ".to_vec()]);
        assert_eq!(software_name(&v).as_deref(), Some("Adobe Lightroom 13.1"));
    }
}
