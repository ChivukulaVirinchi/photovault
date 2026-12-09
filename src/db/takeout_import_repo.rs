//! Durable bookkeeping for Google Photos Takeout imports.

use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension, Result as SqliteResult};

pub struct TakeoutImportRepo<'a> {
    conn: &'a Connection,
}

#[derive(Debug, Clone)]
pub struct TakeoutLedgerItem {
    pub content_hash: String,
    pub file_path: String,
    pub metadata_json: Option<String>,
    pub albums: BTreeSet<String>,
}

impl<'a> TakeoutImportRepo<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn path_for_hash(&self, content_hash: &str) -> SqliteResult<Option<String>> {
        self.conn
            .query_row(
                "SELECT file_path FROM google_takeout_items WHERE content_hash = ?1",
                params![content_hash],
                |row| row.get(0),
            )
            .optional()
    }

    pub fn upsert_items(&self, items: &[TakeoutLedgerItem]) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        for item in items {
            tx.execute(
                r#"
                INSERT INTO google_takeout_items (content_hash, file_path, metadata_json)
                VALUES (?1, ?2, ?3)
                ON CONFLICT(content_hash) DO UPDATE SET
                    file_path = excluded.file_path,
                    metadata_json = COALESCE(excluded.metadata_json, google_takeout_items.metadata_json),
                    updated_at = CURRENT_TIMESTAMP
                "#,
                params![item.content_hash, item.file_path, item.metadata_json],
            )?;
            for album in &item.albums {
                tx.execute(
                    "INSERT OR IGNORE INTO google_takeout_albums (content_hash, album_name) VALUES (?1, ?2)",
                    params![item.content_hash, album],
                )?;
            }
        }
        tx.commit()
    }

    pub fn candidate_existing_files(
        &self,
        sizes: &std::collections::HashSet<i64>,
    ) -> SqliteResult<Vec<(String, i64)>> {
        Ok(self
            .candidates_with_content_hash(sizes)?
            .into_iter()
            .map(|(path, size, _, _)| (path, size))
            .collect())
    }

    pub(crate) fn candidates_with_content_hash(
        &self,
        sizes: &std::collections::HashSet<i64>,
    ) -> SqliteResult<Vec<HashCandidate>> {
        let sizes = serde_json::to_string(sizes)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let mut stmt = self.conn.prepare(
            "SELECT file_path, file_size, file_mtime, content_hash FROM photos
             WHERE is_trashed = FALSE AND file_size IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = stmt.query_map([sizes], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect()
    }
}

/// A library photo that might be an imported file: path, size, modified
/// time, content hash.
pub(crate) type HashCandidate = (String, i64, Option<i64>, Option<String>);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use tempfile::tempdir;

    #[test]
    fn upsert_is_idempotent_and_unions_albums() {
        let dir = tempdir().unwrap();
        let db = Database::open_for_drive(dir.path()).unwrap();
        crate::db::create_schema(&db.conn).unwrap();
        let repo = TakeoutImportRepo::new(&db.conn);
        let item = |metadata: Option<&str>, album: &str| TakeoutLedgerItem {
            content_hash: "abc".into(),
            file_path: "Imported from Google Photos/2020/a.jpg".into(),
            metadata_json: metadata.map(str::to_string),
            albums: BTreeSet::from([album.to_string()]),
        };
        repo.upsert_items(&[item(Some(r#"{"favorited":true}"#), "Trip")])
            .unwrap();
        repo.upsert_items(&[item(None, "Family")]).unwrap();

        assert_eq!(
            repo.path_for_hash("abc").unwrap().as_deref(),
            Some("Imported from Google Photos/2020/a.jpg")
        );
        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM google_takeout_albums WHERE content_hash = 'abc'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }
}
