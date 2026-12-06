//! Memories — N-years-ago rediscovery (read-only).

use chrono::Local;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::dto::{MemoryCardDto, MemoryDetailDto, PhotoSummaryDto};
use crate::state::AppState;
use crate::thumbnail_upgrade::{upgrade_covers_to_medium, CoverInput};
use crate::{CommandError, CommandResult};

use std::collections::HashSet;

/// A memory without its clutter. A cover that was clutter moves to the
/// best photo left; a memory with too little left is dropped.
fn without_clutter(
    conn: &rusqlite::Connection,
    card: MemoryCardDto,
    clutter: &HashSet<i64>,
) -> Option<MemoryCardDto> {
    let mut card = card;
    let before = card.photo_ids.len();
    card.photo_ids.retain(|id| !clutter.contains(id));
    // What's left must still be worth a card (see `memories::worth_showing`).
    if before != card.photo_ids.len()
        && !smriti::services::memories::worth_showing(conn, &card.photo_ids).unwrap_or(false)
    {
        return None;
    }
    card.photo_count = card
        .photo_count
        .saturating_sub(before - card.photo_ids.len());
    if clutter.contains(&card.hero_photo_id) {
        let cover = smriti::services::album_suggestions::pick_cover(conn, &card.photo_ids)?;
        let photo = smriti::db::PhotoRepo::new(conn).get_by_id(cover).ok()??;
        card.hero_photo_id = photo.id;
        card.hero_thumbnail_path = photo.thumbnail_path;
        card.hero_focus = None;
    }
    Some(card)
}

/// Run memory work on its own database connection, off the async threads.
/// It never waits for (or holds) the library's shared connection, so the
/// rest of the app stays responsive while it builds. The work also gets
/// the library's clutter (notes, screenshots, photos of screens) as far as
/// it's known, to keep out of memories.
async fn on_own_connection<T: Send + 'static>(
    state: &State<'_, AppState>,
    work: impl FnOnce(&rusqlite::Connection, &HashSet<i64>) -> CommandResult<T> + Send + 'static,
) -> CommandResult<T> {
    let (drive_root, runner) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.drive_root.clone(), lib.semantic_runner.clone())
    };
    tauri::async_runtime::spawn_blocking(move || {
        let conn = smriti::db::open_secondary(&smriti::db::db_path_for(&drive_root))
            .map_err(|e| CommandError::internal(format!("memories: {e}")))?;
        let clutter = crate::clutter::known(&drive_root, &runner, &conn).unwrap_or_default();
        work(&conn, &clutter)
    })
    .await
    .map_err(|e| CommandError::internal(format!("memories worker failed: {e}")))?
}

fn validated_album_name(name: String) -> CommandResult<String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(CommandError::Validation {
            field: "name".into(),
            reason: "must not be empty".into(),
        });
    }
    let normalized = name.to_lowercase();
    if normalized == "favourites" || normalized == "favorites" {
        return Err(CommandError::Validation {
            field: "name".into(),
            reason: "reserved for the Favourites smart album".into(),
        });
    }
    Ok(name)
}

#[derive(Debug, Deserialize)]
pub struct MemoriesSurpriseArgs {
    pub album_id: Option<i64>,
    #[serde(default)]
    pub exclude_ids: Vec<i64>,
}

