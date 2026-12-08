//! Album suggestion detection service.
//!
//! Analyses photo metadata (location, time, faces) to propose trip and event
//! albums that the user can accept, dismiss, or ignore.

use crate::services::story;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{Datelike, NaiveDate};
use rusqlite::{params, Connection};

use crate::db::album_suggestion_repo::AlbumSuggestionRepo;

/// A detected suggestion before persistence.
#[derive(Debug, Clone)]
pub struct DetectedSuggestion {
    pub kind: String,
    pub title: String,
    pub photo_ids: Vec<i64>,
    pub cover_photo_id: Option<i64>,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Default)]
pub struct SuggestionDiagnostics {
    pub total_photos_with_date: i64,
    pub photos_with_city: i64,
    /// Photos that carry GPS lat/lng (with or without a resolved city).
    /// Distinguishes "no place names yet, run Fill in place names" from
    /// "your photos have no GPS metadata at all" — those need
    /// different advice.
    pub photos_with_gps: i64,
    pub home_city: Option<String>,
    pub trip_rows: usize,
    pub trip_gate_duration_rejected: usize,
    pub trip_gate_photo_count_rejected: usize,
    pub trip_gate_rarity_rejected: usize,
    pub trip_gate_home_distance_rejected: usize,
    pub trip_gate_album_overlap_rejected: usize,
    pub trip_candidates_passed: usize,
    pub event_windows: usize,
    pub event_gate_photo_count_rejected: usize,
    pub event_gate_trip_overlap_rejected: usize,
    pub event_gate_signal_rejected: usize,
    pub event_gate_album_overlap_rejected: usize,
    pub event_candidates_passed: usize,
    pub persisted_new: usize,
    pub skipped_existing_fingerprint: usize,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Haversine distance in kilometres between two lat/lng pairs.
pub fn haversine_km(lat1: f64, lng1: f64, lat2: f64, lng2: f64) -> f64 {
    let r = 6371.0; // Earth radius km
    let dlat = (lat2 - lat1).to_radians();
    let dlng = ((lng2 - lng1 + 540.0).rem_euclid(360.0) - 180.0).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlng / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().asin();
    r * c
}

fn parse_date_prefix(date_str: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(date_str.get(..10)?, "%Y-%m-%d").ok()
}

/// People who matter to the user: ones they've named, or who turn up on at
/// least three different days. Strangers in a crowd are neither, so they
/// don't make a busy afternoon look like a gathering. A CTE named `known`.
pub(crate) const KNOWN_PEOPLE_CTE: &str = "known AS MATERIALIZED (
    SELECT f.cluster_id FROM faces f
    JOIN photos p ON p.id = f.photo_id
    JOIN face_clusters c ON c.id = f.cluster_id
    LEFT JOIN person_marks m ON m.cluster_id = f.cluster_id
    WHERE p.is_trashed = FALSE AND f.user_confirmed >= 0
      AND COALESCE(m.set_aside, 0) = 0
    GROUP BY f.cluster_id
    HAVING MAX(COALESCE(TRIM(c.name), '') != '') = 1
        OR MAX(COALESCE(m.is_you, 0)) = 1
        OR COUNT(DISTINCT CASE WHEN (COALESCE(f.user_confirmed, 0) = 1 OR (
               f.bbox_width * f.bbox_height >= 0.0025
               AND f.bbox_width * f.bbox_height * 4.0 >= (
                   SELECT MAX(g.bbox_width * g.bbox_height) FROM faces g
                    WHERE g.photo_id = f.photo_id AND COALESCE(g.user_confirmed, 0) >= 0)
               AND NOT (f.sharpness IS NOT NULL AND f.sharpness < 60 AND EXISTS (
                   SELECT 1 FROM faces g WHERE g.photo_id = f.photo_id AND g.sharpness >= 150))))
             THEN substr(p.date_taken, 1, 10) END) >= 3)";

/// The people [`KNOWN_PEOPLE_CTE`] picks out, worked out once and again
/// only when faces, names or marks change: it scans every face, too slow to
/// run for each title.
pub fn known_people(conn: &Connection) -> std::sync::Arc<HashSet<i64>> {
    use std::sync::{Arc, Mutex};
    static CACHE: Mutex<Option<(String, Arc<HashSet<i64>>)>> = Mutex::new(None);
    let fingerprint: String = conn
        .query_row(
            "SELECT (SELECT count(*) || ':' || total(cluster_id) || ':' || total(user_confirmed)
                     || ':' || ifnull(max(id), 0) FROM faces)
                 || '|' || (SELECT ifnull(group_concat(id || '=' || name), '') FROM face_clusters
                            WHERE name IS NOT NULL)
                 || '|' || (SELECT ifnull(group_concat(cluster_id || ':' || set_aside || is_you), '')
                            FROM person_marks)
                 || '|' || (SELECT total(is_trashed) FROM photos)",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    let key = format!("{}|{fingerprint}", conn.path().unwrap_or(""));
    if let Some((k, known)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *k == key {
            return known.clone();
        }
    }
    let known: HashSet<i64> = conn
        .prepare(&format!(
            "WITH {KNOWN_PEOPLE_CTE} SELECT cluster_id FROM known"
        ))
        .and_then(|mut stmt| {
            stmt.query_map([], |r| r.get(0))?
                .collect::<Result<HashSet<i64>, _>>()
        })
        .unwrap_or_default();
    let known = Arc::new(known);
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, known.clone()));
    known
}

/// A suggestion overlapping one the user already decided on (or one still
/// waiting) by at least this share of the smaller set is the same moment.
const SAME_MOMENT_OVERLAP: f64 = 0.5;

fn overlaps(a: &HashSet<i64>, b: &[i64]) -> bool {
    let shared = b.iter().filter(|id| a.contains(id)).count();
    let smaller = a.len().min(b.len()).max(1);
    shared as f64 / smaller as f64 >= SAME_MOMENT_OVERLAP
}

