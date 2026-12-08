//! Incremental re-indexing service.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, Result as SqliteResult};
use walkdir::WalkDir;

use crate::db::face_repo::FaceRepo;
use crate::services::exclusions::ExclusionMatcher;
use crate::services::path_util::safe_join_relative;
use crate::services::scanner::calculate_fast_hash;

#[derive(Debug, Default, Clone)]
pub struct IndexChanges {
    pub added: Vec<PathBuf>,
    pub removed: Vec<(i64, PathBuf)>,
    pub moved: Vec<(i64, PathBuf, PathBuf)>,
    pub modified: Vec<(i64, PathBuf)>,
    /// Folders or files the walk could not read. Indexed photos under them
    /// are left alone rather than reported as removed.
    pub unreadable: usize,
}

impl IndexChanges {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.moved.is_empty()
            && self.modified.is_empty()
    }
}

#[derive(Debug, Default, Clone)]
pub struct ApplyResult {
    pub new_files: usize,
    pub moves_applied: usize,
    pub removals_applied: usize,
    pub updates_applied: usize,
}

/// Outcome of [`Reindexer::reconcile_existing`].
#[derive(Debug, Default, Clone)]
pub struct ReconcileOutcome {
    pub applied: ApplyResult,
    /// Missing photos that were *not* trashed because so many vanished at
    /// once that a disconnected folder or drive is the likelier cause.
    pub held_back_removals: usize,
    pub unreadable: usize,
}

/// Below this many missing photos, removals are always applied.
const MASS_REMOVAL_MIN: usize = 25;
/// Above this share (1 / N) of the active library, removals are held back
/// for explicit confirmation.
const MASS_REMOVAL_FRACTION: usize = 5;

pub struct Reindexer {
    supported_extensions: HashSet<String>,
    scan_hidden_folders: bool,
}

impl Default for Reindexer {
    fn default() -> Self {
        Self::new()
    }
}

impl Reindexer {
    pub fn new() -> Self {
        Self::new_with_options(false)
    }

    pub fn new_with_options(scan_hidden_folders: bool) -> Self {
        // Share format support with the initial scanner.
        let mut supported_extensions = HashSet::new();
        for ext in crate::services::scanner::SUPPORTED_EXTENSIONS {
            supported_extensions.insert(ext.to_string());
        }

        Self {
            supported_extensions,
            scan_hidden_folders,
        }
    }

    pub fn detect_changes(
        &self,
        conn: &Connection,
        drive_root: &Path,
    ) -> SqliteResult<IndexChanges> {
        let metadata = fs::metadata(drive_root)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        if !metadata.is_dir() {
            return Err(rusqlite::Error::InvalidParameterName(
                "library root is not a directory".into(),
            ));
        }
        let mut changes = IndexChanges::default();
        let exclusions = ExclusionMatcher::from_db(conn)?;

        // Use a temp table instead of loading everything into a HashMap.
        // This keeps memory usage O(1) in Rust regardless of library size.
        conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS found_files (
                path TEXT PRIMARY KEY,
                mtime INTEGER,
                size INTEGER
            );
            DELETE FROM found_files;",
        )?;

        let mut insert_stmt = conn
            .prepare("INSERT OR IGNORE INTO found_files (path, mtime, size) VALUES (?1, ?2, ?3)")?;

        // Relative paths the walk could not read. A permission error on one
        // folder must neither abort the whole pass nor make every photo
        // inside it look deleted.
        let mut unreadable_prefixes: Vec<String> = Vec::new();

        for entry in WalkDir::new(drive_root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !self.should_skip(drive_root, e.path(), &exclusions))
        {
            let entry = match entry {
                Ok(e) => e,
                Err(error) => {
                    let relative = error
                        .path()
                        .filter(|p| *p != drive_root)
                        .and_then(|p| p.strip_prefix(drive_root).ok())
                        .map(crate::services::path_util::relative_path_for_storage);
                    match relative {
                        Some(relative) => {
                            tracing::warn!("reindex: skipping unreadable {relative}: {error}");
                            unreadable_prefixes.push(relative);
                            continue;
                        }
                        // The root itself became unreadable (drive unplugged
                        // mid-walk): nothing can be concluded.
                        None => {
                            return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
                        }
                    }
                }
            };

            if !entry.file_type().is_file() {
                continue;
            }

            let ext = entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_lowercase())
                .unwrap_or_default();

