//! People (face clusters) — read-only commands for M1.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use rusqlite::OptionalExtension;
use smriti::db::face_repo::{
    FaceClusterRecord, FaceDetail, FaceRepo, FaceSnapshot, FaceState, MergeReceipt,
};
use smriti::db::{db_path_for, open_secondary};

use crate::dto::{
    ClusterSuggestionDto, FaceDetailDto, JobIdDto, Page, PendingFaceCountDto, PersonDto,
    ReviewFaceCountDto,
};
use crate::events::{EV_FACES_COMPLETE, EV_FACES_PROGRESS};
use crate::jobs::{self, emit};
use crate::state::{AppState, JobKind};
use crate::{CommandError, CommandResult};

const FACE_THUMBNAIL_FALLBACK_CANDIDATES: usize = 50;

fn take_page_probe<T>(mut rows: Vec<T>, limit: usize) -> (Vec<T>, bool) {
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    (rows, has_more)
}

fn current_face_cluster_id(conn: &rusqlite::Connection, face_id: i64) -> CommandResult<i64> {
    let cluster_id: Option<Option<i64>> = conn
        .query_row(
            "SELECT cluster_id FROM faces WHERE id = ?1",
            rusqlite::params![face_id],
            |row| row.get(0),
        )
        .optional()?;
    match cluster_id {
        Some(Some(id)) => Ok(id),
        Some(None) => Err(CommandError::Validation {
            field: "face_id".into(),
            reason: "face is not assigned to a cluster".into(),
        }),
        None => Err(CommandError::not_found("face", face_id)),
    }
}

fn face_cluster_exists(conn: &rusqlite::Connection, cluster_id: i64) -> CommandResult<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM face_clusters WHERE id = ?1",
            rusqlite::params![cluster_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// The person `id` refers to now. A page or list opened before a merge or
/// a regroup still holds the old id; it follows the person to where they
/// went instead of failing with "no longer here".
fn resolve_person(conn: &rusqlite::Connection, id: i64) -> CommandResult<i64> {
    FaceRepo::new(conn)
        .resolve_cluster(id)?
        .ok_or_else(|| CommandError::not_found("person", id))
}

fn ensure_face_cluster(conn: &rusqlite::Connection, cluster_id: i64) -> CommandResult<()> {
    if face_cluster_exists(conn, cluster_id)? {
        Ok(())
    } else {
        Err(CommandError::not_found("person", cluster_id))
    }
}

fn clusters_cannot_merge(
    conn: &rusqlite::Connection,
    source_id: i64,
    target_id: i64,
) -> CommandResult<bool> {
    let blocked: i64 = conn.query_row(
        r#"
        SELECT COUNT(*) FROM cluster_cannot_merge
        WHERE (cluster_a_id = ?1 AND cluster_b_id = ?2)
           OR (cluster_a_id = ?2 AND cluster_b_id = ?1)
        "#,
        rusqlite::params![source_id, target_id],
        |row| row.get(0),
    )?;
    Ok(blocked > 0)
}

/// Clusters with a face thumbnail resolved for each. `only` limits the
/// work to one person (detail pages). Fallback faces are looked up only for
/// clusters whose representative thumbnail is missing, which on a healthy
/// library is none of them.
async fn load_clusters_with_thumbnail_paths(
    db: Arc<tokio::sync::Mutex<smriti::db::Database>>,
    drive_root: std::path::PathBuf,
    only: Option<i64>,
) -> CommandResult<Vec<FaceClusterRecord>> {
    let mut clusters: Vec<FaceClusterRecord> = {
        let db = db.lock().await;
        let repo = FaceRepo::new(&db.conn);
        match only {
            Some(id) => repo.get_cluster(id)?.into_iter().collect(),
            None => repo.get_all_clusters()?,
        }
    };

    let faces_dir = smriti::services::cache_location::faces_dir(&drive_root);
    let face_path = |face_id: i64| format!(".photovault/faces/{face_id}.jpg");
    let (mut clusters, missing) = {
        let faces_dir = faces_dir.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let mut missing = Vec::new();
            for cluster in &mut clusters {
                cluster.face_thumbnail_path = cluster
                    .representative_face_id
                    .filter(|id| faces_dir.join(format!("{id}.jpg")).exists())
                    .map(face_path);
                if cluster.face_thumbnail_path.is_none() {
                    missing.push(cluster.id);
                }
            }
            (clusters, missing)
        })
        .await
        .map_err(|e| CommandError::Internal {
            message: format!("face thumbnail lookup worker failed: {e}"),
        })?
    };
    if missing.is_empty() {
        return Ok(clusters);
    }

    let fallback_candidates = {
        let db = db.lock().await;
        FaceRepo::new(&db.conn)
            .face_thumbnail_candidates(&missing, FACE_THUMBNAIL_FALLBACK_CANDIDATES)?
    };
    let clusters = tauri::async_runtime::spawn_blocking(move || {
        for cluster in &mut clusters {
            if cluster.face_thumbnail_path.is_some() {
                continue;
            }
            let Some(candidates) = fallback_candidates.get(&cluster.id) else {
                continue;
            };
            if let Some(face_id) = candidates
                .iter()
                .copied()
                .find(|id| faces_dir.join(format!("{id}.jpg")).exists())
            {
                cluster.face_thumbnail_path = Some(face_path(face_id));
                if cluster.representative_face_id != Some(face_id) {
                    cluster.representative_face_id = Some(face_id);
                }
            }
        }
        clusters
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("face thumbnail lookup worker failed: {e}"),
    })?;

    Ok(clusters)
}

#[cfg(test)]
mod tests {
    use super::current_face_cluster_id;
    use crate::CommandError;
    use rusqlite::Connection;

    #[test]
    fn current_face_cluster_id_rejects_unclustered_face_cleanly() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE faces (id INTEGER PRIMARY KEY, cluster_id INTEGER);
             INSERT INTO faces (id, cluster_id) VALUES (1, NULL), (2, 9);",
        )
        .unwrap();

        assert_eq!(current_face_cluster_id(&conn, 2).unwrap(), 9);
        let err = current_face_cluster_id(&conn, 1).unwrap_err();
        assert!(matches!(err, CommandError::Validation { .. }));
        let err = current_face_cluster_id(&conn, 99).unwrap_err();
        assert!(matches!(err, CommandError::NotFound { .. }));
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct PeopleListArgs {
    #[serde(default)]
    pub named_only: bool,
    pub min_photos: Option<i64>,
}

#[tauri::command]
pub async fn people_list(
    state: State<'_, AppState>,
    args: PeopleListArgs,
) -> CommandResult<Vec<PersonDto>> {
    let (db, drive_root) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.db.clone(), lib.drive_root.clone())
    };
    let mut clusters = load_clusters_with_thumbnail_paths(db.clone(), drive_root, None).await?;
    if args.named_only {
        clusters.retain(|c| c.name.is_some() && !c.name.as_deref().unwrap_or("").is_empty());
    }
    if let Some(min) = args.min_photos {
        clusters.retain(|c| c.photo_count >= min);
    }
    let standings = {
        let db = db.lock().await;
        smriti::services::circle::standings(&db.conn)?
    };
    Ok(clusters
        .into_iter()
        .map(|c| PersonDto::from(c).with_standing(&standings))
        .collect())
}

/// Count of photos with `faces_processed = FALSE`. Drives the
/// "Resume face detection" banner on the People page.
#[tauri::command]
pub async fn people_pending_face_count(
    state: State<'_, AppState>,
) -> CommandResult<PendingFaceCountDto> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let pending_photos = FaceRepo::new(&db.conn).count_pending_face_processing()?;
    Ok(PendingFaceCountDto { pending_photos })
}

// ---------- face-level commands (Phase B) ----------

#[derive(Debug, Deserialize)]
pub struct FaceListArgs {
    pub person_id: i64,
    pub status: String,
    pub cursor: Option<i64>,
    pub limit: Option<u32>,
}

#[tauri::command]
pub async fn people_face_list(
    state: State<'_, AppState>,
    args: FaceListArgs,
) -> CommandResult<Page<FaceDetailDto>> {
    use smriti::db::face_repo::FaceStatus;

    let path = {
        let library = state.library.read().await;
        let lib = library.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&path)?;
        let repo = FaceRepo::new(&conn);

        let status = match args.status.as_str() {
            "confirmed" => FaceStatus::Confirmed,
            "unconfirmed" => FaceStatus::Unconfirmed,
            _ => FaceStatus::All,
        };

        let limit = args.limit.unwrap_or(50).clamp(1, 200) as usize;
        let faces = if args.status == "doubtful" {
            // Only the faces worth asking about, most doubtful first: a face
            // that looks like the ones already confirmed isn't a question.
            let order =
                smriti::services::face_processor::regroup::doubtful_faces(&conn, args.person_id)?;
            let start = args
                .cursor
                .and_then(|cursor| order.iter().position(|id| *id == cursor))
                .map_or(0, |idx| idx + 1);
            let end = (start + limit + 1).min(order.len());
            repo.review_faces_by_id(args.person_id, &order[start..end])?
        } else {
            repo.get_faces_by_cluster(args.person_id, status, args.cursor, limit + 1)?
        };

        let cluster_name = repo.get_cluster(args.person_id)?.and_then(|c| c.name);

        let (faces, has_more) = take_page_probe(faces, limit);
        let next_cursor = faces.last().map(|f| f.face_id);

        let items: Vec<FaceDetailDto> = faces
            .into_iter()
            .map(|mut f| {
                f.cluster_id = Some(args.person_id);
                let mut dto: FaceDetailDto = f.into();
                dto.cluster_name = cluster_name.clone();
                dto
            })
            .collect();

        Ok(Page {
            items,
            next_cursor: next_cursor.map(|c| c.to_string()),
            has_more,
            total: None,
        })
    })
    .await
    .map_err(|e| CommandError::internal(format!("face review worker failed: {e}")))?
}