/// Compute a stable fingerprint from a sorted set of photo IDs.
/// Uses std DefaultHasher for speed (no crypto needed).
pub fn compute_fingerprint(photo_ids: &[i64]) -> String {
    let mut sorted = photo_ids.to_vec();
    sorted.sort_unstable();
    let mut hasher = DefaultHasher::new();
    sorted.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Pick the best cover photo from a list of IDs. User favourites and the
/// existing duplicate/burst quality ranking lead; faces and landscape framing
/// break ties.
pub fn pick_cover(conn: &Connection, photo_ids: &[i64]) -> Option<i64> {
    if photo_ids.is_empty() {
        return None;
    }

    // Build a comma-separated list for IN clause
    let placeholders: Vec<String> = photo_ids.iter().map(|_| "?".to_string()).collect();
    let in_clause = placeholders.join(",");

    let sql = format!(
        r#"SELECT p.id FROM photos p
           LEFT JOIN faces f ON p.id = f.photo_id
           WHERE p.id IN ({})
             AND p.is_trashed = FALSE
           GROUP BY p.id
           ORDER BY
             p.media_type = 'photo' DESC,
             p.is_favorite DESC,
             -- A blurry cover is the first thing anyone sees; unmeasured
             -- photos aren't held against.
             COALESCE((SELECT q.sharpness >= {blurry} FROM photo_quality q WHERE q.photo_id = p.id), 1) DESC,
             COALESCE((SELECT q.sharpness >= {soft} FROM photo_quality q WHERE q.photo_id = p.id), 1) DESC,
             COALESCE((
               SELECT MAX(psm.quality_score)
               FROM photo_stack_members psm
               WHERE psm.photo_id = p.id
             ), 0) DESC,
             COUNT(f.id) > 0 DESC,
             p.width > p.height DESC,
             p.date_taken DESC
           LIMIT 1"#,
        in_clause,
        blurry = crate::services::quality::BLURRY,
        soft = crate::services::quality::SOFT,
    );

    let mut stmt = conn.prepare(&sql).ok()?;
    let params: Vec<rusqlite::types::Value> = photo_ids
        .iter()
        .map(|id| rusqlite::types::Value::Integer(*id))
        .collect();
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params
        .iter()
        .map(|v| v as &dyn rusqlite::types::ToSql)
        .collect();
    stmt.query_row(&*param_refs, |row| row.get::<_, i64>(0))
        .ok()
}

/// A day out's or a gathering's title written again from what is known
/// now: scenes found since, people named since. Trips keep theirs (they
/// depend on where home was that year, worked out at detection). `None`
/// when the kind isn't re-titled.
pub fn fresh_title(
    conn: &Connection,
    kind: &str,
    photo_ids: &[i64],
    avoid: &[String],
    budget: &crate::services::title_writer::Budget,
) -> Option<String> {
    let writer_kind = match kind {
        "event" => "day_out",
        "gathering" => "gathering",
        _ => return None,
    };
    let key = format!("{kind}-{}", photo_ids.first().copied().unwrap_or(0));
    let today = chrono::Local::now().date_naive();
    let facts = story::Facts::gather(conn, photo_ids);
    if let Some(t) = crate::services::title_writer::title_from(
        conn,
        writer_kind,
        photo_ids,
        &facts,
        today,
        &key,
        avoid,
        budget,
    ) {
        return Some(t);
    }
    match kind {
        "event" => Some(story::moment(&facts).joined()),
        _ => Some(story::gathering(&facts).joined()),
    }
}

/// [`pick_cover`], passing over photos in `avoid` (screenshots, notes and
/// other clutter) unless that is all there is.
pub fn pick_cover_avoiding(
    conn: &Connection,
    photo_ids: &[i64],
    avoid: &HashSet<i64>,
) -> Option<i64> {
    let usable: Vec<i64> = photo_ids
        .iter()
        .copied()
        .filter(|id| !avoid.contains(id))
        .collect();
    if usable.is_empty() {
        pick_cover(conn, photo_ids)
    } else {
        pick_cover(conn, &usable)
    }
}

/// Suggestions in `list` that repeat something already there: half or
/// more of their photos (or of the other's, when it is smaller) are in one
/// of the user's albums, or in a suggestion earlier in `list`. Each
/// detection run adds its groups, and older ones covering the same day
/// stay pending, so the same afternoon was offered three times over.
pub fn repeated_suggestions(
    conn: &Connection,
    list: &[(i64, &[i64])],
) -> rusqlite::Result<HashSet<i64>> {
    let mut albums: HashMap<i64, HashSet<i64>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT ap.album_id, ap.photo_id FROM album_photos ap
               JOIN photos p ON p.id = ap.photo_id
              WHERE p.is_trashed = FALSE",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (album, photo) = row?;
            albums.entry(album).or_default().insert(photo);
        }
    }
    let mut kept: Vec<HashSet<i64>> = Vec::new();
    let mut repeats = HashSet::new();
    for (id, photos) in list {
        let set: HashSet<i64> = photos.iter().copied().collect();
        let repeats_one = |other: &HashSet<i64>| {
            let shared = set.intersection(other).count();
            shared > 0 && shared * 2 >= set.len().min(other.len())
        };
        if albums.values().any(repeats_one) || kept.iter().any(repeats_one) {
            repeats.insert(*id);
        } else {
            kept.push(set);
        }
    }
    Ok(repeats)
}

// ---------------------------------------------------------------------------
// Home city detection
// ---------------------------------------------------------------------------

/// Determine the user's "home city" — the city with the most distinct photo-weeks.
/// Returns (city, country, centroid_lat, centroid_lng) or None.
/// The home city set in Settings, if any. The app sets it at start and
/// whenever the setting changes, so every feature agrees on where home is.
static HOME_OVERRIDE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

pub fn set_home_override(city: Option<String>) {
    *HOME_OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) =
        city.filter(|c| !c.trim().is_empty());
}

pub fn home_override() -> Option<String> {
    HOME_OVERRIDE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Where home is: the city set in Settings, or else the one with the most
/// weeks of photos. Trips, memories and titles all use this.
pub fn home(conn: &Connection) -> Option<(String, String, f64, f64)> {
    detect_home_city(conn, home_override().as_deref())
}

pub fn detect_home_city(
    conn: &Connection,
    override_city: Option<&str>,
) -> Option<(String, String, f64, f64)> {
    // If user provided an override, look it up
    if let Some(city_name) = override_city {
        if !city_name.trim().is_empty() {
            let result: Option<(String, String, f64, f64)> = conn
                .query_row(
                    r#"SELECT location_city, COALESCE(location_country,''),
                              AVG(gps_latitude), AVG(gps_longitude)
                       FROM photos
                       WHERE location_city = ?1
                         AND gps_latitude IS NOT NULL
                         AND is_trashed = FALSE
                       GROUP BY location_city, COALESCE(location_country,'')
                       ORDER BY COUNT(DISTINCT strftime('%Y-%W', date_taken)) DESC
                       LIMIT 1"#,
                    params![city_name.trim()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .ok();
            if result.is_some() {
                return result;
            }
        }
    }

    // Auto-detect: city with most distinct weeks of photos
    conn.query_row(
        r#"SELECT location_city, COALESCE(location_country,''),
                  AVG(gps_latitude), AVG(gps_longitude)
           FROM photos
           WHERE location_city IS NOT NULL
             AND gps_latitude IS NOT NULL
             AND is_trashed = FALSE
           GROUP BY location_city, COALESCE(location_country,'')
           ORDER BY COUNT(DISTINCT strftime('%Y-%W', date_taken)) DESC
           LIMIT 1"#,
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .ok()
}

// ---------------------------------------------------------------------------
// Trip detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct TripPhoto {
    id: i64,
    city: String,
    country: String,
    date: NaiveDate,
    people: HashSet<i64>,
}

#[derive(Debug, Default)]
struct TripSpan {
    start: Option<NaiveDate>,
    end: Option<NaiveDate>,
    located_photo_ids: Vec<i64>,
    stops: Vec<(String, String)>,
    people: HashSet<i64>,
}

impl TripSpan {
    fn push(&mut self, photo: &TripPhoto) {
        self.start.get_or_insert(photo.date);
        self.end = Some(photo.date);
        self.located_photo_ids.push(photo.id);
        self.people.extend(photo.people.iter().copied());
        let stop = (photo.city.clone(), photo.country.clone());
        if self.stops.last() != Some(&stop) {
            self.stops.push(stop);
        }
    }

    fn is_empty(&self) -> bool {
        self.located_photo_ids.is_empty()
    }
}

/// Fewest distinct weeks with photos for a city to count as that year's home.
const HOME_YEAR_MIN_WEEKS: i64 = 6;

/// For each year, the city with the most distinct weeks of photos, when it
/// has at least [`HOME_YEAR_MIN_WEEKS`], with its centre.
/// A city (with its country) and its centre, when known.
type HomePlace = ((String, String), Option<(f64, f64)>);

fn home_by_year(conn: &Connection) -> HashMap<i32, HomePlace> {
    let mut out = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        r#"SELECT CAST(substr(date_taken, 1, 4) AS INTEGER) AS year,
                  location_city, COALESCE(location_country, ''),
                  COUNT(DISTINCT strftime('%Y-%W', date_taken)) AS weeks,
                  AVG(gps_latitude), AVG(gps_longitude)
             FROM photos
            WHERE is_trashed = FALSE
              AND location_city IS NOT NULL AND location_city != ''
              AND date_taken IS NOT NULL
            GROUP BY year, location_city, COALESCE(location_country, '')
            ORDER BY year, weeks DESC"#,
    ) else {
        return out;
    };
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<i32>>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<f64>>(4)?,
            r.get::<_, Option<f64>>(5)?,
        ))
    });
    let Ok(rows) = rows else { return out };
    for (year, city, country, weeks, lat, lng) in rows.flatten() {
        let Some(year) = year else { continue };
        if weeks < HOME_YEAR_MIN_WEEKS || out.contains_key(&year) {
            continue;
        }
        out.insert(year, ((city, country), lat.zip(lng)));
    }
    out
}

