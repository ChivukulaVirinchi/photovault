//! "Same person?" suggestions: pairs of people who are probably one person
//! split in two (lighting, age, glasses, angle).
//!
//! Clustering already merges pairs it is sure about. This finds the pairs
//! just below that bar and asks, rather than guessing: a wrong automatic
//! merge is far more costly than a question. Nothing here merges anything.
//!
//! Pairs are scored the way grouping joins people: the average similarity
//! of every face pair across the two people's galleries. (The closest few
//! pairs alone ranked mixed-up groups and look-alikes first.) A pair
//! is never suggested when the people appear together in a photo, when they
//! were marked as different ("Never"), while snoozed ("Not now"), or when
//! both are a single face.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Result as SqliteResult};

use crate::db::face_repo::FaceRepo;

/// Lowest score worth asking about. Grouping joins on its own from 0.50 (the
/// default); on a real library, pieces of one person sat at 0.43-0.50 and
/// different people at 0.40 and below.
pub const ASK_FROM: f32 = 0.42;

/// A person seen in one photo is asked about only from this score.
const LONE_FACE_FROM: f32 = 0.50;

/// Cheap first cut on the average faces, before scoring a pair properly.
const CENTROID_FLOOR: f32 = 0.25;

/// Unnamed people considered, largest first. Named people always are.
const MAX_UNNAMED: usize = 500;

/// How long "Not now" keeps a pair from being asked again.
pub const SNOOZE_DAYS: i64 = 30;

const SNOOZE_KEY: &str = "people.same_person_snoozed";

/// Two people who may be the same, `a < b`.
#[derive(Debug, Clone, PartialEq)]
pub struct SamePersonPair {
    pub a: i64,
    pub b: i64,
    pub score: f32,
}

struct Person {
    named: bool,
    faces: i64,
    gallery: Vec<Vec<f32>>,
    centroid: Vec<f32>,
    /// Average of the gallery (not made unit length): the mean similarity
    /// between two galleries is the dot product of their averages, one
    /// comparison per pair instead of one per pair of faces.
    mean: Vec<f32>,
}

/// Up to `limit` pairs worth asking about, those involving a named person
/// first, then closest first.
pub fn suggestions(conn: &Connection, limit: usize, now: i64) -> SqliteResult<Vec<SamePersonPair>> {
    let repo = FaceRepo::new(conn);
    let mut people = load_people(conn, &repo)?;
    if people.len() < 2 {
        return Ok(Vec::new());
    }

    // Only about your people: a pair of strangers from the background is
    // not a question worth anyone's time, and a person set aside is settled.
    let standings = crate::services::circle::standings(conn)?;
    people.retain(|id, _| standings.get(id).is_none_or(|s| !s.set_aside));
    let close = |id: &i64| standings.get(id).is_some_and(|s| s.close());

    let cannot = repo.get_cannot_merge_map()?;
    let snoozed = snoozed_pairs(conn, now)?;
    let mut photos: HashMap<i64, HashSet<i64>> = HashMap::new();
    for (cluster, photo) in repo.get_cluster_photo_ids()? {
        photos.entry(cluster).or_default().insert(photo);
    }

    // Unnamed people beyond the cap would make the pass quadratic in the
    // number of strangers; the largest are the ones worth asking about.
    let mut unnamed: Vec<(i64, i64)> = people
        .iter()
        .filter(|(_, p)| !p.named)
        .map(|(&id, p)| (id, p.faces))
        .collect();
    if unnamed.len() > MAX_UNNAMED {
        unnamed.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
        for (id, _) in unnamed.drain(MAX_UNNAMED..) {
            people.remove(&id);
        }
    }

    let mut ids: Vec<i64> = people.keys().copied().collect();
    ids.sort_unstable();
    let mut found = Vec::new();
    for (i, &a) in ids.iter().enumerate() {
        for &b in &ids[i + 1..] {
            let (pa, pb) = (&people[&a], &people[&b]);
            // Two lone faces are a coin toss to show and settle little.
            if !(close(&a) || close(&b))
                || pa.faces.max(pb.faces) < 2
                || dot(&pa.centroid, &pb.centroid) < CENTROID_FLOOR
                || cannot.get(&a).is_some_and(|s| s.contains(&b))
                || snoozed.contains(&(a, b))
                || photos
                    .get(&a)
                    .zip(photos.get(&b))
                    .is_some_and(|(x, y)| x.iter().any(|p| y.contains(p)))
            {
                continue;
            }
            let score = dot(&pa.mean, &pb.mean);
            // One face is weak evidence: ask about it only when it's close.
            let lone = pa.faces.min(pb.faces) < 2;
            if score >= ASK_FROM && (!lone || score >= LONE_FACE_FROM) {
                // Ask first where one answer settles the most: two sizeable
                // pieces of a person before a lone face, closer pairs first
                // among similar sizes.
                let worth = score + 0.05 * (pa.faces.min(pb.faces).max(1) as f32).ln();
                found.push((pa.named || pb.named, worth, SamePersonPair { a, b, score }));
            }
        }
    }
    found.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.total_cmp(&x.1)));
    Ok(found.into_iter().take(limit).map(|(_, _, p)| p).collect())
}

