//! Journeys — trips found from where and when photos were taken, told as
//! a route to relive (read-only).

use serde::{Deserialize, Serialize};
use tauri::State;

use smriti::services::journeys::{self, route};

use crate::state::AppState;
use crate::{CommandError, CommandResult};

use std::collections::HashSet;

/// Runs on a connection of its own: finding journeys reads every photo's
/// time and place, and shouldn't hold up the rest of the app.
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
            .map_err(|e| CommandError::internal(format!("journeys: {e}")))?;
        // Screenshots and notes taken on a trip aren't moments of it.
        let clutter = crate::clutter::known(&drive_root, &runner, &conn).unwrap_or_default();
        work(&conn, &clutter)
    })
    .await
    .map_err(|e| CommandError::internal(format!("journeys worker failed: {e}")))?
}

/// Every journey, newest first.
#[tauri::command]
pub async fn journeys_list(state: State<'_, AppState>) -> CommandResult<Vec<route::Summary>> {
    on_own_connection(&state, |conn, clutter| {
        let all = journeys::all(conn);
        Ok(route::summaries(conn, &all, clutter))
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct JourneysGetArgs {
    pub id: String,
}

/// A person in a journey.
#[derive(Debug, Serialize)]
pub struct JourneyPerson {
    pub id: i64,
    pub name: Option<String>,
    pub photo_count: usize,
}

#[derive(Debug, Serialize)]
pub struct JourneyDto {
    #[serde(flatten)]
    pub route: route::Route,
    pub people_named: Vec<JourneyPerson>,
}

/// One journey's whole route.
#[tauri::command]
pub async fn journeys_get(
    state: State<'_, AppState>,
    args: JourneysGetArgs,
) -> CommandResult<JourneyDto> {
    on_own_connection(&state, move |conn, clutter| {
        let all = journeys::all(conn);
        let journey = all
            .iter()
            .find(|j| j.id == args.id)
            .ok_or_else(|| CommandError::not_found("journey", &args.id))?;
        let route = route::route(conn, journey, clutter);
        let people_named = route
            .people
            .iter()
            .map(|&(id, photo_count)| JourneyPerson {
                id,
                name: conn
                    .query_row(
                        "SELECT NULLIF(TRIM(name), '') FROM face_clusters WHERE id = ?1",
                        [id],
                        |r| r.get(0),
                    )
                    .ok()
                    .flatten(),
                photo_count,
            })
            .collect();
        Ok(JourneyDto {
            route,
            people_named,
        })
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
    on_own_connection(&state, move |conn, _| {
        Ok(journeys::for_photos(conn, &args.photo_ids).map(|j| j.id))
    })
    .await
}