/// Detect complete journeys rather than independent city visits.
///
/// A trip starts when the timeline leaves the inferred home city and ends on a
/// return home or a long gap. A short quiet stretch may remain connected when
/// the same people appear on both sides. City changes inside that interval
/// become ordered stops, so a two-week Jaipur -> Jodhpur -> Udaipur journey is
/// proposed as one album. Once the dated envelope is known, photos without GPS
/// are included as well.
pub fn detect_trips(
    conn: &Connection,
    home: Option<&(String, String, f64, f64)>,
) -> Vec<DetectedSuggestion> {
    let rows: Vec<TripPhoto> = {
        let mut stmt = match conn.prepare(
            r#"SELECT p.id, p.location_city, COALESCE(p.location_country,''), p.date_taken,
                      (SELECT GROUP_CONCAT(DISTINCT f.cluster_id)
                       FROM faces f
                       WHERE f.photo_id = p.id AND f.cluster_id IS NOT NULL)
               FROM photos p
               WHERE p.location_city IS NOT NULL AND p.location_city != ''
                 AND p.date_taken IS NOT NULL
                 AND p.is_trashed = FALSE
               ORDER BY p.date_taken, p.id"#,
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .and_then(|iter| iter.collect::<rusqlite::Result<Vec<_>>>())
        .unwrap_or_else(|e| {
            tracing::warn!("album trip detection skipped: failed reading city rows: {e}");
            Vec::new()
        })
        .into_iter()
        .filter_map(|(id, city, country, raw_date, people_csv)| {
            Some(TripPhoto {
                id,
                city,
                country,
                date: parse_date_prefix(&raw_date)?,
                people: people_csv
                    .as_deref()
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|value| value.parse().ok())
                    .collect(),
            })
        })
        .collect()
    };

    if rows.is_empty() {
        return Vec::new();
    }

    let city_centroids: HashMap<(String, String), (f64, f64)> = {
        let mut stmt = match conn.prepare(
            r#"SELECT location_city, COALESCE(location_country,''), AVG(gps_latitude), AVG(gps_longitude)
                   FROM photos
                   WHERE location_city IS NOT NULL AND gps_latitude IS NOT NULL AND is_trashed = FALSE
                   GROUP BY location_city, COALESCE(location_country,'')"#,
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                (row.get::<_, f64>(2)?, row.get::<_, f64>(3)?),
            ))
        })
        .and_then(|iter| iter.collect::<rusqlite::Result<HashMap<_, _>>>())
        .unwrap_or_else(|e| {
            tracing::warn!("album trip detection skipped: failed reading city centroid rows: {e}");
            HashMap::new()
        })
    };

    let album_photo_set: HashSet<i64> = {
        match conn.prepare("SELECT DISTINCT photo_id FROM album_photos") {
            Ok(mut stmt) => stmt
                .query_map([], |row| row.get::<_, i64>(0))
                .and_then(|iter| iter.collect::<rusqlite::Result<HashSet<_>>>())
                .unwrap_or_else(|e| {
                    tracing::warn!(
                        "album trip detection continuing without album membership filter: {e}"
                    );
                    HashSet::new()
                }),
            Err(_) => HashSet::new(),
        }
    };

    let inferred_home: Option<(String, String)> = if home.is_none() {
        conn.query_row(
            r#"SELECT location_city, COALESCE(location_country, '')
               FROM photos
               WHERE is_trashed = FALSE
                 AND location_city IS NOT NULL AND location_city != ''
                 AND date_taken IS NOT NULL
               GROUP BY location_city, COALESCE(location_country, '')
               ORDER BY COUNT(DISTINCT strftime('%Y-%W', date_taken)) DESC
               LIMIT 1"#,
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()
    } else {
        None
    };
    let home_place = home.map(|h| (h.0.as_str(), h.1.as_str())).or_else(|| {
        inferred_home
            .as_ref()
            .map(|(city, country)| (city.as_str(), country.as_str()))
    });
    let home_coords = home.map(|h| (h.2, h.3));
    // Where home was each year. People move: one home for the whole
    // library made years of everyday life in a new city read as trips
    // ("Time away in Jabalpur" while living there). A home chosen in
    // Settings stays home throughout; the city lived in each year is home
    // that year as well.
    let yearly_home = home_by_year(conn);
    let is_home = |photo: &TripPhoto| {
        if home_place == Some((photo.city.as_str(), photo.country.as_str())) {
            return true;
        }
        if let Some((place, centre)) = yearly_home.get(&photo.date.year()) {
            if (place.0.as_str(), place.1.as_str()) == (photo.city.as_str(), photo.country.as_str())
            {
                return true;
            }
            let here = (photo.city.clone(), photo.country.clone());
            if let (Some((hlat, hlng)), Some((clat, clng))) = (centre, city_centroids.get(&here)) {
                if haversine_km(*hlat, *hlng, *clat, *clng) < 50.0 {
                    return true;
                }
            }
        }
        let place = (photo.city.clone(), photo.country.clone());
        matches!(
            (home_coords, city_centroids.get(&place)),
            (Some((hlat, hlng)), Some((clat, clng)))
                if haversine_km(hlat, hlng, *clat, *clng) < 50.0
        )
    };

    let mut spans = Vec::new();
    let mut current = TripSpan::default();
    for photo in &rows {
        if is_home(photo) {
            if !current.is_empty() {
                spans.push(std::mem::take(&mut current));
            }
            continue;
        }
        if let Some(end) = current.end {
            let gap = (photo.date - end).num_days();
            let people_continue = !photo.people.is_disjoint(&current.people);
            if gap > 10 || (gap > 4 && !people_continue) {
                spans.push(std::mem::take(&mut current));
            }
        }
        current.push(photo);
    }
    if !current.is_empty() {
        spans.push(current);
    }

    let mut suggestions = Vec::new();
    for span in spans {
        let (Some(start), Some(end)) = (span.start, span.end) else {
            continue;
        };
        let duration_days = (end - start).num_days() + 1;
        if duration_days < 3 {
            continue;
        }

        let mut photo_ids = photos_in_date_envelope(conn, start, end);
        if photo_ids.is_empty() {
            photo_ids = span.located_photo_ids;
        }
        photo_ids.sort_unstable();
        photo_ids.dedup();
        if photo_ids.len() < 15 {
            continue;
        }

        let in_album = photo_ids
            .iter()
            .filter(|id| album_photo_set.contains(id))
            .count();
        if in_album as f64 / photo_ids.len() as f64 > 0.60 {
            continue;
        }

        let facts = story::Facts::gather_with_home(
            conn,
            &photo_ids,
            home_place.map(|(city, country)| (city.to_string(), country.to_string())),
        );
        let title = story::trip(conn, &facts).joined();

        let fp = compute_fingerprint(&photo_ids);
        let cover = pick_cover(conn, &photo_ids);

        suggestions.push(DetectedSuggestion {
            kind: "trip".to_string(),
            title,
            photo_ids,
            cover_photo_id: cover,
            fingerprint: fp,
        });
    }

    suggestions
}

