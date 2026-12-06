//! Insights Dashboard — compute aggregate statistics from the photo library.
//!
//! `compute()` runs ~12 SQL queries against the photos/faces/albums tables
//! and returns an `InsightsData` struct with everything the view needs.

use std::collections::HashMap;

use rusqlite::{params, Connection, Result as SqliteResult};

/// A person stat row for the top-people section.
#[derive(Debug, Clone)]
pub struct PersonStat {
    pub cluster_id: i64,
    pub name: String,
    pub photo_count: i64,
    /// Representative face ID (used to locate the face crop thumbnail).
    pub face_id: Option<i64>,
    /// Resolved absolute path to the face crop image (populated post-query).
    pub face_crop_path: Option<String>,
}

/// A location stat row for the top-locations section.
#[derive(Debug, Clone)]
pub struct LocationStat {
    pub city: String,
    pub country: String,
    pub photo_count: i64,
}

/// A country stat row for the top-countries section.
#[derive(Debug, Clone)]
pub struct CountryStat {
    pub country: String,
    pub photo_count: i64,
}

/// A camera stat row for the camera-breakdown section.
#[derive(Debug, Clone)]
pub struct CameraStat {
    pub camera: String,
    pub photo_count: i64,
}

/// All data needed by the Insights dashboard view. Boxed in the message
/// because it is large.
#[derive(Debug, Clone)]
pub struct InsightsData {
    pub total_photos: i64,
    pub date_range_start: Option<String>,
    pub date_range_end: Option<String>,
    pub people_count: i64,
    pub album_count: i64,
    pub country_count: i64,
    pub city_count: i64,
    /// How many photos in scope have GPS coordinates. Lets the view tell
    /// "no GPS data yet" apart from "GPS data but no geocoder result".
    pub photos_with_gps: i64,
    pub hero_photo_id: Option<i64>,
    pub hero_thumbnail_path: Option<String>,
    /// Day-level photo counts for the heatmap: "YYYY-MM-DD" -> count.
    pub heatmap: HashMap<String, i64>,
    /// The year the heatmap covers.
    pub heatmap_year: i32,
    /// Month-level counts for every year in the library: "YYYY-MM" -> count.
    /// Not filtered by `year` — the share card shows the whole library, not
    /// one year's days, so this is always all-time.
    pub months_by_year: HashMap<String, i64>,
    /// Monthly photo counts (index 0 = January, 11 = December).
    pub monthly_counts: [i64; 12],
    pub top_people: Vec<PersonStat>,
    pub top_locations: Vec<LocationStat>,
    pub top_countries: Vec<CountryStat>,
    pub top_cameras: Vec<CameraStat>,
    /// Distinct years present in the library (descending).
    pub available_years: Vec<i32>,
}

/// Build a year filter clause. When `year` is Some, returns
/// `" AND strftime('%Y', date_taken) = 'YYYY'"`. Otherwise empty.
fn year_clause(year: Option<i32>) -> String {
    match year {
        Some(y) => format!(" AND strftime('%Y', date_taken) = '{}'", y),
        None => String::new(),
    }
}

fn normalized_datetime_sql(column: &str) -> String {
    format!(
        "CASE WHEN instr({0}, 'T') > 0 THEN replace(substr({0}, 1, 19), 'T', ' ') ELSE substr({0}, 1, 19) END",
        column
    )
}

