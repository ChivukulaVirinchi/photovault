//! Write/mutation methods for FaceRepo.

use rusqlite::{params, OptionalExtension, Result as SqliteResult};

use super::{FaceClusterRecord, FaceRepo, MergeReceipt, PastMerge};

impl<'a> FaceRepo<'a> {
    /// Name a cluster (set the person's name)
    pub fn name_cluster(&self, cluster_id: i64, name: &str) -> SqliteResult<()> {
        self.conn.execute(
            "UPDATE face_clusters SET name = NULLIF(?1, ''), updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
            params![name, cluster_id],
        )?;
        Ok(())
    }

    /// Delete a face cluster — "this isn't a real person" gesture.
    ///
    /// Its faces are set aside (`user_confirmed = -1`), so the next
    /// clustering pass doesn't quietly rebuild the same person.
    /// Inferred-identity links and gallery embeddings rooted at the
    /// cluster cascade away (FK ON DELETE CASCADE in the schema).
    pub fn delete_cluster(&self, cluster_id: i64) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE faces SET cluster_id = NULL, user_confirmed = -1 WHERE cluster_id = ?1",
            params![cluster_id],
        )?;
        tx.execute(
            "DELETE FROM photo_inferred_identities WHERE cluster_id = ?1",
            params![cluster_id],
        )?;
        tx.execute(
            "DELETE FROM person_gallery_embeddings WHERE cluster_id = ?1",
            params![cluster_id],
        )?;
        tx.execute(
            "DELETE FROM face_clusters WHERE id = ?1",
            params![cluster_id],
        )?;
        tx.commit()
    }

    /// "Not a face": set a detection aside for good. It leaves its person
    /// and clustering never picks it up again (`user_confirmed = -1`).
    pub fn ignore_face(&self, face_id: i64) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        let cluster_id: Option<i64> = tx
            .query_row(
                "SELECT cluster_id FROM faces WHERE id = ?1",
                params![face_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        tx.execute(
            "UPDATE faces SET cluster_id = NULL, user_confirmed = -1 WHERE id = ?1",
            params![face_id],
        )?;
        tx.execute(
            "DELETE FROM face_review_queue WHERE face_id = ?1",
            params![face_id],
        )?;
        if let Some(cluster_id) = cluster_id {
            Self::refresh_cluster_stats_tx(&tx, cluster_id)?;
            Self::refresh_gallery_tx(&tx, cluster_id)?;
        }
        tx.commit()
    }

    /// Delete a face and everything recorded about it (a hand-added face
    /// being taken back). Its person's count and gallery follow.
    pub fn delete_face(&self, face_id: i64) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        let cluster_id: Option<i64> = tx
            .query_row(
                "SELECT cluster_id FROM faces WHERE id = ?1",
                params![face_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        for sql in [
            "DELETE FROM person_gallery_embeddings WHERE face_id = ?1",
            "DELETE FROM face_negatives WHERE face_id = ?1",
            "DELETE FROM face_review_queue WHERE face_id = ?1",
            "DELETE FROM faces WHERE id = ?1",
        ] {
            tx.execute(sql, params![face_id])?;
        }
        if let Some(cluster_id) = cluster_id {
            Self::refresh_cluster_stats_tx(&tx, cluster_id)?;
            Self::refresh_gallery_tx(&tx, cluster_id)?;
        }
        tx.commit()
    }

    /// Take a face out of review without deciding about it ("not sure").
    /// It keeps its person; review just stops asking.
    pub fn skip_review_face(&self, face_id: i64) -> SqliteResult<()> {
        self.conn.execute(
            r#"INSERT INTO library_meta (key, value) VALUES ('people.review_skipped', json_array(?1))
               ON CONFLICT(key) DO UPDATE SET value = json_insert(value, '$[#]', ?1)"#,
            params![face_id],
        )?;
        Ok(())
    }

    /// Assign an existing face to an existing cluster and update cluster metadata.
    pub fn assign_face_to_cluster(&self, face_id: i64, cluster_id: i64) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;

        tx.execute(
            "UPDATE faces SET cluster_id = ?1 WHERE id = ?2",
            params![cluster_id, face_id],
        )?;

        Self::refresh_cluster_stats_tx(&tx, cluster_id)?;
        Self::refresh_gallery_tx(&tx, cluster_id)?;

        tx.commit()
    }

    /// Moves all faces from source to target, updates counts, deletes source.
    /// Refuses if a cannot-merge constraint exists between the two clusters.
    pub fn merge_clusters(
        &self,
        source_id: i64,
        target_id: i64,
    ) -> SqliteResult<Option<MergeReceipt>> {
        Ok(self
            .merge_clusters_with_person(source_id, target_id)?
            .map(|(receipt, _)| receipt))
    }

    pub fn merge_clusters_with_person(
        &self,
        source_id: i64,
        target_id: i64,
    ) -> SqliteResult<Option<(MergeReceipt, FaceClusterRecord)>> {
        if source_id == target_id {
            return Ok(None);
        }
        let tx = rusqlite::Transaction::new_unchecked(
            self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let blocked: i64 = tx.query_row(
            r#"
            SELECT COUNT(*) FROM cluster_cannot_merge
            WHERE (cluster_a_id = ?1 AND cluster_b_id = ?2)
               OR (cluster_a_id = ?2 AND cluster_b_id = ?1)
            "#,
            params![source_id, target_id],
            |row| row.get(0),
        )?;
        if blocked > 0 {
            tracing::warn!(
                "Refusing to merge clusters {} and {}: user marked them different",
                source_id,
                target_id
            );
            return Ok(None);
        }

        let (source_name, source_user_named, source_user_kept): (Option<String>, bool, bool) = tx
            .query_row(
            "SELECT name, COALESCE(is_user_named, 0), user_kept FROM face_clusters WHERE id = ?1",
            params![source_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let face_ids: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT id FROM faces WHERE cluster_id = ?1")?;
            let rows = stmt.query_map(params![source_id], |row| row.get(0))?;
            rows.collect::<SqliteResult<_>>()?
        };
        let (target_name, target_user_kept): (Option<String>, bool) = tx.query_row(
            "SELECT name, user_kept FROM face_clusters WHERE id = ?1",
            [target_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let source_marks = merge_marks(&tx, source_id)?;
        let target_marks = merge_marks(&tx, target_id)?;
        let target_took_name = target_name.is_none() && source_name.is_some();

        if target_took_name {
            tx.execute(
                "UPDATE face_clusters SET name = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
                params![source_name, target_id],
            )?;
        }

        // Move all faces from source to target
        tx.execute(
            "UPDATE faces SET cluster_id = ?1 WHERE cluster_id = ?2",
            params![target_id, source_id],
        )?;
        // Put together by hand: automatic regrouping keeps it as one.
        tx.execute(
            "UPDATE face_clusters SET user_kept = 1 WHERE id = ?1",
            params![target_id],
        )?;

        let source_inferences = {
            let mut stmt = tx.prepare(
                "SELECT photo_id, source_photo_id, confidence, is_inferred
                 FROM photo_inferred_identities WHERE cluster_id = ?1",
            )?;
            let rows = stmt.query_map([source_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?;
            rows.collect::<SqliteResult<_>>()?
        };
        let added_inference_ids = {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO photo_inferred_identities
                     (photo_id, cluster_id, source_photo_id, confidence, is_inferred)
                 SELECT photo_id, ?1, source_photo_id, confidence, is_inferred
                 FROM photo_inferred_identities WHERE cluster_id = ?2 RETURNING id",
            )?;
            let rows = stmt.query_map(params![target_id, source_id], |row| row.get(0))?;
            rows.collect::<SqliteResult<_>>()?
        };
        tx.execute(
            "UPDATE person_gallery_embeddings SET cluster_id = ?1
             WHERE cluster_id = ?2 AND source = 'user_confirmed'",
            params![target_id, source_id],
        )?;

        Self::refresh_cluster_stats_tx(&tx, target_id)?;
        Self::refresh_gallery_tx(&tx, target_id)?;

        // Delete source cluster
        tx.execute(
            "DELETE FROM face_clusters WHERE id = ?1",
            params![source_id],
        )?;
        // Anything still holding the old id (an open page, a list) finds
        // the person where they went.
        Self::redirect_tx(&tx, source_id, target_id)?;
        crate::services::circle::carry_marks_tx(&tx, source_id, target_id)?;

        let merged_marks = merge_marks(&tx, target_id)?;
        let target = FaceRepo::new(&tx)
            .get_cluster(target_id)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let receipt = MergeReceipt {
            source_id,
            target_id,
            source_name,
            source_user_named,
            face_ids,
            target_took_name,
            source_user_kept,
            target_user_kept,
            source_marks,
            target_marks,
            merged_marks,
            source_inferences,
            added_inference_ids,
        };
        // Kept, so the two can be separated again long after the toast.
        // Merges into the source now live in the target.
        tx.execute(
            "UPDATE person_merges SET target_id = ?1 WHERE target_id = ?2",
            params![target_id, source_id],
        )?;
        tx.execute(
            "INSERT INTO person_merges (target_id, source_id, receipt) VALUES (?1, ?2, ?3)",
            params![
                target_id,
                source_id,
                serde_json::to_string(&receipt)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?
            ],
        )?;
        tx.commit()?;
        Ok(Some((receipt, target)))
    }

    /// Merges into this person that can still be undone, newest first.
    pub fn merges_into(&self, person: i64) -> SqliteResult<Vec<PastMerge>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.receipt, m.created_at,
                    (SELECT COUNT(*) FROM faces f WHERE f.cluster_id = m.target_id
                        AND f.id IN (SELECT value FROM json_each(m.receipt, '$.face_ids')))
             FROM person_merges m WHERE m.target_id = ?1
             ORDER BY m.id DESC LIMIT 10",
        )?;
        let rows = stmt.query_map([person], |r| {
            let receipt: String = r.get(1)?;
            Ok((r.get(0)?, receipt, r.get(2)?, r.get(3)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, receipt, created_at, faces_left): (i64, String, i64, i64) = row?;
            let Ok(receipt) = serde_json::from_str::<MergeReceipt>(&receipt) else {
                continue;
            };
            if faces_left > 0 {
                out.push(PastMerge {
                    id,
                    source_name: receipt.source_name,
                    faces: faces_left,
                    created_at,
                });
            }
        }
        Ok(out)
    }

    /// Undo a merge kept in [`Self::merges_into`], however long ago: the
    /// faces that came in and are still there go back out.
    pub fn separate_merge(&self, merge_id: i64) -> SqliteResult<i64> {
        let (target_id, receipt): (i64, String) = self.conn.query_row(
            "SELECT target_id, receipt FROM person_merges WHERE id = ?1",
            [merge_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut receipt: MergeReceipt = serde_json::from_str(&receipt).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })?;
        if receipt.target_id != target_id {
            // The person they joined has since joined someone else, by hand:
            // that one stays as it is.
            receipt.target_id = target_id;
            receipt.target_took_name = false;
            receipt.target_user_kept = true;
            receipt.added_inference_ids.clear();
        }
        self.unmerge_clusters(&receipt)?;
        Ok(receipt.source_id)
    }

    /// Remember that person `old` is now `new`, and point anything that
    /// went to `old` straight at `new`.
    pub(crate) fn redirect_tx(tx: &rusqlite::Transaction, old: i64, new: i64) -> SqliteResult<()> {
        if old == new {
            return Ok(());
        }
        tx.execute(
            "UPDATE cluster_redirects SET new_id = ?2 WHERE new_id = ?1",
            params![old, new],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO cluster_redirects (old_id, new_id) VALUES (?1, ?2)",
            params![old, new],
        )?;
        tx.execute("DELETE FROM cluster_redirects WHERE old_id = new_id", [])?;
        Ok(())
    }

    /// Undo a merge: bring the source person back with their faces and
    /// remember the two are different people, so clustering never merges
    /// them again. Inferred photo links are rebuilt by the next face pass.
    pub fn unmerge_clusters(&self, receipt: &MergeReceipt) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO face_clusters (id, name, is_user_named, user_kept) VALUES (?1, ?2, ?3, ?4)",
            params![
                receipt.source_id,
                receipt.source_name,
                receipt.source_user_named,
                receipt.source_user_kept
            ],
        )?;
        tx.execute(
            "DELETE FROM cluster_redirects WHERE old_id = ?1",
            params![receipt.source_id],
        )?;
        {
            // Faces the user has moved elsewhere since stay where they are.
            let mut stmt =
                tx.prepare("UPDATE faces SET cluster_id = ?1 WHERE id = ?2 AND cluster_id = ?3")?;
            let mut moved = 0;
            for face_id in &receipt.face_ids {
                moved += stmt.execute(params![receipt.source_id, face_id, receipt.target_id])?;
            }
            if moved == 0 && !receipt.face_ids.is_empty() {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
        }
        if receipt.target_took_name {
            tx.execute(
                "UPDATE face_clusters SET name = NULL, updated_at = CURRENT_TIMESTAMP WHERE id = ?1 AND name IS ?2",
                params![receipt.target_id, receipt.source_name],
            )?;
        }
        tx.execute(
            "UPDATE face_clusters SET user_kept = ?2 WHERE id = ?1",
            params![receipt.target_id, receipt.target_user_kept],
        )?;
        if merge_marks(&tx, receipt.target_id)? == receipt.merged_marks {
            restore_merge_marks(&tx, receipt.target_id, receipt.target_marks.as_ref())?;
            restore_merge_marks(&tx, receipt.source_id, receipt.source_marks.as_ref())?;
        }
        for &(photo, source, confidence, inferred) in &receipt.source_inferences {
            tx.execute(
                "INSERT OR IGNORE INTO photo_inferred_identities
                    (photo_id, cluster_id, source_photo_id, confidence, is_inferred)
                 SELECT ?1, ?2, ?3, ?4, ?5
                 WHERE EXISTS (SELECT 1 FROM photos WHERE id = ?1)
                   AND EXISTS (SELECT 1 FROM photos WHERE id = ?3)",
                params![photo, receipt.source_id, source, confidence, inferred],
            )?;
        }
        for id in &receipt.added_inference_ids {
            tx.execute(
                "DELETE FROM photo_inferred_identities WHERE id = ?1 AND cluster_id = ?2",
                params![id, receipt.target_id],
            )?;
        }
        tx.execute(
            "UPDATE person_gallery_embeddings SET cluster_id = ?1 WHERE cluster_id = ?2
             AND source = 'user_confirmed' AND face_id IN (SELECT id FROM faces WHERE cluster_id = ?1)",
            params![receipt.source_id, receipt.target_id],
        )?;
        let (a, b) = (
            receipt.source_id.min(receipt.target_id),
            receipt.source_id.max(receipt.target_id),
        );
        tx.execute(
            "INSERT OR IGNORE INTO cluster_cannot_merge (cluster_a_id, cluster_b_id) VALUES (?1, ?2)",
            params![a, b],
        )?;
        tx.execute(
            "DELETE FROM person_merges WHERE source_id = ?1",
            params![receipt.source_id],
        )?;
        for cluster_id in [receipt.source_id, receipt.target_id] {
            Self::refresh_cluster_stats_tx(&tx, cluster_id)?;
            Self::refresh_gallery_tx(&tx, cluster_id)?;
        }
        tx.commit()
    }

    /// Load all cannot-merge pairs (returns them in both directions for easy lookup).
    pub fn get_cannot_merge_map(
        &self,
    ) -> SqliteResult<std::collections::HashMap<i64, std::collections::HashSet<i64>>> {
        let mut stmt = self
            .conn
            .prepare("SELECT cluster_a_id, cluster_b_id FROM cluster_cannot_merge")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;

        let mut map: std::collections::HashMap<i64, std::collections::HashSet<i64>> =
            std::collections::HashMap::new();
        for row in rows {
            let (a, b) = row?;
            map.entry(a).or_default().insert(b);
            map.entry(b).or_default().insert(a);
        }
        Ok(map)
    }

    /// The user just put this face with this person, so an earlier "not
    /// this person" about the pair is out of date: the latest choice wins.
    /// Left in place, clustering and "Find more like this" would keep
    /// working against the correction.
    fn clear_negative_tx(
        tx: &rusqlite::Transaction<'_>,
        face_id: i64,
        cluster_id: i64,
    ) -> SqliteResult<()> {
        tx.execute(
            "DELETE FROM face_negatives WHERE face_id = ?1 AND not_cluster_id = ?2",
            params![face_id, cluster_id],
        )?;
        Ok(())
    }

    /// Confirm a face: set user_confirmed=1. Add to gallery if not already.
    pub fn confirm_face(&self, face_id: i64) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;

        tx.execute(
            "UPDATE faces SET user_confirmed = 1 WHERE id = ?1",
            params![face_id],
        )?;

        let (cluster_id, embedding_bytes, confidence): (i64, Vec<u8>, Option<f32>) = tx.query_row(
            "SELECT cluster_id, embedding, confidence FROM faces WHERE id = ?1",
            params![face_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Self::clear_negative_tx(&tx, face_id, cluster_id)?;

        tx.execute(
            r#"
            INSERT INTO person_gallery_embeddings
                (cluster_id, face_id, embedding, quality_score, source)
            VALUES (?1, ?2, ?3, ?4, 'user_confirmed')
            ON CONFLICT(cluster_id, face_id) DO UPDATE SET
                source = 'user_confirmed',
                quality_score = excluded.quality_score
            "#,
            params![
                cluster_id,
                face_id,
                embedding_bytes,
                confidence.unwrap_or(0.0)
            ],
        )?;

        Self::refresh_cluster_stats_tx(&tx, cluster_id)?;
        Self::refresh_gallery_tx(&tx, cluster_id)?;

        tx.commit()
    }

    /// Reject face to unknown: set cluster_id=NULL, user_confirmed=0. Write negative.
    pub fn reject_face_to_unknown(&self, face_id: i64, prev_cluster_id: i64) -> SqliteResult<()> {
        self.reject_faces_to_unknown(&[face_id], prev_cluster_id)
    }

    /// [`Self::reject_face_to_unknown`] for several faces of one person: the
    /// person's count and gallery are rebuilt once, not once per face.
    pub fn reject_faces_to_unknown(
        &self,
        face_ids: &[i64],
        prev_cluster_id: i64,
    ) -> SqliteResult<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;

        for &face_id in face_ids {
            tx.execute(
                "INSERT OR IGNORE INTO face_negatives (face_id, not_cluster_id) VALUES (?1, ?2)",
                params![face_id, prev_cluster_id],
            )?;

            let updated = tx.execute(
                "UPDATE faces SET cluster_id = NULL, user_confirmed = 0 WHERE id = ?1 AND cluster_id = ?2",
                params![face_id, prev_cluster_id],
            )?;
            if updated == 0 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            tx.execute(
                "DELETE FROM person_gallery_embeddings WHERE face_id = ?1 AND cluster_id = ?2",
                params![face_id, prev_cluster_id],
            )?;
        }

        Self::refresh_cluster_stats_tx(&tx, prev_cluster_id)?;
        Self::refresh_gallery_tx(&tx, prev_cluster_id)?;

        tx.commit()
    }

    /// Reassign a face to a different cluster. Marks user_confirmed=1, writes negative
    /// against the old cluster_id so it won't come back.
    pub fn reassign_face(
        &self,
        face_id: i64,
        new_cluster_id: i64,
        old_cluster_id: i64,
    ) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;

        tx.execute(
            "INSERT OR IGNORE INTO face_negatives (face_id, not_cluster_id) VALUES (?1, ?2)",
            params![face_id, old_cluster_id],
        )?;

        tx.execute(
            "UPDATE faces SET cluster_id = ?1, user_confirmed = 1 WHERE id = ?2",
            params![new_cluster_id, face_id],
        )?;
        Self::clear_negative_tx(&tx, face_id, new_cluster_id)?;

        let embedding_bytes: Vec<u8> = tx.query_row(
            "SELECT embedding FROM faces WHERE id = ?1",
            params![face_id],
            |row| row.get(0),
        )?;
        let confidence: Option<f32> = tx
            .query_row(
                "SELECT confidence FROM faces WHERE id = ?1",
                params![face_id],
                |row| row.get(0),
            )
            .ok();

        tx.execute(
            r#"
            INSERT INTO person_gallery_embeddings
                (cluster_id, face_id, embedding, quality_score, source)
            VALUES (?1, ?2, ?3, ?4, 'user_confirmed')
            ON CONFLICT(cluster_id, face_id) DO UPDATE SET
                source = 'user_confirmed',
                quality_score = excluded.quality_score
            "#,
            params![
                new_cluster_id,
                face_id,
                embedding_bytes,
                confidence.unwrap_or(0.0)
            ],
        )?;

        // A confirmed face stays in a gallery through refreshes; it has left.
        tx.execute(
            "DELETE FROM person_gallery_embeddings WHERE cluster_id = ?1 AND face_id = ?2",
            params![old_cluster_id, face_id],
        )?;
        Self::refresh_cluster_stats_tx(&tx, old_cluster_id)?;
        Self::refresh_gallery_tx(&tx, old_cluster_id)?;
        Self::refresh_cluster_stats_tx(&tx, new_cluster_id)?;
        Self::refresh_gallery_tx(&tx, new_cluster_id)?;

        tx.commit()
    }

    /// Confirm a currently-unassigned face into a cluster (used by K-similar flow).
    pub fn confirm_face_to_cluster(&self, face_id: i64, cluster_id: i64) -> SqliteResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        // The person the face is leaving, if any: its count and gallery must
        // stop including the face too.
        let previous: Option<i64> = tx
            .query_row(
                "SELECT cluster_id FROM faces WHERE id = ?1",
                params![face_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten()
            .filter(|&c| c != cluster_id);

        tx.execute(
            "UPDATE faces SET cluster_id = ?1, user_confirmed = 1 WHERE id = ?2",
            params![cluster_id, face_id],
        )?;
        Self::clear_negative_tx(&tx, face_id, cluster_id)?;

        let embedding_bytes: Vec<u8> = tx.query_row(
            "SELECT embedding FROM faces WHERE id = ?1",
            params![face_id],
            |row| row.get(0),
        )?;
        let confidence: Option<f32> = tx
            .query_row(
                "SELECT confidence FROM faces WHERE id = ?1",
                params![face_id],
                |row| row.get(0),
            )
            .ok();

        tx.execute(
            r#"
            INSERT INTO person_gallery_embeddings
                (cluster_id, face_id, embedding, quality_score, source)
            VALUES (?1, ?2, ?3, ?4, 'user_confirmed')
            ON CONFLICT(cluster_id, face_id) DO UPDATE SET
                source = 'user_confirmed',
                quality_score = excluded.quality_score
            "#,
            params![
                cluster_id,
                face_id,
                embedding_bytes,
                confidence.unwrap_or(0.0)
            ],
        )?;

        Self::refresh_cluster_stats_tx(&tx, cluster_id)?;
        Self::refresh_gallery_tx(&tx, cluster_id)?;
        if let Some(previous) = previous {
            tx.execute(
                "DELETE FROM person_gallery_embeddings WHERE cluster_id = ?1 AND face_id = ?2",
                params![previous, face_id],
            )?;
            Self::refresh_cluster_stats_tx(&tx, previous)?;
            Self::refresh_gallery_tx(&tx, previous)?;
        }

        tx.commit()
    }
}

type MergeMarks = (bool, bool, Option<String>);

fn merge_marks(conn: &rusqlite::Connection, id: i64) -> SqliteResult<Option<MergeMarks>> {
    conn.query_row(
        "SELECT set_aside, is_you, birthday FROM person_marks WHERE cluster_id = ?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
}

fn restore_merge_marks(
    conn: &rusqlite::Connection,
    id: i64,
    marks: Option<&MergeMarks>,
) -> SqliteResult<()> {
    match marks {
        Some((aside, you, birthday)) => conn.execute(
            "INSERT INTO person_marks (cluster_id, set_aside, is_you, birthday) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(cluster_id) DO UPDATE SET set_aside = excluded.set_aside,
                 is_you = excluded.is_you, birthday = excluded.birthday",
            params![id, aside, you, birthday],
        )?,
        None => conn.execute("DELETE FROM person_marks WHERE cluster_id = ?1", [id])?,
    };
    Ok(())
}