#[tauri::command]
pub async fn memories_surprise(
    state: State<'_, AppState>,
    args: MemoriesSurpriseArgs,
) -> CommandResult<Vec<PhotoSummaryDto>> {
    let db_path = {
        let library = state.library.read().await;
        let lib = library.as_ref().ok_or(CommandError::LibraryClosed)?;
        smriti::db::db_path_for(&lib.drive_root)
    };
    tauri::async_runtime::spawn_blocking(move || {
        let conn = smriti::db::open_secondary(&db_path)?;
        // Honor exclusions strictly. When the seen-set covers the whole
        // pool, return empty and let the frontend decide to start a
        // fresh pass — silently re-serving recent slides made surprise
        // sessions repeat photos and feel like they were bouncing.
        let ids =
            smriti::services::memories::surprise_photos(&conn, args.album_id, &args.exclude_ids)?;
        let photos = smriti::db::PhotoRepo::new(&conn).get_by_ids(&ids)?;
        let by_id: std::collections::HashMap<_, _> = photos.iter().map(|p| (p.id, p)).collect();
        Ok(ids
            .iter()
            .filter_map(|id| by_id.get(id))
            .map(|p| PhotoSummaryDto::from(*p))
            .collect())
    })
    .await
    .map_err(|error| CommandError::internal(format!("surprise worker failed: {error}")))?
}

#[tauri::command]
pub async fn memories_today(state: State<'_, AppState>) -> CommandResult<Vec<MemoryCardDto>> {
    if !smriti::config::AppConfig::load().memories_enabled {
        return Ok(Vec::new());
    }
    let (drive_root, thumbs) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.drive_root.clone(), lib.thumbnails.clone())
    };
    let (cards, hero_inputs) = on_own_connection(&state, |conn, clutter| {
        let today = Local::now().date_naive();
        if !smriti::services::memories::library_is_old_enough(conn, today) {
            return Ok((Vec::new(), Vec::new()));
        }
        let cards = smriti::services::memories::generate_for_today_cached(conn, today)
            .map_err(|s| CommandError::internal(format!("memories: {s}")))?;
        let dtos: Vec<MemoryCardDto> = cards
            .into_iter()
            .filter_map(|c| without_clutter(conn, c.into(), clutter))
            .collect();
        // Keep the small rendition as an immediate fallback. A medium
        // upgrade is best effort; a failed/slow source must not turn a
        // perfectly usable card into an empty image.
        let inputs = collect_hero_inputs(conn, &dtos)?;
        Ok((dtos, inputs))
    })
    .await?;
    if cards.is_empty() {
        return Ok(cards);
    }

    learn_taste_in_background(drive_root.clone());
    let upgrades = upgrade_covers_to_medium(thumbs, drive_root, hero_inputs).await;
    let mut cards = cards;
    for (idx, path) in upgrades {
        if let Some(c) = cards.get_mut(idx) {
            c.hero_thumbnail_path = path;
        }
    }
    Ok(cards)
}

#[derive(Debug, Deserialize)]
pub struct MemoriesDetailArgs {
    pub memory_id: String,
}

#[tauri::command]
pub async fn memories_detail(
    state: State<'_, AppState>,
    args: MemoriesDetailArgs,
) -> CommandResult<MemoryDetailDto> {
    if !smriti::config::AppConfig::load().memories_enabled {
        return Err(CommandError::not_found("memory", args.memory_id));
    }
    let (drive_root, thumbs) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.drive_root.clone(), lib.thumbnails.clone())
    };
    let memory_id = args.memory_id.clone();
    let (mut dto, photos, hero_input) = on_own_connection(&state, move |conn, clutter| {
        let today = Local::now().date_naive();
        let cards = smriti::services::memories::generate_for_today_cached(conn, today)
            .map_err(|s| CommandError::internal(format!("memories: {s}")))?;
        let card = cards
            .into_iter()
            .find(|c| c.id == memory_id)
            .ok_or_else(|| CommandError::not_found("memory", memory_id.clone()))?;
        let dto = without_clutter(conn, card.into(), clutter)
            .ok_or_else(|| CommandError::not_found("memory", memory_id.clone()))?;
        let photos = smriti::db::PhotoRepo::new(conn).get_by_ids(&dto.photo_ids)?;
        let inputs = collect_hero_inputs(conn, std::slice::from_ref(&dto))?;
        let summaries: Vec<PhotoSummaryDto> = photos.iter().map(PhotoSummaryDto::from).collect();
        Ok((dto, summaries, inputs))
    })
    .await?;

    let upgrades = upgrade_covers_to_medium(thumbs, drive_root, hero_input).await;
    if let Some((_, path)) = upgrades.into_iter().next() {
        dto.hero_thumbnail_path = path;
    }
    Ok(MemoryDetailDto { card: dto, photos })
}

