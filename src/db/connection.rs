//! Database connection management

use std::path::{Path, PathBuf};

use rusqlite::{Connection, Result as SqliteResult};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum DatabaseError {
    #[error("Failed to open database: {0}")]
    OpenError(#[from] rusqlite::Error),

    #[error("Database path does not exist: {0}")]
    PathNotFound(PathBuf),

    #[error("Failed to create .photovault directory: {0}")]
    DirectoryCreationError(std::io::Error),
}

/// Database wrapper with path information
pub struct Database {
    pub conn: Connection,
}

impl Drop for Database {
    fn drop(&mut self) {
        // Best-effort PASSIVE checkpoint on drop. The clean-exit path
        // already calls `flush_and_close` (TRUNCATE), so this only
        // catches accidental drops (panics, early-return paths) and
        // never blocks long.
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
    }
}

/// Returns the on-drive metadata directory.
///
/// The folder name is `.photovault` for backwards compatibility with
/// libraries indexed before the rename — see `LIBRARY_METADATA_DIR`.
pub fn library_metadata_dir(drive_root: &Path) -> PathBuf {
    drive_root.join(super::LIBRARY_METADATA_DIR)
}

/// Returns the SQLite database file path for a drive root.
///
/// Use this when a background task needs to open its own connection
/// to the same database — e.g. duplicate / burst detection runs in
/// `spawn_blocking` and shouldn't compete with the shared
/// `Arc<Mutex<Database>>` for a lock. SQLite WAL handles the
/// concurrent reader/writer.
pub fn db_path_for(drive_root: &Path) -> PathBuf {
    library_metadata_dir(drive_root).join("photovault.db")
}

/// Open a fresh connection to an existing Smriti database.
///
/// Configures the same pragmas as `open_for_drive` so background
/// detection tasks see the same performance profile. The journal mode
/// was chosen when the library opened; this connection follows the file
/// rather than detecting the drive again.
/// Returns an error if the path doesn't exist or can't be opened.
pub fn open_secondary(db_path: &Path) -> Result<Connection, DatabaseError> {
    let conn = Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // Reading the journal mode can meet another connection's commit.
    conn.busy_timeout(std::time::Duration::from_secs(15))?;
    let journal: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    Database::configure_connection(&conn, !journal.eq_ignore_ascii_case("wal"))?;
    Ok(conn)
}

impl Database {
    /// Open or create database on a drive
    ///
    /// # Arguments
    /// * `drive_root` - Root path of the drive to index (e.g., "/media/photos")
    ///
    /// # Returns
    /// A Database instance with an open connection
    pub fn open_for_drive<P: AsRef<Path>>(drive_root: P) -> Result<Self, DatabaseError> {
        let drive_root = drive_root.as_ref().to_path_buf();

        if !drive_root.exists() {
            return Err(DatabaseError::PathNotFound(drive_root));
        }

        let metadata_dir = library_metadata_dir(&drive_root);
        if !metadata_dir.exists() {
            std::fs::create_dir_all(&metadata_dir)
                .map_err(DatabaseError::DirectoryCreationError)?;
        }

        let db_path = metadata_dir.join("photovault.db");
        let conn = Connection::open(&db_path)?;

        let network = super::network_drive::network_drive(&drive_root).active();
        Self::configure_connection(&conn, network)?;
        Self::set_journal_mode(&conn, network)?;

        Ok(Self { conn })
    }

    /// Configure SQLite connection for optimal performance. `network`
    /// selects the profile for a library on a network share (see
    /// `network_drive`).
    pub(crate) fn configure_connection(conn: &Connection, network: bool) -> SqliteResult<()> {
        // Wait for a busy lock instead of failing immediately. Without
        // this, two writers (e.g. face-processor writer thread + scanner
        // upserts during a re-index) surface SQLITE_BUSY to the user
        // instead of retrying. Network round-trips hold locks longer.
        conn.pragma_update(None, "busy_timeout", if network { 15000 } else { 5000 })?;

        // Balance between safety and speed. Without WAL, NORMAL can lose
        // a commit on power loss, so the network profile syncs fully.
        conn.pragma_update(None, "synchronous", if network { "FULL" } else { "NORMAL" })?;

        // 64MB cache
        conn.pragma_update(None, "cache_size", -64000)?;

        // Temp tables in memory
        conn.pragma_update(None, "temp_store", "MEMORY")?;

        // Memory-map up to 256MB, on the computer's own disk only. Never over
        // a network: another client's writes would not show up in the mapped
        // pages. Never on an external drive: if it disconnects, touching a
        // mapped page kills the process outright (an in-page error), where a
        // normal read just fails and Smriti can wait for the drive.
        let external = conn
            .path()
            .is_some_and(|p| crate::services::cache_location::on_external_drive(Path::new(p)));
        conn.pragma_update(
            None,
            "mmap_size",
            if network || external { 0 } else { 268435456 },
        )?;

        // Foreign key enforcement
        conn.pragma_update(None, "foreign_keys", "ON")?;

        Ok(())
    }

    /// WAL for concurrent reads on local disks; the rollback journal on
    /// network shares, where WAL's shared-memory index does not work.
    /// The mode is stored in the file, so a library moved between a NAS
    /// and a local disk switches on its next open.
    fn set_journal_mode(conn: &Connection, network: bool) -> SqliteResult<()> {
        if !network {
            return conn.pragma_update(None, "journal_mode", "WAL");
        }
        // Leaving WAL reads the WAL index, which on a share may be
        // unusable. EXCLUSIVE locking keeps that index in private memory
        // instead; normal locking returns afterwards so background
        // connections can share the file.
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        let switched = conn.query_row("PRAGMA journal_mode = DELETE", [], |row| {
            row.get::<_, String>(0)
        });
        conn.pragma_update(None, "locking_mode", "NORMAL")?;
        // The exclusive lock is released on the next access.
        conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |_| Ok(()))?;
        match switched {
            Ok(mode) if mode.eq_ignore_ascii_case("delete") => {}
            // Still usable, just without the safer journal. Retried on the
            // next open.
            Ok(mode) => tracing::warn!("network library stays in {mode} journal mode"),
            Err(e) => tracing::warn!("network library could not leave WAL mode: {e}"),
        }
        Ok(())
    }

    /// Check if this is a fresh database (needs schema creation)
    pub fn needs_schema(&self) -> SqliteResult<bool> {
        let count: i32 = self.conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='photos'",
            [],
            |row| row.get(0),
        )?;
        Ok(count == 0)
    }

    /// Aggressively flush WAL to the main DB file and consume the
    /// connection. Use on drive deselect / app exit so a yanked USB
    /// drive doesn't leave unwritten data behind. TRUNCATE is the
    /// strict mode (vs PASSIVE) — it both checkpoints AND empties the
    /// WAL file.
    pub fn flush_and_close(self) {
        if let Err(e) = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            tracing::debug!("WAL truncate-checkpoint failed: {}", e);
        }
        // Connection drops here, releasing file handles.
    }

    /// Flush WAL into the main DB file while the connection stays open.
    /// Called on app exit (the shared connection is behind an Arc, so it
    /// cannot be consumed like `flush_and_close`) so a drive yanked or a
    /// catalog copied right after the window closes cannot lose recent
    /// commits that were still sitting in the WAL. Best-effort: a
    /// checkpoint blocked by readers is skipped rather than awaited.
    pub fn checkpoint_truncate(&self) {
        if let Err(e) = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            tracing::debug!("exit WAL checkpoint failed: {}", e);
        }
    }

    /// Create a backup of the database file.
    ///
    /// Takes a consistent SQLite snapshot, including committed WAL transactions.
    pub fn backup(drive_root: &Path, max_backups: usize) -> std::io::Result<PathBuf> {
        if max_backups == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "max_backups must be positive",
            ));
        }
        let db_path = library_metadata_dir(drive_root).join("photovault.db");
        if !db_path.exists() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Database file not found",
            ));
        }

        let backup_dir = library_metadata_dir(drive_root).join("backups");
        std::fs::create_dir_all(&backup_dir)?;

        // Name with timestamp
        let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S_%f");
        let backup_path = backup_dir.join(format!("photovault_{}.db", timestamp));

        let conn = open_secondary(&db_path).map_err(std::io::Error::other)?;
        conn.execute("VACUUM INTO ?1", [backup_path.to_string_lossy().as_ref()])
            .map_err(std::io::Error::other)?;

        // Clean old backups (keep max_backups newest)
        let mut backups: Vec<_> = std::fs::read_dir(&backup_dir)?
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.path()
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("photovault_") && n.ends_with(".db"))
                    .unwrap_or(false)
            })
            .collect();

        backups.sort_by_key(|e| std::cmp::Reverse(e.path()));

        for old in backups.into_iter().skip(max_backups) {
            let _ = std::fs::remove_file(old.path());
        }

        tracing::info!("Database backed up to {}", backup_path.display());
        Ok(backup_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_open_for_drive() {
        let temp = tempdir().unwrap();
        let db = Database::open_for_drive(temp.path()).unwrap();

        let table_count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(table_count >= 0);
        assert!(temp.path().join(".photovault").exists());
    }
}
