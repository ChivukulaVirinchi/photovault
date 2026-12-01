//! What this person treasures, learned quietly from what they do.
//!
//! No questions, no ratings. The signals are things people do anyway:
//! favouriting a photo, sharing it, coming back to look at it again, and
//! throwing photos away. Each indexed photo already has a visual-search
//! vector; the photos someone cares about pull a "taste" direction one way,
//! the ones they bin pull it the other. Every photo then gets a score for
//! how close it is to that taste, and the rest of Smriti uses it to choose
//! which photos a memory shows, which photo is its cover, which memories
//! come first, and what goes into suggested collages.
//!
//! Everything stays on this computer and in the library. Until there is
//! enough to go on, there is no taste at all and nothing changes.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::services::semantic::{SemanticSearchService, SEMANTIC_DIM};

/// Photos someone must have shown they care about before taste is learned.
pub const MIN_SIGNALS: usize = 8;

/// Views before a photo counts as one someone comes back to.
const REVISIT_VIEWS: i64 = 3;

/// How much the binned photos push away, relative to the loved ones' pull.
const AWAY: f32 = 0.5;

const KEY: &str = "taste.key";

/// Someone looked at this photo in the viewer.
pub fn record_view(conn: &Connection, photo_id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO photo_engagement (photo_id, views, last_viewed_at) VALUES (?1, 1, ?2)
         ON CONFLICT(photo_id) DO UPDATE SET views = views + 1, last_viewed_at = excluded.last_viewed_at",
        params![photo_id, now],
    )?;
    Ok(())
}

/// Someone shared these photos.
pub fn record_share(conn: &Connection, photo_ids: &[i64]) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(
        "INSERT INTO photo_engagement (photo_id, shares) VALUES (?1, 1)
         ON CONFLICT(photo_id) DO UPDATE SET shares = shares + 1",
    )?;
    for id in photo_ids {
        stmt.execute(params![id])?;
    }
    Ok(())
}

/// What taste would be learned from now; equal while nothing changed.
fn signals_key(conn: &Connection) -> rusqlite::Result<String> {
    conn.query_row(
        "SELECT (SELECT count(*) || ':' || total(id) FROM photos WHERE is_favorite)
             || '|' || (SELECT count(*) || ':' || total(id) FROM photos WHERE is_trashed)
             || '|' || (SELECT total(views) || ':' || total(shares) FROM photo_engagement)
             || '|' || (SELECT revision FROM semantic_revision WHERE id = 1)",
        [],
        |row| row.get(0),
    )
}

/// Whether the signals changed since taste was last learned.
pub fn is_stale(conn: &Connection) -> rusqlite::Result<bool> {
    let learned: Option<String> = conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = ?1",
            [KEY],
            |r| r.get(0),
        )
        .optional()?;
    Ok(learned.as_deref() != Some(signals_key(conn)?.as_str()))
}

/// How strongly each photo says "I care about this" (positive) or "not
/// this" (negative).
fn signals(conn: &Connection) -> rusqlite::Result<HashMap<i64, f32>> {
    let mut out = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT p.id, p.is_trashed, COALESCE(p.is_favorite, FALSE),
                COALESCE(e.views, 0), COALESCE(e.shares, 0)
         FROM photos p LEFT JOIN photo_engagement e ON e.photo_id = p.id
         WHERE p.is_favorite OR p.is_trashed OR e.photo_id IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, bool>(1)?,
            row.get::<_, bool>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
        ))
    })?;
    for row in rows {
        let (id, trashed, favourite, views, shares) = row?;
        let weight = if trashed {
            -1.0
        } else {
            let mut w = 0.0;
            if favourite {
                w += 1.0;
            }
            w += 0.4 * shares.min(3) as f32;
            if views >= REVISIT_VIEWS {
                w += 0.3 + 0.05 * (views - REVISIT_VIEWS).min(6) as f32;
            }
            w
        };
        if weight != 0.0 {
            out.insert(id, weight);
        }
    }
    Ok(out)
}