fn photos_in_date_envelope(conn: &Connection, start: NaiveDate, end: NaiveDate) -> Vec<i64> {
    let end_exclusive = end.succ_opt().unwrap_or(end).format("%Y-%m-%d").to_string();
    let mut stmt = match conn.prepare(
        r#"SELECT id
           FROM photos
           WHERE is_trashed = FALSE
             AND date_taken >= ?1 AND date_taken < ?2
           ORDER BY date_taken, id"#,
    ) {
        Ok(stmt) => stmt,
        Err(_) => return Vec::new(),
    };
    stmt.query_map(
        params![start.format("%Y-%m-%d").to_string(), end_exclusive],
        |row| row.get(0),
    )
    .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
    .unwrap_or_default()
}

fn curate_story_photos(conn: &Connection, photo_ids: &[i64]) -> Vec<i64> {
    if photo_ids.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for chunk in photo_ids.chunks(900) {
        let placeholders = (0..chunk.len()).map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            r#"SELECT p.id
               FROM photos p
               WHERE p.id IN ({placeholders})
                 AND p.is_trashed = FALSE
                 AND NOT EXISTS (
                     SELECT 1
                     FROM photo_stack_members psm
                     JOIN photo_stacks ps ON ps.id = psm.stack_id
                     WHERE psm.photo_id = p.id
                       AND ps.dismissed = FALSE
                       AND psm.is_cover = FALSE
                 )
               ORDER BY p.date_taken, p.id"#
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            return photo_ids.to_vec();
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
            row.get::<_, i64>(0)
        }) else {
            return photo_ids.to_vec();
        };
        out.extend(rows.flatten());
    }
    out
}

// ---------------------------------------------------------------------------
// Event detection
// ---------------------------------------------------------------------------

/// Detect event suggestions via a 4-hour sliding window.
/// An event is a burst of >= 8 photos separated by <= 4 hours from their
/// neighbours, with a signal check (faces or single-location).
pub fn detect_events(conn: &Connection, trip_photo_ids: &HashSet<i64>) -> Vec<DetectedSuggestion> {
    // Query all photos with date_taken, ordered chronologically
    let rows: Vec<(i64, String, Option<String>, Option<i64>)> = {
        let mut stmt = match conn.prepare(&format!(
            r#"WITH {KNOWN_PEOPLE_CTE}
               SELECT p.id, p.date_taken, p.location_city,
                      (SELECT f.cluster_id FROM faces f
                       WHERE f.photo_id = p.id AND f.cluster_id IN (SELECT cluster_id FROM known)
                         AND {prominent}
                       LIMIT 1)
               FROM photos p
               WHERE p.date_taken IS NOT NULL AND p.is_trashed = FALSE
               ORDER BY p.date_taken"#,
            prominent = crate::services::circle::PROMINENT,
        )) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .and_then(|iter| iter.collect::<rusqlite::Result<Vec<_>>>())
        .unwrap_or_else(|e| {
            tracing::warn!("album event detection skipped: failed reading event rows: {e}");
            Vec::new()
        })
    };

    if rows.is_empty() {
        return Vec::new();
    }

    // Photo IDs already in user albums
    let album_photo_set: HashSet<i64> = {
        match conn.prepare("SELECT DISTINCT photo_id FROM album_photos") {
            Ok(mut stmt) => stmt
                .query_map([], |row| row.get::<_, i64>(0))
                .and_then(|iter| iter.collect::<rusqlite::Result<HashSet<_>>>())
                .unwrap_or_else(|e| {
                    tracing::warn!(
                        "album event detection continuing without album membership filter: {e}"
                    );
                    HashSet::new()
                }),
            Err(_) => HashSet::new(),
        }
    };

    // Parse timestamps
    struct EventPhoto {
        id: i64,
        ts: i64, // unix epoch seconds
        city: Option<String>,
        cluster_id: Option<i64>,
    }

    let parsed: Vec<EventPhoto> = rows
        .into_iter()
        .filter_map(|(id, dt, city, cluster)| {
            let normalized = if dt.contains('T') {
                dt.replace('T', " ")
            } else {
                dt.clone()
            };
            let ts = chrono::NaiveDateTime::parse_from_str(
                &normalized[..normalized.len().min(19)],
                "%Y-%m-%d %H:%M:%S",
            )
            .ok()
            .map(|ndt| ndt.and_utc().timestamp())
            .or_else(|| {
                parse_date_prefix(&normalized)
                    .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp())
            })?;
            Some(EventPhoto {
                id,
                ts,
                city,
                cluster_id: cluster,
            })
        })
        .collect();

    // Split into windows at 4-hour gaps
    let four_hours = 4 * 3600;
    let mut windows: Vec<Vec<&EventPhoto>> = Vec::new();
    let mut current_window: Vec<&EventPhoto> = Vec::new();

    for photo in &parsed {
        if let Some(last) = current_window.last() {
            if photo.ts - last.ts > four_hours && !current_window.is_empty() {
                windows.push(std::mem::take(&mut current_window));
            }
        }
        current_window.push(photo);
    }
    if !current_window.is_empty() {
        windows.push(current_window);
    }

    let mut suggestions = Vec::new();

    for window in &windows {
        // Gate 1: >= 15 photos. Same noise-reduction reasoning as the
        // trip detector — short bursts at home aren't event-worthy.
        if window.len() < 15 {
            continue;
        }

        let ids: Vec<i64> = window.iter().map(|p| p.id).collect();

        // Gate 2: not > 70% in trips
        let in_trip = ids.iter().filter(|id| trip_photo_ids.contains(id)).count();
        if !ids.is_empty() && in_trip as f64 / ids.len() as f64 > 0.70 {
            continue;
        }

        // Gate 3: signal check — 2+ face clusters OR location spans < 3 days
        let cluster_ids: HashSet<i64> = window.iter().filter_map(|p| p.cluster_id).collect();
        let distinct_days: HashSet<i64> = window.iter().map(|p| p.ts / 86400).collect();
        let location_days: HashSet<String> = window.iter().filter_map(|p| p.city.clone()).collect();

        let has_face_signal = cluster_ids.len() >= 2;
        let has_location_signal = !location_days.is_empty() && distinct_days.len() <= 3;

        if !has_face_signal && !has_location_signal {
            continue;
        }

        // Gate 4: not > 60% already in albums
        let in_album = ids.iter().filter(|id| album_photo_set.contains(id)).count();
        if !ids.is_empty() && in_album as f64 / ids.len() as f64 > 0.60 {
            continue;
        }

        let title = story::moment(&story::Facts::gather(conn, &ids)).joined();

        let fp = compute_fingerprint(&ids);
        let cover = pick_cover(conn, &ids);

        suggestions.push(DetectedSuggestion {
            kind: "event".to_string(),
            title,
            photo_ids: ids,
            cover_photo_id: cover,
            fingerprint: fp,
        });
    }

    suggestions
}

