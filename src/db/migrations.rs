//! Database migrations for schema versioning

use rusqlite::{Connection, Result as SqliteResult};

/// The highest schema version this binary knows how to produce. Bump
/// this in lockstep with each new `migrate_vN_to_vM` (and add the
/// matching `if current_version < N` line in `run_migrations`).
///
/// `run_migrations` refuses to open a DB whose `schema_version` is
/// higher than this — that would mean a newer build wrote it, and
/// blindly reading would expose missing tables / columns to old code.
pub const MAX_KNOWN_SCHEMA_VERSION: i32 = 45;

/// Get the current schema version
pub fn get_schema_version(conn: &Connection) -> SqliteResult<i32> {
    let result = conn.query_row("SELECT MAX(version) FROM schema_version", [], |row| {
        row.get(0)
    });

    match result {
        Ok(version) => Ok(version),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(0),
        Err(e) => Err(e),
    }
}

/// Distinct error returned by `run_migrations` when the DB is newer
/// than this binary supports. Surfaced to the user with a friendlier
/// message than a generic SQLite error.
#[derive(Debug)]
pub struct SchemaTooNewError {
    pub db_version: i32,
    pub max_supported: i32,
}

impl std::fmt::Display for SchemaTooNewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Library was created by a newer version of Smriti \
             (schema v{}). This build only supports up to v{}. \
             Please update Smriti to open this library.",
            self.db_version, self.max_supported
        )
    }
}

impl std::error::Error for SchemaTooNewError {}

/// Run any pending migrations
pub fn run_migrations(conn: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    let current_version = get_schema_version(conn).unwrap_or(0);

    // Forward-compat guard: don't read schemas this binary doesn't
    // know about. Better to refuse opening than to silently
    // mis-interpret unfamiliar columns or miss new tables.
    if current_version > MAX_KNOWN_SCHEMA_VERSION {
        return Err(Box::new(SchemaTooNewError {
            db_version: current_version,
            max_supported: MAX_KNOWN_SCHEMA_VERSION,
        }));
    }

    if current_version < 2 {
        migrate_v1_to_v2(conn)?;
    }
    if current_version < 3 {
        migrate_v2_to_v3(conn)?;
    }
    if current_version < 4 {
        migrate_v3_to_v4(conn)?;
    }
    if current_version < 5 {
        migrate_v4_to_v5(conn)?;
    }
    if current_version < 6 {
        migrate_v5_to_v6(conn)?;
    }
    if current_version < 7 {
        migrate_v6_to_v7(conn)?;
    }
    if current_version < 8 {
        migrate_v7_to_v8(conn)?;
    }
    if current_version < 9 {
        migrate_v8_to_v9(conn)?;
    }
    if current_version < 10 {
        migrate_v9_to_v10(conn)?;
    }
    if current_version < 11 {
        migrate_v10_to_v11(conn)?;
    }
    if current_version < 12 {
        migrate_v11_to_v12(conn)?;
    }
    if current_version < 13 {
        migrate_v12_to_v13(conn)?;
    }
    if current_version < 14 {
        migrate_v13_to_v14(conn)?;
    }
    if current_version < 15 {
        migrate_v14_to_v15(conn)?;
    }
    if current_version < 16 {
        migrate_v15_to_v16(conn)?;
    }
    if current_version < 17 {
        migrate_v16_to_v17(conn)?;
    }
    if current_version < 18 {
        migrate_v17_to_v18(conn)?;
    }
    if current_version < 19 {
        migrate_v18_to_v19(conn)?;
    }
    if current_version < 20 {
        migrate_v19_to_v20(conn)?;
    }
    if current_version < 21 {
        migrate_v20_to_v21(conn)?;
    }
    if current_version < 22 {
        migrate_v21_to_v22(conn)?;
    }
    if current_version < 23 {
        migrate_v22_to_v23(conn)?;
    }
    if current_version < 24 {
        migrate_v23_to_v24(conn)?;
    }
    if current_version < 25 {
        migrate_v24_to_v25(conn)?;
    }
    if current_version < 26 {
        migrate_v25_to_v26(conn)?;
    }
    if current_version < 27 {
        migrate_v26_to_v27(conn)?;
    }
    if current_version < 28 {
        migrate_v27_to_v28(conn)?;
    }
    if current_version < 29 {
        migrate_v28_to_v29(conn)?;
    }
    if current_version < 30 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(super::schema::SEMANTIC_REVISION_SQL)?;
        tx.execute("INSERT INTO schema_version(version) VALUES (30)", [])?;
        tx.commit()?;
    }
    if current_version < 31 {
        migrate_v30_to_v31(conn)?;
    }
    if current_version < 32 {
        migrate_v31_to_v32(conn)?;
    }
    if current_version < 33 {
        migrate_v32_to_v33(conn)?;
    }
    if current_version < 34 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(super::schema::TASTE_SQL)?;
        tx.execute("INSERT INTO schema_version (version) VALUES (34)", [])?;
        tx.commit()?;
        tracing::info!("Migrated database to schema version 34 (taste)");
    }
    if current_version < 35 {
        migrate_v34_to_v35(conn)?;
    }
    if current_version < 36 {
        migrate_v35_to_v36(conn)?;
    }
    if current_version < 37 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(super::schema::CURATION_SQL)?;
        tx.execute("INSERT INTO schema_version (version) VALUES (37)", [])?;
        tx.commit()?;
        tracing::info!("Migrated database to schema version 37 (photo quality, scenes)");
    }
    if current_version < 38 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(super::schema::PEOPLE_MARKS_SQL)?;
        tx.execute("INSERT INTO schema_version (version) VALUES (38)", [])?;
        tx.commit()?;
        tracing::info!("Migrated database to schema version 38 (people marks)");
    }
    if current_version < 39 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(super::schema::CONCEPTS_SQL)?;
        tx.execute("INSERT INTO schema_version (version) VALUES (39)", [])?;
        tx.commit()?;
        tracing::info!("Migrated database to schema version 39 (photo concepts)");
    }
    if current_version < 40 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(super::schema::WRITTEN_TITLES_SQL)?;
        tx.execute("INSERT INTO schema_version (version) VALUES (40)", [])?;
        tx.commit()?;
        tracing::info!("Migrated database to schema version 40 (written titles)");
    }
    if current_version < 41 {
        let tx = conn.unchecked_transaction()?;
        super::schema::create_memories_revision(&tx)?;
        tx.execute_batch(
            "DROP INDEX IF EXISTS idx_photos_path;
             DROP INDEX IF EXISTS idx_google_takeout_items_path;
             CREATE INDEX IF NOT EXISTS idx_photos_live_file_size ON photos(file_size) WHERE is_trashed = FALSE;
             INSERT INTO schema_version (version) VALUES (41);",
        )?;
        tx.commit()?;
    }
    if current_version < 42 {
        migrate_v41_to_v42(conn)?;
    }
    if current_version < 43 {
        migrate_v42_to_v43(conn)?;
    }
    if current_version < 44 {
        migrate_v43_to_v44(conn)?;
    }
    if current_version < 45 {
        migrate_v44_to_v45(conn)?;
    }
    ensure_performance_indexes(conn)?;
    let updated_version = get_schema_version(conn).unwrap_or(current_version);
    tracing::info!("Database at schema version {}", updated_version);
    Ok(())
}