#[derive(Debug, Deserialize)]
pub struct UnclusteredFaceListArgs {
    /// Bounded newest-face preview, including already assigned faces.
    #[serde(default)]
    pub recent: bool,
    pub cursor: Option<i64>,
    pub limit: Option<u32>,
}

#[tauri::command]
pub async fn people_unclustered_faces(
    state: State<'_, AppState>,
    args: UnclusteredFaceListArgs,
) -> CommandResult<Page<FaceDetailDto>> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let repo = FaceRepo::new(&db.conn);
    let limit = args.limit.unwrap_or(24).clamp(1, 100) as usize;
    let faces = if args.recent {
        repo.get_recent_faces(limit)?
    } else {
        repo.get_unclustered_faces(args.cursor, limit + 1)?
    };
    let (faces, has_more) = take_page_probe(faces, limit);
    let next_cursor = faces.last().map(|f| f.face_id);
    let items: Vec<FaceDetailDto> = faces.into_iter().map(FaceDetailDto::from).collect();

    Ok(Page {
        items,
        next_cursor: next_cursor.map(|c| c.to_string()),
        has_more,
        total: None,
    })
}

/// Regroup people in the background shortly after the user corrects a face,
/// so the correction carries through: a face taken out of a person can land
/// with whoever it really is, and pieces of a person merged by hand pull in
/// the rest. Several quick corrections share one run; a face scan in progress
/// regroups by itself.
pub(crate) fn regroup_soon<R: tauri::Runtime>(app: &AppHandle<R>) {
    regroup_after(app, REGROUP_AFTER_DECISION_MS);
}

/// Long enough that an Undo offered for a decision (10 s) still finds the
/// face where the decision left it.
const REGROUP_AFTER_DECISION_MS: u64 = 11_000;

pub(crate) fn regroup_after<R: tauri::Runtime>(app: &AppHandle<R>, delay_ms: u64) {
    let session = app
        .state::<AppState>()
        .active_session
        .load(std::sync::atomic::Ordering::Acquire);
    regroup_in_session(app, delay_ms, session);
}

fn regroup_in_session<R: tauri::Runtime>(app: &AppHandle<R>, delay_ms: u64, session: u64) {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static ASKED: AtomicU64 = AtomicU64::new(0);
    static RUNNING: AtomicBool = AtomicBool::new(false);
    let ticket = ASKED.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        if ASKED.load(Ordering::SeqCst) != ticket {
            return; // a later correction will run it
        }
        let state = app.state::<AppState>();
        if state.active_session.load(Ordering::Acquire) != session {
            return;
        }
        if state
            .jobs
            .lock()
            .await
            .has_any_of_kind(JobKind::FaceProcessing)
        {
            return;
        }
        let Some(drive_root) = state
            .library
            .read()
            .await
            .as_ref()
            .filter(|lib| lib.session_id == session)
            .map(|lib| lib.drive_root.clone())
        else {
            return;
        };
        if RUNNING.swap(true, Ordering::SeqCst) {
            // One is under way; ask again once it's done.
            let again = app.clone();
            tauri::async_runtime::spawn(async move {
                while RUNNING.load(Ordering::SeqCst) {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                regroup_in_session(&again, 0, session);
            });
            return;
        }
        let result = tauri::async_runtime::spawn_blocking(move || -> Result<usize, String> {
            let conn = open_secondary(&db_path_for(&drive_root)).map_err(|e| e.to_string())?;
            let threshold = smriti::config::AppConfig::load().face_clustering_threshold;
            smriti::services::face_processor::FaceProcessor::run_clustering(
                &FaceRepo::new(&conn),
                threshold,
            )
        })
        .await;
        RUNNING.store(false, Ordering::SeqCst);
        if state.active_session.load(Ordering::Acquire) != session {
            return;
        }
        match result {
            Ok(Ok(_)) => {
                let _ = app.emit(crate::events::EV_PEOPLE_REGROUPED, ());
            }
            // The user changed people while it worked: nothing was written,
            // so work it out again from what they did.
            Ok(Err(e))
                if e == smriti::services::face_processor::regroup::CHANGED_WHILE_GROUPING =>
            {
                regroup_in_session(&app, 2_000, session);
            }
            Ok(Err(e)) => tracing::warn!("Regrouping after a correction failed: {e}"),
            Err(e) => tracing::warn!("Regrouping after a correction failed: {e}"),
        }
    });
}

#[derive(Debug, Deserialize)]
pub struct FaceActionArgs {
    pub face_id: i64,
    #[serde(default)]
    pub not_cluster_id: Option<i64>,
}

