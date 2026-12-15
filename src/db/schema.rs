//! Database schema creation
//!
//! Creates all tables needed for Smriti. The schema is designed to:
//! - Support all Phase 1 features
//! - Be extensible for Phase 2
//! - Allow efficient queries with proper indexes

use rusqlite::{Connection, Result as SqliteResult};

/// Create the complete database schema
///
/// This should be called once when initializing a new database.
pub fn create_schema(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(SCHEMA_SQL)?;
    conn.execute_batch(SEMANTIC_REVISION_SQL)?;
    conn.execute_batch(TASTE_SQL)?;
    conn.execute_batch(CURATION_SQL)?;
    conn.execute_batch(PEOPLE_MARKS_SQL)?;
    conn.execute_batch(CONCEPTS_SQL)?;
    conn.execute_batch(WRITTEN_TITLES_SQL)?;
    create_memories_revision(conn)?;
    tracing::info!("Database schema created successfully");
    Ok(())
}

pub(crate) fn create_memories_revision(conn: &Connection) -> SqliteResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS memories_revision (id INTEGER PRIMARY KEY CHECK(id = 1), revision INTEGER NOT NULL);
         INSERT OR IGNORE INTO memories_revision VALUES (1, 0);",
    )?;
    for table in [
        "photos",
        "faces",
        "face_clusters",
        "photo_inferred_identities",
        "memory_blocks",
        "photo_quality",
        "photo_scenes",
        "photo_concepts",
        "written_titles",
        "person_marks",
    ] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            let (event_sql, when) = match (table, event) {
                ("photos", "UPDATE") => (
                    "UPDATE OF is_trashed, is_favorite, date_taken, location_city, location_country,
                     gps_latitude, gps_longitude, thumbnail_path, file_path, width, height",
                    "",
                ),
                ("faces", "INSERT") => (event, "WHEN NEW.cluster_id IS NOT NULL"),
                ("faces", "DELETE") => (event, "WHEN OLD.cluster_id IS NOT NULL"),
                ("faces", "UPDATE") => (event, "WHEN OLD.cluster_id IS NOT NULL OR NEW.cluster_id IS NOT NULL"),
                _ => (event, ""),
            };
            conn.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS memories_revision_{table}_{event}
                 AFTER {event_sql} ON {table} {when} BEGIN
                     UPDATE memories_revision SET revision = revision + 1 WHERE id = 1;
                 END;"
            ))?;
        }
    }
    Ok(())
}

pub(crate) const SEMANTIC_REVISION_SQL: &str = "
CREATE TABLE IF NOT EXISTS semantic_revision (id INTEGER PRIMARY KEY CHECK(id = 1), revision INTEGER NOT NULL);
INSERT OR IGNORE INTO semantic_revision VALUES (1, 0);
CREATE TRIGGER IF NOT EXISTS semantic_revision_insert AFTER INSERT ON semantic_index_state BEGIN
    UPDATE semantic_revision SET revision = revision + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS semantic_revision_update AFTER UPDATE ON semantic_index_state BEGIN
    UPDATE semantic_revision SET revision = revision + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS semantic_revision_delete AFTER DELETE ON semantic_index_state BEGIN
    UPDATE semantic_revision SET revision = revision + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS semantic_revision_visibility AFTER UPDATE OF is_trashed ON photos
WHEN old.is_trashed IS NOT new.is_trashed BEGIN
    UPDATE semantic_revision SET revision = revision + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS semantic_revision_photo_delete AFTER DELETE ON photos BEGIN
    UPDATE semantic_revision SET revision = revision + 1 WHERE id = 1;
END;
";