/// "Not now": don't ask about this pair for [`SNOOZE_DAYS`].
pub fn snooze(conn: &Connection, a: i64, b: i64, now: i64) -> SqliteResult<()> {
    let mut map = read_snoozes(conn)?;
    map.retain(|_, until| *until > now);
    map.insert(pair_key(a, b), now + SNOOZE_DAYS * 86_400);
    let value = serde_json::to_string(&map).unwrap_or_else(|_| "{}".into());
    conn.execute(
        "INSERT INTO library_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SNOOZE_KEY, value],
    )?;
    Ok(())
}

/// "Never": these two are different people, for clustering and merging too.
pub fn never(conn: &Connection, a: i64, b: i64) -> SqliteResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO cluster_cannot_merge (cluster_a_id, cluster_b_id) VALUES (?1, ?2)",
        params![a.min(b), a.max(b)],
    )?;
    Ok(())
}

/// A person's clearest faces, best first, for showing them side by side.
pub fn sample_faces(conn: &Connection, cluster_id: i64, limit: usize) -> SqliteResult<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT f.id FROM faces f JOIN photos p ON p.id = f.photo_id
         WHERE f.cluster_id = ?1 AND f.user_confirmed >= 0 AND p.is_trashed = FALSE
         ORDER BY f.user_confirmed DESC, f.confidence DESC, f.id
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![cluster_id, limit as i64], |row| row.get(0))?;
    rows.collect()
}

fn load_people(conn: &Connection, repo: &FaceRepo) -> SqliteResult<HashMap<i64, Person>> {
    let mut people: HashMap<i64, Person> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, name IS NOT NULL AND TRIM(name) != '', face_count FROM face_clusters",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (id, named, faces) = row?;
            people.insert(
                id,
                Person {
                    named,
                    faces,
                    gallery: Vec::new(),
                    centroid: Vec::new(),
                    mean: Vec::new(),
                },
            );
        }
    }
    for g in repo.get_gallery_embeddings()? {
        if let Some(person) = people.get_mut(&g.cluster_id) {
            person
                .gallery
                .push(unit(g.embedding.vector.iter().copied().collect()));
        }
    }
    people.retain(|_, p| !p.gallery.is_empty());
    for person in people.values_mut() {
        person.mean = average(&person.gallery);
        person.centroid = unit(person.mean.clone());
    }
    Ok(people)
}

fn snoozed_pairs(conn: &Connection, now: i64) -> SqliteResult<HashSet<(i64, i64)>> {
    Ok(read_snoozes(conn)?
        .into_iter()
        .filter(|(_, until)| *until > now)
        .filter_map(|(key, _)| {
            let (a, b) = key.split_once('-')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .collect())
}

fn read_snoozes(conn: &Connection) -> SqliteResult<HashMap<String, i64>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = ?1",
            params![SNOOZE_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

fn pair_key(a: i64, b: i64) -> String {
    format!("{}-{}", a.min(b), a.max(b))
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The element-wise average of `vectors` (all the same length, at least one).
fn average(vectors: &[Vec<f32>]) -> Vec<f32> {
    let mut sum = vec![0.0f32; vectors[0].len()];
    for v in vectors {
        for (s, x) in sum.iter_mut().zip(v) {
            *s += x;
        }
    }
    let n = vectors.len() as f32;
    sum.iter_mut().for_each(|s| *s /= n);
    sum
}

/// Mean similarity over every pair of faces, the slow way: what
/// `dot(average(a), average(b))` must equal.
#[cfg(test)]
fn mean_similarity(a: &[Vec<f32>], b: &[Vec<f32>]) -> f32 {
    let mut sum = 0.0f32;
    let mut n = 0usize;
    for x in a {
        for y in b {
            sum += dot(x, y);
            n += 1;
        }
    }
    if n == 0 {
        0.0
    } else {
        sum / n as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_score_by_their_average_similarity() {
        let a = vec![vec![1.0, 0.0], vec![0.0, 1.0]];
        let b = vec![vec![1.0, 0.0], vec![0.6, 0.8]];
        // Pair scores: 1.0, 0.6, 0.0, 0.8 -> 0.6 on average.
        assert!((mean_similarity(&a, &b) - 0.6).abs() < 1e-6);
        assert_eq!(mean_similarity(&[], &b), 0.0);
        assert!((dot(&average(&a), &average(&b)) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn pair_keys_ignore_order() {
        assert_eq!(pair_key(9, 4), "4-9");
        assert_eq!(pair_key(4, 9), "4-9");
    }
}