// ---------- mutations ----------

#[derive(Debug, Deserialize)]
pub struct MemoriesSaveAsAlbumArgs {
    pub memory_id: String,
    pub name: Option<String>,
}

#[tauri::command]
pub async fn memories_save_as_album(
    state: State<'_, AppState>,
    args: MemoriesSaveAsAlbumArgs,
) -> CommandResult<crate::dto::AlbumDto> {
    if !smriti::config::AppConfig::load().memories_enabled {
        return Err(CommandError::not_found("memory", args.memory_id));
    }
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let today = Local::now().date_naive();
    let cards = smriti::services::memories::generate_for_today_cached(&db.conn, today)
        .map_err(|s| CommandError::internal(format!("memories: {s}")))?;
    let card = cards
        .into_iter()
        .find(|c| c.id == args.memory_id)
        .ok_or_else(|| CommandError::not_found("memory", args.memory_id.clone()))?;

    let album_repo = smriti::db::album_repo::AlbumRepo::new(&db.conn);
    let name = validated_album_name(args.name.unwrap_or(card.title.clone()))?;
    let album_id = album_repo.create(&name)?;
    if !card.photo_ids.is_empty() {
        album_repo.add_photos(album_id, &card.photo_ids)?;
        album_repo.auto_pick_cover(album_id)?;
    }
    album_repo
        .get_all()?
        .into_iter()
        .find(|a| a.id == album_id)
        .map(Into::into)
        .ok_or_else(|| CommandError::not_found("album", album_id))
}

/// Collects (card_index, file_path, file_hash, orientation) for every
/// card whose hero photo exists. Feeds `upgrade_covers_to_medium` so
/// the medium thumbnail generation runs outside the DB lock.
#[derive(Debug, Deserialize)]
pub struct MemoriesHideArgs {
    pub memory_id: String,
}

/// Hide one of today's memories for good. Returns the key that
/// [`memories_unhide`] takes to undo it.
#[tauri::command]
pub async fn memories_hide(
    state: State<'_, AppState>,
    args: MemoriesHideArgs,
) -> CommandResult<String> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let today = Local::now().date_naive();
    let cards = smriti::services::memories::generate_for_today_cached(&db.conn, today)
        .map_err(|s| CommandError::internal(format!("memories: {s}")))?;
    let card = cards
        .into_iter()
        .find(|c| c.id == args.memory_id)
        .ok_or_else(|| CommandError::not_found("memory", args.memory_id.clone()))?;
    smriti::services::memories::hide(&db.conn, &card.hide_key)?;
    Ok(card.hide_key)
}

#[derive(Debug, Deserialize)]
pub struct MemoriesUnhideArgs {
    pub hide_key: String,
}

#[tauri::command]
pub async fn memories_unhide(
    state: State<'_, AppState>,
    args: MemoriesUnhideArgs,
) -> CommandResult<()> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    smriti::services::memories::unhide(&db.conn, &args.hide_key)?;
    Ok(())
}