            if !self.supported_extensions.contains(&ext) {
                continue;
            }

            // Forward-slash-normalized so a Windows write and a Linux
            // write of the same drive produce identical strings.
            let relative_path = match entry.path().strip_prefix(drive_root).ok() {
                Some(p) => crate::services::path_util::relative_path_for_storage(p),
                None => continue,
            };

            let metadata = match fs::metadata(entry.path()) {
                Ok(metadata) => metadata,
                Err(error) => {
                    tracing::warn!("reindex: skipping unreadable {relative_path}: {error}");
                    unreadable_prefixes.push(relative_path);
                    continue;
                }
            };
            let mtime = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);

            insert_stmt.execute(params![relative_path, mtime, metadata.len() as i64])?;
        }
        drop(insert_stmt);

        // Added files: on disk but not in DB
        {
            let mut stmt = conn.prepare(
                "SELECT f.path FROM temp.found_files f
                 LEFT JOIN photos p ON p.file_path = f.path
                 WHERE p.id IS NULL",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                let path = row?;
                if let Ok(full) = safe_join_relative(drive_root, &path) {
                    changes.added.push(full);
                }
            }
        }

        // Modified files: matching path but different size or mtime
        {
            let mut stmt = conn.prepare(
                "SELECT p.id, p.file_path, p.file_size, p.file_mtime, f.size, f.mtime
                   FROM photos p
                   INNER JOIN temp.found_files f ON f.path = p.file_path
                  WHERE p.is_trashed = FALSE
                    AND (f.mtime IS NOT p.file_mtime OR f.size != p.file_size)",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            })?;
            for row in rows {
                let (id, path, stored_size, stored_mtime, disk_size, disk_mtime) = row?;
                if !content_may_have_changed(stored_size, stored_mtime, disk_size, disk_mtime) {
                    continue;
                }
                if let Ok(full) = safe_join_relative(drive_root, &path) {
                    changes.modified.push((id, full));
                }
            }
        }

        // Removed files: in DB but not on disk
        // Also check for moves (same hash, different path)
        {
            let mut stmt = conn.prepare(
                "SELECT p.id, p.file_path, p.file_hash, p.file_size, p.content_hash FROM photos p
                 LEFT JOIN temp.found_files f ON f.path = p.file_path
                 WHERE p.is_trashed = FALSE AND f.path IS NULL",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?;

            let mut missing = Vec::new();
            for row in rows {
                let row = row?;
                // Files under unreadable folders, or of a type this build no
                // longer indexes, were never in `found_files` — they are not
                // missing, so they must not be trashed.
                if !is_under_any_prefix(&row.1, &unreadable_prefixes)
                    && self.is_supported_path(&row.1)
                {
                    missing.push(row);
                }
            }

            // Pre-hash all candidate (added) files exactly once into a hash → path map.
            // Without this, we'd re-hash every candidate for every missing file (N×M).
            // Hashes computed here use the same fast hash as the scanner so
            // the result matches the stored `photos.file_hash` column.
            let candidate_paths: Vec<String> = changes
                .added
                .iter()
                .filter_map(|p| p.strip_prefix(drive_root).ok())
                .map(crate::services::path_util::relative_path_for_storage)
                .collect();

            let missing_hashes: HashSet<&str> = missing.iter().map(|row| row.2.as_str()).collect();
            let mut hash_to_candidate: HashMap<String, Vec<String>> = HashMap::new();
            for relative in candidate_paths
                .iter()
                .filter(|_| !missing_hashes.is_empty())
            {
                let Ok(full) = safe_join_relative(drive_root, relative) else {
                    continue;
                };
                let Ok(meta) = fs::metadata(&full) else {
                    continue;
                };
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64);
                if let Ok(hash) = calculate_fast_hash(&full, meta.len(), mtime) {
                    if !missing_hashes.contains(hash.as_str()) {
                        continue;
                    }
                    hash_to_candidate
                        .entry(hash)
                        .or_default()
                        .push(relative.clone());
                }
            }

            let mut consumed_candidates: HashSet<String> = HashSet::new();
            let mut verified = HashMap::new();
            for (id, old_path, hash, size, content_hash) in &missing {
                let candidate = hash_to_candidate
                    .get(hash)
                    .into_iter()
                    .flatten()
                    .find(|path| {
                        if consumed_candidates.contains(*path) {
                            return false;
                        }
                        if *size <= crate::services::scanner::FAST_HASH_PREFIX_BYTES as i64 {
                            return true;
                        }
                        let Some(expected) = content_hash else {
                            return false;
                        };
                        let actual = verified.entry(path.as_str()).or_insert_with(|| {
                            let full = safe_join_relative(drive_root, path).ok()?;
                            crate::services::scanner::calculate_hash(full).ok()
                        });
                        actual.as_ref() == Some(expected)
                    });
                match candidate {
                    Some(new_path) => {
                        consumed_candidates.insert(new_path.clone());
                        changes
                            .moved
                            .push((*id, PathBuf::from(old_path), PathBuf::from(new_path)));
                    }
                    _ => {
                        changes.removed.push((*id, PathBuf::from(old_path)));
                    }
                }
            }

            // Files matched as moves are no longer "added"; drop them from the added list.
            if !consumed_candidates.is_empty() {
                changes.added.retain(|p| {
                    let relative = p
                        .strip_prefix(drive_root)
                        .ok()
                        .map(crate::services::path_util::relative_path_for_storage)
                        .unwrap_or_default();
                    !consumed_candidates.contains(&relative)
                });
            }
        }

        conn.execute("DROP TABLE IF EXISTS temp.found_files", [])?;

        changes.unreadable = unreadable_prefixes.len();
        Ok(changes)
    }

    /// Bring already-indexed rows in line with the disk: follow moves,
    /// trash photos whose files are gone and reset photos edited outside
    /// Smriti. New files are left to the scanner.
    ///
    /// When an unusually large share of the library is missing at once the
    /// removals are held back (see [`ReconcileOutcome::held_back_removals`])
    /// so a disconnected sub-folder or share doesn't empty the library into
    /// the trash.
    pub fn reconcile_existing(
        &self,
        conn: &Connection,
        drive_root: &Path,
    ) -> SqliteResult<ReconcileOutcome> {
        let mut changes = self.detect_changes(conn, drive_root)?;
        changes.added.clear();

        let mut held_back_removals = 0;
        if !changes.removed.is_empty() {
            let active: i64 = conn.query_row(
                "SELECT COUNT(*) FROM photos WHERE is_trashed = FALSE",
                [],
                |row| row.get(0),
            )?;
            if is_mass_removal(changes.removed.len(), active.max(0) as usize) {
                held_back_removals = changes.removed.len();
                changes.removed.clear();
            }
        }

        let applied = if changes.is_empty() {
            ApplyResult::default()
        } else {
            self.apply_changes(conn, &changes)?
        };
        Ok(ReconcileOutcome {
            applied,
            held_back_removals,
            unreadable: changes.unreadable,
        })
    }

    pub fn apply_changes(
        &self,
        conn: &Connection,
        changes: &IndexChanges,
    ) -> SqliteResult<ApplyResult> {
        let mut result = ApplyResult::default();
        let tx = conn.unchecked_transaction()?;

        for (photo_id, _old_path, new_path) in &changes.moved {
            let new_relative = crate::services::path_util::relative_path_for_storage(new_path);
            let new_file_name = new_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&new_relative)
                .to_string();
            tx.execute(
                "UPDATE photos
                    SET file_path = ?1,
                        file_name = ?2,
                        updated_at = CURRENT_TIMESTAMP
                  WHERE id = ?3",
                params![new_relative, new_file_name, photo_id],
            )?;
            result.moves_applied += 1;
        }

        let removed_ids: Vec<_> = changes.removed.iter().map(|(id, _)| *id).collect();
        result.removals_applied =
            crate::services::trash::TrashService::trash_photos_tx(&tx, &removed_ids)?;

        for (photo_id, path) in &changes.modified {
            clear_face_derivatives_for_photo(&tx, *photo_id)?;
            let file_facts = fs::metadata(path).ok().and_then(|meta| {
                let size = i64::try_from(meta.len()).ok()?;
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64);
                let hash = calculate_fast_hash(path, meta.len(), mtime).ok()?;
                Some((size, mtime, hash))
            });
            let (file_size, file_mtime, file_hash) = match file_facts {
                Some((size, mtime, hash)) => (Some(size), mtime, Some(hash)),
                None => (None, None, None),
            };
            tx.execute(
                "UPDATE photos
                    SET file_size = COALESCE(?2, file_size),
                        file_mtime = COALESCE(?3, file_mtime),
                        file_hash = COALESCE(?4, file_hash),
                        metadata_extracted = FALSE,
                        thumbnailed = FALSE,
                        thumbnail_path = NULL,
                        faces_processed = FALSE,
                        face_attempts = 0,
                        phash = NULL,
                        content_hash = NULL,
                        brightness = NULL,
                        updated_at = CURRENT_TIMESTAMP
                  WHERE id = ?1",
                params![photo_id, file_size, file_mtime, file_hash],
            )?;
            result.updates_applied += 1;
            tx.execute(
                "DELETE FROM semantic_index_state WHERE photo_id = ?1",
                [photo_id],
            )?;
        }

        if !changes.added.is_empty() {
            let db_path: String = tx.query_row(
                "SELECT file FROM pragma_database_list WHERE name = 'main'",
                [],
                |row| row.get(0),
            )?;
            let root = Path::new(&db_path)
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| {
                    rusqlite::Error::InvalidParameterName(
                        "new files require an on-disk library database".into(),
                    )
                })?;
            // SQLite may report a canonical path even when the library was
            // opened through an OS alias (notably /var -> /private/var on
            // macOS). Compare canonical paths so valid additions remain under
            // the same physical library root on every platform.
            let root = fs::canonicalize(root)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            let mut insert = tx.prepare(
                "INSERT INTO photos(file_path,file_name,file_hash,file_size,file_mtime,media_type)
                VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(file_path) DO NOTHING",
            )?;
            for path in &changes.added {
                let canonical_path = fs::canonicalize(path)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
                let relative = canonical_path
                    .strip_prefix(&root)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
                let relative = crate::services::path_util::relative_path_for_storage(relative);
                crate::services::path_util::safe_existing_path_under_root(&root, &relative)
                    .map_err(rusqlite::Error::InvalidParameterName)?;
                let metadata = fs::metadata(&canonical_path)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
                let mtime = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|time| time.as_secs() as i64);
                let hash = calculate_fast_hash(&canonical_path, metadata.len(), mtime)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
                let media_type = crate::services::scanner::media_type_for_path(&canonical_path)
                    .ok_or_else(|| {
                        rusqlite::Error::InvalidParameterName("unsupported media file".into())
                    })?;
                result.new_files += insert.execute(params![
                    relative,
                    canonical_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    hash,
                    metadata.len() as i64,
                    mtime,
                    media_type.as_str()
                ])?;
            }
        }
        tx.commit()?;
        if !changes.modified.is_empty() {
            FaceRepo::new(conn).normalize_cluster_stats()?;
        }
        Ok(result)
    }

    fn is_supported_path(&self, relative: &str) -> bool {
        Path::new(relative)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| self.supported_extensions.contains(&e.to_ascii_lowercase()))
    }

    fn should_skip(&self, drive_root: &Path, path: &Path, exclusions: &ExclusionMatcher) -> bool {
        if path == drive_root {
            return false;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !self.scan_hidden_folders && name.starts_with('.') {
            return true;
        }
        // Same skip list as the scanner, so a reindex never reports the
        // scanner's deliberately skipped folders (e.g. Synology `@eaDir`)
        // as new files.
        crate::services::scanner::SKIP_DIRECTORIES.contains(&name)
            || exclusions.should_skip_path(drive_root, path)
    }
}