/// Compute all insights data. Designed to run inside `spawn_blocking`.
pub fn compute(conn: &Connection, year: Option<i32>) -> SqliteResult<InsightsData> {
    let _legacy = year_clause(year);
    let dt = normalized_datetime_sql("date_taken");
    let yc = match year {
        Some(y) => format!(" AND strftime('%Y', {}) = '{}'", dt, y),
        None => String::new(),
    };

    // 1+2. Total photos + min/max date — collapsed into a single
    // SELECT. Three round-trips → one. The aggregations all share
    // the same FROM / WHERE so SQLite can do them in one scan.
    let (total_photos, date_range_start, date_range_end): (i64, Option<String>, Option<String>) =
        conn.query_row(
            &format!(
                "SELECT COUNT(*),
                        MIN(CASE WHEN date_taken IS NOT NULL THEN {dt} END),
                        MAX(CASE WHEN date_taken IS NOT NULL THEN {dt} END)
                 FROM photos
                 WHERE is_trashed = FALSE{yc}",
                dt = dt,
                yc = yc
            ),
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;

    // 3. People count: people Smriti knows (named, or seen on three
    // different days) with photos in scope. Counting only named people said
    // "0 people" to everyone who hadn't named anyone yet.
    let people_count: i64 = conn.query_row(
        &format!(
            "WITH {known}
             SELECT COUNT(DISTINCT fc.id)
             FROM face_clusters fc
             JOIN faces f ON f.cluster_id = fc.id
             JOIN photos p ON p.id = f.photo_id
             WHERE fc.id IN (SELECT cluster_id FROM known)
               AND p.is_trashed = FALSE{}",
            yc.replace(&dt, &normalized_datetime_sql("p.date_taken")),
            known = crate::services::album_suggestions::KNOWN_PEOPLE_CTE,
        ),
        [],
        |row| row.get(0),
    )?;

    // 4. Album count — distinct albums that have photos in scope
    let album_count: i64 = conn.query_row(
        &format!(
            "SELECT COUNT(DISTINCT a.id)
             FROM albums a
             JOIN album_photos ap ON ap.album_id = a.id
             JOIN photos p ON p.id = ap.photo_id
             WHERE p.is_trashed = FALSE{}",
            yc.replace(&dt, &normalized_datetime_sql("p.date_taken"))
        ),
        [],
        |row| row.get(0),
    )?;

    // 5. Country + city counts + GPS-tagged count (one query, three aggs).
    let (country_count, city_count, photos_with_gps): (i64, i64, i64) = conn.query_row(
        &format!(
            "SELECT
                COUNT(DISTINCT CASE WHEN location_country IS NOT NULL AND location_country != ''
                                    THEN location_country END),
                COUNT(DISTINCT CASE WHEN location_city IS NOT NULL AND location_city != ''
                                    THEN location_city || char(31) || COALESCE(location_country, '') END),
                SUM(CASE WHEN gps_latitude IS NOT NULL AND gps_longitude IS NOT NULL THEN 1 ELSE 0 END)
             FROM photos
             WHERE is_trashed = FALSE{}",
            yc
        ),
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, Option<i64>>(2)?.unwrap_or(0))),
    )?;

    // 6. Hero photo — prefer photos with faces, landscape orientation, newest
    let hero_photo_id: Option<i64> = conn
        .query_row(
            &format!(
                "SELECT p.id
                 FROM photos p
                 LEFT JOIN faces f ON f.photo_id = p.id
                 WHERE p.is_trashed = FALSE
                   AND p.thumbnail_path IS NOT NULL{}
                 GROUP BY p.id
                 ORDER BY (COUNT(f.id) > 0) DESC,
                          (COALESCE(p.width, 0) > COALESCE(p.height, 0)) DESC,
                           CASE WHEN instr(p.date_taken, 'T') > 0 THEN replace(substr(p.date_taken, 1, 19), 'T', ' ') ELSE substr(p.date_taken, 1, 19) END DESC
                  LIMIT 1",
                yc
            ),
            [],
            |row| row.get(0),
        )
        .ok();

    // Determine heatmap year: if a specific year is selected, use it;
    // otherwise use the most recent year with photos.
    let heatmap_year: i32 = if let Some(y) = year {
        y
    } else {
        conn.query_row(
            "SELECT CAST(strftime('%Y', MAX(CASE WHEN instr(date_taken, 'T') > 0 THEN replace(substr(date_taken, 1, 19), 'T', ' ') ELSE substr(date_taken, 1, 19) END)) AS INTEGER)
             FROM photos
             WHERE is_trashed = FALSE AND date_taken IS NOT NULL",
            [],
            |row| row.get::<_, Option<i32>>(0),
        )
        .ok()
        .flatten()
        .unwrap_or(chrono::Local::now().date_naive().year())
    };

    // 7. Heatmap day counts for the selected year
    let mut heatmap = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT DATE(CASE WHEN instr(date_taken, 'T') > 0 THEN replace(substr(date_taken, 1, 19), 'T', ' ') ELSE substr(date_taken, 1, 19) END) AS d, COUNT(*) AS c
             FROM photos
             WHERE is_trashed = FALSE
               AND date_taken IS NOT NULL
                AND strftime('%Y', CASE WHEN instr(date_taken, 'T') > 0 THEN replace(substr(date_taken, 1, 19), 'T', ' ') ELSE substr(date_taken, 1, 19) END) = ?1
              GROUP BY d",
        )?;
        let rows = stmt.query_map(params![heatmap_year.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for (day, count) in rows.flatten() {
            heatmap.insert(day, count);
        }
    }

    // 8. Monthly counts (for the selected year if any, otherwise all time)
    let mut monthly_counts = [0i64; 12];
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT CAST(strftime('%m', CASE WHEN instr(date_taken, 'T') > 0 THEN replace(substr(date_taken, 1, 19), 'T', ' ') ELSE substr(date_taken, 1, 19) END) AS INTEGER) AS m, COUNT(*) AS c
             FROM photos
             WHERE is_trashed = FALSE
               AND date_taken IS NOT NULL{}
             GROUP BY m",
            yc
        ))?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i32>(0)?, row.get::<_, i64>(1)?)))?;
        for (month, count) in rows.flatten() {
            if (1..=12).contains(&month) {
                monthly_counts[(month - 1) as usize] = count;
            }
        }
    }

    // 9. Top 5 people (named clusters only, by photo count)
    let mut top_people = Vec::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT fc.id, fc.name, COUNT(DISTINCT f.photo_id) AS cnt, fc.representative_face_id
             FROM face_clusters fc
             JOIN faces f ON f.cluster_id = fc.id
             JOIN photos p ON p.id = f.photo_id
             WHERE fc.name IS NOT NULL
               AND p.is_trashed = FALSE{}
             GROUP BY fc.id
             ORDER BY cnt DESC
             LIMIT 10",
            yc.replace(&dt, &normalized_datetime_sql("p.date_taken"))
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok(PersonStat {
                cluster_id: row.get(0)?,
                name: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                photo_count: row.get(2)?,
                face_id: row.get(3)?,
                face_crop_path: None, // resolved later
            })
        })?;
        for stat in rows.flatten() {
            top_people.push(stat);
        }
    }

    // 10. Cities by photo count. Every one, so "Show all" matches the
    // city count above it (a cap of 30 read "37 cities ... Show all 30").
    let mut top_locations = Vec::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT location_city, location_country, COUNT(*) AS cnt
             FROM photos
             WHERE is_trashed = FALSE
               AND location_city IS NOT NULL
               AND location_city != ''{}
             GROUP BY location_city, location_country
             ORDER BY cnt DESC
             LIMIT 500",
            yc
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok(LocationStat {
                city: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                country: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                photo_count: row.get(2)?,
            })
        })?;
        for stat in rows.flatten() {
            top_locations.push(stat);
        }
    }

    // 10b. Top countries (by photo count). Separate aggregation so a
    // country with photos spread across many cities still surfaces.
    let mut top_countries = Vec::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT location_country, COUNT(*) AS cnt
             FROM photos
             WHERE is_trashed = FALSE
               AND location_country IS NOT NULL
               AND location_country != ''{}
             GROUP BY location_country
             ORDER BY cnt DESC
             LIMIT 20",
            yc
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok(CountryStat {
                country: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                photo_count: row.get(1)?,
            })
        })?;
        for stat in rows.flatten() {
            top_countries.push(stat);
        }
    }

    // 11. Top cameras. Group raw EXIF make/model first, then collapse
    // known codenames into user-facing names.
    let mut top_cameras = Vec::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT NULLIF(TRIM(camera_make), '') AS make,
                    NULLIF(TRIM(camera_model), '') AS model,
                    COUNT(*) AS cnt
             FROM photos
             WHERE is_trashed = FALSE
               AND (NULLIF(TRIM(camera_make), '') IS NOT NULL
                    OR NULLIF(TRIM(camera_model), '') IS NOT NULL){}
             GROUP BY make, model
             ORDER BY cnt DESC
             LIMIT 100",
            yc
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut grouped: HashMap<String, i64> = HashMap::new();
        for (make, model, count) in rows.flatten() {
            if let Some(name) = crate::services::camera_names::friendly_camera_name(
                make.as_deref(),
                model.as_deref(),
            ) {
                *grouped.entry(name).or_insert(0) += count;
            }
        }
        let mut cameras: Vec<CameraStat> = grouped
            .into_iter()
            .map(|(camera, photo_count)| CameraStat {
                camera,
                photo_count,
            })
            .collect();
        cameras.sort_by(|a, b| {
            b.photo_count
                .cmp(&a.photo_count)
                .then(a.camera.cmp(&b.camera))
        });
        top_cameras.extend(cameras.into_iter().take(3));
    }

    // 8b. Month counts for every year. One grouped scan; the card needs the
    // whole library's shape, not a single year.
    let mut months_by_year = HashMap::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT strftime('%Y-%m', {dt}) AS ym, COUNT(*) AS c
             FROM photos
             WHERE is_trashed = FALSE
               AND date_taken IS NOT NULL
             GROUP BY ym"
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for (month, count) in rows.flatten() {
            months_by_year.insert(month, count);
        }
    }

    // 12. Available years (descending)
    let mut available_years = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT CAST(strftime('%Y', CASE WHEN instr(date_taken, 'T') > 0 THEN replace(substr(date_taken, 1, 19), 'T', ' ') ELSE substr(date_taken, 1, 19) END) AS INTEGER) AS y
             FROM photos
             WHERE is_trashed = FALSE AND date_taken IS NOT NULL
             ORDER BY y DESC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, i32>(0))?;
        for y in rows.flatten() {
            available_years.push(y);
        }
    }

    Ok(InsightsData {
        total_photos,
        date_range_start,
        date_range_end,
        people_count,
        album_count,
        country_count,
        city_count,
        photos_with_gps,
        hero_photo_id,
        hero_thumbnail_path: None, // resolved by the loader
        heatmap,
        heatmap_year,
        months_by_year,
        monthly_counts,
        top_people,
        top_locations,
        top_countries,
        top_cameras,
        available_years,
    })
}