// ---------------------------------------------------------------------------
// Gatherings detector — face-driven, no GPS required.
// ---------------------------------------------------------------------------

/// A "gathering" is a 1–2 day window with ≥ 8 photos that contain at
/// least 2 distinct named-or-unnamed face clusters. The intent is to
/// catch family weekends, parties, and outings on libraries that
/// have no location metadata at all (old phones, scanned DSLR exports).
///
/// We exclude photos already claimed by trip / event detectors so the
/// same weekend doesn't get suggested twice from different angles.
pub fn detect_gatherings(
    conn: &Connection,
    excluded_photo_ids: &HashSet<i64>,
) -> Vec<DetectedSuggestion> {
    // Pull every photo that has at least one face assigned to a cluster,
    // ordered by date. Group key is the day bucket (UTC date).
    let mut stmt = match conn.prepare(&format!(
        r#"
        WITH {KNOWN_PEOPLE_CTE}
        SELECT DISTINCT
            p.id,
            CAST(strftime('%s', p.date_taken) AS INTEGER) AS ts,
            f.cluster_id
        FROM photos p
        JOIN faces  f ON f.photo_id = p.id
        WHERE p.is_trashed = FALSE
          AND p.date_taken IS NOT NULL
          AND f.cluster_id IN (SELECT cluster_id FROM known)
          AND {prominent}
        ORDER BY p.date_taken
        "#,
        prominent = crate::services::circle::PROMINENT,
    )) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    type Row = (i64, i64, i64); // (photo_id, ts, cluster_id)
    let rows: Vec<Row> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .and_then(|iter| iter.collect::<rusqlite::Result<Vec<_>>>())
        .unwrap_or_else(|e| {
            tracing::warn!("album people-gathering detection skipped: failed reading rows: {e}");
            Vec::new()
        });

    if rows.is_empty() {
        return Vec::new();
    }

    // Sliding-window grouping by day bucket. Two consecutive days (or
    // a Sat→Sun) get fused into one gathering when they share clusters.
    let secs_per_day: i64 = 86_400;
    let max_span_days: i64 = 2;

    struct Window {
        start_ts: i64,
        end_ts: i64,
        photo_ids: Vec<i64>,
        cluster_ids: HashSet<i64>,
    }

    let mut windows: Vec<Window> = Vec::new();
    let mut cur: Option<Window> = None;
    let mut last_seen_photo: HashMap<i64, i64> = HashMap::new(); // photo_id → ts (dedup ts across cluster rows)

    for (photo_id, ts, cluster_id) in &rows {
        let ts = *ts;
        let pid = *photo_id;
        let cid = *cluster_id;
        let mut new_window = false;
        if let Some(c) = &cur {
            // Extend if within span.
            if (ts - c.start_ts) <= max_span_days * secs_per_day {
                // ok, extend
            } else {
                new_window = true;
            }
        } else {
            new_window = true;
        }
        if new_window {
            if let Some(w) = cur.take() {
                if !w.photo_ids.is_empty() {
                    windows.push(w);
                }
            }
            cur = Some(Window {
                start_ts: ts,
                end_ts: ts,
                photo_ids: Vec::new(),
                cluster_ids: HashSet::new(),
            });
        }
        let Some(w) = cur.as_mut() else {
            continue;
        };
        w.cluster_ids.insert(cid);
        w.end_ts = w.end_ts.max(ts);
        // Avoid double-pushing the same photo (it appears once per
        // cluster row from the JOIN).
        let prev_ts = last_seen_photo.get(&pid).copied();
        if prev_ts.is_none() {
            w.photo_ids.push(pid);
        }
        last_seen_photo.insert(pid, ts);
    }
    if let Some(w) = cur.take() {
        if !w.photo_ids.is_empty() {
            windows.push(w);
        }
    }

    let mut out = Vec::new();
    for mut w in windows {
        // Drop photos already used by other detectors.
        w.photo_ids.retain(|p| !excluded_photo_ids.contains(p));
        if w.photo_ids.len() < 8 || w.cluster_ids.len() < 2 {
            continue;
        }

        let title = story::gathering(&story::Facts::gather(conn, &w.photo_ids)).joined();

        let cover_photo_id = pick_cover(conn, &w.photo_ids);
        let fingerprint = compute_fingerprint(&w.photo_ids);

        out.push(DetectedSuggestion {
            kind: "gathering".to_string(),
            title,
            photo_ids: w.photo_ids,
            cover_photo_id,
            fingerprint,
        });
    }

    out
}

// ---------------------------------------------------------------------------
// Top-level pipeline
// ---------------------------------------------------------------------------