/// Learn taste again from the current signals and store each photo's score
/// in `photo_taste` (from -1 to 1, 0 for "no different from the rest").
/// Returns the photos scored; 0 when there isn't enough to go on yet, in
/// which case any old taste is cleared.
pub fn learn(conn: &Connection, drive_root: &Path) -> Result<usize, String> {
    let key = signals_key(conn).map_err(|e| e.to_string())?;
    let signals = signals(conn).map_err(|e| e.to_string())?;
    let semantic = SemanticSearchService::new(drive_root);

    // Pass 1: the average photo, and the loved and binned ones' averages.
    let mut all = vec![0f64; SEMANTIC_DIM];
    let mut loved = vec![0f64; SEMANTIC_DIM];
    let mut binned = vec![0f64; SEMANTIC_DIM];
    let (mut n_all, mut w_loved, mut w_binned, mut n_loved) = (0f64, 0f64, 0f64, 0usize);
    semantic
        .for_each_vector(conn, |id, trashed, v| {
            if !trashed {
                add(&mut all, v, 1.0);
                n_all += 1.0;
            }
            match signals.get(&id) {
                Some(&w) if w > 0.0 => {
                    add(&mut loved, v, w as f64);
                    w_loved += w as f64;
                    n_loved += 1;
                }
                Some(&w) if w < 0.0 => {
                    add(&mut binned, v, 1.0);
                    w_binned += 1.0;
                }
                _ => {}
            }
        })
        .map_err(|e| e.to_string())?;

    let store = |scores: &[(i64, f32)]| -> Result<(), String> {
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM photo_taste", [])
            .map_err(|e| e.to_string())?;
        {
            let mut insert = tx
                .prepare("INSERT INTO photo_taste (photo_id, score) VALUES (?1, ?2)")
                .map_err(|e| e.to_string())?;
            for (id, score) in scores {
                insert
                    .execute(params![id, score])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.execute(
            "INSERT INTO library_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![KEY, key],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    };

    if n_loved < MIN_SIGNALS || n_all < 2.0 {
        store(&[])?;
        return Ok(0);
    }
    scale(&mut all, 1.0 / n_all);
    scale(&mut loved, 1.0 / w_loved);
    // Taste is what the loved photos have that photos in general don't,
    // minus a little of what the binned ones have.
    let mut taste: Vec<f64> = loved.iter().zip(&all).map(|(l, a)| l - a).collect();
    if w_binned > 0.0 {
        scale(&mut binned, 1.0 / w_binned);
        for ((t, b), a) in taste.iter_mut().zip(&binned).zip(&all) {
            *t -= AWAY as f64 * (b - a);
        }
    }
    let norm = taste.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm < 1e-9 {
        store(&[])?;
        return Ok(0);
    }
    scale(&mut taste, 1.0 / norm);

    // Pass 2: each photo's closeness to taste, relative to the library.
    let mut raw: Vec<(i64, f64)> = Vec::new();
    semantic
        .for_each_vector(conn, |id, trashed, v| {
            if !trashed {
                let s: f64 = v
                    .iter()
                    .zip(&taste)
                    .zip(&all)
                    .map(|((x, t), a)| (*x as f64 - a) * t)
                    .sum();
                raw.push((id, s));
            }
        })
        .map_err(|e| e.to_string())?;
    let scores = standardise(&raw);
    store(&scores)?;
    Ok(scores.len())
}

/// Scores as spread across the library, squashed into -1..1, so "a lot
/// like what you love" means the same in every library.
fn standardise(raw: &[(i64, f64)]) -> Vec<(i64, f32)> {
    let n = raw.len().max(1) as f64;
    let mean = raw.iter().map(|(_, s)| s).sum::<f64>() / n;
    let var = raw.iter().map(|(_, s)| (s - mean).powi(2)).sum::<f64>() / n;
    let sd = var.sqrt().max(1e-9);
    raw.iter()
        .map(|&(id, s)| (id, (((s - mean) / sd) / 2.0).tanh() as f32))
        .collect()
}

fn add(sum: &mut [f64], v: &[f32], w: f64) {
    for (s, x) in sum.iter_mut().zip(v) {
        *s += *x as f64 * w;
    }
}

fn scale(v: &mut [f64], by: f64) {
    v.iter_mut().for_each(|x| *x *= by);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit vector mostly along `axis`, a little along `other`.
    fn vector(axis: usize, other: usize, mix: f32) -> Vec<f32> {
        let mut v = vec![0.0f32; SEMANTIC_DIM];
        v[axis] = 1.0 - mix;
        v[other] = mix;
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter_mut().for_each(|x| *x /= n);
        v
    }

    #[test]
    fn taste_pulls_toward_what_is_loved_and_away_from_what_is_binned() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open_for_drive(dir.path()).unwrap();
        crate::db::create_schema(&db.conn).unwrap();
        crate::db::migrations::run_migrations(&db.conn).unwrap();
        let conn = &db.conn;
        // 1..=10 sunsets (axis 0), 11..=20 receipts (axis 1), 21..=30 mixed.
        let mut vectors = Vec::new();
        for id in 1..=30i64 {
            conn.execute(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size) VALUES (?1, ?2, ?2, ?2, 1)",
                params![id, format!("p{id}.jpg")],
            )
            .unwrap();
            let v = match id {
                1..=10 => vector(0, 2, 0.05 * (id % 3) as f32),
                11..=20 => vector(1, 2, 0.05 * (id % 3) as f32),
                _ => vector(2, (id % 2) as usize, 0.3),
            };
            vectors.push((id, v));
        }
        SemanticSearchService::new(dir.path())
            .index_for_test(conn, &vectors)
            .unwrap();

        // Not enough yet: nothing learned, nothing changes.
        assert_eq!(learn(conn, dir.path()).unwrap(), 0);

        // Eight sunsets favourited, one viewed again and again; receipts binned.
        conn.execute("UPDATE photos SET is_favorite = TRUE WHERE id <= 8", [])
            .unwrap();
        for _ in 0..4 {
            record_view(conn, 9, 1).unwrap();
        }
        conn.execute(
            "UPDATE photos SET is_trashed = TRUE WHERE id BETWEEN 11 AND 14",
            [],
        )
        .unwrap();
        assert!(is_stale(conn).unwrap());
        assert_eq!(learn(conn, dir.path()).unwrap(), 26);
        assert!(!is_stale(conn).unwrap());

        let score = |id: i64| -> f32 {
            conn.query_row(
                "SELECT score FROM photo_taste WHERE photo_id = ?1",
                [id],
                |r| r.get::<_, f64>(0),
            )
            .unwrap() as f32
        };
        // The unfavourited sunset is close to taste; kept receipts are not.
        assert!(score(10) > 0.4, "sunset {}", score(10));
        assert!(score(18) < -0.2, "receipt {}", score(18));
        assert!(score(10) > score(25) && score(25) > score(18));

        // Sharing counts too, and changes what is learned.
        record_share(conn, &[25]).unwrap();
        assert!(is_stale(conn).unwrap());
    }

    #[test]
    fn standardised_scores_centre_on_zero_and_stay_in_range() {
        let raw: Vec<(i64, f64)> = (0..100).map(|i| (i, i as f64)).collect();
        let s = standardise(&raw);
        assert!(s.iter().all(|(_, x)| (-1.0..=1.0).contains(x)));
        assert!(s[0].1 < -0.6 && s[99].1 > 0.6);
        assert!(s[50].1.abs() < 0.05);
    }
}