/// Cheap threshold probe for milestone checks.
///
/// `compute` runs roughly a dozen grouped scans; milestones only need
/// five counters, so the store can probe first and pay for the full
/// aggregation only when a threshold is actually crossed.
#[derive(Debug, Clone)]
pub struct MilestoneProbe {
    pub total_photos: i64,
    pub first_year: Option<i64>,
    pub last_year: Option<i64>,
    pub people_count: i64,
    pub city_count: i64,
}

pub fn compute_milestone_probe(conn: &Connection) -> SqliteResult<MilestoneProbe> {
    let total_photos: i64 = conn.query_row(
        "SELECT COUNT(*) FROM photos WHERE is_trashed = FALSE",
        [],
        |row| row.get(0),
    )?;
    let (first_date, last_date): (Option<String>, Option<String>) = conn.query_row(
        "SELECT MIN(date_taken), MAX(date_taken)
         FROM photos
         WHERE is_trashed = FALSE AND date_taken IS NOT NULL",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let year_of =
        |value: Option<String>| -> Option<i64> { value.and_then(|s| s.get(0..4)?.parse().ok()) };
    let people_count: i64 = conn.query_row(
        &format!(
            "WITH {known}
             SELECT COUNT(DISTINCT fc.id)
             FROM face_clusters fc
             JOIN faces f ON f.cluster_id = fc.id
             JOIN photos p ON p.id = f.photo_id
             WHERE fc.id IN (SELECT cluster_id FROM known)
               AND p.is_trashed = FALSE",
            known = crate::services::album_suggestions::KNOWN_PEOPLE_CTE,
        ),
        [],
        |row| row.get(0),
    )?;
    let city_count: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT CASE WHEN location_city IS NOT NULL AND location_city != ''
                    THEN location_city || char(31) || COALESCE(location_country, '') END)
         FROM photos
         WHERE is_trashed = FALSE",
        [],
        |row| row.get(0),
    )?;
    Ok(MilestoneProbe {
        total_photos,
        first_year: year_of(first_date),
        last_year: year_of(last_date),
        people_count,
        city_count,
    })
}

use chrono::Datelike;

#[cfg(test)]
mod tests {
    use super::compute;
    use crate::db::create_schema;
    use rusqlite::Connection;

    #[test]
    fn top_locations_keep_same_city_in_different_countries_separate() {
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO photos
                (id, file_path, file_name, file_hash, file_size, date_taken, location_city, location_country, is_trashed)
             VALUES
                (1, 'a.jpg', 'a.jpg', 'hash-a', 10, '2026-01-02T00:00:00Z', 'Springfield', 'USA', 0),
                (2, 'b.jpg', 'b.jpg', 'hash-b', 10, '2026-01-01T00:00:00Z', 'Springfield', 'Canada', 0)",
            [],
        )
        .unwrap();

        let data = compute(&conn, None).unwrap();
        assert_eq!(data.city_count, 2);
        let springfields = data
            .top_locations
            .iter()
            .filter(|location| location.city == "Springfield")
            .collect::<Vec<_>>();

        assert_eq!(springfields.len(), 2);
        assert!(springfields
            .iter()
            .any(|location| location.country == "USA"));
        assert!(springfields
            .iter()
            .any(|location| location.country == "Canada"));
    }
}
