//! Journeys — trips found from where and when photos were taken, told as
//! a route to relive (read-only).

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;
use tauri::State;

use smriti::services::journeys::{self, route};

use crate::state::AppState;
use crate::{CommandError, CommandResult};

/// Runs on a connection of its own: finding journeys reads every photo's
/// time and place, and shouldn't hold up the rest of the app. `work` gets
/// the library's clutter and its folder too.
async fn on_own_connection<T: Send + 'static>(
    state: &State<'_, AppState>,
    work: impl FnOnce(&rusqlite::Connection, &HashSet<i64>, &Path) -> CommandResult<T> + Send + 'static,
) -> CommandResult<T> {
    let (drive_root, runner) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.drive_root.clone(), lib.semantic_runner.clone())
    };
    tauri::async_runtime::spawn_blocking(move || {
        let conn = smriti::db::open_secondary(&smriti::db::db_path_for(&drive_root))
            .map_err(|e| CommandError::internal(format!("journeys: {e}")))?;
        // Screenshots and notes taken on a trip aren't moments of it.
        let clutter = crate::clutter::known(&drive_root, &runner, &conn).unwrap_or_default();
        work(&conn, &clutter, &drive_root)
    })
    .await
    .map_err(|e| CommandError::internal(format!("journeys worker failed: {e}")))?
}

/// Every journey, newest first.
#[tauri::command]
pub async fn journeys_list(state: State<'_, AppState>) -> CommandResult<Vec<route::Summary>> {
    on_own_connection(&state, |conn, clutter, _| {
        let all = journeys::all(conn);
        Ok(route::summaries(conn, &all, clutter))
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct JourneysGetArgs {
    pub id: String,
}

/// The route of the journey with this id.
fn route_of(
    conn: &rusqlite::Connection,
    id: &str,
    clutter: &HashSet<i64>,
) -> CommandResult<route::Route> {
    let all = journeys::all(conn);
    let journey = all
        .iter()
        .find(|j| j.id == id)
        .ok_or_else(|| CommandError::not_found("journey", id))?;
    Ok(route::route(conn, journey, clutter))
}

/// One journey's whole route.
#[tauri::command]
pub async fn journeys_get(
    state: State<'_, AppState>,
    args: JourneysGetArgs,
) -> CommandResult<route::Route> {
    on_own_connection(&state, move |conn, clutter, _| {
        route_of(conn, &args.id, clutter)
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct JourneysForPhotosArgs {
    pub photo_ids: Vec<i64>,
}

/// The journey these photos (an album, a memory) are mostly from.
#[tauri::command]
pub async fn journeys_for_photos(
    state: State<'_, AppState>,
    args: JourneysForPhotosArgs,
) -> CommandResult<Option<String>> {
    on_own_connection(&state, move |conn, _, _| {
        Ok(journeys::for_photos(conn, &args.photo_ids).map(|j| j.id))
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct JourneysRoadArgs {
    pub id: String,
    /// Ask the route service when the roads aren't kept yet. The user
    /// turns this on; otherwise only a kept trace is returned.
    pub ask: bool,
}

/// The roads across a journey's gaps between photos far apart, or None
/// when not traced (or the route service couldn't be reached).
#[tauri::command]
pub async fn journeys_road(
    state: State<'_, AppState>,
    args: JourneysRoadArgs,
) -> CommandResult<Option<Vec<journeys::roads::Road>>> {
    on_own_connection(&state, move |conn, clutter, drive_root| {
        let route = route_of(conn, &args.id, clutter)?;
        let dir = smriti::services::cache_location::journeys_dir(drive_root);
        if let Some(roads) = journeys::roads::kept(&dir, &args.id, &route) {
            return Ok(Some(roads));
        }
        if !args.ask {
            return Ok(None);
        }
        match journeys::roads::trace(&dir, &args.id, &route) {
            Ok(roads) => Ok(Some(roads)),
            Err(e) => {
                tracing::info!("journeys: roads not traced: {e}");
                Ok(None)
            }
        }
    })
    .await
}