pub fn detect_suggestions_with_diagnostics_cancel(
    conn: &Connection,
    home_city_override: Option<&str>,
    cancel: Option<&AtomicBool>,
) -> (Vec<DetectedSuggestion>, SuggestionDiagnostics) {
    let mut diag = SuggestionDiagnostics {
        total_photos_with_date: conn
            .query_row(
                "SELECT COUNT(*) FROM photos WHERE is_trashed = FALSE AND date_taken IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0),
        photos_with_city: conn
            .query_row(
                "SELECT COUNT(*) FROM photos WHERE is_trashed = FALSE AND location_city IS NOT NULL AND location_city != ''",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0),
        photos_with_gps: conn
            .query_row(
                "SELECT COUNT(*) FROM photos WHERE is_trashed = FALSE AND gps_latitude IS NOT NULL AND gps_longitude IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0),
        ..SuggestionDiagnostics::default()
    };

    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return (Vec::new(), diag);
    }

    let repo = AlbumSuggestionRepo::new(conn);
    let existing_fps: HashSet<String> = repo
        .get_all_fingerprints()
        .unwrap_or_default()
        .into_iter()
        .collect();
    // Every earlier suggestion's photos, by kind: a changed version of a
    // suggestion the user dismissed (one photo more or less) stays
    // dismissed, and a waiting one isn't offered twice.
    let earlier = repo.photo_sets_by_kind().unwrap_or_default();

    if diag.total_photos_with_date < 20 {
        tracing::info!(
            "suggestions: insufficient dated photos ({})",
            diag.total_photos_with_date
        );
        return (Vec::new(), diag);
    }

    let home = detect_home_city(conn, home_city_override);
    diag.home_city = home.as_ref().map(|h| h.0.clone());
    let trips = detect_trips(conn, home.as_ref());
    diag.trip_candidates_passed = trips.len();

    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return (Vec::new(), diag);
    }

    // Coarse gate diagnostics for trips.
    {
        let mut stmt = conn
            .prepare(
                r#"SELECT p.id, p.location_city, COALESCE(p.location_country,''), p.date_taken
                   FROM photos p
                   WHERE p.location_city IS NOT NULL
                     AND p.date_taken IS NOT NULL
                     AND p.is_trashed = FALSE
                   ORDER BY p.location_city, COALESCE(p.location_country,''), p.date_taken"#,
            )
            .ok();
        if let Some(ref mut stmt) = stmt {
            let rows: Vec<(i64, String, String, String)> = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .and_then(|iter| iter.collect::<rusqlite::Result<Vec<_>>>())
                .unwrap_or_default();
            diag.trip_rows = rows.len();

            let total_weeks: i64 = conn
                .query_row(
                    "SELECT COUNT(DISTINCT strftime('%Y-%W', date_taken)) FROM photos WHERE date_taken IS NOT NULL AND is_trashed = FALSE",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(1)
                .max(1);
            let city_weeks: HashMap<(String, String), i64> = {
                match conn.prepare(
                    r#"SELECT location_city, COALESCE(location_country,''), COUNT(DISTINCT strftime('%Y-%W', date_taken))
                           FROM photos
                           WHERE location_city IS NOT NULL AND date_taken IS NOT NULL AND is_trashed = FALSE
                           GROUP BY location_city, COALESCE(location_country,'')"#,
                ) {
                    Ok(mut stmt) => stmt
                        .query_map([], |row| {
                            Ok((
                                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                                row.get::<_, i64>(2)?,
                            ))
                        })
                        .and_then(|iter| iter.collect::<rusqlite::Result<HashMap<_, _>>>())
                        .unwrap_or_default(),
                    Err(_) => HashMap::new(),
                }
            };

            let mut spans: Vec<(String, String, NaiveDate, NaiveDate, usize)> = Vec::new();
            let mut city = String::new();
            let mut country = String::new();
            let mut dates: Vec<NaiveDate> = Vec::new();
            let mut flush = |city: &str, country: &str, dates: &mut Vec<NaiveDate>| {
                if city.is_empty() || dates.is_empty() {
                    dates.clear();
                    return;
                }
                dates.sort();
                let mut start = dates[0];
                let mut end = dates[0];
                let mut count = 1usize;
                for d in dates.iter().skip(1).copied() {
                    if (d - end).num_days() > 3 {
                        spans.push((city.to_string(), country.to_string(), start, end, count));
                        start = d;
                        count = 0;
                    }
                    end = d;
                    count += 1;
                }
                spans.push((city.to_string(), country.to_string(), start, end, count));
                dates.clear();
            };
            for (_, c, co, ds) in rows {
                let Some(d) = parse_date_prefix(&ds) else {
                    continue;
                };
                if c != city || co != country {
                    flush(&city, &country, &mut dates);
                    city = c;
                    country = co;
                }
                dates.push(d);
            }
            flush(&city, &country, &mut dates);

            for (city, country, start, end, count) in spans {
                let duration_days = (end - start).num_days() + 1;
                if duration_days < 3 {
                    diag.trip_gate_duration_rejected += 1;
                    continue;
                }
                if count < 15 {
                    diag.trip_gate_photo_count_rejected += 1;
                    continue;
                }
                let cw = city_weeks.get(&(city, country)).copied().unwrap_or(0);
                if cw as f64 / total_weeks as f64 >= 0.10 {
                    diag.trip_gate_rarity_rejected += 1;
                    continue;
                }
            }
        }
    }

    // Collect all trip photo IDs for the event filter gate
    let trip_photo_ids: HashSet<i64> = trips
        .iter()
        .flat_map(|t| t.photo_ids.iter().copied())
        .collect();

    let events = detect_events(conn, &trip_photo_ids);
    diag.event_candidates_passed = events.len();

    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return (Vec::new(), diag);
    }

    // Gatherings: face-driven, no GPS needed. Catches "weekend with
    // people" scenarios that trips and events miss on libraries
    // without location metadata.
    let already_used: HashSet<i64> = trips
        .iter()
        .chain(events.iter())
        .flat_map(|s| s.photo_ids.iter().copied())
        .collect();
    let gatherings = detect_gatherings(conn, &already_used);

    let mut all: Vec<DetectedSuggestion> = Vec::new();
    all.extend(trips);
    all.extend(events);
    all.extend(gatherings);
    for suggestion in &mut all {
        suggestion.photo_ids = curate_story_photos(conn, &suggestion.photo_ids);
        suggestion.cover_photo_id = pick_cover(conn, &suggestion.photo_ids);
        suggestion.fingerprint = compute_fingerprint(&suggestion.photo_ids);
    }
    all.retain(|suggestion| !suggestion.photo_ids.is_empty());
    let found: Vec<(String, HashSet<i64>, String)> = all
        .iter()
        .map(|s| {
            (
                s.kind.clone(),
                s.photo_ids.iter().copied().collect(),
                s.fingerprint.clone(),
            )
        })
        .collect();

    // Persist only new suggestions (no matching fingerprint)
    let mut persisted = Vec::new();
    for s in all {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            break;
        }
        let same_moment = earlier
            .iter()
            .any(|(kind, set)| *kind == s.kind && overlaps(set, &s.photo_ids));
        if existing_fps.contains(&s.fingerprint) || same_moment {
            diag.skipped_existing_fingerprint += 1;
            // Keep a still-pending suggestion's title current, e.g. after a
            // person is named.
            let _ = repo.retitle_pending(&s.fingerprint, &s.title);
            continue;
        }
        match repo.insert(
            &s.kind,
            &s.title,
            &s.photo_ids,
            s.cover_photo_id,
            &s.fingerprint,
        ) {
            Ok(_id) => {
                tracing::info!("New {} suggestion: {}", s.kind, s.title);
                persisted.push(s);
                diag.persisted_new += 1;
            }
            Err(e) => {
                tracing::warn!("Failed to insert suggestion: {}", e);
            }
        }
    }

    // Waiting suggestions this run no longer finds (made under older rules,
    // or for photos since trashed or put in albums) are retired. Without
    // this they piled up: the same day offered three times, and trips home
    // detected before home could change over the years.
    if !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        if let Ok(pending) = repo.get_pending() {
            for p in pending {
                let ids = p.photo_ids();
                // Found again means much the same photos, not just a few of
                // them: a real two-day trip inside an old month-long "trip"
                // doesn't keep the month alive.
                let still_found = found.iter().any(|(kind, set, fp)| {
                    let shared = ids.iter().filter(|id| set.contains(id)).count();
                    *fp == p.fingerprint
                        || (*kind == p.kind && shared * 2 >= ids.len().max(set.len()).max(1))
                });
                if !still_found {
                    let _ = repo.delete_pending(p.id);
                }
            }
        }
    }

    // Cleanup old non-pending records (> 180 days)
    let _ = repo.cleanup_old(180);

    tracing::info!(
        "suggestions diagnostics: dated={}, with_city={}, home_city={:?}, trip_passed={}, event_passed={}, persisted={}, skipped_fp={}",
        diag.total_photos_with_date,
        diag.photos_with_city,
        diag.home_city,
        diag.trip_candidates_passed,
        diag.event_candidates_passed,
        diag.persisted_new,
        diag.skipped_existing_fingerprint
    );

    (persisted, diag)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::sync::atomic::AtomicBool;

    fn create_trip_test_schema(conn: &Connection) {
        conn.execute_batch(
            r#"
            CREATE TABLE photos (
                id INTEGER PRIMARY KEY,
                location_city TEXT,
                location_country TEXT,
                date_taken TEXT,
                gps_latitude REAL,
                gps_longitude REAL,
                is_trashed BOOLEAN DEFAULT FALSE
            );
            "#,
        )
        .unwrap();
    }

    #[test]
    fn a_city_lived_in_for_a_year_is_home_that_year() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        // Two years in Vizag (the busiest city overall), then a year living
        // in Jabalpur with photos most weeks, and one real trip to Goa.
        let mut id = 0;
        let mut add = |city: &str, date: String| {
            id += 1;
            let (lat, lng) = match city {
                "Visakhapatnam" => (17.69, 83.22),
                "Jabalpur" => (23.18, 79.99),
                _ => (15.30, 74.12),
            };
            conn.execute(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size,
                    location_city, location_country, date_taken, gps_latitude, gps_longitude)
                 VALUES (?1, ?6, ?6, ?6, 1, ?2, 'India', ?3, ?4, ?5)",
                params![id, city, date, lat, lng, format!("{id}.jpg")],
            )
            .unwrap();
        };
        for year in [2022, 2023] {
            for week in 0..40 {
                add(
                    "Visakhapatnam",
                    format!(
                        "{year}-{:02}-{:02}T10:00:00",
                        1 + week / 4,
                        1 + (week % 4) * 7
                    ),
                );
            }
        }
        // Living there: a photo most days for half the year.
        let new_year = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        for day in 0..180 {
            let date = new_year + chrono::Duration::days(day);
            add("Jabalpur", format!("{}T10:00:00", date.format("%Y-%m-%d")));
        }
        for day in 0..4 {
            for shot in 0..5 {
                add("Goa", format!("2025-11-{:02}T1{shot}:00:00", 10 + day));
            }
        }
        let suggestions = detect_trips(&conn, None);
        let titles: Vec<&str> = suggestions.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(suggestions.len(), 1, "{titles:?}");
        assert!(titles[0].contains("Goa"), "{titles:?}");
    }

    #[test]
    fn suggestions_that_repeat_an_album_or_each_other_are_hidden() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE photos (id INTEGER PRIMARY KEY, is_trashed BOOLEAN DEFAULT FALSE);
             CREATE TABLE album_photos (album_id INTEGER, photo_id INTEGER);",
        )
        .unwrap();
        for id in 1..=40 {
            conn.execute("INSERT INTO photos (id) VALUES (?1)", [id])
                .unwrap();
        }
        for id in 1..=10 {
            conn.execute("INSERT INTO album_photos VALUES (1, ?1)", [id])
                .unwrap();
        }
        let already_an_album: Vec<i64> = (1..=10).collect();
        let afternoon: Vec<i64> = (20..=30).collect();
        let same_day: Vec<i64> = (18..=32).collect();
        let another_day: Vec<i64> = (33..=40).collect();
        let list = [
            (100, already_an_album.as_slice()),
            (101, afternoon.as_slice()),
            (102, same_day.as_slice()),
            (103, another_day.as_slice()),
        ];
        let hidden = repeated_suggestions(&conn, &list).unwrap();
        assert_eq!(hidden, HashSet::from([100, 102]));
    }

    #[test]
    fn detect_trips_tolerates_missing_album_photos_table() {
        let conn = Connection::open_in_memory().unwrap();
        create_trip_test_schema(&conn);
        conn.execute_batch(
            r#"
            INSERT INTO photos
                (id, location_city, location_country, date_taken, gps_latitude, gps_longitude, is_trashed)
            VALUES
                (1, 'Goa', 'India', '2024-01-01T10:00:00Z', 15.2993, 74.1240, FALSE),
                (2, 'Goa', 'India', '2024-01-02T10:00:00Z', 15.2993, 74.1240, FALSE),
                (3, 'Goa', 'India', '2024-01-03T10:00:00Z', 15.2993, 74.1240, FALSE);
            "#,
        )
        .unwrap();

        let suggestions = detect_trips(&conn, None);
        assert!(suggestions.is_empty());
    }

    #[test]
    fn detect_trips_does_not_merge_same_city_name_across_countries() {
        let conn = Connection::open_in_memory().unwrap();
        create_trip_test_schema(&conn);
        let mut id = 1;
        for country in ["Canada", "United Kingdom"] {
            for day in 1..=4 {
                for shot in 0..2 {
                    conn.execute(
                        r#"INSERT INTO photos
                           (id, location_city, location_country, date_taken, gps_latitude, gps_longitude, is_trashed)
                           VALUES (?1, 'London', ?2, ?3, 51.5, -0.1, FALSE)"#,
                        params![
                            id,
                            country,
                            format!("2024-01-{day:02}T10:00:{shot:02}Z")
                        ],
                    )
                    .unwrap();
                    id += 1;
                }
            }
        }
        for week in 1..=20 {
            let date = NaiveDate::from_ymd_opt(2023, 1, 1)
                .unwrap()
                .checked_add_days(chrono::Days::new((week - 1) * 7))
                .unwrap();
            conn.execute(
                "INSERT INTO photos (id, date_taken, is_trashed) VALUES (?1, ?2, FALSE)",
                params![id, format!("{date}T00:00:00Z")],
            )
            .unwrap();
            id += 1;
        }

        let suggestions = detect_trips(&conn, None);
        assert!(suggestions.is_empty());
    }

    #[test]
    fn detect_trips_keeps_multiple_stops_and_unlocated_photos_in_one_journey() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        let stops = [
            ("Jaipur", 1_u32, 4_u32, 26.9124, 75.7873),
            ("Jodhpur", 5, 8, 26.2389, 73.0243),
            ("Udaipur", 9, 12, 24.5854, 73.7125),
        ];
        let mut id = 1_i64;
        for (city, first_day, last_day, lat, lng) in stops {
            for day in first_day..=last_day {
                for shot in 0..2 {
                    conn.execute(
                        r#"INSERT INTO photos
                           (id, file_path, file_name, file_hash, file_size, date_taken,
                            gps_latitude, gps_longitude, location_city, location_country)
                           VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, 'India')"#,
                        params![
                            id,
                            format!("{id}.jpg"),
                            format!("{id}.jpg"),
                            format!("hash-{id}"),
                            format!("2024-03-{day:02}T10:00:{shot:02}Z"),
                            lat,
                            lng,
                            city,
                        ],
                    )
                    .unwrap();
                    id += 1;
                }
            }
        }
        let unlocated_id = id;
        conn.execute(
            r#"INSERT INTO photos
               (id, file_path, file_name, file_hash, file_size, date_taken)
               VALUES (?1, ?2, ?3, ?4, 1, '2024-03-06T20:00:00Z')"#,
            params![
                unlocated_id,
                format!("{unlocated_id}.jpg"),
                format!("{unlocated_id}.jpg"),
                format!("hash-{unlocated_id}")
            ],
        )
        .unwrap();

        let home = ("Delhi".to_string(), "India".to_string(), 28.6139, 77.2090);
        let suggestions = detect_trips(&conn, Some(&home));

        assert_eq!(suggestions.len(), 1);
        let trip = &suggestions[0];
        assert!(trip
            .title
            .starts_with("Jaipur, Jodhpur and Udaipur  ·  Mar 1 – 12, 2024"));
        assert!(trip.photo_ids.contains(&unlocated_id));
        assert_eq!(trip.photo_ids.len(), 25);
    }

    #[test]
    fn suggestion_detection_skips_short_malformed_dates() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE photos (
                id INTEGER PRIMARY KEY,
                location_city TEXT,
                location_country TEXT,
                date_taken TEXT,
                gps_latitude REAL,
                gps_longitude REAL,
                is_trashed BOOLEAN DEFAULT FALSE
            );
            CREATE TABLE album_suggestions (
                id INTEGER PRIMARY KEY,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                photo_ids_json TEXT NOT NULL,
                cover_photo_id INTEGER,
                fingerprint TEXT NOT NULL,
                status TEXT NOT NULL,
                seen_count INTEGER NOT NULL DEFAULT 0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            "#,
        )
        .unwrap();
        for id in 1..=22 {
            conn.execute(
                r#"INSERT INTO photos
                   (id, location_city, location_country, date_taken, gps_latitude, gps_longitude, is_trashed)
                   VALUES (?1, 'Goa', 'India', 'bad', 15.2993, 74.1240, FALSE)"#,
                params![id],
            )
            .unwrap();
        }

        let (suggestions, _diag) = detect_suggestions_with_diagnostics_cancel(&conn, None, None);
        assert!(suggestions.is_empty());
    }

    #[test]
    fn a_changed_version_of_a_moment_counts_as_the_same_moment() {
        let dismissed: HashSet<i64> = (1..=20).collect();
        // One photo more, one photo less: still the trip the user said no to.
        assert!(overlaps(&dismissed, &(1..=21).collect::<Vec<_>>()));
        assert!(overlaps(&dismissed, &(2..=20).collect::<Vec<_>>()));
        // A different weekend that shares a couple of photos is not.
        assert!(!overlaps(&dismissed, &(19..=40).collect::<Vec<_>>()));
    }

    #[test]
    fn dismissals_outlive_cleanup() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        let repo = AlbumSuggestionRepo::new(&conn);
        let dismissed = repo.insert("trip", "Goa", &[1, 2], None, "a").unwrap();
        let accepted = repo.insert("trip", "Pune", &[3, 4], None, "b").unwrap();
        repo.dismiss(dismissed).unwrap();
        repo.accept(accepted).unwrap();
        conn.execute("UPDATE album_suggestions SET created_at = '2000-01-01'", [])
            .unwrap();
        assert_eq!(repo.cleanup_old(180).unwrap(), 1);
        assert_eq!(repo.get_all_fingerprints().unwrap(), vec!["a".to_string()]);
    }

    #[test]
    fn suggestions_no_longer_found_are_retired_but_dismissals_stay() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        // Everyday photos at home: nothing to suggest.
        for id in 1..=30 {
            conn.execute(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, date_taken,
                    gps_latitude, gps_longitude, location_city, location_country)
                 VALUES (?1, ?2, ?2, ?2, 1, ?3, 23.18, 79.99, 'Jabalpur', 'India')",
                params![
                    id,
                    format!("{id}.jpg"),
                    format!("2025-03-{:02}T10:00:00", 1 + id % 28)
                ],
            )
            .unwrap();
        }
        let repo = AlbumSuggestionRepo::new(&conn);
        let stale = repo
            .insert("trip", "Time away in Jabalpur", &[1, 2, 3], None, "old")
            .unwrap();
        let dismissed = repo
            .insert("trip", "Somewhere", &[4, 5, 6], None, "no")
            .unwrap();
        repo.dismiss(dismissed).unwrap();

        let cancel = AtomicBool::new(true);
        detect_suggestions_with_diagnostics_cancel(&conn, None, Some(&cancel));
        assert_eq!(
            repo.get_pending().unwrap().len(),
            1,
            "a stopped run changes nothing"
        );

        detect_suggestions_with_diagnostics_cancel(&conn, None, None);
        assert!(repo.get_pending().unwrap().iter().all(|p| p.id != stale));
        let mut fps = repo.get_all_fingerprints().unwrap();
        fps.sort();
        assert!(fps.contains(&"no".to_string()), "{fps:?}");
    }

    #[test]
    fn haversine_uses_shortest_path_across_date_line() {
        assert!(haversine_km(0.0, 179.9, 0.0, -179.9) < 25.0);
    }

    #[test]
    fn cancelled_detection_persists_no_suggestions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE photos (
                id INTEGER PRIMARY KEY,
                location_city TEXT,
                location_country TEXT,
                date_taken TEXT,
                gps_latitude REAL,
                gps_longitude REAL,
                is_trashed BOOLEAN DEFAULT FALSE
            );
            CREATE TABLE album_suggestions (
                id INTEGER PRIMARY KEY,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                photo_ids_json TEXT NOT NULL,
                cover_photo_id INTEGER,
                fingerprint TEXT NOT NULL,
                status TEXT NOT NULL,
                seen_count INTEGER NOT NULL DEFAULT 0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO photos
                (id, location_city, location_country, date_taken, gps_latitude, gps_longitude, is_trashed)
            VALUES
                (1, 'Goa', 'India', '2024-01-01T10:00:00Z', 15.2993, 74.1240, FALSE),
                (2, 'Goa', 'India', '2024-01-02T10:00:00Z', 15.2993, 74.1240, FALSE);
            "#,
        )
        .unwrap();

        let cancel = AtomicBool::new(true);
        let (suggestions, _diag) =
            detect_suggestions_with_diagnostics_cancel(&conn, None, Some(&cancel));
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM album_suggestions", [], |row| {
                row.get(0)
            })
            .unwrap();

        assert!(suggestions.is_empty());
        assert_eq!(count, 0);
    }
}