fn is_under_any_prefix(path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| {
        path == prefix
            || (path.len() > prefix.len()
                && path.starts_with(prefix.as_str())
                && path.as_bytes()[prefix.len()] == b'/')
    })
}

fn is_mass_removal(missing: usize, active: usize) -> bool {
    missing >= MASS_REMOVAL_MIN && missing * MASS_REMOVAL_FRACTION > active
}

/// Whether a size/mtime difference means the file content may have changed.
///
/// A same-size file whose mtime moved by up to 2 s (FAT resolution) or by a
/// whole number of quarter hours within ±14 h (FAT/exFAT store local time,
/// so a timezone or DST change shifts every mtime on the drive) is treated
/// as unchanged: re-processing it would discard its faces for nothing.
fn content_may_have_changed(
    stored_size: i64,
    stored_mtime: Option<i64>,
    disk_size: i64,
    disk_mtime: Option<i64>,
) -> bool {
    if stored_size != disk_size {
        return true;
    }
    let (Some(stored), Some(disk)) = (stored_mtime, disk_mtime) else {
        // Rows without a recorded mtime: size is all we can compare.
        return false;
    };
    let delta = (disk - stored).abs();
    if delta <= 2 {
        return false;
    }
    !(delta % 900 == 0 && delta <= 14 * 3600)
}