fn collect_hero_inputs(
    conn: &rusqlite::Connection,
    cards: &[MemoryCardDto],
) -> rusqlite::Result<Vec<CoverInput>> {
    if cards.is_empty() {
        return Ok(Vec::new());
    }
    let repo = smriti::db::PhotoRepo::new(conn);
    let mut out = Vec::with_capacity(cards.len());
    for (idx, c) in cards.iter().enumerate() {
        if let Some(p) = repo.get_by_id(c.hero_photo_id)? {
            out.push((idx, p.file_path, p.file_hash, p.orientation));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::validated_album_name;
    use crate::CommandError;

    #[test]
    fn memory_album_name_matches_album_validation() {
        assert_eq!(validated_album_name(" Trip ".into()).unwrap(), "Trip");
        assert!(matches!(
            validated_album_name("   ".into()),
            Err(CommandError::Validation { .. })
        ));
        assert!(matches!(
            validated_album_name("Favorites".into()),
            Err(CommandError::Validation { .. })
        ));
    }
}

/// Learn taste again when what it learns from changed (see
/// `smriti::services::taste`), on its own connection and one thread, so
/// Memories never waits for it: the next visit uses what it learned.
fn learn_taste_in_background(drive_root: std::path::PathBuf) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let result = smriti::db::open_secondary(&smriti::db::db_path_for(&drive_root))
            .map_err(|e| e.to_string())
            .and_then(|conn| {
                measure_quality(&conn, &drive_root);
                if smriti::services::taste::is_stale(&conn).map_err(|e| e.to_string())? {
                    smriti::services::taste::learn(&conn, &drive_root).map(Some)
                } else {
                    Ok(None)
                }
            });
        match result {
            Ok(Some(scored)) => tracing::info!("Taste learned; {scored} photos scored"),
            Ok(None) => {}
            Err(e) => tracing::debug!("Taste not learned: {e}"),
        }
        RUNNING.store(false, Ordering::Release);
    });
}

/// Measure how sharp photos are (see `smriti::services::quality`), a batch
/// at a time with a pause between, so it never competes with what the user
/// is doing. A library is measured once; after that only new photos are.
fn measure_quality(conn: &rusqlite::Connection, drive_root: &std::path::Path) {
    let mut total = 0;
    loop {
        match smriti::services::quality::measure_pending(conn, drive_root, 100) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) => {
                tracing::debug!("Photo quality not measured: {e}");
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if total > 0 {
        tracing::info!("Photo quality measured for {total} photos");
    }
}

/// One photo in a memory's story.
#[derive(Debug, Serialize)]
pub struct StoryShotDto {
    pub photo_id: i64,
    pub hold_ms: u32,
    /// Where to drift toward, as fractions of the photo.
    pub focus: [f32; 2],
}

#[derive(Debug, Serialize)]
pub struct StoryChapterDto {
    pub label: Option<String>,
    pub shots: Vec<StoryShotDto>,
}

#[derive(Debug, Serialize)]
pub struct StoryDto {
    pub title: String,
    pub subtitle: String,
    pub chapters: Vec<StoryChapterDto>,
}

/// A memory told as a short story: title, chapters, pacing, focus.
#[tauri::command]
pub async fn memories_story(
    state: State<'_, AppState>,
    args: MemoriesDetailArgs,
) -> CommandResult<StoryDto> {
    let memory_id = args.memory_id.clone();
    let reel = on_own_connection(&state, move |conn, clutter| {
        let today = Local::now().date_naive();
        let card = smriti::services::memories::generate_for_today_cached(conn, today)
            .map_err(|s| CommandError::internal(format!("memories: {s}")))?
            .into_iter()
            .find(|c| c.id == memory_id)
            .ok_or_else(|| CommandError::not_found("memory", memory_id.clone()))?;
        let ids: Vec<i64> = card
            .photo_ids
            .iter()
            .copied()
            .filter(|id| !clutter.contains(id))
            .collect();
        let ids = if ids.is_empty() {
            card.photo_ids.clone()
        } else {
            ids
        };
        Ok(smriti::services::reel::build(conn, &ids, &card.title)?)
    })
    .await?;
    Ok(StoryDto {
        title: reel.title,
        subtitle: reel.subtitle,
        chapters: reel
            .chapters
            .into_iter()
            .map(|c| StoryChapterDto {
                label: c.label,
                shots: c
                    .shots
                    .into_iter()
                    .map(|s| StoryShotDto {
                        photo_id: s.photo_id,
                        hold_ms: s.hold_ms,
                        focus: [s.focus.0, s.focus.1],
                    })
                    .collect(),
            })
            .collect(),
    })
}