#[tauri::command]
pub async fn people_face_confirm<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: FaceActionArgs,
) -> CommandResult<String> {
    let result = (async move {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        let db = lib.db.lock().await;
        undoable(&lib.drive_root, &db.conn, args.face_id, || {
            Ok(FaceRepo::new(&db.conn).confirm_face(args.face_id)?)
        })
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

#[derive(Debug, Deserialize)]
pub struct FaceConfirmToClusterArgs {
    pub face_id: i64,
    pub cluster_id: i64,
}

#[tauri::command]
pub async fn people_face_confirm_to_cluster<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: FaceConfirmToClusterArgs,
) -> CommandResult<String> {
    let result = (async move {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        let db = lib.db.lock().await;
        ensure_face_cluster(&db.conn, args.cluster_id)?;
        undoable(&lib.drive_root, &db.conn, args.face_id, || {
            Ok(FaceRepo::new(&db.conn).confirm_face_to_cluster(args.face_id, args.cluster_id)?)
        })
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

#[tauri::command]
pub async fn people_face_reject<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: FaceActionArgs,
) -> CommandResult<String> {
    let result = (async move {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
        let repo = FaceRepo::new(&db.conn);
        let current = db.conn.query_row(
            "SELECT cluster_id FROM faces WHERE id = ?1",
            [args.face_id],
            |row| row.get::<_, Option<i64>>(0),
        ).optional()?.ok_or_else(|| CommandError::not_found("face", args.face_id))?;
        let rejected = args.not_cluster_id.or(current).ok_or_else(|| CommandError::Validation {
            field: "face_id".into(),
            reason: "face is not assigned to a person".into(),
        })?;
        ensure_face_cluster(&db.conn, rejected)?;
        if current != Some(rejected) {
            return undoable(&lib.drive_root, &db.conn, args.face_id, || {
                db.conn.execute(
                    "INSERT OR IGNORE INTO face_negatives (face_id, not_cluster_id) VALUES (?1, ?2)",
                    rusqlite::params![args.face_id, rejected],
                )?;
                Ok(())
            });
        }
        let mut ids = vec![args.face_id];
        ids.extend(smriti::services::face_processor::regroup::lookalikes_in(
            &db.conn, args.face_id, rejected,
        )?);
        undoable_many(&lib.drive_root, &db.conn, &ids, || {
            Ok(repo.reject_faces_to_unknown(&ids, rejected)?)
        })
    }).await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

#[derive(Debug, Deserialize)]
pub struct FaceReassignArgs {
    pub face_id: i64,
    pub target_cluster_id: i64,
}

#[tauri::command]
pub async fn people_face_reassign<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: FaceReassignArgs,
) -> CommandResult<String> {
    let result = (async move {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        let db = lib.db.lock().await;

        ensure_face_cluster(&db.conn, args.target_cluster_id)?;
        let old_cluster_id = current_face_cluster_id(&db.conn, args.face_id)?;
        undoable(&lib.drive_root, &db.conn, args.face_id, || {
            let repo = FaceRepo::new(&db.conn);
            if old_cluster_id == args.target_cluster_id {
                repo.confirm_face(args.face_id)?;
            } else {
                repo.reassign_face(args.face_id, args.target_cluster_id, old_cluster_id)?;
            }
            Ok(())
        })
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

#[derive(Debug, Deserialize)]
pub struct FaceSuggestArgs {
    pub face_id: i64,
    pub top_k: Option<u32>,
}

#[tauri::command]
pub async fn people_face_suggest_clusters(
    state: State<'_, AppState>,
    args: FaceSuggestArgs,
) -> CommandResult<Vec<ClusterSuggestionDto>> {
    use smriti::ml::{retrieve_candidates, FaceEmbedding};

    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let face_id = args.face_id;
    let top_k = args.top_k.unwrap_or(3).clamp(1, 25) as usize;

    tauri::async_runtime::spawn_blocking(move || -> CommandResult<Vec<ClusterSuggestionDto>> {
        let conn = open_secondary(&db_path)?;
        let repo = FaceRepo::new(&conn);

        let embedding_bytes: Vec<u8> = conn.query_row(
            "SELECT embedding FROM faces WHERE id = ?1",
            rusqlite::params![face_id],
            |row| row.get(0),
        )?;
        let query_emb =
            FaceEmbedding::from_bytes(&embedding_bytes).ok_or_else(|| CommandError::Internal {
                message: "Corrupted face embedding".into(),
            })?;

        let galleries = repo.get_gallery_embeddings()?;
        let mut grouped: std::collections::HashMap<i64, Vec<(i64, FaceEmbedding)>> =
            std::collections::HashMap::new();
        for g in galleries {
            grouped
                .entry(g.cluster_id)
                .or_default()
                .push((g.face_id, g.embedding));
        }
        let grouped_vec: Vec<(i64, Vec<(i64, FaceEmbedding)>)> = grouped.into_iter().collect();

        let negatives = repo.get_negatives_for_face(face_id)?;
        let exclude: std::collections::HashSet<i64> = negatives.into_iter().collect();

        let hits = retrieve_candidates(&query_emb, &grouped_vec, top_k, 0.3, &exclude);

        let clusters = repo.get_all_clusters()?;
        Ok(hits
            .into_iter()
            .take(top_k)
            .map(|hit| {
                let cluster = clusters.iter().find(|c| c.id == hit.cluster_id);
                ClusterSuggestionDto {
                    cluster_id: hit.cluster_id,
                    name: cluster
                        .and_then(|c| c.name.clone())
                        .unwrap_or_else(|| format!("Person {}", hit.cluster_id)),
                    score: hit.score,
                    face_count: cluster.map(|c| c.photo_count).unwrap_or(0),
                    representative_face_id: cluster.and_then(|c| c.representative_face_id),
                }
            })
            .collect())
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("face suggestion worker failed: {e}"),
    })?
}

#[derive(Debug, Deserialize)]
pub struct KSimilarArgs {
    pub cluster_id: i64,
    pub k: Option<u32>,
}

#[tauri::command]
pub async fn people_k_similar_to_cluster(
    state: State<'_, AppState>,
    args: KSimilarArgs,
) -> CommandResult<Vec<FaceDetailDto>> {
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    let cluster_id = args.cluster_id;
    let k = args.k.unwrap_or(20).clamp(1, 100) as usize;

    tauri::async_runtime::spawn_blocking(move || -> CommandResult<Vec<FaceDetailDto>> {
        let conn = open_secondary(&db_path)?;
        let repo = FaceRepo::new(&conn);
        let scored = repo.k_similar_to_cluster(cluster_id, k)?;

        let mut cluster_name: Option<String> = None;
        if let Ok(clusters) = repo.get_all_clusters() {
            cluster_name = clusters
                .iter()
                .find(|c| c.id == cluster_id)
                .and_then(|c| c.name.clone());
        }

        // Each face's photo, so the dialog can show where it's from.
        let mut photo_of = std::collections::HashMap::new();
        {
            let mut stmt = conn.prepare("SELECT photo_id FROM faces WHERE id = ?1")?;
            for (face_id, _) in &scored {
                if let Some(photo_id) = stmt
                    .query_row([face_id], |row| row.get::<_, i64>(0))
                    .optional()?
                {
                    photo_of.insert(*face_id, photo_id);
                }
            }
        }

        Ok(scored
            .into_iter()
            .map(|(face_id, score)| {
                // `confidence` carries how close the face is to this person.
                let mut dto: FaceDetailDto = FaceDetail {
                    face_id,
                    photo_id: photo_of.get(&face_id).copied().unwrap_or(0),
                    cluster_id: None,
                    confidence: score,
                    user_confirmed: 0,
                }
                .into();
                dto.thumbnail_path = Some(format!(".photovault/faces/{}.jpg", face_id));
                dto.cluster_name = cluster_name.clone();
                dto
            })
            .collect())
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("similar face worker failed: {e}"),
    })?
}

#[tauri::command]
pub async fn people_review_face_count(
    state: State<'_, AppState>,
) -> CommandResult<ReviewFaceCountDto> {
    // Only the faces worth a question (see `regroup::all_doubts`): counting
    // every unconfirmed face asked people to check thousands of faces that
    // plainly belong where they are.
    let db_path = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        db_path_for(&lib.drive_root)
    };
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_secondary(&db_path)?;
        let doubts = smriti::services::face_processor::regroup::all_doubts(&conn)?;
        Ok(ReviewFaceCountDto {
            unconfirmed_total: doubts.iter().map(|(_, f)| f.len() as i64).sum(),
            clusters_with_unconfirmed: doubts.len() as i64,
        })
    })
    .await
    .map_err(|e| CommandError::internal(format!("face doubts worker failed: {e}")))?
}

#[derive(Debug, Deserialize)]
pub struct PeopleNextUnconfirmedFacesArgs {
    pub limit: Option<u32>,
    #[serde(default)]
    pub excluded_face_ids: Vec<i64>,
}

#[tauri::command]
pub async fn people_next_unconfirmed_faces(
    state: State<'_, AppState>,
    args: PeopleNextUnconfirmedFacesArgs,
) -> CommandResult<Page<FaceDetailDto>> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let repo = FaceRepo::new(&db.conn);
    let limit = args.limit.unwrap_or(200).clamp(1, 200) as usize;
    let excluded_face_ids: Vec<i64> = args
        .excluded_face_ids
        .into_iter()
        .filter(|id| *id > 0)
        .take(5_000)
        .collect();
    // The next person with doubts left (skipped faces aside), their most
    // doubtful faces first.
    let excluded: std::collections::HashSet<i64> = excluded_face_ids.iter().copied().collect();
    let next = smriti::services::face_processor::regroup::all_doubts(&db.conn)?
        .into_iter()
        .map(|(cluster, faces)| {
            let left: Vec<i64> = faces
                .into_iter()
                .filter(|f| !excluded.contains(f))
                .collect();
            (cluster, left)
        })
        .find(|(_, left)| !left.is_empty());
    let faces = match next {
        Some((cluster, order)) => {
            let mut by_id: std::collections::HashMap<i64, _> = repo
                .get_faces_by_cluster(
                    cluster,
                    smriti::db::face_repo::FaceStatus::Unconfirmed,
                    None,
                    usize::MAX >> 1,
                )?
                .into_iter()
                .map(|f| (f.face_id, f))
                .collect();
            order
                .into_iter()
                .filter_map(|id| by_id.remove(&id))
                .map(|mut f| {
                    f.cluster_id = Some(cluster);
                    f
                })
                .take(limit + 1)
                .collect()
        }
        None => Vec::new(),
    };
    let (faces, has_more) = take_page_probe(faces, limit);
    let cluster_id = faces.first().and_then(|f| f.cluster_id);
    // Unnamed clusters have a NULL name, so read it as optional.
    let cluster_name: Option<String> = match cluster_id {
        Some(id) => db
            .conn
            .query_row(
                "SELECT name FROM face_clusters WHERE id = ?1",
                rusqlite::params![id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten(),
        None => None,
    };
    let next_cursor = faces.last().map(|f| f.face_id);
    let items = faces
        .into_iter()
        .map(|f| {
            let mut dto: FaceDetailDto = f.into();
            dto.cluster_name = cluster_name.clone();
            dto
        })
        .collect();

    Ok(Page {
        items,
        next_cursor: next_cursor.map(|c| c.to_string()),
        has_more,
        total: None,
    })
}

#[derive(Debug, Deserialize)]
pub struct PeopleGetArgs {
    pub id: i64,
}

#[tauri::command]
pub async fn people_get(
    state: State<'_, AppState>,
    args: PeopleGetArgs,
) -> CommandResult<PersonDto> {
    let (db, drive_root) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.db.clone(), lib.drive_root.clone())
    };
    let id = {
        let db = db.lock().await;
        resolve_person(&db.conn, args.id)?
    };
    let clusters = load_clusters_with_thumbnail_paths(db.clone(), drive_root, Some(id)).await?;
    let c = clusters
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| CommandError::not_found("person", args.id))?;
    let standings = {
        let db = db.lock().await;
        smriti::services::circle::standings_for(&db.conn, Some(id))?
    };
    Ok(PersonDto::from(c).with_standing(&standings))
}

// ---------- who matters (smriti::services::circle) ----------

#[derive(Debug, Deserialize)]
pub struct PeopleSetAsideArgs {
    pub id: i64,
    pub aside: bool,
}

/// Set someone aside ("not someone I keep up with"), or bring them back.
/// Their face is ignored in People, titles and questions; every photo
/// they're in stays where it is.
#[tauri::command]
pub async fn people_set_aside(
    state: State<'_, AppState>,
    args: PeopleSetAsideArgs,
) -> CommandResult<()> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let id = resolve_person(&db.conn, args.id)?;
    smriti::services::circle::set_aside(&db.conn, id, args.aside)?;
    smriti::services::circle::mark_asked(&db.conn, &format!("know.{id}"), "answered")?;
    Ok(())
}

/// "This is me."
#[tauri::command]
pub async fn people_set_you(state: State<'_, AppState>, args: PeopleGetArgs) -> CommandResult<()> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let id = resolve_person(&db.conn, args.id)?;
    smriti::services::circle::set_you(&db.conn, id)?;
    smriti::services::circle::mark_asked(&db.conn, "you", "answered")?;
    Ok(())
}

/// One thing worth asking the user about their people, or nothing.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PeopleQuestionDto {
    /// "Is this you?"
    You {
        person: PersonDto,
        faces: Vec<String>,
    },
    /// "Is 14 March Meera's birthday?"
    Birthday {
        person: PersonDto,
        faces: Vec<String>,
        month_day: String,
        years: usize,
    },
    /// "Do you know them?" for someone often front and centre, unnamed.
    Know {
        person: PersonDto,
        faces: Vec<String>,
        days: i64,
        /// Photos they're front and centre in.
        photos: i64,
    },
    /// "Are these all Amma?" for people given the same name: `person` has
    /// the most photos, `others` would merge into them. One face each.
    SameName {
        person: PersonDto,
        others: Vec<PersonDto>,
        faces: Vec<String>,
    },
}

