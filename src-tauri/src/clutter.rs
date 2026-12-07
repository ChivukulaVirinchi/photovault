//! Photos that are clutter rather than memories: notes, receipts,
//! screenshots, photos of screens (see `smriti::services::junk`). Found by
//! visual search when it's installed, else screenshots by name. The same
//! pass labels what photos show (`smriti::services::scenes`), for titles.
//!
//! Working it out loads the visual model, which takes seconds the first
//! time, so callers never wait for it: [`known`] answers from what was
//! found for the library as it is now, and otherwise starts finding out in
//! the background and answers `None`. Memories and album covers use it the
//! next time they're asked for.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use smriti::services::semantic::{SemanticModelRunner, SemanticSearchService};

pub type Runner = Arc<Mutex<Option<SemanticModelRunner>>>;

/// What the answer depends on: the library, how many photos visual search
/// has indexed, and the newest photo.
type Key = (PathBuf, u64, i64);
static CACHE: Mutex<Option<(Key, Arc<HashSet<i64>>)>> = Mutex::new(None);
static WORKING: AtomicBool = AtomicBool::new(false);

fn key_for(drive_root: &Path, conn: &rusqlite::Connection) -> Key {
    let indexed = SemanticSearchService::new(drive_root)
        .status(conn)
        .map(|s| s.indexed_photos)
        .unwrap_or(0);
    let newest: i64 = conn
        .query_row("SELECT ifnull(max(id), 0) FROM photos", [], |r| r.get(0))
        .unwrap_or(0);
    (drive_root.to_path_buf(), indexed, newest)
}

/// Clutter in the library, if it's known for the library as it is now.
pub fn known(
    drive_root: &Path,
    runner: &Runner,
    conn: &rusqlite::Connection,
) -> Option<Arc<HashSet<i64>>> {
    let key = key_for(drive_root, conn);
    if let Some((cached, set)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *cached == key {
            return Some(set.clone());
        }
    }
    if !WORKING.swap(true, Ordering::AcqRel) {
        let runner = runner.clone();
        std::thread::spawn(move || {
            let found = find(&key.0, &runner);
            if let Some(found) = found {
                *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, Arc::new(found)));
            }
            WORKING.store(false, Ordering::Release);
        });
    }
    None
}

fn find(drive_root: &Path, runner: &Runner) -> Option<HashSet<i64>> {
    let conn = smriti::db::open_secondary(&smriti::db::db_path_for(drive_root)).ok()?;
    label_scenes(drive_root, runner, &conn);
    match crate::commands::assistant::junk_groups(drive_root, runner, &conn, None) {
        Ok(groups) => Some(groups.into_iter().flat_map(|(_, ids)| ids).collect()),
        Err(e) => {
            tracing::debug!("clutter unavailable: {e}");
            None
        }
    }
}

/// Label what new photos show, with the visual model already loaded for
/// clutter. Kept in the library, so each photo is looked at once.
fn label_scenes(drive_root: &Path, runner: &Runner, conn: &rusqlite::Connection) {
    use smriti::services::concepts::{self, ConceptModel};
    use smriti::services::scenes::{self, SceneModel};
    static MODEL: std::sync::OnceLock<SceneModel> = std::sync::OnceLock::new();
    static THINGS: std::sync::OnceLock<ConceptModel> = std::sync::OnceLock::new();
    let svc = SemanticSearchService::new(drive_root);
    let usable = svc
        .status(conn)
        .is_ok_and(|s| s.assets_installed && s.onnx_runtime_installed && s.indexed_photos > 0);
    if !usable {
        return;
    }
    if MODEL.get().is_none() {
        let Ok(mut runner) = runner.lock() else {
            return;
        };
        if runner.is_none() {
            *runner = SemanticSearchService::model_runner().ok();
        }
        if let Some(runner) = runner.as_mut() {
            match SceneModel::new(runner) {
                Ok(model) => {
                    let _ = MODEL.set(model);
                }
                Err(e) => tracing::debug!("scene descriptions unavailable: {e}"),
            }
            if THINGS.get().is_none() {
                match ConceptModel::new(runner) {
                    Ok(model) => {
                        let _ = THINGS.set(model);
                    }
                    Err(e) => tracing::debug!("photo things unavailable: {e}"),
                }
            }
        }
    }
    if let Some(model) = MODEL.get() {
        match scenes::label_pending(conn, &svc, model) {
            Ok(0) => {}
            Ok(n) => tracing::info!("Scenes labelled for {n} photos"),
            Err(e) => tracing::debug!("scenes not labelled: {e}"),
        }
    }
    if let Some(model) = THINGS.get() {
        match concepts::label_pending(conn, &svc, model) {
            Ok(0) => {}
            Ok(n) => tracing::info!("Things found in {n} photos"),
            Err(e) => tracing::debug!("things not found: {e}"),
        }
    }
}