/// What Smriti knows about how good a photo is and what's in it (see
/// `services::quality` and `services::scenes`), and where a person went when
/// regrouping folded them into someone else.
pub(crate) const CURATION_SQL: &str = "
CREATE TABLE IF NOT EXISTS photo_quality (
    photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    sharpness REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS photo_scenes (
    photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    scene TEXT
);
CREATE INDEX IF NOT EXISTS idx_photo_scenes_scene ON photo_scenes(scene);
CREATE TABLE IF NOT EXISTS cluster_redirects (
    old_id INTEGER PRIMARY KEY,
    new_id INTEGER NOT NULL
);
";

/// What the user has told Smriti about people (see `services::circle`):
/// someone set aside as not part of their life, which person is them, and
/// birthdays they confirmed ("MM-DD").
pub(crate) const PEOPLE_MARKS_SQL: &str = "
CREATE TABLE IF NOT EXISTS person_marks (
    cluster_id INTEGER PRIMARY KEY,
    set_aside INTEGER NOT NULL DEFAULT 0,
    is_you INTEGER NOT NULL DEFAULT 0,
    birthday TEXT
);
";

/// Drafts the title writer wrote (see `services::title_writer`), by what it
/// was told: written once, chosen from each time.
pub(crate) const WRITTEN_TITLES_SQL: &str = "
CREATE TABLE IF NOT EXISTS written_titles (
    key TEXT PRIMARY KEY,
    drafts TEXT NOT NULL
);
";

/// Up to three things each photo shows (see `services::concepts`), comma
/// separated; empty when nothing stood out.
pub(crate) const CONCEPTS_SQL: &str = "
CREATE TABLE IF NOT EXISTS photo_concepts (
    photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    concepts TEXT NOT NULL
);
";

/// What the user does with photos (looks at again, shares) and the taste
/// learned from it. See `services::taste`.
pub(crate) const TASTE_SQL: &str = "
CREATE TABLE IF NOT EXISTS photo_engagement (
    photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    views INTEGER NOT NULL DEFAULT 0,
    shares INTEGER NOT NULL DEFAULT 0,
    last_viewed_at INTEGER
);
CREATE TABLE IF NOT EXISTS photo_taste (
    photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    score REAL NOT NULL
);
";

const SCHEMA_SQL: &str = r#"
-- ============================================================
-- SCHEMA VERSION
-- ============================================================

CREATE TABLE IF NOT EXISTS schema_version (
    version INTEGER PRIMARY KEY,
    applied_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

INSERT INTO schema_version (version) VALUES (34);

-- ============================================================
-- LIBRARY META — key/value store for library-level bookkeeping
-- (e.g. the thumbnail-repair cursor)
-- ============================================================

CREATE TABLE IF NOT EXISTS library_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- ============================================================
-- PHOTOS TABLE
-- Core photo metadata
-- ============================================================

CREATE TABLE IF NOT EXISTS photos (
    id INTEGER PRIMARY KEY,

    -- File information
    file_path TEXT NOT NULL,           -- Relative path from drive root
    file_name TEXT NOT NULL,
    file_hash TEXT NOT NULL,           -- SHA256 for duplicate detection
    file_size INTEGER NOT NULL,
    file_mtime INTEGER,                -- File modification time (unix timestamp)

    -- EXIF metadata
    date_taken DATETIME,               -- From EXIF, fallback to file mtime
    date_taken_source TEXT,            -- 'exif' | 'filename' | 'mtime'
    gps_latitude REAL,
    gps_longitude REAL,
    location_city TEXT,                -- Reverse geocoded
    location_country TEXT,             -- Reverse geocoded
    camera_make TEXT,
    camera_model TEXT,
    iso INTEGER,                       -- ISO sensitivity
    aperture TEXT,                     -- e.g. "f/2.8"
    shutter_speed TEXT,                -- e.g. "1/125"
    focal_length TEXT,                 -- e.g. "50mm"
    lens_model TEXT,                   -- e.g. "iPhone 15 Pro back camera"
    flash TEXT,                        -- "Fired" or "Off"
    gps_altitude REAL,                 -- meters above/below sea level
    width INTEGER,
    height INTEGER,
    orientation INTEGER DEFAULT 1,

    -- Media metadata
    media_type TEXT NOT NULL DEFAULT 'photo', -- 'photo' | 'video'
    duration_ms INTEGER,
    video_codec TEXT,
    audio_codec TEXT,
    frame_rate REAL,
    bitrate INTEGER,
    has_audio BOOLEAN DEFAULT FALSE,

    -- Processing state
    thumbnail_path TEXT,               -- Path to cached thumbnail (relative)
    faces_processed BOOLEAN DEFAULT FALSE,
    face_attempts INTEGER NOT NULL DEFAULT 0, -- failed face-detection runs
    face_rescan INTEGER NOT NULL DEFAULT 0,   -- look again, keeping decisions: 1 = faces found by an older detector, 2 = the file changed
    metadata_extracted BOOLEAN DEFAULT FALSE,
    thumbnailed BOOLEAN DEFAULT FALSE,
    brightness REAL,                   -- Average luma in [0,1], cached from face pipeline
    phash INTEGER,                     -- 64-bit DCT perceptual hash for near-duplicate detection
    content_hash TEXT,                 -- cached full-file SHA-256 for exact duplicate grouping

    -- Soft delete
    is_favorite BOOLEAN DEFAULT FALSE,
    is_trashed BOOLEAN DEFAULT FALSE,
    trashed_at DATETIME,

    -- Timestamps
    indexed_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,

    UNIQUE(file_path)
);

-- ============================================================
-- FACES TABLE
-- Detected faces in photos
-- ============================================================

CREATE TABLE IF NOT EXISTS faces (
    id INTEGER PRIMARY KEY,
    photo_id INTEGER NOT NULL,
    
    -- Bounding box (normalized 0-1 coordinates)
    bbox_x REAL NOT NULL,
    bbox_y REAL NOT NULL,
    bbox_width REAL NOT NULL,
    bbox_height REAL NOT NULL,
    
    -- Face embedding (512-dimensional vector, stored as blob)
    embedding BLOB NOT NULL,
    
    -- Clustering
    cluster_id INTEGER,                -- NULL = unassigned
    confidence REAL,                   -- Detection confidence
    sharpness REAL,                    -- Detail in the aligned crop; NULL = not measured yet
    quality REAL,                      -- Raw embedding length: low = the model couldn't read the face; NULL = not measured yet

    -- Interactive feedback: 0=untouched, 1=user confirmed, -1=user rejected from a candidate
    user_confirmed INTEGER DEFAULT 0,
    realign INTEGER NOT NULL DEFAULT 0, -- the re-scan didn't find it again: 1 = its embedding is from the old alignment, 2 = the file changed

    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,

    FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
    FOREIGN KEY (cluster_id) REFERENCES face_clusters(id) ON DELETE SET NULL
);

-- ============================================================
-- FACE CLUSTERS TABLE  
-- A cluster represents a person
-- ============================================================

CREATE TABLE IF NOT EXISTS face_clusters (
    id INTEGER PRIMARY KEY,
    name TEXT,                         -- NULL = unnamed, user sets this
    representative_face_id INTEGER,    -- Best face for this cluster (for display)
    face_count INTEGER DEFAULT 0,
    photo_count INTEGER DEFAULT 0,

    -- 1 if the user has explicitly named/confirmed this cluster
    is_user_named INTEGER DEFAULT 0,

    -- 1 once the user put faces together by hand (a merge): kept as one
    user_kept INTEGER NOT NULL DEFAULT 0,

    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,

    FOREIGN KEY (representative_face_id) REFERENCES faces(id) ON DELETE SET NULL
);

-- ============================================================
-- INFERRED IDENTITIES
-- Contextual person links for photos without visible faces
-- ============================================================

CREATE TABLE IF NOT EXISTS photo_inferred_identities (
    id INTEGER PRIMARY KEY,
    photo_id INTEGER NOT NULL,
    cluster_id INTEGER NOT NULL,
    source_photo_id INTEGER NOT NULL,
    confidence REAL NOT NULL,
    is_inferred BOOLEAN DEFAULT TRUE,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,

    FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
    FOREIGN KEY (cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
    FOREIGN KEY (source_photo_id) REFERENCES photos(id) ON DELETE CASCADE,
    UNIQUE(photo_id, cluster_id)
);

CREATE TABLE IF NOT EXISTS person_gallery_embeddings (
    id INTEGER PRIMARY KEY,
    cluster_id INTEGER NOT NULL,
    face_id INTEGER NOT NULL,
    embedding BLOB NOT NULL,
    pose_label TEXT,
    quality_score REAL,
    -- 'auto' = chosen by diversity sampling, 'user_confirmed' = sticky user decision
    source TEXT DEFAULT 'auto',
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,

    FOREIGN KEY (cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
    FOREIGN KEY (face_id) REFERENCES faces(id) ON DELETE CASCADE,
    UNIQUE(cluster_id, face_id)
);

-- ============================================================
-- INTERACTIVE FEEDBACK
-- User-driven constraints and review queue for face recognition
-- ============================================================

CREATE TABLE IF NOT EXISTS cluster_cannot_merge (
    id INTEGER PRIMARY KEY,
    cluster_a_id INTEGER NOT NULL,
    cluster_b_id INTEGER NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,

    FOREIGN KEY (cluster_a_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
    FOREIGN KEY (cluster_b_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
    UNIQUE(cluster_a_id, cluster_b_id)
);

CREATE TABLE IF NOT EXISTS face_review_queue (
    id INTEGER PRIMARY KEY,
    face_id INTEGER NOT NULL,
    candidate_cluster_id INTEGER NOT NULL,
    score REAL NOT NULL,               -- top match score (higher = better)
    ambiguity REAL,                    -- score margin to 2nd candidate (lower = more ambiguous)
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    resolved_at DATETIME,
    resolved_as TEXT,                  -- 'same' | 'different' | 'skipped'

    FOREIGN KEY (face_id) REFERENCES faces(id) ON DELETE CASCADE,
    FOREIGN KEY (candidate_cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE,
    UNIQUE(face_id, candidate_cluster_id)
);

-- People put together by hand, kept so they can be separated again later.
CREATE TABLE IF NOT EXISTS person_merges (
    id         INTEGER PRIMARY KEY,
    target_id  INTEGER NOT NULL,
    source_id  INTEGER NOT NULL,
    receipt    TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
);
CREATE INDEX IF NOT EXISTS idx_person_merges_target ON person_merges(target_id);

CREATE TABLE IF NOT EXISTS face_negatives (
    face_id        INTEGER NOT NULL,
    not_cluster_id INTEGER NOT NULL,
    created_at     INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    PRIMARY KEY (face_id, not_cluster_id),
    FOREIGN KEY (face_id)        REFERENCES faces(id)         ON DELETE CASCADE,
    FOREIGN KEY (not_cluster_id) REFERENCES face_clusters(id) ON DELETE CASCADE
);

-- Single-row table: rejection counts from a face-processing run. No
-- longer written; kept so existing libraries keep a matching schema.
CREATE TABLE IF NOT EXISTS face_processing_stats (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    rejected_small    INTEGER NOT NULL DEFAULT 0,
    rejected_lowconf  INTEGER NOT NULL DEFAULT 0,
    rejected_blurry   INTEGER NOT NULL DEFAULT 0,
    rejected_yaw      INTEGER NOT NULL DEFAULT 0,
    completed_at      INTEGER NOT NULL DEFAULT (strftime('%s','now'))
);

-- ============================================================
-- MEMORY BLOCKS
-- User preferences for the Memories feature: hide memories involving
-- specific people, or (future) specific date ranges.
-- ============================================================

CREATE TABLE IF NOT EXISTS memory_blocks (
    id              INTEGER PRIMARY KEY,
    kind            TEXT NOT NULL,      -- 'person' (v1); 'date_range' future
    target_key      TEXT NOT NULL,      -- cluster_id as string, or "MM-DD..MM-DD"
    created_at      DATETIME DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(kind, target_key)
);

-- ============================================================
-- ALBUMS
-- User-created photo collections
-- ============================================================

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

-- ============================================================
-- GOOGLE PHOTOS TAKEOUT
-- Durable source metadata and album membership for resumable imports.
-- Originals remain ordinary files under the library root.
-- ============================================================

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

-- ============================================================
-- ALBUM SUGGESTIONS
-- Auto-detected trip/event album proposals
-- ============================================================

CREATE TABLE IF NOT EXISTS album_suggestions (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,                 -- 'trip' | 'event'
    title TEXT NOT NULL,
    photo_ids_json TEXT NOT NULL,       -- JSON array of photo IDs
    cover_photo_id INTEGER,
    fingerprint TEXT NOT NULL,          -- Hash of sorted photo IDs
    status TEXT NOT NULL DEFAULT 'pending', -- 'pending' | 'accepted' | 'dismissed'
    seen_count INTEGER DEFAULT 0,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (cover_photo_id) REFERENCES photos(id) ON DELETE SET NULL
);

-- ============================================================
-- DUPLICATE GROUPS
-- Groups of identical or near-identical photos
-- ============================================================

CREATE TABLE IF NOT EXISTS duplicate_groups (
    id INTEGER PRIMARY KEY,
    group_hash TEXT,                   -- Shared hash
    duplicate_type TEXT NOT NULL,      -- 'exact' | 'perceptual'
    resolved BOOLEAN DEFAULT FALSE,    -- User has dealt with this group
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS duplicate_group_members (
    id INTEGER PRIMARY KEY,
    group_id INTEGER NOT NULL,
    photo_id INTEGER NOT NULL,
    is_suggested_keep BOOLEAN DEFAULT FALSE,  -- Our recommendation
    
    FOREIGN KEY (group_id) REFERENCES duplicate_groups(id) ON DELETE CASCADE,
    FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
    UNIQUE(group_id, photo_id)
);

-- ============================================================
-- BURST GROUPS
-- Photos taken within seconds of each other
-- ============================================================

CREATE TABLE IF NOT EXISTS burst_groups (
    id INTEGER PRIMARY KEY,
    start_time DATETIME NOT NULL,
    end_time DATETIME NOT NULL,
    photo_count INTEGER DEFAULT 0,
    resolved BOOLEAN DEFAULT FALSE,    -- User has reviewed this burst
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS burst_group_members (
    id INTEGER PRIMARY KEY,
    group_id INTEGER NOT NULL,
    photo_id INTEGER NOT NULL,
    sharpness_score REAL,             -- Higher = sharper
    blur_score REAL,                  -- Lower = less blur
    face_count INTEGER DEFAULT 0,
    is_suggested_best BOOLEAN DEFAULT FALSE,
    
    FOREIGN KEY (group_id) REFERENCES burst_groups(id) ON DELETE CASCADE,
    FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE,
    UNIQUE(group_id, photo_id)
);

-- ============================================================
-- PHOTO STACKS
-- Timeline presentation groups for high-confidence related photos
-- ============================================================

CREATE TABLE IF NOT EXISTS photo_stacks (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,                  -- 'exact_duplicate' | 'perceptual_duplicate' | 'burst'
    source_group_id INTEGER NOT NULL,    -- duplicate_groups.id or burst_groups.id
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

-- ============================================================
-- TRASH TABLE
-- Tracks soft-deleted photos for restore/permanent delete
-- ============================================================

CREATE TABLE IF NOT EXISTS trash (
    id INTEGER PRIMARY KEY,
    photo_id INTEGER NOT NULL UNIQUE,
    original_path TEXT NOT NULL,
    trashed_at DATETIME DEFAULT CURRENT_TIMESTAMP,

    FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE
);

-- ============================================================
-- RECENT SEARCHES
-- Per-library search history (last N queries)
-- ============================================================

CREATE TABLE IF NOT EXISTS recent_searches (
    id INTEGER PRIMARY KEY,
    query TEXT NOT NULL,
    last_used DATETIME DEFAULT CURRENT_TIMESTAMP,
    use_count INTEGER DEFAULT 1,
    UNIQUE(query)
);

-- ============================================================
-- EXCLUDED FOLDERS
-- Per-library folders skipped by scanner and reindexer
-- ============================================================

CREATE TABLE IF NOT EXISTS excluded_folders (
    relative_path TEXT PRIMARY KEY,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

-- ============================================================
-- SEMANTIC SEARCH
-- ============================================================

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

-- ============================================================
-- INDEXES FOR PERFORMANCE
-- ============================================================

-- Photos
CREATE INDEX IF NOT EXISTS idx_photos_date ON photos(date_taken);
CREATE INDEX IF NOT EXISTS idx_photos_live_file_size ON photos(file_size) WHERE is_trashed = FALSE;
CREATE INDEX IF NOT EXISTS idx_photos_hash ON photos(file_hash);
CREATE INDEX IF NOT EXISTS idx_photos_location ON photos(location_country, location_city);
CREATE INDEX IF NOT EXISTS idx_photos_gps_bounds
    ON photos(is_trashed, gps_latitude, gps_longitude)
    WHERE gps_latitude IS NOT NULL AND gps_longitude IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_photos_trashed ON photos(is_trashed);
CREATE INDEX IF NOT EXISTS idx_photos_media_type ON photos(media_type);
CREATE INDEX IF NOT EXISTS idx_photos_favorite
    ON photos(is_favorite, date_taken DESC) WHERE is_favorite = TRUE;
CREATE INDEX IF NOT EXISTS idx_photos_favorite_order
    ON photos(is_favorite, is_trashed, (date_taken IS NULL), date_taken DESC, id DESC)
    WHERE is_favorite = TRUE;
CREATE INDEX IF NOT EXISTS idx_photos_metadata_extracted
    ON photos(metadata_extracted) WHERE metadata_extracted = FALSE;
CREATE INDEX IF NOT EXISTS idx_photos_thumbnailed
    ON photos(thumbnailed) WHERE thumbnailed = FALSE;
CREATE INDEX IF NOT EXISTS idx_photos_trashed_date
    ON photos(is_trashed, date_taken DESC);
CREATE INDEX IF NOT EXISTS idx_photos_timeline_order
    ON photos(is_trashed, (date_taken IS NULL), date_taken DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_photos_faces_processed_trashed
    ON photos(faces_processed, is_trashed, date_taken DESC);
CREATE INDEX IF NOT EXISTS idx_photos_phash ON photos(phash) WHERE phash IS NOT NULL;

-- Faces
CREATE INDEX IF NOT EXISTS idx_faces_cluster ON faces(cluster_id);
CREATE INDEX IF NOT EXISTS idx_faces_photo ON faces(photo_id);
CREATE INDEX IF NOT EXISTS idx_faces_cluster_confidence
    ON faces(cluster_id, confidence DESC, id);
CREATE INDEX IF NOT EXISTS idx_faces_photo_cluster
    ON faces(photo_id, cluster_id);
CREATE INDEX IF NOT EXISTS idx_faces_review_pending
    ON faces(user_confirmed, cluster_id, id)
    WHERE user_confirmed = 0 AND cluster_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_face_clusters_name ON face_clusters(name);
CREATE INDEX IF NOT EXISTS idx_inferred_photo ON photo_inferred_identities(photo_id);
CREATE INDEX IF NOT EXISTS idx_inferred_cluster ON photo_inferred_identities(cluster_id);
CREATE INDEX IF NOT EXISTS idx_inferred_is_inferred ON photo_inferred_identities(is_inferred);
CREATE INDEX IF NOT EXISTS idx_gallery_cluster ON person_gallery_embeddings(cluster_id);
CREATE INDEX IF NOT EXISTS idx_gallery_face ON person_gallery_embeddings(face_id);
CREATE INDEX IF NOT EXISTS idx_gallery_source ON person_gallery_embeddings(source);
CREATE INDEX IF NOT EXISTS idx_cannot_merge_a ON cluster_cannot_merge(cluster_a_id);
CREATE INDEX IF NOT EXISTS idx_cannot_merge_b ON cluster_cannot_merge(cluster_b_id);
CREATE INDEX IF NOT EXISTS idx_review_queue_face ON face_review_queue(face_id);
CREATE INDEX IF NOT EXISTS idx_review_queue_cluster ON face_review_queue(candidate_cluster_id);
CREATE INDEX IF NOT EXISTS idx_review_queue_unresolved ON face_review_queue(resolved_at)
    WHERE resolved_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_face_negatives_cluster ON face_negatives(not_cluster_id);
CREATE INDEX IF NOT EXISTS idx_memory_blocks_kind ON memory_blocks(kind);
-- Duplicate and burst group members
CREATE INDEX IF NOT EXISTS idx_dup_members_group ON duplicate_group_members(group_id);
CREATE INDEX IF NOT EXISTS idx_dup_members_photo ON duplicate_group_members(photo_id);
CREATE INDEX IF NOT EXISTS idx_burst_members_group ON burst_group_members(group_id);
CREATE INDEX IF NOT EXISTS idx_burst_members_photo ON burst_group_members(photo_id);
CREATE INDEX IF NOT EXISTS idx_photo_stacks_cover ON photo_stacks(cover_photo_id);
CREATE INDEX IF NOT EXISTS idx_photo_stacks_active ON photo_stacks(dismissed, kind);
CREATE INDEX IF NOT EXISTS idx_photo_stack_members_stack ON photo_stack_members(stack_id);
CREATE INDEX IF NOT EXISTS idx_photo_stack_members_photo ON photo_stack_members(photo_id);
CREATE INDEX IF NOT EXISTS idx_photo_stack_members_cover ON photo_stack_members(stack_id, is_cover);
CREATE INDEX IF NOT EXISTS idx_trash_trashed_at ON trash(trashed_at);

-- Albums
CREATE INDEX IF NOT EXISTS idx_album_photos_album ON album_photos(album_id);
CREATE INDEX IF NOT EXISTS idx_album_photos_photo ON album_photos(photo_id);

-- Album suggestions
CREATE INDEX IF NOT EXISTS idx_album_suggestions_status ON album_suggestions(status);
CREATE INDEX IF NOT EXISTS idx_album_suggestions_fingerprint ON album_suggestions(fingerprint);

-- Recent searches
CREATE INDEX IF NOT EXISTS idx_recent_searches_used ON recent_searches(last_used DESC);

-- Semantic search
CREATE INDEX IF NOT EXISTS idx_semantic_state_status
    ON semantic_index_state(model_key, status);
CREATE INDEX IF NOT EXISTS idx_semantic_state_photo
    ON semantic_index_state(photo_id);
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn test_create_schema() {
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();

        // Verify photos table exists
        let count: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='photos'",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(count, 1);

        let count: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='excluded_folders'",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(count, 1);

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
}