/// People given the same name (the user named each "Amma" without merging):
/// the group with the most photos not asked about yet, largest first (the
/// one marked as the user first in theirs).
fn same_name_group(conn: &rusqlite::Connection) -> CommandResult<Option<Vec<i64>>> {
    use smriti::services::circle;
    let mut stmt = conn.prepare(
        // The person marked as the user counts as named "you", and leads.
        "SELECT c.id,
                CASE WHEN COALESCE(m.is_you, 0) = 1 THEN 'you' ELSE LOWER(TRIM(c.name)) END,
                COUNT(DISTINCT f.photo_id) AS n
           FROM face_clusters c JOIN faces f ON f.cluster_id = c.id
           LEFT JOIN person_marks m ON m.cluster_id = c.id
          WHERE (TRIM(COALESCE(c.name, '')) != '' OR COALESCE(m.is_you, 0) = 1)
            AND COALESCE(m.set_aside, 0) = 0
          GROUP BY c.id ORDER BY MAX(COALESCE(m.is_you, 0)) DESC, n DESC",
    )?;
    let rows: Vec<(i64, String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut groups: Vec<(i64, Vec<i64>)> = Vec::new();
    let mut by_name: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (id, name, n) in rows {
        let at = *by_name.entry(name).or_insert_with(|| {
            groups.push((0, Vec::new()));
            groups.len() - 1
        });
        groups[at].0 += n;
        groups[at].1.push(id);
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.0));
    for (_, ids) in groups.into_iter().filter(|(_, ids)| ids.len() > 1) {
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        let key = format!(
            "same.{}",
            sorted
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join("-")
        );
        if circle::was_asked(conn, &key)? {
            continue;
        }
        let keep = ids[0];
        let mergeable: Vec<i64> = ids
            .into_iter()
            .filter(|&o| o == keep || !clusters_cannot_merge(conn, o, keep).unwrap_or(true))
            .collect();
        if mergeable.len() > 1 {
            return Ok(Some(mergeable));
        }
    }
    Ok(None)
}

/// The one question worth asking next, most useful first: who the user is
/// (it shapes every title), then birthdays, then who the regulars are.
/// Each is asked once; questions only come from a strong case.
#[tauri::command]
pub async fn people_question(
    state: State<'_, AppState>,
) -> CommandResult<Option<PeopleQuestionDto>> {
    use smriti::services::{circle, same_person};
    let (db, drive_root) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.db.clone(), lib.drive_root.clone())
    };
    enum Ask {
        You(i64),
        Birthday(i64, String, usize),
        Know(i64, i64, i64),
        SameName(Vec<i64>),
    }
    let (ask, faces) = {
        let db = db.lock().await;
        let conn = &db.conn;
        let ask = if let Some(ids) = same_name_group(conn)? {
            Some(Ask::SameName(ids))
        } else if let Some(id) = circle::you_candidate(conn)? {
            Some(Ask::You(id))
        } else if let Some(g) = circle::birthday_candidates(conn)?.into_iter().next() {
            Some(Ask::Birthday(g.person_id, g.month_day, g.years))
        } else {
            let mut regulars: Vec<(i64, i64, i64)> = circle::standings(conn)?
                .into_iter()
                .filter(|(_, s)| s.close() && !s.named && !s.is_you)
                .map(|(id, s)| (id, s.prominent_days, s.prominent_photos))
                .collect();
            regulars.sort_by(|a, b| (b.1, b.2).cmp(&(a.1, a.2)).then(a.0.cmp(&b.0)));
            let mut next = None;
            for (id, days, photos) in regulars {
                if !circle::was_asked(conn, &format!("know.{id}"))? {
                    next = Some(Ask::Know(id, days, photos));
                    break;
                }
            }
            next
        };
        let Some(ask) = ask else {
            return Ok(None);
        };
        let faces: Vec<String> = match &ask {
            // One face from each, so the user can compare them.
            Ask::SameName(ids) => ids
                .iter()
                .take(4)
                .filter_map(|&i| {
                    same_person::sample_faces(conn, i, 1)
                        .ok()?
                        .into_iter()
                        .next()
                })
                .map(|f| format!(".photovault/faces/{f}.jpg"))
                .collect(),
            Ask::You(id) | Ask::Birthday(id, _, _) | Ask::Know(id, _, _) => {
                same_person::sample_faces(conn, *id, 4)?
                    .into_iter()
                    .map(|f| format!(".photovault/faces/{f}.jpg"))
                    .collect()
            }
        };
        (ask, faces)
    };
    let id = match &ask {
        Ask::You(id) | Ask::Birthday(id, _, _) | Ask::Know(id, _, _) => *id,
        Ask::SameName(ids) => ids[0],
    };
    let others: Vec<PersonDto> = match &ask {
        Ask::SameName(ids) => {
            let mut out = Vec::new();
            for &o in &ids[1..] {
                if let Some(c) =
                    load_clusters_with_thumbnail_paths(db.clone(), drive_root.clone(), Some(o))
                        .await?
                        .into_iter()
                        .find(|c| c.id == o)
                {
                    out.push(PersonDto::from(c));
                }
            }
            out
        }
        _ => Vec::new(),
    };
    let Some(c) = load_clusters_with_thumbnail_paths(db, drive_root, Some(id))
        .await?
        .into_iter()
        .find(|c| c.id == id)
    else {
        return Ok(None);
    };
    let person = PersonDto::from(c);
    Ok(Some(match ask {
        Ask::You(_) => PeopleQuestionDto::You { person, faces },
        Ask::Birthday(_, month_day, years) => PeopleQuestionDto::Birthday {
            person,
            faces,
            month_day,
            years,
        },
        Ask::Know(_, days, photos) => PeopleQuestionDto::Know {
            person,
            faces,
            days,
            photos,
        },
        Ask::SameName(_) => PeopleQuestionDto::SameName {
            person,
            others,
            faces,
        },
    }))
}

#[derive(Debug, Deserialize)]
pub struct PeopleAnswerArgs {
    /// "you" | "birthday" | "know"
    pub kind: String,
    pub id: i64,
    /// "yes" | "no" (and for "know": "keep" | "aside")
    pub answer: String,
    #[serde(default)]
    pub month_day: Option<String>,
}