fn clear_face_derivatives_for_photo(
    tx: &rusqlite::Transaction<'_>,
    photo_id: i64,
) -> SqliteResult<()> {
    let face_ids = {
        let mut stmt = tx.prepare("SELECT id FROM faces WHERE photo_id = ?1")?;
        let rows = stmt.query_map(params![photo_id], |row| row.get::<_, i64>(0))?;
        rows.collect::<SqliteResult<Vec<_>>>()?
    };

    for face_id in face_ids {
        tx.execute(
            "DELETE FROM face_review_queue WHERE face_id = ?1",
            params![face_id],
        )?;
        tx.execute(
            "DELETE FROM face_negatives WHERE face_id = ?1",
            params![face_id],
        )?;
        tx.execute(
            "DELETE FROM person_gallery_embeddings WHERE face_id = ?1",
            params![face_id],
        )?;
        tx.execute("DELETE FROM faces WHERE id = ?1", params![face_id])?;
    }

    tx.execute(
        "DELETE FROM photo_inferred_identities WHERE photo_id = ?1 OR source_photo_id = ?1",
        params![photo_id],
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_schema;
    use crate::services::scanner::calculate_hash;
    use std::io::Write;
    use tempfile::tempdir;

    /// Two files sharing a 64 KB prefix but differing afterwards must hash
    /// differently. The previous quick_hash (64 KB only) collided here, which
    /// caused the reindexer to misidentify distinct files as moves of each
    /// other.
    #[test]
    fn full_hash_distinguishes_files_with_shared_prefix() {
        let temp = tempdir().unwrap();
        let prefix = vec![0xABu8; 65_536];

        let path_a = temp.path().join("a.bin");
        let mut f = fs::File::create(&path_a).unwrap();
        f.write_all(&prefix).unwrap();
        f.write_all(&[0x01u8; 4096]).unwrap();
        drop(f);

        let path_b = temp.path().join("b.bin");
        let mut f = fs::File::create(&path_b).unwrap();
        f.write_all(&prefix).unwrap();
        f.write_all(&[0x02u8; 4096]).unwrap();
        drop(f);

        let hash_a = calculate_hash(&path_a).unwrap();
        let hash_b = calculate_hash(&path_b).unwrap();
        assert_ne!(
            hash_a, hash_b,
            "files differing past the first 64 KB must produce different hashes"
        );
    }

    #[test]
    fn reindexer_excludes_folder_descendants() {
        let temp = tempdir().unwrap();
        let excluded = temp.path().join("Trips").join("Goa");
        let similar = temp.path().join("Trips").join("Goa2");
        fs::create_dir_all(&excluded).unwrap();
        fs::create_dir_all(&similar).unwrap();

        let matcher = ExclusionMatcher::new(vec!["Trips/Goa".into()]);
        let reindexer = Reindexer::new();

        assert!(reindexer.should_skip(temp.path(), &excluded, &matcher));
        assert!(!reindexer.should_skip(temp.path(), &similar, &matcher));
    }

    #[test]
    fn apply_removed_files_creates_trash_rows() {
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, is_trashed)
             VALUES (1, 'missing.jpg', 'missing.jpg', 'hash', 8, FALSE)",
            [],
        )
        .unwrap();

        let changes = IndexChanges {
            removed: vec![(1, PathBuf::from("missing.jpg"))],
            ..IndexChanges::default()
        };
        let result = Reindexer::new().apply_changes(&conn, &changes).unwrap();

        assert_eq!(result.removals_applied, 1);
        let is_trashed: bool = conn
            .query_row("SELECT is_trashed FROM photos WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(is_trashed);
        let original_path: String = conn
            .query_row(
                "SELECT original_path FROM trash WHERE photo_id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(original_path, "missing.jpg");
    }

    #[test]
    fn detect_changes_uses_file_mtime_for_modified_files() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("photo.jpg");
        fs::write(&path, vec![0xABu8; 12_000]).unwrap();
        let metadata = fs::metadata(&path).unwrap();
        let current_mtime = metadata
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;

        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO photos (
                id, file_path, file_name, file_hash, file_size, file_mtime,
                metadata_extracted, thumbnailed, faces_processed, updated_at
             ) VALUES (
                1, 'photo.jpg', 'photo.jpg', 'hash', 12000, ?1,
                TRUE, TRUE, TRUE, datetime('now', '+1 day')
             )",
            [current_mtime - 10],
        )
        .unwrap();

        let changes = Reindexer::new_with_options(true)
            .detect_changes(&conn, temp.path())
            .unwrap();
        assert_eq!(changes.modified.len(), 1);
        assert_eq!(changes.modified[0].0, 1);
    }

    #[test]
    fn detect_changes_identifies_moved_files() {
        let temp = tempdir().unwrap();
        let new_dir = temp.path().join("new");
        fs::create_dir_all(&new_dir).unwrap();
        let new_path = new_dir.join("photo.jpg");
        fs::write(&new_path, vec![0xEFu8; 12_000]).unwrap();
        let meta = fs::metadata(&new_path).unwrap();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        let hash = calculate_fast_hash(&new_path, meta.len(), mtime).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, is_trashed)
             VALUES (1, 'old/photo.jpg', 'photo.jpg', ?1, ?2, FALSE)",
            params![hash, meta.len() as i64],
        )
        .unwrap();

        let changes = Reindexer::new_with_options(true)
            .detect_changes(&conn, temp.path())
            .unwrap();

        assert_eq!(changes.moved.len(), 1);
        assert_eq!(changes.moved[0].0, 1);
        assert_eq!(changes.moved[0].1, PathBuf::from("old/photo.jpg"));
        assert_eq!(changes.moved[0].2, PathBuf::from("new/photo.jpg"));
        assert!(changes.added.is_empty());
        assert!(changes.removed.is_empty());
    }

    #[test]
    fn apply_modified_files_resets_stale_processing_state() {
        let temp = tempdir().unwrap();
        let changed_path = temp.path().join("changed.jpg");
        fs::write(&changed_path, vec![0xCDu8; 12_000]).unwrap();
        let meta = fs::metadata(&changed_path).unwrap();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        let expected_hash = calculate_fast_hash(&changed_path, meta.len(), mtime).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO photos (
                id, file_path, file_name, file_hash, file_size, thumbnail_path,
                file_mtime,
                metadata_extracted, thumbnailed, faces_processed
             ) VALUES (
                1, 'changed.jpg', 'changed.jpg', 'old-hash', 8, '.photovault/thumbnails/medium/v2/ha/hash.jpg',
                1,
                TRUE, TRUE, TRUE
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size)
             VALUES (2, 'other.jpg', 'other.jpg', 'other-hash', 8)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO face_clusters (id, name, representative_face_id, face_count, photo_count)
             VALUES (10, NULL, NULL, 1, 2), (20, 'Other', NULL, 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO faces (
                id, photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                embedding, cluster_id, confidence, user_confirmed
             )
             VALUES (100, 1, 0.1, 0.1, 0.2, 0.2, zeroblob(16), 10, 0.99, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE face_clusters SET representative_face_id = 100 WHERE id = 10",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO face_review_queue (face_id, candidate_cluster_id, score)
             VALUES (100, 20, 0.75)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO face_negatives (face_id, not_cluster_id) VALUES (100, 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO person_gallery_embeddings (cluster_id, face_id, embedding)
             VALUES (10, 100, zeroblob(16))",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO photo_inferred_identities (photo_id, cluster_id, source_photo_id, confidence)
             VALUES (1, 10, 2, 0.5)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO photo_inferred_identities (photo_id, cluster_id, source_photo_id, confidence)
             VALUES (2, 10, 1, 0.5)",
            [],
        )
        .unwrap();

        let changes = IndexChanges {
            modified: vec![(1, changed_path.clone())],
            ..IndexChanges::default()
        };
        let result = Reindexer::new().apply_changes(&conn, &changes).unwrap();
        assert_eq!(result.updates_applied, 1);

        let row: (bool, bool, bool, Option<String>, i64, Option<i64>, String) = conn
            .query_row(
                "SELECT metadata_extracted, thumbnailed, faces_processed, thumbnail_path,
                        file_size, file_mtime, file_hash
                   FROM photos WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                false,
                false,
                false,
                None,
                meta.len() as i64,
                mtime,
                expected_hash
            )
        );

        for table in [
            "faces",
            "face_review_queue",
            "face_negatives",
            "person_gallery_embeddings",
            "photo_inferred_identities",
        ] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table} should be cleared");
        }
        let cluster_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM face_clusters WHERE id = 10",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cluster_count, 0, "empty stale cluster should be pruned");
    }

    #[test]
    fn timezone_and_fat_mtime_shifts_are_not_modifications() {
        // Same size, FAT 2 s rounding / whole-hour / half-hour / DST shifts.
        for delta in [1, 2, 3600, -3600, 1800, 5 * 3600 + 1800, 14 * 3600] {
            assert!(
                !content_may_have_changed(100, Some(1_000_000), 100, Some(1_000_000 + delta)),
                "delta {delta} should be treated as unchanged"
            );
        }
        // Real edits.
        assert!(content_may_have_changed(
            100,
            Some(1_000_000),
            101,
            Some(1_000_000)
        ));
        assert!(content_may_have_changed(
            100,
            Some(1_000_000),
            100,
            Some(1_000_123)
        ));
        assert!(content_may_have_changed(
            100,
            Some(1_000_000),
            100,
            Some(1_000_000 + 15 * 3600)
        ));
        // Legacy rows without an mtime only compare size.
        assert!(!content_may_have_changed(100, None, 100, Some(5)));
    }

    #[test]
    fn prefix_match_respects_path_components() {
        let prefixes = vec!["Trips/Goa".to_string()];
        assert!(is_under_any_prefix("Trips/Goa", &prefixes));
        assert!(is_under_any_prefix("Trips/Goa/a.jpg", &prefixes));
        assert!(!is_under_any_prefix("Trips/Goa2/a.jpg", &prefixes));
    }

    #[test]
    fn reindexer_skips_scanner_skip_directories() {
        let temp = tempdir().unwrap();
        let ea = temp.path().join("@eaDir");
        fs::create_dir_all(&ea).unwrap();
        let matcher = ExclusionMatcher::new(vec![]);
        assert!(Reindexer::new().should_skip(temp.path(), &ea, &matcher));
    }

    fn insert_photo_row(conn: &Connection, id: i64, path: &str) {
        conn.execute(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, is_trashed)
             VALUES (?1, ?2, ?2, ?3, 2048, FALSE)",
            params![id, path, format!("hash-{id}")],
        )
        .unwrap();
    }

    #[test]
    fn reconcile_trashes_a_few_missing_files() {
        let temp = tempdir().unwrap();
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        for id in 1..=10 {
            let name = format!("p{id}.jpg");
            let path = temp.path().join(&name);
            fs::write(&path, vec![0u8; 2048]).unwrap();
            insert_photo_row(&conn, id, &name);
        }
        // Record the real mtimes so present files aren't seen as modified.
        for id in 1..=10 {
            let meta = fs::metadata(temp.path().join(format!("p{id}.jpg"))).unwrap();
            let mtime = meta
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            conn.execute(
                "UPDATE photos SET file_mtime = ?1 WHERE id = ?2",
                params![mtime, id],
            )
            .unwrap();
        }
        fs::remove_file(temp.path().join("p3.jpg")).unwrap();

        let outcome = Reindexer::new_with_options(true)
            .reconcile_existing(&conn, temp.path())
            .unwrap();
        assert_eq!(outcome.applied.removals_applied, 1);
        assert_eq!(outcome.applied.updates_applied, 0);
        assert_eq!(outcome.held_back_removals, 0);
    }

    #[test]
    fn reconcile_never_trashes_types_no_longer_indexed() {
        let temp = tempdir().unwrap();
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        // Indexed by an older build; the file is still on disk, but the
        // walk no longer reports .avif files.
        fs::write(temp.path().join("old.avif"), vec![0u8; 2048]).unwrap();
        insert_photo_row(&conn, 1, "old.avif");

        let outcome = Reindexer::new_with_options(true)
            .reconcile_existing(&conn, temp.path())
            .unwrap();
        assert_eq!(outcome.applied.removals_applied, 0);
        assert_eq!(outcome.held_back_removals, 0);
    }

    #[test]
    fn reconcile_holds_back_mass_removal() {
        let temp = tempdir().unwrap();
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        // 40 indexed photos, none present on disk: looks like a
        // disconnected folder, not 40 deliberate deletions.
        for id in 1..=40 {
            insert_photo_row(&conn, id, &format!("Gone/p{id}.jpg"));
        }

        let outcome = Reindexer::new_with_options(true)
            .reconcile_existing(&conn, temp.path())
            .unwrap();
        assert_eq!(outcome.applied.removals_applied, 0);
        assert_eq!(outcome.held_back_removals, 40);
        let trashed: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM photos WHERE is_trashed = TRUE",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(trashed, 0);
    }

    #[test]
    fn reindex_matches_two_identical_moves_to_distinct_destinations() {
        let dir = tempdir().unwrap();
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();

        for id in 1..=2 {
            let path = dir.path().join(format!("old{id}.jpg"));
            std::fs::write(&path, [42; 2048]).unwrap();
            let mtime = std::fs::metadata(&path)
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            let hash = calculate_fast_hash(&path, 2048, Some(mtime)).unwrap();
            conn.execute(
                "INSERT INTO photos(id,file_path,file_name,file_hash,file_size,file_mtime)
                 VALUES(?1,?2,?2,?3,2048,?4)",
                params![id, format!("old{id}.jpg"), hash, mtime],
            )
            .unwrap();
            std::fs::rename(&path, dir.path().join(format!("new{id}.jpg"))).unwrap();
        }
        let changes = Reindexer::new().detect_changes(&conn, dir.path()).unwrap();
        assert_eq!(changes.moved.len(), 2);
        assert_ne!(changes.moved[0].2, changes.moved[1].2);
        assert!(changes.removed.is_empty());
    }

    #[test]
    fn apply_moved_files_updates_file_name() {
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size)
             VALUES (1, 'old/name.jpg', 'name.jpg', 'hash', 8)",
            [],
        )
        .unwrap();

        let changes = IndexChanges {
            moved: vec![(
                1,
                PathBuf::from("old/name.jpg"),
                PathBuf::from("new/renamed.jpg"),
            )],
            ..IndexChanges::default()
        };
        let result = Reindexer::new().apply_changes(&conn, &changes).unwrap();
        assert_eq!(result.moves_applied, 1);

        let row: (String, String) = conn
            .query_row(
                "SELECT file_path, file_name FROM photos WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, ("new/renamed.jpg".into(), "renamed.jpg".into()));
    }
}