/// v42: keep how much the face model could make of each face (the length of
/// its raw embedding). Failed faces (turned away, half cut off, statues)
/// come out short and all alike, and grouping kept piling them into one
/// "person". NULL for faces found before this; filled in from the saved crop.
fn migrate_v41_to_v42(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    let has_table = tx
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'faces'")?
        .exists([])?;
    let exists = tx
        .prepare("SELECT 1 FROM pragma_table_info('faces') WHERE name = 'quality'")?
        .exists([])?;
    if has_table && !exists {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN quality REAL;")?;
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (42)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 42 (face quality)");
    Ok(())
}

/// v43: look at every photo's faces again with the corrected face detector
/// (it squashed photos square and placed faces half a step off). The next
/// face run updates each face in place — its people, names and the user's
/// decisions stay — and adds faces it missed before.
fn migrate_v42_to_v43(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    let has_table = tx
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'photos'")?
        .exists([])?;
    let exists = tx
        .prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name = 'face_rescan'")?
        .exists([])?;
    if has_table && !exists {
        tx.execute_batch(
            "ALTER TABLE photos ADD COLUMN face_rescan INTEGER NOT NULL DEFAULT 0;
             UPDATE photos SET face_rescan = 1
              WHERE faces_processed = TRUE AND is_trashed = FALSE;",
        )?;
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (43)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 43 (face re-scan)");
    Ok(())
}

/// v44: keep each merge the user makes, so the two can be separated again
/// long after the Undo button has gone.
fn migrate_v43_to_v44(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS person_merges (
             id         INTEGER PRIMARY KEY,
             target_id  INTEGER NOT NULL,
             source_id  INTEGER NOT NULL,
             receipt    TEXT NOT NULL,
             created_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
         );
         CREATE INDEX IF NOT EXISTS idx_person_merges_target ON person_merges(target_id);",
    )?;
    tx.execute("INSERT INTO schema_version (version) VALUES (44)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 44 (merges kept)");
    Ok(())
}

/// v45: mark faces the re-scan didn't find again, so they can be found
/// once more in their own box and read the way every other face is.
fn migrate_v44_to_v45(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    let has_table = tx
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'faces'")?
        .exists([])?;
    let exists = tx
        .prepare("SELECT 1 FROM pragma_table_info('faces') WHERE name = 'realign'")?
        .exists([])?;
    if has_table && !exists {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN realign INTEGER NOT NULL DEFAULT 0;")?;
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (45)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 45 (faces to find again)");
    Ok(())
}

/// v36: remember people the user put together by hand (a merge), so the
/// automatic regrouping never splits them again.
fn migrate_v35_to_v36(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    let exists = tx
        .prepare("SELECT 1 FROM pragma_table_info('face_clusters') WHERE name = 'user_kept'")?
        .exists([])?;
    let has_table = tx
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'face_clusters'")?
        .exists([])?;
    if has_table && !exists {
        tx.execute_batch(
            "ALTER TABLE face_clusters ADD COLUMN user_kept INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (36)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 36 (people kept together)");
    Ok(())
}

/// v35: keep each face's sharpness, so grouping can tell faces it can rely
/// on from blurry ones that only bridge different people together. NULL for
/// faces found before this; grouping fills it in from the saved face crop.
fn migrate_v34_to_v35(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    let exists = tx
        .prepare("SELECT 1 FROM pragma_table_info('faces') WHERE name = 'sharpness'")?
        .exists([])?;
    if !exists {
        tx.execute_batch("ALTER TABLE faces ADD COLUMN sharpness REAL;")?;
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (35)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 35 (face sharpness)");
    Ok(())
}

/// v33: count failed face-detection runs per photo, so a transient failure
/// (unplugged drive, missing decoder) is retried instead of being recorded
/// forever as "no faces".
fn migrate_v32_to_v33(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    let exists = tx
        .prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name = 'face_attempts'")?
        .exists([])?;
    if !exists {
        tx.execute_batch(
            "ALTER TABLE photos ADD COLUMN face_attempts INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (33)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 33 (face detection attempts)");
    Ok(())
}

fn migrate_v31_to_v32(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        DROP TRIGGER IF EXISTS photos_fts_insert;
        DROP TRIGGER IF EXISTS photos_fts_update;
        DROP TRIGGER IF EXISTS photos_fts_delete;
        DROP TABLE IF EXISTS photos_fts;
        DROP INDEX IF EXISTS idx_photos_content_category;
        DROP INDEX IF EXISTS idx_photos_ocr_processed;
        "#,
    )?;
    for column in [
        "content_category",
        "ocr_text",
        "ocr_processed",
        "ocr_confidence",
    ] {
        let exists = tx
            .prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name = ?1")?
            .exists([column])?;
        if exists {
            tx.execute_batch(&format!("ALTER TABLE photos DROP COLUMN {column};"))?;
        }
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (32)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 32 (removed unused OCR state)");
    Ok(())
}

fn migrate_v30_to_v31(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    // SQLite has no ADD COLUMN IF NOT EXISTS; guard the ALTER so the
    // migration also tolerates databases whose photos table was created
    // by a create_schema that already carries the column (tests).
    let has_content_hash = tx
        .prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name = 'content_hash'")?
        .exists([])?;
    if !has_content_hash {
        tx.execute_batch("ALTER TABLE photos ADD COLUMN content_hash TEXT;")?;
    }
    tx.execute_batch(
        r#"
        -- Small key/value store for library-level bookkeeping (e.g. the
        -- thumbnail-repair cursor).
        CREATE TABLE IF NOT EXISTS library_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        INSERT INTO schema_version (version) VALUES (31);
        "#,
    )?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 31 (content hash cache, library_meta)");
    Ok(())
}

fn migrate_v28_to_v29(conn: &Connection) -> SqliteResult<()> {
    conn.execute("INSERT INTO schema_version(version) VALUES (29)", [])?;
    Ok(())
}

fn migrate_v27_to_v28(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS google_takeout_items (
            content_hash TEXT PRIMARY KEY,
            file_path TEXT NOT NULL UNIQUE,
            metadata_json TEXT,
            imported_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE IF NOT EXISTS google_takeout_albums (
            content_hash TEXT NOT NULL,
            album_name TEXT NOT NULL,
            PRIMARY KEY (content_hash, album_name),
            FOREIGN KEY (content_hash) REFERENCES google_takeout_items(content_hash)
                ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_google_takeout_items_path
            ON google_takeout_items(file_path);

        INSERT INTO schema_version (version) VALUES (28);
        "#,
    )?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 28 (Google Takeout imports)");
    Ok(())
}

/// Add the indexes the hot queries depend on.
///
/// Each statement runs independently and a failure is logged rather than
/// propagated. These are performance hints, not correctness requirements, and
/// they reference columns introduced by different migrations — so on a catalog
/// that predates one of those columns, `execute_batch` would stop at the first
/// failing statement and silently skip every index after it. Running them
/// separately means one unavailable column cannot cost us the other indexes,
/// and cannot fail an open.
fn ensure_performance_indexes(conn: &Connection) -> SqliteResult<()> {
    const INDEXES: &[(&str, &str)] = &[
        (
            "idx_photos_hash_trashed",
            "CREATE INDEX IF NOT EXISTS idx_photos_hash_trashed ON photos(file_hash, is_trashed)",
        ),
        (
            "idx_photos_timeline_order",
            "CREATE INDEX IF NOT EXISTS idx_photos_timeline_order
                ON photos(is_trashed, (date_taken IS NULL), date_taken DESC, id DESC)",
        ),
        (
            "idx_photos_content_hash",
            "CREATE INDEX IF NOT EXISTS idx_photos_content_hash
                ON photos(content_hash) WHERE content_hash IS NOT NULL",
        ),
        (
            "idx_photos_file_size",
            "CREATE INDEX IF NOT EXISTS idx_photos_file_size ON photos(file_size)",
        ),
        (
            "idx_photos_favorite_order",
            "CREATE INDEX IF NOT EXISTS idx_photos_favorite_order
                ON photos(is_favorite, is_trashed, (date_taken IS NULL), date_taken DESC, id DESC)
                WHERE is_favorite = TRUE",
        ),
        (
            "idx_photos_gps_bounds",
            "CREATE INDEX IF NOT EXISTS idx_photos_gps_bounds
                ON photos(is_trashed, gps_latitude, gps_longitude)
                WHERE gps_latitude IS NOT NULL AND gps_longitude IS NOT NULL",
        ),
        // Place filters for search. `resolve_countries` and `resolve_cities`
        // both aggregate the location columns over every non-trashed row, and
        // ran on every search *and every page* of one. The pre-existing
        // idx_photos_location(country, city) cannot serve them because
        // is_trashed is not a prefix column. This is a covering index: both
        // statements read location columns and is_trashed and nothing else.
        // Stored as a normal (not partial) index so a future reader that omits
        // the IS NOT NULL guard still uses it.
        (
            "idx_photos_place",
            "CREATE INDEX IF NOT EXISTS idx_photos_place
                ON photos(is_trashed, location_country, location_city)",
        ),
        (
            "idx_faces_review_pending",
            "CREATE INDEX IF NOT EXISTS idx_faces_review_pending
                ON faces(user_confirmed, cluster_id, id)
                WHERE user_confirmed = 0 AND cluster_id IS NOT NULL",
        ),
    ];

    for (name, sql) in INDEXES {
        if let Err(error) = conn.execute(sql, []) {
            tracing::debug!("performance index {name} not created: {error}");
        }
    }
    Ok(())
}

fn migrate_v26_to_v27(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS albums (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            cover_photo_id INTEGER,
            cover_auto_picked BOOLEAN DEFAULT TRUE,
            photo_count INTEGER DEFAULT 0,
            created_by TEXT NOT NULL DEFAULT 'user' CHECK(created_by IN ('user', 'agent')),
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (cover_photo_id) REFERENCES photos(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS album_photos (
            id INTEGER PRIMARY KEY,
            album_id INTEGER NOT NULL,
            photo_id INTEGER NOT NULL,
            added_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (album_id) REFERENCES albums(id) ON DELETE CASCADE,
            FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
            UNIQUE(album_id, photo_id)
        );

        CREATE INDEX IF NOT EXISTS idx_album_photos_album ON album_photos(album_id);
        CREATE INDEX IF NOT EXISTS idx_album_photos_photo ON album_photos(photo_id);
        "#,
    )?;
    match tx.execute(
        "ALTER TABLE albums ADD COLUMN created_by TEXT NOT NULL DEFAULT 'user' CHECK(created_by IN ('user', 'agent'))",
        [],
    ) {
        Ok(_) => {}
        Err(e) => {
            let msg = e.to_string();
            if !msg.contains("duplicate column") {
                return Err(e);
            }
        }
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (27)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 27 (album provenance)");
    Ok(())
}

fn migrate_v25_to_v26(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS semantic_index_state (
            photo_id INTEGER NOT NULL,
            model_key TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending'
                CHECK(status IN ('pending', 'indexed', 'failed', 'unsupported')),
            vector_offset INTEGER,
            vector_dim INTEGER,
            attempts INTEGER NOT NULL DEFAULT 0,
            last_error TEXT,
            indexed_at DATETIME,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (photo_id, model_key),
            FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_semantic_state_status
            ON semantic_index_state(model_key, status);
        CREATE INDEX IF NOT EXISTS idx_semantic_state_photo
            ON semantic_index_state(photo_id);

        INSERT INTO schema_version (version) VALUES (26);
        "#,
    )?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 26 (semantic search)");
    Ok(())
}

fn migrate_v24_to_v25(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS excluded_folders (
            relative_path TEXT PRIMARY KEY,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP
        );

        INSERT INTO schema_version (version) VALUES (25);
        "#,
    )?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 25 (excluded folders)");
    Ok(())
}

fn migrate_v23_to_v24(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    match tx.execute(
        "ALTER TABLE photos ADD COLUMN is_favorite BOOLEAN DEFAULT FALSE",
        [],
    ) {
        Ok(_) => {}
        Err(e) => {
            let msg = e.to_string();
            if !msg.contains("duplicate column") {
                return Err(e);
            }
        }
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_photos_favorite ON photos(is_favorite, date_taken DESC) WHERE is_favorite = TRUE",
        [],
    )?;
    tx.execute("INSERT INTO schema_version (version) VALUES (24)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 24 (favorites smart album)");
    Ok(())
}

fn migrate_v22_to_v23(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    for (col, def) in &[
        ("media_type", "TEXT NOT NULL DEFAULT 'photo'"),
        ("duration_ms", "INTEGER"),
        ("video_codec", "TEXT"),
        ("audio_codec", "TEXT"),
        ("frame_rate", "REAL"),
        ("bitrate", "INTEGER"),
        ("has_audio", "BOOLEAN DEFAULT FALSE"),
    ] {
        let sql = format!("ALTER TABLE photos ADD COLUMN {} {}", col, def);
        match tx.execute(&sql, []) {
            Ok(_) => {}
            Err(e) => {
                let msg = e.to_string();
                if !msg.contains("duplicate column") {
                    return Err(e);
                }
            }
        }
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_photos_media_type ON photos(media_type)",
        [],
    )?;
    tx.execute("INSERT INTO schema_version (version) VALUES (23)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 23 (video media metadata)");
    Ok(())
}

fn migrate_v21_to_v22(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS photo_stacks (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            source_group_id INTEGER NOT NULL,
            source_group_hash TEXT,
            cover_photo_id INTEGER NOT NULL,
            confidence REAL NOT NULL DEFAULT 1.0,
            dismissed BOOLEAN DEFAULT FALSE,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(kind, source_group_id)
        );

        CREATE TABLE IF NOT EXISTS photo_stack_members (
            id INTEGER PRIMARY KEY,
            stack_id INTEGER NOT NULL,
            photo_id INTEGER NOT NULL,
            quality_score REAL NOT NULL DEFAULT 0,
            score_reasons TEXT,
            is_cover BOOLEAN DEFAULT FALSE,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (stack_id) REFERENCES photo_stacks(id) ON DELETE CASCADE,
            FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
            UNIQUE(stack_id, photo_id)
        );

        CREATE INDEX IF NOT EXISTS idx_photo_stacks_cover ON photo_stacks(cover_photo_id);
        CREATE INDEX IF NOT EXISTS idx_photo_stacks_active ON photo_stacks(dismissed, kind);
        CREATE INDEX IF NOT EXISTS idx_photo_stack_members_stack ON photo_stack_members(stack_id);
        CREATE INDEX IF NOT EXISTS idx_photo_stack_members_photo ON photo_stack_members(photo_id);
        CREATE INDEX IF NOT EXISTS idx_photo_stack_members_cover ON photo_stack_members(stack_id, is_cover);
        "#,
    )?;
    tx.execute("INSERT INTO schema_version (version) VALUES (22)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 22 (timeline photo stacks)");
    Ok(())
}

fn migrate_v18_to_v19(conn: &Connection) -> SqliteResult<()> {
    // Streaming scanner pipeline stage flags.
    // Existing rows: anything inserted by the legacy scanner already
    // has EXIF and (if successful) a thumbnail. Mark them done so the
    // new workers don't re-process them.
    let tx = conn.unchecked_transaction()?;
    for (col, def) in &[
        ("metadata_extracted", "BOOLEAN DEFAULT FALSE"),
        ("thumbnailed", "BOOLEAN DEFAULT FALSE"),
    ] {
        let sql = format!("ALTER TABLE photos ADD COLUMN {} {}", col, def);
        match tx.execute(&sql, []) {
            Ok(_) => {}
            Err(e) => {
                let msg = e.to_string();
                if !msg.contains("duplicate column") {
                    return Err(e);
                }
            }
        }
    }
    tx.execute(
        "UPDATE photos SET metadata_extracted = TRUE WHERE date_taken IS NOT NULL OR camera_make IS NOT NULL",
        [],
    )?;
    tx.execute(
        "UPDATE photos SET thumbnailed = TRUE WHERE thumbnail_path IS NOT NULL",
        [],
    )?;
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_photos_metadata_extracted ON photos(metadata_extracted) WHERE metadata_extracted = FALSE",
        [],
    )?;
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_photos_thumbnailed ON photos(thumbnailed) WHERE thumbnailed = FALSE",
        [],
    )?;
    tx.execute("INSERT INTO schema_version (version) VALUES (19)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 19 (scanner pipeline stages)");
    Ok(())
}

fn migrate_v19_to_v20(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS face_negatives (
            face_id        INTEGER NOT NULL,
            not_cluster_id INTEGER NOT NULL,
            created_at     INTEGER NOT NULL DEFAULT (strftime('%s','now')),
            PRIMARY KEY (face_id, not_cluster_id),
            FOREIGN KEY (face_id)        REFERENCES faces(id)         ON DELETE CASCADE,
            FOREIGN KEY (not_cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_face_negatives_cluster ON face_negatives(not_cluster_id);
        INSERT INTO schema_version (version) VALUES (20);
        "#,
    )?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 20 (face_negatives)");
    Ok(())
}

fn migrate_v20_to_v21(conn: &Connection) -> SqliteResult<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS face_processing_stats (
            id                INTEGER PRIMARY KEY CHECK (id = 1),
            rejected_small    INTEGER NOT NULL DEFAULT 0,
            rejected_lowconf  INTEGER NOT NULL DEFAULT 0,
            rejected_blurry   INTEGER NOT NULL DEFAULT 0,
            rejected_yaw      INTEGER NOT NULL DEFAULT 0,
            completed_at      INTEGER NOT NULL DEFAULT (strftime('%s','now'))
        );
        INSERT INTO schema_version (version) VALUES (21);
        "#,
    )?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 21 (face_processing_stats)");
    Ok(())
}

fn migrate_v17_to_v18(conn: &Connection) -> SqliteResult<()> {
    // Perceptual hash for near-duplicate detection. 64-bit DCT phash;
    // populated lazily by the thumbnail pipeline (see services/thumbnail.rs)
    // and read by DuplicateDetector::find_perceptual_duplicates.
    let tx = conn.unchecked_transaction()?;
    match tx.execute("ALTER TABLE photos ADD COLUMN phash INTEGER", []) {
        Ok(_) => {}
        Err(e) => {
            let msg = e.to_string();
            if !msg.contains("duplicate column") {
                return Err(e);
            }
        }
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_photos_phash ON photos(phash) WHERE phash IS NOT NULL",
        [],
    )?;
    tx.execute("INSERT INTO schema_version (version) VALUES (18)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 18 (photos.phash)");
    Ok(())
}

fn migrate_v16_to_v17(conn: &Connection) -> SqliteResult<()> {
    // Persist average brightness per photo. Previously face_processor
    // recomputed it every run; now it's stored, queried via SQL during
    // contextual identity propagation, and reused across runs.
    let tx = conn.unchecked_transaction()?;
    match tx.execute("ALTER TABLE photos ADD COLUMN brightness REAL", []) {
        Ok(_) => {}
        Err(e) => {
            let msg = e.to_string();
            if !msg.contains("duplicate column") {
                return Err(e);
            }
        }
    }
    tx.execute("INSERT INTO schema_version (version) VALUES (17)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 17 (photos.brightness)");
    Ok(())
}

fn migrate_v15_to_v16(conn: &Connection) -> SqliteResult<()> {
    // Path-string normalization: rewrite stored relative paths to use
    // forward slashes only. Backslashes from prior Windows writes are
    // remapped so the same drive opens identically on every OS.
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        r#"
        UPDATE photos SET file_path = REPLACE(file_path, '\', '/');
        UPDATE photos SET thumbnail_path = REPLACE(thumbnail_path, '\', '/')
            WHERE thumbnail_path IS NOT NULL;
        UPDATE trash SET original_path = REPLACE(original_path, '\', '/');

        INSERT INTO schema_version (version) VALUES (16);
        "#,
    )?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 16 (forward-slash paths)");
    Ok(())
}

fn migrate_v14_to_v15(conn: &Connection) -> SqliteResult<()> {
    // Phase 2 Track A4/B2: composite indexes for hot query paths.
    // Single-column indexes exist for these columns already, but the
    // combined access pattern (filter-then-sort) hit the table before.
    conn.execute_batch(
        r#"
        CREATE INDEX IF NOT EXISTS idx_photos_trashed_date
            ON photos(is_trashed, date_taken DESC);

        CREATE INDEX IF NOT EXISTS idx_photos_faces_processed_trashed
            ON photos(faces_processed, is_trashed, date_taken DESC);

        CREATE INDEX IF NOT EXISTS idx_faces_cluster_confidence
            ON faces(cluster_id, confidence DESC, id);

        CREATE INDEX IF NOT EXISTS idx_faces_photo_cluster
            ON faces(photo_id, cluster_id);

        INSERT INTO schema_version (version) VALUES (15);
        "#,
    )?;
    tracing::info!("Migrated database to schema version 15 (composite indexes)");
    Ok(())
}

fn migrate_v13_to_v14(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS recent_searches (
            id INTEGER PRIMARY KEY,
            query TEXT NOT NULL,
            last_used DATETIME DEFAULT CURRENT_TIMESTAMP,
            use_count INTEGER DEFAULT 1,
            UNIQUE(query)
        );

        CREATE INDEX IF NOT EXISTS idx_recent_searches_used
            ON recent_searches(last_used DESC);

        INSERT INTO schema_version (version) VALUES (14);
        "#,
    )?;
    tracing::info!("Migrated database to schema version 14 (recent searches)");
    Ok(())
}

fn migrate_v12_to_v13(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS album_suggestions (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            title TEXT NOT NULL,
            photo_ids_json TEXT NOT NULL,
            cover_photo_id INTEGER,
            fingerprint TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            seen_count INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (cover_photo_id) REFERENCES photos(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_album_suggestions_status ON album_suggestions(status);
        CREATE INDEX IF NOT EXISTS idx_album_suggestions_fingerprint ON album_suggestions(fingerprint);

        INSERT INTO schema_version (version) VALUES (13);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 13 (album suggestions)");
    Ok(())
}

fn migrate_v11_to_v12(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS albums (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            cover_photo_id INTEGER,
            cover_auto_picked BOOLEAN DEFAULT TRUE,
            photo_count INTEGER DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (cover_photo_id) REFERENCES photos(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS album_photos (
            id INTEGER PRIMARY KEY,
            album_id INTEGER NOT NULL,
            photo_id INTEGER NOT NULL,
            added_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (album_id) REFERENCES albums(id) ON DELETE CASCADE,
            FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
            UNIQUE(album_id, photo_id)
        );

        CREATE INDEX IF NOT EXISTS idx_album_photos_album ON album_photos(album_id);
        CREATE INDEX IF NOT EXISTS idx_album_photos_photo ON album_photos(photo_id);

        INSERT INTO schema_version (version) VALUES (12);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 12 (albums)");
    Ok(())
}

fn migrate_v10_to_v11(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS memory_blocks (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            target_key TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(kind, target_key)
        );

        CREATE INDEX IF NOT EXISTS idx_memory_blocks_kind ON memory_blocks(kind);

        INSERT INTO schema_version (version) VALUES (11);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 11 (memory blocks)");
    Ok(())
}

fn migrate_v3_to_v4(conn: &Connection) -> SqliteResult<()> {
    // Add lens_model, flash, gps_altitude (these were missed in v3).
    // Wrap in an explicit transaction so a crash mid-loop doesn't leave
    // some columns added without bumping schema_version.
    let tx = conn.unchecked_transaction()?;
    let columns = [
        ("lens_model", "TEXT"),
        ("flash", "TEXT"),
        ("gps_altitude", "REAL"),
    ];

    for (col, col_type) in &columns {
        let sql = format!("ALTER TABLE photos ADD COLUMN {} {}", col, col_type);
        match tx.execute(&sql, []) {
            Ok(_) => {}
            Err(e) => {
                let msg = e.to_string();
                if !msg.contains("duplicate column") {
                    return Err(e);
                }
            }
        }
    }

    tx.execute("INSERT INTO schema_version (version) VALUES (4)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 4 (lens, flash, altitude)");
    Ok(())
}

fn migrate_v5_to_v6(conn: &Connection) -> SqliteResult<()> {
    conn.execute("INSERT INTO schema_version (version) VALUES (6)", [])?;
    Ok(())
}

fn migrate_v6_to_v7(conn: &Connection) -> SqliteResult<()> {
    match conn.execute(
        "ALTER TABLE face_clusters ADD COLUMN photo_count INTEGER DEFAULT 0",
        [],
    ) {
        Ok(_) => {}
        Err(e) => {
            let msg = e.to_string();
            if !msg.contains("duplicate column") {
                return Err(e);
            }
        }
    }

    conn.execute_batch(
        r#"
        UPDATE face_clusters
        SET
            face_count = (SELECT COUNT(*) FROM faces WHERE cluster_id = face_clusters.id),
            photo_count = (
                SELECT COUNT(DISTINCT photo_id)
                FROM (
                    SELECT photo_id FROM faces WHERE cluster_id = face_clusters.id
                    UNION
                    SELECT photo_id FROM photo_inferred_identities WHERE cluster_id = face_clusters.id
                )
            ),
            representative_face_id = (
                SELECT id
                FROM faces
                WHERE cluster_id = face_clusters.id
                ORDER BY confidence DESC
                LIMIT 1
            ),
            updated_at = CURRENT_TIMESTAMP;

        INSERT INTO schema_version (version) VALUES (7);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 7 (face cluster photo counts)");
    Ok(())
}

fn migrate_v7_to_v8(conn: &Connection) -> SqliteResult<()> {
    match conn.execute(
        "ALTER TABLE photo_inferred_identities ADD COLUMN is_inferred BOOLEAN DEFAULT TRUE",
        [],
    ) {
        Ok(_) => {}
        Err(e) => {
            let msg = e.to_string();
            if !msg.contains("duplicate column") {
                return Err(e);
            }
        }
    }

    conn.execute_batch(
        r#"
        UPDATE photo_inferred_identities
        SET is_inferred = TRUE
        WHERE is_inferred IS NULL;

        CREATE INDEX IF NOT EXISTS idx_inferred_is_inferred ON photo_inferred_identities(is_inferred);

        INSERT INTO schema_version (version) VALUES (8);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 8 (inferred identity flag)");
    Ok(())
}

fn migrate_v9_to_v10(conn: &Connection) -> SqliteResult<()> {
    let add_col = |sql: &str| -> SqliteResult<()> {
        match conn.execute(sql, []) {
            Ok(_) => Ok(()),
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("duplicate column") {
                    Ok(())
                } else {
                    Err(e)
                }
            }
        }
    };

    add_col("ALTER TABLE faces ADD COLUMN user_confirmed INTEGER DEFAULT 0")?;
    add_col("ALTER TABLE face_clusters ADD COLUMN is_user_named INTEGER DEFAULT 0")?;
    add_col("ALTER TABLE person_gallery_embeddings ADD COLUMN source TEXT DEFAULT 'auto'")?;

    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS cluster_cannot_merge (
            id INTEGER PRIMARY KEY,
            cluster_a_id INTEGER NOT NULL,
            cluster_b_id INTEGER NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (cluster_a_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
            FOREIGN KEY (cluster_b_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
            UNIQUE(cluster_a_id, cluster_b_id)
        );

        CREATE INDEX IF NOT EXISTS idx_cannot_merge_a ON cluster_cannot_merge(cluster_a_id);
        CREATE INDEX IF NOT EXISTS idx_cannot_merge_b ON cluster_cannot_merge(cluster_b_id);

        CREATE TABLE IF NOT EXISTS face_review_queue (
            id INTEGER PRIMARY KEY,
            face_id INTEGER NOT NULL,
            candidate_cluster_id INTEGER NOT NULL,
            score REAL NOT NULL,
            ambiguity REAL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            resolved_at DATETIME,
            resolved_as TEXT,
            FOREIGN KEY (face_id) REFERENCES faces(id) ON DELETE CASCADE,
            FOREIGN KEY (candidate_cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
            UNIQUE(face_id, candidate_cluster_id)
        );

        CREATE INDEX IF NOT EXISTS idx_review_queue_face ON face_review_queue(face_id);
        CREATE INDEX IF NOT EXISTS idx_review_queue_cluster ON face_review_queue(candidate_cluster_id);
        CREATE INDEX IF NOT EXISTS idx_review_queue_unresolved
            ON face_review_queue(resolved_at) WHERE resolved_at IS NULL;

        CREATE INDEX IF NOT EXISTS idx_gallery_source ON person_gallery_embeddings(source);

        INSERT INTO schema_version (version) VALUES (10);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 10 (face feedback tables)");
    Ok(())
}

fn migrate_v8_to_v9(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS person_gallery_embeddings (
            id INTEGER PRIMARY KEY,
            cluster_id INTEGER NOT NULL,
            face_id INTEGER NOT NULL,
            embedding BLOB NOT NULL,
            pose_label TEXT,
            quality_score REAL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,

            FOREIGN KEY (cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
            FOREIGN KEY (face_id) REFERENCES faces(id) ON DELETE CASCADE,
            UNIQUE(cluster_id, face_id)
        );

        CREATE INDEX IF NOT EXISTS idx_gallery_cluster ON person_gallery_embeddings(cluster_id);
        CREATE INDEX IF NOT EXISTS idx_gallery_face ON person_gallery_embeddings(face_id);

        INSERT INTO schema_version (version) VALUES (9);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 9 (person gallery embeddings)");
    Ok(())
}

fn migrate_v4_to_v5(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS photo_inferred_identities (
            id INTEGER PRIMARY KEY,
            photo_id INTEGER NOT NULL,
            cluster_id INTEGER NOT NULL,
            source_photo_id INTEGER NOT NULL,
            confidence REAL NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,

            FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
            FOREIGN KEY (cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
            FOREIGN KEY (source_photo_id) REFERENCES photos(id) ON DELETE CASCADE,
            UNIQUE(photo_id, cluster_id)
        );

        CREATE INDEX IF NOT EXISTS idx_inferred_photo ON photo_inferred_identities(photo_id);
        CREATE INDEX IF NOT EXISTS idx_inferred_cluster ON photo_inferred_identities(cluster_id);

        INSERT INTO schema_version (version) VALUES (5);
        "#,
    )?;

    tracing::info!("Migrated database to schema version 5 (inferred identities)");
    Ok(())
}

fn migrate_v2_to_v3(conn: &Connection) -> SqliteResult<()> {
    // Add EXIF shooting parameters. Wrap the ALTER loop + version
    // bump in one transaction so partial application can't leave us
    // with some columns added but schema_version still at 2.
    let tx = conn.unchecked_transaction()?;
    let columns = [
        ("iso", "INTEGER"),
        ("aperture", "TEXT"),
        ("shutter_speed", "TEXT"),
        ("focal_length", "TEXT"),
        ("lens_model", "TEXT"),
        ("flash", "TEXT"),
        ("gps_altitude", "REAL"),
    ];

    for (col, col_type) in &columns {
        let sql = format!("ALTER TABLE photos ADD COLUMN {} {}", col, col_type);
        match tx.execute(&sql, []) {
            Ok(_) => {}
            Err(e) => {
                // Column may already exist if migration was partially applied
                let msg = e.to_string();
                if !msg.contains("duplicate column") {
                    return Err(e);
                }
            }
        }
    }

    tx.execute("INSERT INTO schema_version (version) VALUES (3)", [])?;
    tx.commit()?;
    tracing::info!("Migrated database to schema version 3 (EXIF shooting params)");
    Ok(())
}

fn migrate_v1_to_v2(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS trash (
            id INTEGER PRIMARY KEY,
            photo_id INTEGER NOT NULL UNIQUE,
            original_path TEXT NOT NULL,
            trashed_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_trash_trashed_at ON trash(trashed_at);
        CREATE INDEX IF NOT EXISTS idx_face_clusters_name ON face_clusters(name);

        INSERT INTO schema_version (version) VALUES (2);
        "#,
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn revision_28_fixture() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::create_schema(&conn).unwrap();
        conn.execute_batch(
            "DROP TRIGGER semantic_revision_insert;
             DROP TRIGGER semantic_revision_update;
             DROP TRIGGER semantic_revision_delete;
             DROP TRIGGER semantic_revision_visibility;
             DROP TRIGGER semantic_revision_photo_delete;
             DROP TABLE semantic_revision;
             DELETE FROM schema_version;
             INSERT INTO schema_version(version) VALUES(28);
             INSERT INTO photos(file_path,file_name,file_hash,file_size)
                VALUES('one.jpg','one.jpg','abcd',1);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn latest_migrations_match_fresh_objects() {
        let migrated = revision_28_fixture();
        run_migrations(&migrated).unwrap();
        run_migrations(&migrated).unwrap();
        let fresh = Connection::open_in_memory().unwrap();
        crate::db::create_schema(&fresh).unwrap();
        run_migrations(&fresh).unwrap();
        fn objects(conn: &Connection) -> Vec<(String, String)> {
            conn.prepare("SELECT type,name FROM sqlite_master ORDER BY type,name")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        }
        assert_eq!(objects(&migrated), objects(&fresh));
        assert_eq!(
            get_schema_version(&migrated).unwrap(),
            MAX_KNOWN_SCHEMA_VERSION
        );
        assert_eq!(
            migrated
                .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
        assert!(!migrated
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap());
    }

    #[test]
    fn run_migrations_reports_newer_schema_version() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE schema_version (
                version INTEGER PRIMARY KEY,
                applied_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO schema_version (version) VALUES (999);
            "#,
        )
        .unwrap();

        let err = run_migrations(&conn).unwrap_err();
        let schema = err
            .downcast_ref::<SchemaTooNewError>()
            .expect("newer schema should produce SchemaTooNewError");
        assert_eq!(schema.db_version, 999);
        assert_eq!(schema.max_supported, MAX_KNOWN_SCHEMA_VERSION);
    }

    #[test]
    fn migrate_v27_to_v28_adds_takeout_ledger() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE schema_version (
                version INTEGER PRIMARY KEY,
                applied_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO schema_version (version) VALUES (27);
            "#,
        )
        .unwrap();

        migrate_v27_to_v28(&conn).unwrap();
        assert_eq!(get_schema_version(&conn).unwrap(), 28);
        let table_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table'
                   AND name IN ('google_takeout_items', 'google_takeout_albums')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 2);
    }

    #[test]
    fn run_migrations_adds_timeline_order_index_without_version_bump() {
        let conn = Connection::open_in_memory().unwrap();
        super::super::schema::create_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO schema_version (version) VALUES (?1)",
            [MAX_KNOWN_SCHEMA_VERSION],
        )
        .unwrap();
        conn.execute_batch("DROP INDEX IF EXISTS idx_photos_timeline_order")
            .unwrap();

        run_migrations(&conn).unwrap();

        let version = get_schema_version(&conn).unwrap();
        assert_eq!(version, MAX_KNOWN_SCHEMA_VERSION);
        let plan = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT id FROM photos
                 WHERE is_trashed = 0
                 ORDER BY date_taken IS NULL ASC, date_taken DESC, id DESC
                 LIMIT 50",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("\n");
        assert!(plan.contains("idx_photos_timeline_order"), "{plan}");
        assert!(!plan.contains("USE TEMP B-TREE"), "{plan}");
        let plan = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT id FROM faces
                 WHERE cluster_id = 10 AND user_confirmed = 0
                 ORDER BY id ASC
                 LIMIT 50",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("\n");
        assert!(plan.contains("idx_faces_review_pending"), "{plan}");
        assert!(!plan.contains("USE TEMP B-TREE"), "{plan}");
        let plan = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT id FROM photos
                 WHERE is_favorite = TRUE AND is_trashed = 0
                 ORDER BY date_taken IS NULL ASC, date_taken DESC, id DESC
                 LIMIT 50",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("\n");
        assert!(plan.contains("idx_photos_favorite_order"), "{plan}");
        assert!(!plan.contains("USE TEMP B-TREE"), "{plan}");
        let plan = conn
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT id FROM photos
                 WHERE is_trashed = 0
                   AND gps_latitude IS NOT NULL
                   AND gps_longitude IS NOT NULL
                   AND gps_latitude >= 10.0 AND gps_latitude <= 20.0
                   AND gps_longitude >= 70.0 AND gps_longitude <= 80.0
                 LIMIT 50",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("\n");
        assert!(plan.contains("idx_photos_gps_bounds"), "{plan}");
    }

    #[test]
    fn test_migrate_v18_to_v19() -> rusqlite::Result<()> {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY, applied_at DATETIME DEFAULT CURRENT_TIMESTAMP);
            INSERT INTO schema_version (version) VALUES (1);

            CREATE TABLE IF NOT EXISTS photos (
                id INTEGER PRIMARY KEY,
                file_path TEXT NOT NULL,
                file_name TEXT NOT NULL,
                file_hash TEXT NOT NULL,
                file_size INTEGER NOT NULL,
                file_mtime INTEGER,
                date_taken DATETIME,
                date_taken_source TEXT,
                gps_latitude REAL,
                gps_longitude REAL,
                location_city TEXT,
                location_country TEXT,
                camera_make TEXT,
                camera_model TEXT,
                iso INTEGER,
                aperture TEXT,
                shutter_speed TEXT,
                focal_length TEXT,
                lens_model TEXT,
                flash TEXT,
                gps_altitude REAL,
                width INTEGER,
                height INTEGER,
                orientation INTEGER DEFAULT 1,
                thumbnail_path TEXT,
                faces_processed BOOLEAN DEFAULT FALSE,
                brightness REAL,
                phash INTEGER,
                is_trashed BOOLEAN DEFAULT FALSE,
                trashed_at DATETIME,
                indexed_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                UNIQUE(file_path)
            );
            "#,
        ).unwrap();

        // Insert a row that already has EXIF data (simulates legacy scanner)
        conn.execute(
            "INSERT INTO photos (file_path, file_name, file_hash, file_size, date_taken, camera_make, thumbnail_path, faces_processed) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
            rusqlite::params!["/photos/img1.jpg", "img1.jpg", "abc123", 1000000, "2024-01-01T00:00:00Z", "Canon", "thumb/img1.jpg"],
        ).unwrap();

        // Insert a row with no EXIF and no thumbnail
        conn.execute(
            "INSERT INTO photos (file_path, file_name, file_hash, file_size, faces_processed) VALUES (?1, ?2, ?3, ?4, 0)",
            rusqlite::params!["/photos/img2.png", "img2.png", "def456", 500000],
        ).unwrap();

        // Advance schema version to 18 (simulate all prior migrations done)
        conn.execute("INSERT INTO schema_version (version) VALUES (18)", [])
            .unwrap();

        // Run v18->v19 migration
        migrate_v18_to_v19(&conn).unwrap();

        // Verify columns exist
        let columns: Vec<String> = conn
            .prepare("PRAGMA table_info(photos)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert!(columns.iter().any(|c| c == "metadata_extracted"));
        assert!(columns.iter().any(|c| c == "thumbnailed"));

        // Row with EXIF data should have metadata_extracted = TRUE
        let meta_flag: bool = conn
            .query_row(
                "SELECT metadata_extracted FROM photos WHERE file_path = '/photos/img1.jpg'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(meta_flag);

        // Row without EXIF should have metadata_extracted = FALSE
        let meta_flag2: bool = conn
            .query_row(
                "SELECT metadata_extracted FROM photos WHERE file_path = '/photos/img2.png'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!meta_flag2);

        // Row with thumbnail should have thumbnailed = TRUE
        let thumb_flag: bool = conn
            .query_row(
                "SELECT thumbnailed FROM photos WHERE file_path = '/photos/img1.jpg'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(thumb_flag);

        // Row without thumbnail should have thumbnailed = FALSE
        let thumb_flag2: bool = conn
            .query_row(
                "SELECT thumbnailed FROM photos WHERE file_path = '/photos/img2.png'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!thumb_flag2);

        // Verify partial indexes exist
        let idx_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name IN ('idx_photos_metadata_extracted', 'idx_photos_thumbnailed')",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(idx_count, 2);
        Ok(())
    }

    #[test]
    fn test_migrate_v24_to_v25() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE schema_version (
                version INTEGER PRIMARY KEY,
                applied_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO schema_version (version) VALUES (24);
            "#,
        )
        .unwrap();

        migrate_v24_to_v25(&conn).unwrap();

        let table_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='excluded_folders'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 1);

        let version = get_schema_version(&conn).unwrap();
        assert_eq!(version, 25);
    }
}