/// The user's answer to a [`people_question`]: never asked again either way.
#[tauri::command]
pub async fn people_answer(
    state: State<'_, AppState>,
    args: PeopleAnswerArgs,
) -> CommandResult<()> {
    use smriti::services::circle;
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let conn = &db.conn;
    let id = resolve_person(conn, args.id)?;
    let yes = args.answer == "yes";
    match args.kind.as_str() {
        "you" => {
            if yes {
                circle::set_you(conn, id)?;
            }
            circle::mark_asked(conn, "you", &args.answer)?;
        }
        "birthday" => {
            let day = args.month_day.as_deref().unwrap_or_default();
            let valid = day.len() == 5
                && chrono::NaiveDate::parse_from_str(&format!("2000-{day}"), "%Y-%m-%d").is_ok();
            if yes && valid {
                circle::set_birthday(conn, id, day)?;
            }
            circle::mark_asked(conn, &format!("birthday.{id}"), &args.answer)?;
        }
        "know" => {
            if args.answer == "aside" {
                circle::set_aside(conn, id, true)?;
            }
            circle::mark_asked(conn, &format!("know.{id}"), &args.answer)?;
        }
        // Merging is `people_merge`, one by one (each undoable); a "no"
        // settles the question for this group.
        "same_name" => {
            if let Some(mut ids) = same_name_group(conn)?.filter(|ids| ids.contains(&id)) {
                ids.sort_unstable();
                let key = format!(
                    "same.{}",
                    ids.iter().map(i64::to_string).collect::<Vec<_>>().join("-")
                );
                circle::mark_asked(conn, &key, &args.answer)?;
            }
        }
        _ => {
            return Err(CommandError::Validation {
                field: "kind".into(),
                reason: "expected \"you\", \"birthday\", \"know\" or \"same_name\"".into(),
            })
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn people_photo_ids(
    state: State<'_, AppState>,
    args: PeopleGetArgs,
) -> CommandResult<Vec<i64>> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let id = resolve_person(&db.conn, args.id)?;
    Ok(FaceRepo::new(&db.conn).get_photos_for_cluster(id)?)
}

// ---------- mutations ----------

#[derive(Debug, Deserialize)]
pub struct PeopleRenameArgs {
    pub id: i64,
    pub name: Option<String>,
}

#[tauri::command]
pub async fn people_rename(
    state: State<'_, AppState>,
    args: PeopleRenameArgs,
) -> CommandResult<PersonDto> {
    let library = state.library.read().await;
    let lib = library.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let repo = FaceRepo::new(&db.conn);
    let id = resolve_person(&db.conn, args.id)?;
    let mut cluster = repo
        .get_cluster(id)?
        .ok_or_else(|| CommandError::not_found("person", id))?;
    let standings = smriti::services::circle::standings_for(&db.conn, Some(id))?;
    let name = args.name.unwrap_or_default();
    repo.name_cluster(id, &name)?;
    cluster.name = (!name.is_empty()).then_some(name);
    Ok(person_from_cluster(cluster).with_standing(&standings))
}

fn person_from_cluster(mut cluster: FaceClusterRecord) -> PersonDto {
    cluster.face_thumbnail_path = cluster
        .representative_face_id
        .map(|id| format!(".photovault/faces/{id}.jpg"));
    cluster.into()
}

#[derive(Debug, Deserialize)]
pub struct PeopleMergeArgs {
    pub source_id: i64,
    pub target_id: i64,
}

/// What [`people_unmerge`] needs to undo a merge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeUndoDto {
    #[serde(flatten)]
    pub receipt: MergeReceipt,
    pub library_session_id: u64,
}

#[derive(Debug, Serialize)]
pub struct PeopleMergeResultDto {
    pub person: PersonDto,
    pub undo: MergeUndoDto,
}

#[tauri::command]
pub async fn people_merge<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: PeopleMergeArgs,
) -> CommandResult<PeopleMergeResultDto> {
    let result = (async move {
        let library = state.library.read().await;
        let lib = library.as_ref().ok_or(CommandError::LibraryClosed)?;
        let db = lib.db.lock().await;
        let source_id = resolve_person(&db.conn, args.source_id)?;
        let target_id = resolve_person(&db.conn, args.target_id)?;
        if source_id == target_id {
            return Err(CommandError::Conflict {
                reason: "source and target are the same cluster".into(),
            });
        }
        let (receipt, cluster) = FaceRepo::new(&db.conn)
            .merge_clusters_with_person(source_id, target_id)?
            .ok_or_else(|| CommandError::Conflict {
                reason: "these people were previously marked as different".into(),
            })?;
        Ok(PeopleMergeResultDto {
            person: person_from_cluster(cluster),
            undo: MergeUndoDto {
                receipt,
                library_session_id: lib.session_id,
            },
        })
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

/// Undo [`people_merge`]: the two become separate people again, for good.
#[tauri::command]
pub async fn people_unmerge<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: MergeUndoDto,
) -> CommandResult<()> {
    let result = (async move {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        super::trash::validate_library_session(lib.session_id, Some(args.library_session_id))?;
        let db = lib.db.lock().await;
        ensure_face_cluster(&db.conn, args.receipt.target_id)?;
        FaceRepo::new(&db.conn).unmerge_clusters(&args.receipt)?;
        Ok(())
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

#[derive(Debug, Deserialize)]
pub struct PeopleMergesArgs {
    pub id: i64,
}

/// Merges into this person that can still be undone, newest first.
#[tauri::command]
pub async fn people_merges(
    state: State<'_, AppState>,
    args: PeopleMergesArgs,
) -> CommandResult<Vec<smriti::db::face_repo::PastMerge>> {
    let library = state.library.read().await;
    let lib = library.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let id = resolve_person(&db.conn, args.id)?;
    Ok(FaceRepo::new(&db.conn).merges_into(id)?)
}

#[derive(Debug, Deserialize)]
pub struct PeopleSeparateArgs {
    pub merge_id: i64,
}

/// Separate a merge kept by [`people_merges`], however long ago it was:
/// the person comes back, and the two are never merged again.
#[tauri::command]
pub async fn people_separate<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: PeopleSeparateArgs,
) -> CommandResult<i64> {
    let merge_id = args.merge_id;
    let result = (async move {
        let library = state.library.read().await;
        let lib = library.as_ref().ok_or(CommandError::LibraryClosed)?;
        let db = lib.db.lock().await;
        FaceRepo::new(&db.conn)
            .separate_merge(merge_id)
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => CommandError::Conflict {
                    reason: "those faces have all moved since".into(),
                },
                rusqlite::Error::SqliteFailure(f, _)
                    if f.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    CommandError::Conflict {
                        reason: "that person can't be brought back any more".into(),
                    }
                }
                e => e.into(),
            })
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

#[derive(Debug, Deserialize)]
pub struct FaceIgnoreArgs {
    pub face_id: i64,
}

/// "Not a face": the detection leaves its person and is never grouped again.
#[tauri::command]
pub async fn people_face_ignore<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: FaceIgnoreArgs,
) -> CommandResult<String> {
    let result = (async move {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        let db = lib.db.lock().await;
        undoable(&lib.drive_root, &db.conn, args.face_id, || {
            Ok(FaceRepo::new(&db.conn).ignore_face(args.face_id)?)
        })
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

/// "Not sure" in face review: the face stops coming up for review.
#[tauri::command]
pub async fn people_face_skip(
    state: State<'_, AppState>,
    args: FaceIgnoreArgs,
) -> CommandResult<String> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    undoable(&lib.drive_root, &db.conn, args.face_id, || {
        Ok(FaceRepo::new(&db.conn).skip_review_face(args.face_id)?)
    })
}

// ---------- undo ----------

/// A face decision that can be taken back while the app runs.
struct FaceUndo {
    token: String,
    library: std::path::PathBuf,
    /// Every face the decision changed, as it was and as it was left.
    faces: Vec<(FaceSnapshot, Option<FaceState>)>,
}

/// Recent decisions, newest last. Undo is offered for seconds, so a short
/// memory is plenty.
static FACE_UNDO: std::sync::Mutex<Vec<FaceUndo>> = std::sync::Mutex::new(Vec::new());
const FACE_UNDO_KEPT: usize = 50;

/// Make a decision about one face and keep what taking it back needs.
/// Returns the token [`people_face_undo`] takes.
fn undoable(
    library: &std::path::Path,
    conn: &rusqlite::Connection,
    face_id: i64,
    decide: impl FnOnce() -> CommandResult<()>,
) -> CommandResult<String> {
    undoable_many(library, conn, &[face_id], decide)
}

/// [`undoable`] for a decision that changes several faces at once; the first
/// id must exist, the rest are taken as they are.
fn undoable_many(
    library: &std::path::Path,
    conn: &rusqlite::Connection,
    face_ids: &[i64],
    decide: impl FnOnce() -> CommandResult<()>,
) -> CommandResult<String> {
    let repo = FaceRepo::new(conn);
    let mut before = Vec::new();
    for (i, &id) in face_ids.iter().enumerate() {
        match repo.snapshot_face(id).optional()? {
            Some(snap) => before.push(snap),
            None if i == 0 => return Err(CommandError::not_found("face", id)),
            None => {}
        }
    }
    decide()?;
    let mut faces = Vec::new();
    for snap in before {
        let after = repo.face_state(snap.face_id)?;
        faces.push((snap, after));
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let token = format!(
        "face-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let mut kept = FACE_UNDO.lock().unwrap_or_else(|e| e.into_inner());
    kept.push(FaceUndo {
        token: token.clone(),
        library: library.to_path_buf(),
        faces,
    });
    let excess = kept.len().saturating_sub(FACE_UNDO_KEPT);
    kept.drain(..excess);
    Ok(token)
}

#[derive(Debug, Deserialize)]
pub struct FaceUndoArgs {
    pub token: String,
}

/// Take back a face decision, if nothing has changed the face since.
#[tauri::command]
pub async fn people_face_undo<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: FaceUndoArgs,
) -> CommandResult<()> {
    let result = (async move {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        let db = lib.db.lock().await;
        let undo = {
            let mut kept = FACE_UNDO.lock().unwrap_or_else(|e| e.into_inner());
            let at = kept
                .iter()
                .position(|u| u.token == args.token && u.library == lib.drive_root)
                .ok_or_else(|| CommandError::Conflict {
                    reason: "that can no longer be undone".into(),
                })?;
            kept.remove(at)
        };
        let repo = FaceRepo::new(&db.conn);
        for (before, after) in &undo.faces {
            if repo.face_state(before.face_id)? != *after {
                return Err(CommandError::Conflict {
                    reason: "that face has changed since, so nothing was undone".into(),
                });
            }
        }
        let befores: Vec<_> = undo.faces.iter().map(|(before, _)| before).collect();
        repo.restore_faces(&befores)?;
        Ok(())
    })
    .await;
    if result.is_ok() {
        regroup_soon(&app);
    }
    result
}

#[derive(Debug, Deserialize)]
pub struct PeopleMemoriesHiddenArgs {
    pub id: i64,
    pub hidden: Option<bool>,
}

/// Whether a person is kept out of Memories and collage suggestions. With
/// `hidden` set, changes it first.
#[tauri::command]
pub async fn people_memories_hidden(
    state: State<'_, AppState>,
    args: PeopleMemoriesHiddenArgs,
) -> CommandResult<bool> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    ensure_face_cluster(&db.conn, args.id)?;
    let key = args.id.to_string();
    match args.hidden {
        Some(true) => {
            db.conn.execute(
                "INSERT OR IGNORE INTO memory_blocks (kind, target_key) VALUES ('person', ?1)",
                [&key],
            )?;
        }
        Some(false) => {
            db.conn.execute(
                "DELETE FROM memory_blocks WHERE kind = 'person' AND target_key = ?1",
                [&key],
            )?;
        }
        None => {}
    }
    Ok(db
        .conn
        .query_row(
            "SELECT 1 FROM memory_blocks WHERE kind = 'person' AND target_key = ?1",
            [&key],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

#[derive(Debug, Deserialize)]
pub struct PeopleDeleteArgs {
    pub id: i64,
}

#[tauri::command]
pub async fn people_delete(
    state: State<'_, AppState>,
    args: PeopleDeleteArgs,
) -> CommandResult<()> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    ensure_face_cluster(&db.conn, args.id)?;
    FaceRepo::new(&db.conn).delete_cluster(args.id)?;
    Ok(())
}

// ---------- faces in a photo ----------

#[derive(Debug, Deserialize)]
pub struct PhotoFacesArgs {
    pub photo_id: i64,
}

/// A face in one photo, for the photo's People panel.
#[derive(Debug, Serialize)]
pub struct PhotoFaceDto {
    pub face_id: i64,
    /// Normalised `[x, y, width, height]` in display orientation.
    pub bbox: [f32; 4],
    pub person_id: Option<i64>,
    pub name: Option<String>,
    /// The user said this face is this person.
    pub confirmed: bool,
    /// Library-relative path of the face crop.
    pub crop_path: String,
}

impl From<smriti::db::face_repo::PhotoFace> for PhotoFaceDto {
    fn from(f: smriti::db::face_repo::PhotoFace) -> Self {
        Self {
            face_id: f.face_id,
            bbox: [f.bbox.0, f.bbox.1, f.bbox.2, f.bbox.3],
            person_id: f.cluster_id,
            name: f.name,
            confirmed: f.confirmed,
            crop_path: format!(".photovault/faces/{}.jpg", f.face_id),
        }
    }
}

/// The faces in a photo and who each one is, left to right.
#[tauri::command]
pub async fn people_photo_faces(
    state: State<'_, AppState>,
    args: PhotoFacesArgs,
) -> CommandResult<Vec<PhotoFaceDto>> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    Ok(FaceRepo::new(&db.conn)
        .faces_in_photo(args.photo_id)?
        .into_iter()
        .map(PhotoFaceDto::from)
        .collect())
}

#[derive(Debug, Deserialize)]
pub struct FaceAddArgs {
    pub photo_id: i64,
    /// Normalised `[x, y, width, height]` the user drew, display orientation.
    pub bbox: [f32; 4],
    /// Who it is; `None` leaves the face for clustering to place.
    pub person_id: Option<i64>,
}

/// Faces added by hand during this run, which [`people_face_remove_added`]
/// may delete again (Undo).
static ADDED_FACES: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());

fn drawn_box_is_valid([x, y, w, h]: [f32; 4]) -> bool {
    [x, y, w, h].iter().all(|v| v.is_finite())
        && x >= 0.0
        && y >= 0.0
        && w > 0.0
        && h > 0.0
        && x + w <= 1.0001
        && y + h <= 1.0001
}

/// A face the detector missed, marked by hand. The detector looks again in
/// just that area and the face is embedded like any other, so it counts for
/// its person in search and on their page.
#[tauri::command]
pub async fn people_face_add(
    state: State<'_, AppState>,
    args: FaceAddArgs,
) -> CommandResult<PhotoFaceDto> {
    use smriti::services::face_processor::{iou, FaceProcessor, ManualFaceError};

    if !drawn_box_is_valid(args.bbox) {
        return Err(CommandError::Validation {
            field: "bbox".into(),
            reason: "the area must lie inside the photo".into(),
        });
    }
    let (db, drive_root) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.db.clone(), lib.drive_root.clone())
    };
    let (relative, orientation) = {
        let db = db.lock().await;
        if let Some(person) = args.person_id {
            ensure_face_cluster(&db.conn, person)?;
        }
        let row: Option<(String, i32, String)> = db
            .conn
            .query_row(
                "SELECT file_path, COALESCE(orientation, 1), media_type FROM photos WHERE id = ?1",
                rusqlite::params![args.photo_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (relative, orientation, media) =
            row.ok_or_else(|| CommandError::not_found("photo", args.photo_id))?;
        if media == "video" {
            return Err(CommandError::Validation {
                field: "photo_id".into(),
                reason: "faces can only be added to photos".into(),
            });
        }
        (relative, orientation)
    };
    let path =
        smriti::services::path_util::safe_join_relative(&drive_root, &relative).map_err(|e| {
            CommandError::Internal {
                message: e.to_string(),
            }
        })?;
    let model_dir = smriti::bootstrap::model_dir();
    let [x, y, w, h] = args.bbox;
    let found = tauri::async_runtime::spawn_blocking(move || {
        FaceProcessor::find_manual_face(&path, orientation, (x, y, w, h), &model_dir)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: e.to_string(),
    })?;
    let face = match found {
        Ok(face) => face,
        Err(ManualFaceError::NoFace) => {
            return Err(CommandError::Conflict {
                reason: "Smriti couldn't find a face there. Try drawing around the whole head."
                    .into(),
            })
        }
        Err(ManualFaceError::Unavailable(reason)) => {
            return Err(CommandError::MlUnavailable { reason })
        }
        Err(ManualFaceError::Image(message)) => return Err(CommandError::Internal { message }),
    };

    let db = db.lock().await;
    let repo = FaceRepo::new(&db.conn);
    if let Some(existing) = repo
        .faces_in_photo(args.photo_id)?
        .into_iter()
        .find(|f| iou(f.bbox, face.bbox) > 0.45)
    {
        return Err(CommandError::Conflict {
            reason: format!(
                "That face is already marked{}. Pick it instead.",
                existing
                    .name
                    .map(|n| format!(" as {n}"))
                    .unwrap_or_default()
            ),
        });
    }
    let face_id = FaceProcessor::insert_manual_face(&db.conn, &drive_root, args.photo_id, &face)?;
    if let Some(person) = args.person_id {
        repo.confirm_face_to_cluster(face_id, person)?;
    }
    {
        let mut added = ADDED_FACES.lock().unwrap_or_else(|e| e.into_inner());
        added.push(face_id);
        let excess = added.len().saturating_sub(FACE_UNDO_KEPT);
        added.drain(..excess);
    }
    repo.faces_in_photo(args.photo_id)?
        .into_iter()
        .find(|f| f.face_id == face_id)
        .map(PhotoFaceDto::from)
        .ok_or_else(|| CommandError::not_found("face", face_id))
}

/// Undo [`people_face_add`]: delete a face added by hand in this run.
#[tauri::command]
pub async fn people_face_remove_added(
    state: State<'_, AppState>,
    args: FaceIgnoreArgs,
) -> CommandResult<()> {
    {
        let mut added = ADDED_FACES.lock().unwrap_or_else(|e| e.into_inner());
        let at = added
            .iter()
            .position(|&id| id == args.face_id)
            .ok_or_else(|| CommandError::Conflict {
                reason: "that can no longer be undone".into(),
            })?;
        added.remove(at);
    }
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    FaceRepo::new(&db.conn).delete_face(args.face_id)?;
    let _ = std::fs::remove_file(
        smriti::services::face_processor::FaceProcessor::faces_dir(&lib.drive_root)
            .join(format!("{}.jpg", args.face_id)),
    );
    Ok(())
}

// ---------- sharper face crops ----------

#[derive(Debug, Deserialize)]
pub struct SharpenFacesArgs {
    pub face_ids: Vec<i64>,
}

/// Faces being sharpened now, so repeat views don't queue them twice.
static SHARPENING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<i64>>> =
    std::sync::LazyLock::new(Default::default);

/// Re-save soft (pre-0.6, 80 px) crops among `face_ids` at full size from
/// the original photos, in the background. Screens showing faces large call
/// this; the sharper crop shows from the next view. Returns how many were
/// queued.
#[tauri::command]
pub async fn people_sharpen_faces(
    state: State<'_, AppState>,
    args: SharpenFacesArgs,
) -> CommandResult<usize> {
    use smriti::services::face_processor::{FaceProcessor, SoftCrop};

    let (db, drive_root) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.db.clone(), lib.drive_root.clone())
    };
    if !smriti::bootstrap::face_processing_assets_available() {
        return Ok(0);
    }
    let ids: Vec<i64> = args.face_ids.into_iter().take(200).collect();
    let soft = {
        let drive_root = drive_root.clone();
        tauri::async_runtime::spawn_blocking(move || {
            ids.into_iter()
                .filter(|&id| FaceProcessor::crop_is_soft(&drive_root, id))
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })?
    };
    let soft: Vec<i64> = {
        let mut busy = SHARPENING.lock().unwrap_or_else(|e| e.into_inner());
        soft.into_iter().filter(|id| busy.insert(*id)).collect()
    };
    if soft.is_empty() {
        return Ok(0);
    }

    // Group by photo so each original is decoded once.
    let mut by_photo: std::collections::BTreeMap<i64, (String, i32, Vec<SoftCrop>)> =
        std::collections::BTreeMap::new();
    {
        let db = db.lock().await;
        let mut stmt = db.conn.prepare(
            "SELECT f.photo_id, p.file_path, COALESCE(p.orientation, 1),
                    f.bbox_x, f.bbox_y, f.bbox_width, f.bbox_height
             FROM faces f JOIN photos p ON p.id = f.photo_id
             WHERE f.id = ?1 AND p.media_type != 'video'",
        )?;
        for &id in &soft {
            let row = stmt
                .query_row(rusqlite::params![id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i32>(2)?,
                        (r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?),
                    ))
                })
                .optional()?;
            if let Some((photo, path, orientation, bbox)) = row {
                by_photo
                    .entry(photo)
                    .or_insert_with(|| (path, orientation, Vec::new()))
                    .2
                    .push(SoftCrop { face_id: id, bbox });
            }
        }
    }

    let queued = soft.len();
    let model_dir = smriti::bootstrap::model_dir();
    tauri::async_runtime::spawn_blocking(move || {
        for (_, (relative, orientation, faces)) in by_photo {
            let Ok(path) = smriti::services::path_util::safe_join_relative(&drive_root, &relative)
            else {
                continue;
            };
            if let Err(e) =
                FaceProcessor::sharpen_crops(&drive_root, &model_dir, &path, orientation, &faces)
            {
                tracing::debug!("Sharpening face crops in {relative} skipped: {e}");
            }
        }
        let mut busy = SHARPENING.lock().unwrap_or_else(|e| e.into_inner());
        for id in soft {
            busy.remove(&id);
        }
    });
    Ok(queued)
}

// ---------- same person? ----------

#[derive(Debug, Deserialize)]
pub struct SamePersonArgs {
    pub limit: Option<u32>,
}

/// Two people who may be one, with a few faces of each.
#[derive(Debug, Serialize)]
pub struct SamePersonDto {
    pub a: PersonDto,
    pub b: PersonDto,
    pub score: f32,
    /// Library-relative face crop paths, clearest first.
    pub a_faces: Vec<String>,
    pub b_faces: Vec<String>,
    /// Who a merge should keep: the named one, else the one in more photos.
    pub keep_id: i64,
}

/// Pairs of people who are probably one person, to ask about.
#[tauri::command]
pub async fn people_same_person_suggestions(
    state: State<'_, AppState>,
    args: SamePersonArgs,
) -> CommandResult<Vec<SamePersonDto>> {
    use smriti::services::same_person;

    let limit = args.limit.unwrap_or(3).clamp(1, 20) as usize;
    let (db, drive_root) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (lib.db.clone(), lib.drive_root.clone())
    };
    let db_path = db_path_for(&drive_root);
    let now = chrono::Utc::now().timestamp();
    let pairs = tauri::async_runtime::spawn_blocking(move || -> CommandResult<_> {
        let conn = open_secondary(&db_path)?;
        let crops = |id| -> CommandResult<Vec<String>> {
            Ok(same_person::sample_faces(&conn, id, 4)?
                .into_iter()
                .map(|f| format!(".photovault/faces/{f}.jpg"))
                .collect())
        };
        // A side with no face left to show can't be asked about.
        let mut out = Vec::new();
        for p in same_person::suggestions(&conn, limit * 2, now)? {
            let (a, b) = (crops(p.a)?, crops(p.b)?);
            if !a.is_empty() && !b.is_empty() {
                out.push((p, a, b));
            }
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: e.to_string(),
    })??;
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let mut people: std::collections::HashMap<i64, PersonDto> =
        load_clusters_with_thumbnail_paths(db, drive_root, None)
            .await?
            .into_iter()
            .map(|c| (c.id, PersonDto::from(c)))
            .collect();
    Ok(pairs
        .into_iter()
        .filter_map(|(p, a_faces, b_faces)| {
            let a = people.remove(&p.a)?;
            let b = people.remove(&p.b)?;
            let keep_id = match (a.name.is_some(), b.name.is_some()) {
                (true, false) => a.id,
                (false, true) => b.id,
                _ if b.photo_count > a.photo_count => b.id,
                _ => a.id,
            };
            Some(SamePersonDto {
                a,
                b,
                score: p.score,
                a_faces,
                b_faces,
                keep_id,
            })
        })
        .collect())
}

#[derive(Debug, Deserialize)]
pub struct SamePersonDecideArgs {
    pub a: i64,
    pub b: i64,
    /// "not_now" or "never". "Same person" is [`people_merge`].
    pub decision: String,
}

/// Answer a "same person?" question without merging.
#[tauri::command]
pub async fn people_same_person_decide(
    state: State<'_, AppState>,
    args: SamePersonDecideArgs,
) -> CommandResult<()> {
    use smriti::services::same_person;

    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    match args.decision.as_str() {
        "not_now" => same_person::snooze(&db.conn, args.a, args.b, chrono::Utc::now().timestamp())?,
        "never" => same_person::never(&db.conn, args.a, args.b)?,
        _ => {
            return Err(CommandError::Validation {
                field: "decision".into(),
                reason: "expected \"not_now\" or \"never\"".into(),
            })
        }
    }
    Ok(())
}

// ---------- jobs ----------

#[derive(Debug, Serialize, Clone)]
pub struct FacesProgressDto {
    pub job_id: String,
    pub stage: String,
    /// Photos the worker has finished processing. Field name matches the
    /// generic wire shape consumed by `jobs.svelte.ts` so the progress
    /// bar lights up without further coalescing.
    pub processed: u64,
    /// Total photos queued for this run. None only on the first
    /// pre-discovery tick, never null afterwards.
    pub total: Option<u64>,
    /// Cumulative faces detected so far. The People page reads this for
    /// its "47 faces found" status line.
    pub faces_found: u64,
    /// Bumped each time the writer thread commits a chunk to disk.
    /// People.svelte refreshes its grid when this increments — that's
    /// how new faces stream in mid-run.
    pub chunks_flushed: u32,
    pub elapsed_ms: u64,
    pub message: Option<String>,
    /// Quality-filter rejection counts (only meaningful on the "complete" event).
    #[serde(default)]
    pub rejected_small: u64,
    #[serde(default)]
    pub rejected_lowconf: u64,
    #[serde(default)]
    pub rejected_blurry: u64,
    #[serde(default)]
    pub rejected_yaw: u64,
    /// Where embeddings are being computed for this run. "bridge" =
    /// configured cloud GPU, "local" = on-device ONNX session. Surfaced
    /// to the UI so the user can confirm cloud bridge is actually
    /// carrying load. Reflects intent (bridge enabled + URL set), not
    /// per-batch runtime health — use Test Connection in Settings for
    /// live status.
    #[serde(default)]
    pub embedder_route: String,
}

/// Optional session guard for deferred setup continuation.
#[derive(Default, Deserialize)]
pub struct PeopleProcessingArgs {
    pub library_session_id: Option<u64>,
}

/// Start the face-processing pipeline (detect + embed + cluster).
///
/// `face_processor::process_photos` opens its own connection to the same
/// SQLite file — SQLite's WAL mode handles the concurrent reader.
#[tauri::command]
pub async fn people_start_processing(
    app: AppHandle,
    state: State<'_, AppState>,
    args: Option<PeopleProcessingArgs>,
) -> CommandResult<JobIdDto> {
    let available =
        tauri::async_runtime::spawn_blocking(smriti::bootstrap::face_processing_assets_available)
            .await
            .map_err(|e| CommandError::Internal {
                message: e.to_string(),
            })?;
    if !available {
        return Err(CommandError::MlUnavailable {
            reason: "Enable face recognition in People or Settings before finding faces.".into(),
        });
    }
    let _lifecycle = state.library_lifecycle.lock().await;
    let drive_root = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        if args
            .as_ref()
            .and_then(|args| args.library_session_id)
            .is_some_and(|session| session != lib.session_id)
        {
            return Err(CommandError::LibraryClosed);
        }
        lib.drive_root.clone()
    };

    let job = jobs::start_job(&state, JobKind::FaceProcessing).await?;
    let job_id = job.id.clone();
    let cancel = job.cancel.clone();
    let app_clone = app.clone();
    let started = job.started_at;
    let job_id_clone = job_id.clone();

    let cfg = smriti::config::AppConfig::load();
    let model_dir = smriti::bootstrap::model_dir();
    let detector_conf = cfg.face_detection_confidence;
    let clustering_threshold = cfg.face_clustering_threshold;
    let resolver_weights = smriti::ml::ResolverWeights {
        cooccurrence: cfg.weight_cooccurrence,
        temporal: cfg.weight_temporal,
        ..Default::default()
    };
    // Snapshot the intended embedder route for the EV_FACES_COMPLETE
    // payload — the engine reports it per progress tick too, but the
    // completion event is emitted on this side and doesn't get the
    // last in-flight value.
    let route_str: String = if cfg.face_gpu_bridge_enabled && cfg.face_gpu_bridge_url.is_some() {
        "bridge".to_string()
    } else {
        "local".to_string()
    };

    tokio::spawn(async move {
        let (tx, rx) =
            async_channel::bounded::<smriti::services::face_processor::FaceProcessingProgress>(64);

        // Forwarder: copies engine progress 1:1 into the Tauri event
        // stream. The engine already publishes real per-photo counts and
        // total — the previous version threw both away in favour of
        // `chunks_flushed`, which is why the UI's progress bar never
        // moved. Track final counts so EV_FACES_COMPLETE carries them.
        let job_id_evt = job_id_clone.clone();
        let app_evt = app_clone.clone();
        let last_seen = Arc::new(std::sync::Mutex::new((0u64, 0u64, 0u32, 0u64)));
        let last_seen_writer = last_seen.clone();
        let forwarder = tokio::spawn(async move {
            while let Ok(p) = rx.recv().await {
                let processed = p.processed as u64;
                let total = p.total as u64;
                let faces = p.faces_found as u64;
                let chunks = p.chunks_flushed;
                {
                    let mut g = last_seen_writer.lock().unwrap_or_else(|e| e.into_inner());
                    *g = (processed, total, chunks, faces);
                }
                let dto = FacesProgressDto {
                    job_id: job_id_evt.clone(),
                    stage: format!("{:?}", p.stage),
                    processed,
                    total: if total == 0 { None } else { Some(total) },
                    faces_found: faces,
                    chunks_flushed: chunks,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    message: Some(format!(
                        "{} face{}",
                        faces,
                        if faces == 1 { "" } else { "s" }
                    )),
                    rejected_small: 0,
                    rejected_lowconf: 0,
                    rejected_blurry: 0,
                    rejected_yaw: 0,
                    embedder_route: p.embedder_route.as_str().to_string(),
                };
                emit(&app_evt, EV_FACES_PROGRESS, dto);
            }
        });

        // Run the pipeline in a blocking thread. Capture the engine's
        // result so the complete event can tell the user whether work
        // actually happened (vs "all photos already processed", vs an
        // error like "model not found").
        let cancel_flag: Option<Arc<std::sync::atomic::AtomicBool>> = Some(cancel.clone());
        let pipeline_result: Result<
            smriti::services::face_processor::FaceProcessingResult,
            String,
        > = tokio::task::spawn_blocking(move || {
            smriti::services::face_processor::FaceProcessor::process_photos(
                &drive_root,
                &model_dir,
                detector_conf,
                clustering_threshold,
                resolver_weights,
                Some(tx),
                cancel_flag,
            )
        })
        .await
        .unwrap_or_else(|join_err| Err(format!("worker panicked: {}", join_err)));
        let _ = forwarder.await;
        if let Err(ref msg) = pipeline_result {
            tracing::error!("face processing failed: {}", msg);
        }

        let (final_processed, final_total, final_chunks, final_faces) = {
            let g = last_seen.lock().unwrap_or_else(|e| e.into_inner());
            *g
        };
        // Build a human-readable summary the UI can show as a toast.
        // Error path takes precedence — a model-missing failure should
        // not look like "Found 0 faces". Then "all already processed"
        // (engine returned Ok with photos_processed=0). Then real
        // counts.
        let message = match &pipeline_result {
            Err(e) => format!("Face detection failed: {}", e),
            Ok(r) if r.photos_processed == 0 && final_total == 0 => {
                "All photos already analysed.".to_string()
            }
            Ok(r) => format!(
                "Found {} face{} in {} photo{}.",
                r.faces_detected,
                if r.faces_detected == 1 { "" } else { "s" },
                r.photos_processed,
                if r.photos_processed == 1 { "" } else { "s" }
            ),
        };
        let (rej_small, rej_lowconf, rej_blurry, rej_yaw) = match &pipeline_result {
            Ok(r) => (
                r.rejected_small as u64,
                r.rejected_lowconf as u64,
                r.rejected_blurry as u64,
                r.rejected_yaw as u64,
            ),
            Err(_) => (0, 0, 0, 0),
        };

        emit(
            &app_clone,
            EV_FACES_COMPLETE,
            FacesProgressDto {
                job_id: job_id_clone.clone(),
                stage: if pipeline_result.is_err() {
                    "error".into()
                } else {
                    "complete".into()
                },
                processed: final_processed,
                total: if final_total == 0 {
                    None
                } else {
                    Some(final_total)
                },
                faces_found: final_faces,
                chunks_flushed: final_chunks,
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: Some(message),
                rejected_small: rej_small,
                rejected_lowconf: rej_lowconf,
                rejected_blurry: rej_blurry,
                rejected_yaw: rej_yaw,
                embedder_route: route_str.clone(),
            },
        );

        let st: tauri::State<AppState> = app_clone.state();
        jobs::finish_job(&st, &job_id_clone).await;
    });

    Ok(JobIdDto { job_id })
}

