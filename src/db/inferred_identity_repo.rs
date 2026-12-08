//! Inferred identity repository
//!
//! Stores contextual person links for photos where no direct face match exists.

use rusqlite::{params, Connection, Result as SqliteResult};

/// Repository for inferred identities.
pub struct InferredIdentityRepo<'a> {
    conn: &'a Connection,
}

impl<'a> InferredIdentityRepo<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert_inferred_identity(
        &self,
        photo_id: i64,
        cluster_id: i64,
        source_photo_id: i64,
        confidence: f32,
    ) -> SqliteResult<()> {
        self.conn.execute(
            r#"
            INSERT INTO photo_inferred_identities (photo_id, cluster_id, source_photo_id, confidence, is_inferred)
            VALUES (?1, ?2, ?3, ?4, TRUE)
            ON CONFLICT(photo_id, cluster_id) DO UPDATE SET
                source_photo_id = excluded.source_photo_id,
                confidence = excluded.confidence,
                is_inferred = TRUE,
                created_at = CURRENT_TIMESTAMP
            "#,
            params![photo_id, cluster_id, source_photo_id, confidence],
        )?;
        self.refresh_cluster_stats(cluster_id)?;
        Ok(())
    }

    fn refresh_cluster_stats(&self, cluster_id: i64) -> SqliteResult<()> {
        self.conn
            .execute(crate::db::face_repo::CLUSTER_STATS, params![cluster_id])
            .map(|_| ())
    }
}