#[derive(Debug, Deserialize)]
pub struct CancelJobArgs {
    pub job_id: String,
}

#[derive(Debug, Serialize)]
pub struct PeopleResetResult {
    pub photos_reflagged: u64,
    pub clusters_dropped: u64,
    pub faces_dropped: u64,
}

/// Wipe everything face-related and ask for a fresh run. Confirmed
/// from the UI behind a destructive-action prompt — drops every face
/// row, every cluster, and flips photos.faces_processed back to FALSE
/// so the next "Find faces" run reprocesses the whole library.
#[tauri::command]
pub async fn people_reset_all(state: State<'_, AppState>) -> CommandResult<PeopleResetResult> {
    let (db, faces_dir) = {
        let lib_guard = state.library.read().await;
        let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
        (
            lib.db.clone(),
            smriti::services::cache_location::faces_dir(&lib.drive_root),
        )
    };

    let (photos_reflagged, clusters_dropped, faces_dropped) = {
        let db = db.lock().await;
        let tx = db.conn.unchecked_transaction()?;
        let faces_dropped = tx.execute("DELETE FROM faces", [])? as u64;
        let clusters_dropped = tx.execute("DELETE FROM face_clusters", [])? as u64;
        // Auxiliary tables that hang off cluster ids — clear them
        // explicitly so the next run starts from a clean slate.
        tx.execute("DELETE FROM photo_inferred_identities", [])?;
        tx.execute("DELETE FROM person_gallery_embeddings", [])?;
        tx.execute("DELETE FROM cluster_cannot_merge", [])?;
        tx.execute("DELETE FROM person_merges", [])?;
        tx.execute("DELETE FROM face_review_queue", [])?;
        let photos_reflagged = tx.execute("UPDATE photos SET faces_processed = FALSE", [])? as u64;
        tx.commit()?;
        (photos_reflagged, clusters_dropped, faces_dropped)
    };

    // Also nuke the on-disk face crops directory — those files are
    // keyed by face_id and would otherwise leak.
    tauri::async_runtime::spawn_blocking(move || {
        if faces_dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&faces_dir) {
                tracing::warn!("failed to remove face crop cache {:?}: {}", faces_dir, e);
            }
            if let Err(e) = std::fs::create_dir_all(&faces_dir) {
                tracing::warn!("failed to recreate face crop cache {:?}: {}", faces_dir, e);
            }
        }
    })
    .await
    .map_err(|e| CommandError::Internal {
        message: format!("face crop reset worker failed: {e}"),
    })?;
    Ok(PeopleResetResult {
        photos_reflagged,
        clusters_dropped,
        faces_dropped,
    })
}

/// Re-cluster from existing embeddings: keeps the detected faces and
/// their on-disk crops, but drops every cluster + assignment so the
/// next face-detection run only does the cluster phase. Useful when
/// the clustering threshold is changed.
#[tauri::command]
pub async fn people_reset_clusters(state: State<'_, AppState>) -> CommandResult<PeopleResetResult> {
    let lib_guard = state.library.read().await;
    let lib = lib_guard.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let tx = db.conn.unchecked_transaction()?;
    // Detach faces from clusters but keep the face rows themselves.
    tx.execute("UPDATE faces SET cluster_id = NULL, user_confirmed = 0", [])?;
    let clusters_dropped = tx.execute("DELETE FROM face_clusters", [])? as u64;
    tx.execute("DELETE FROM photo_inferred_identities", [])?;
    tx.execute("DELETE FROM person_gallery_embeddings", [])?;
    tx.execute("DELETE FROM cluster_cannot_merge", [])?;
    tx.execute("DELETE FROM person_merges", [])?;
    tx.execute("DELETE FROM face_review_queue", [])?;
    tx.commit()?;
    Ok(PeopleResetResult {
        photos_reflagged: 0,
        clusters_dropped,
        faces_dropped: 0,
    })
}
