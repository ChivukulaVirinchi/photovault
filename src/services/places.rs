//! Place names for journeys, country by country.
//!
//! The bundled GeoNames database has only towns of 1,000 people or more,
//! so a mountain pass, a lake or a village up a valley goes unnamed. For
//! each country the library has photos in, the full GeoNames file for that
//! country is downloaded once from `download.geonames.org` (the request
//! names only the country) and the places worth naming a photo after are
//! kept in `places.db`, beside the bundled database, which stays untouched.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags};

use crate::services::album_suggestions::haversine_km;
use crate::services::geocoding::{longitude_ranges, GeocodingService};

/// Where the per-country files come from.
const SOURCE: &str = "https://download.geonames.org/export/dump";
/// The largest country file is a few hundred MB; anything bigger is wrong.
const MAX_DOWNLOAD_BYTES: u64 = 800 * 1024 * 1024;
/// A country counts once at least this many photos were taken in it.
pub const MIN_PHOTOS: usize = 5;
/// Rows written per transaction while building.
const BATCH: usize = 20_000;

/// Things worth naming a photo after that aren't towns: where people go
/// to look at something. Feature codes are unique across GeoNames classes.
const LANDMARKS: &[&str] = &[
    // Mountains and the land.
    "PASS", "PK", "PKS", "MT", "MTS", "VLC", "CNYN", "GRGE", "CAPE", "BCH", "BCHS", "ISL", "CAVE",
    // Water.
    "LK", "LKS", "LKN", "GLCR", "RSV", "WTRF", "WTRFS", "HSP", "HSPS", "LGN", "BAY", "FJD",
    // Built and sacred.
    "TMPL", "MNST", "SHRN", "PGDA", "CSTL", "FT", "PAL", "RUIN", "ANS", "HSTS", "OBPT", "LTHSE",
    "DAM",
];

/// Populated places that aren't somewhere to be: parts of a town, and
/// places abandoned, destroyed or only historical.
const NOT_PLACES: &[&str] = &["PPLX", "PPLH", "PPLQ", "PPLW", "PPLCH", "PPLCD"];

/// One place kept from a country file.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub id: i64,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub feature_code: String,
    pub country_code: String,
    pub population: i64,
    pub landmark: bool,
}

/// A row of a GeoNames country file, if it's a place worth keeping.
/// Columns: geonameid, name, asciiname, alternatenames, latitude,
/// longitude, feature class, feature code, country code, cc2,
/// admin1..admin4, population, elevation, dem, timezone, modified.
pub fn parse_line(line: &str) -> Option<Place> {
    let f: Vec<&str> = line.split('\t').collect();
    if f.len() < 15 {
        return None;
    }
    let (class, code) = (f[6], f[7]);
    let landmark = match class {
        "P" if !NOT_PLACES.contains(&code) => false,
        "T" | "H" | "S" if LANDMARKS.contains(&code) => true,
        _ => return None,
    };
    let name = if f[2].trim().is_empty() { f[1] } else { f[2] }.trim();
    let lat: f64 = f[4].parse().ok()?;
    let lon: f64 = f[5].parse().ok()?;
    if name.is_empty() || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    Some(Place {
        id: f[0].parse().ok()?,
        name: name.to_string(),
        lat,
        lon,
        feature_code: code.to_string(),
        country_code: f[8].to_string(),
        population: f[14].parse().unwrap_or(0),
        landmark,
    })
}

/// `places.db`: in the per-user asset folder where the bundled database is
/// installed (or `$SMRITI_ASSET_DIR`), which the app can always write.
pub fn places_db_path() -> PathBuf {
    std::env::var_os("SMRITI_ASSET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(crate::bootstrap::default_asset_install_dir)
        .join("data")
        .join("places.db")
}

/// A country code as GeoNames names its files: two capital letters.
pub fn valid_country(code: &str) -> bool {
    code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase())
}

fn create_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS places (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            latitude REAL NOT NULL,
            longitude REAL NOT NULL,
            feature_code TEXT NOT NULL,
            country_code TEXT NOT NULL,
            population INTEGER NOT NULL,
            landmark INTEGER NOT NULL
        );
        CREATE VIRTUAL TABLE IF NOT EXISTS places_rtree
            USING rtree(id, min_lat, max_lat, min_lon, max_lon);
        CREATE TABLE IF NOT EXISTS countries (
            code TEXT PRIMARY KEY,
            installed_at INTEGER NOT NULL,
            places INTEGER NOT NULL
        );
        "#,
    )
}

/// Replace one country's places in `conn` with the rows read from a
/// GeoNames country file. Streams, committing in batches; returns how
/// many places were kept. The country row is written last, so a country
/// only counts as installed once all of it is in.
pub fn load_country<R: BufRead>(conn: &Connection, code: &str, rows: R) -> Result<usize, String> {
    create_schema(conn).map_err(|e| format!("places schema: {e}"))?;
    let err = |e: rusqlite::Error| format!("places: {e}");
    conn.execute("DELETE FROM countries WHERE code = ?1", [code])
        .map_err(err)?;
    conn.execute(
        "DELETE FROM places_rtree WHERE id IN (SELECT id FROM places WHERE country_code = ?1)",
        [code],
    )
    .map_err(err)?;
    conn.execute("DELETE FROM places WHERE country_code = ?1", [code])
        .map_err(err)?;

    let mut kept = 0usize;
    let mut in_batch = 0usize;
    conn.execute_batch("BEGIN").map_err(err)?;
    let result = (|| -> Result<(), String> {
        let mut place = conn
            .prepare(
                "INSERT OR IGNORE INTO places
                   (id, name, latitude, longitude, feature_code, country_code, population, landmark)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(err)?;
        let mut tree = conn
            .prepare("INSERT INTO places_rtree VALUES (?1, ?2, ?2, ?3, ?3)")
            .map_err(err)?;
        for line in rows.lines() {
            let line = line.map_err(|e| format!("reading {code} places: {e}"))?;
            let Some(p) = parse_line(&line) else { continue };
            let cc = if p.country_code.is_empty() {
                code
            } else {
                &p.country_code
            };
            let added = place
                .execute(params![
                    p.id,
                    p.name,
                    p.lat,
                    p.lon,
                    p.feature_code,
                    cc,
                    p.population,
                    p.landmark
                ])
                .map_err(err)?;
            if added == 1 {
                tree.execute(params![p.id, p.lat, p.lon]).map_err(err)?;
                kept += 1;
                in_batch += 1;
            }
            if in_batch >= BATCH {
                conn.execute_batch("COMMIT; BEGIN").map_err(err)?;
                in_batch = 0;
            }
        }
        conn.execute(
            "INSERT INTO countries (code, installed_at, places) VALUES (?1, ?2, ?3)",
            params![code, chrono::Utc::now().timestamp(), kept as i64],
        )
        .map_err(err)?;
        Ok(())
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT").map_err(err)?,
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    Ok(kept)
}

/// Add one country from its GeoNames zip (`IN.zip` holds `IN.txt`) to
/// the places database at `db`. Builds a copy beside it and swaps it in,
/// so the live file is never half-written.
pub fn install_country_zip(db: &Path, code: &str, zip_path: &Path) -> Result<usize, String> {
    if !valid_country(code) {
        return Err(format!("not a country code: {code:?}"));
    }
    let dir = db.parent().ok_or("places.db has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let file = File::open(zip_path).map_err(|e| format!("opening {code}.zip: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("reading {code}.zip: {e}"))?;
    let entry = archive
        .by_name(&format!("{code}.txt"))
        .map_err(|e| format!("{code}.zip has no {code}.txt: {e}"))?;

    let temp = dir.join(format!("places.db.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    let built = (|| -> Result<usize, String> {
        if db.exists() {
            std::fs::copy(db, &temp).map_err(|e| format!("copying places.db: {e}"))?;
        }
        let conn = Connection::open(&temp).map_err(|e| format!("opening places: {e}"))?;
        let kept = load_country(&conn, code, BufReader::with_capacity(1 << 20, entry))?;
        conn.close()
            .map_err(|(_, e)| format!("closing places: {e}"))?;
        if !installed(&temp).iter().any(|c| c.code == code) {
            return Err(format!("{code} places failed to install"));
        }
        Ok(kept)
    })();
    let kept = match built {
        Ok(kept) => kept,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
    };
    // Someone reading the old file (a journey being named) holds it open
    // for a moment; on Windows that blocks the swap until they're done.
    let mut tries = 0;
    loop {
        match std::fs::rename(&temp, db) {
            Ok(()) => return Ok(kept),
            Err(_) if tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&temp);
                return Err(format!("replacing places.db: {e}"));
            }
        }
    }
}

/// Why a download didn't happen.
#[derive(Debug)]
pub enum DownloadError {
    /// No connection: try again later, and don't try other countries now.
    Offline(String),
    Failed(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Offline(e) => write!(f, "offline: {e}"),
            DownloadError::Failed(e) => f.write_str(e),
        }
    }
}

/// Download `{code}.zip` from GeoNames into `dir`. The request names only
/// the country. Blocking: call from a thread of its own.
pub fn download_country(code: &str, dir: &Path) -> Result<PathBuf, DownloadError> {
    if !valid_country(code) {
        return Err(DownloadError::Failed(format!(
            "not a country code: {code:?}"
        )));
    }
    let failed = DownloadError::Failed;
    std::fs::create_dir_all(dir).map_err(|e| failed(format!("creating {}: {e}", dir.display())))?;
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("smriti/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30 * 60))
        .build()
        .map_err(|e| failed(e.to_string()))?;
    let url = format!("{SOURCE}/{code}.zip");
    let response = client.get(&url).send().map_err(|e| {
        if e.is_connect() || e.is_timeout() {
            DownloadError::Offline(e.to_string())
        } else {
            failed(e.to_string())
        }
    })?;
    if !response.status().is_success() {
        return Err(failed(format!("{url}: {}", response.status())));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_DOWNLOAD_BYTES)
    {
        return Err(failed(format!("{url} is too large")));
    }
    let part = dir.join(format!("places-{code}.zip.part"));
    let written = (|| -> Result<u64, String> {
        let mut out = File::create(&part).map_err(|e| e.to_string())?;
        let n = std::io::copy(&mut response.take(MAX_DOWNLOAD_BYTES + 1), &mut out)
            .map_err(|e| format!("downloading {code}.zip: {e}"))?;
        out.flush().map_err(|e| e.to_string())?;
        Ok(n)
    })();
    match written {
        Ok(n) if n > 0 && n <= MAX_DOWNLOAD_BYTES => Ok(part),
        Ok(_) => {
            let _ = std::fs::remove_file(&part);
            Err(failed(format!("{url}: empty or too large")))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(failed(e))
        }
    }
}

/// Download one country and add it to `places.db` at `db`.
pub fn fetch_country(db: &Path, code: &str) -> Result<usize, DownloadError> {
    let dir = db
        .parent()
        .ok_or_else(|| DownloadError::Failed("places.db has no folder".into()))?;
    let zip = download_country(code, dir)?;
    let result = install_country_zip(db, code, &zip).map_err(DownloadError::Failed);
    let _ = std::fs::remove_file(&zip);
    result
}

/// A country whose places are installed.
#[derive(Debug, Clone)]
pub struct Installed {
    pub code: String,
    pub places: i64,
}

/// The countries in the places database at `db`.
pub fn installed(db: &Path) -> Vec<Installed> {
    let Ok(conn) = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT code, places FROM countries ORDER BY code") else {
        return Vec::new();
    };
    stmt.query_map([], |r| {
        Ok(Installed {
            code: r.get(0)?,
            places: r.get(1)?,
        })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

/// The countries the library's photos were taken in, with how many
/// photos, most first; only those with at least [`MIN_PHOTOS`]. Photos
/// are grouped into cells about 20 km across, and each cell's country is
/// the country of the nearest town in the bundled database.
pub fn countries_with_photos(library: &Connection, geo: &GeocodingService) -> Vec<(String, usize)> {
    let Ok(mut stmt) = library.prepare(
        "SELECT AVG(gps_latitude), AVG(gps_longitude), COUNT(*) FROM photos
          WHERE is_trashed = FALSE
            AND gps_latitude IS NOT NULL AND gps_longitude IS NOT NULL
            AND NOT (ABS(gps_latitude) < 0.001 AND ABS(gps_longitude) < 0.001)
          GROUP BY ROUND(gps_latitude * 5), ROUND(gps_longitude * 5)",
    ) else {
        return Vec::new();
    };
    let cells: Vec<(f64, f64, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();
    let mut counts: std::collections::HashMap<String, usize> = Default::default();
    for (lat, lon, n) in cells {
        if let Some(code) = geo.country_code_at(lat, lon) {
            *counts.entry(code).or_default() += n as usize;
        }
    }
    let mut out: Vec<(String, usize)> = counts
        .into_iter()
        .filter(|(code, n)| *n >= MIN_PHOTOS && valid_country(code))
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// A place near a spot, from the places database.
#[derive(Debug, Clone)]
pub struct Nearby {
    pub name: String,
    pub country_code: String,
    pub population: i64,
    pub landmark: bool,
    pub km: f64,
}

/// The places database, open for looking up names.
pub struct PlacesIndex {
    conn: Connection,
}

impl PlacesIndex {
    /// The installed places database, if there is one with any country in it.
    pub fn open_default() -> Option<PlacesIndex> {
        PlacesIndex::open(&places_db_path())
    }

    pub fn open(path: &Path) -> Option<PlacesIndex> {
        if !path.exists() {
            return None;
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let countries: i64 = conn
            .query_row("SELECT COUNT(*) FROM countries", [], |r| r.get(0))
            .ok()?;
        (countries > 0).then_some(PlacesIndex { conn })
    }

    /// Places within `km` of (lat, lon): landmarks or towns and villages.
    pub fn within(&self, lat: f64, lon: f64, km: f64, landmarks: bool) -> Vec<Nearby> {
        let dlat = km / 110.57;
        let dlon = km / (111.32 * lat.to_radians().cos().max(0.01));
        let Ok(mut stmt) = self.conn.prepare_cached(
            "SELECT p.name, p.country_code, p.population, p.latitude, p.longitude
               FROM places_rtree t JOIN places p ON p.id = t.id
              WHERE t.min_lat >= ?1 AND t.max_lat <= ?2
                AND t.min_lon >= ?3 AND t.max_lon <= ?4
                AND p.landmark = ?5",
        ) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (w, e) in longitude_ranges(lon, dlon) {
            let rows = stmt.query_map(params![lat - dlat, lat + dlat, w, e, landmarks], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, f64>(4)?,
                ))
            });
            let Ok(rows) = rows else { continue };
            for (name, country_code, population, plat, plon) in rows.flatten() {
                let d = haversine_km(lat, lon, plat, plon);
                if d <= km {
                    out.push(Nearby {
                        name,
                        country_code,
                        population,
                        landmark: landmarks,
                        km: d,
                    });
                }
            }
        }
        out
    }

    /// Towns and villages near enough to name a spot within `max_km`:
    /// the nearest, and every one that could outrank it by being bigger.
    pub fn towns_near(&self, lat: f64, lon: f64, max_km: f64) -> Vec<Nearby> {
        // Find the nearest first, widening; a town ranks at most this many
        // times better than one as near as the nearest by being bigger.
        const BIGGER_REACH: f64 = 2.5;
        for r in [3.0, 10.0, 30.0, max_km] {
            let r = r.min(max_km);
            let near = self.within(lat, lon, r, false);
            if let Some(d0) = near.iter().map(|p| p.km).reduce(f64::min) {
                let reach = (d0 * BIGGER_REACH).max(5.0).min(max_km);
                return if reach <= r {
                    near
                } else {
                    self.within(lat, lon, reach, false)
                };
            }
            if r >= max_km {
                break;
            }
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn row(id: i64, name: &str, lat: f64, lon: f64, class: &str, code: &str, pop: i64) -> String {
        format!(
            "{id}\t{name}\t{name}\t\t{lat}\t{lon}\t{class}\t{code}\tZZ\t\t01\t\t\t\t{pop}\t\t3000\tAsia/Kolkata\t2024-01-01\n"
        )
    }

    fn sample() -> String {
        [
            row(1, "Bigtown", 30.0, 78.0, "P", "PPLA2", 150_000),
            row(2, "Hamlet", 30.5, 78.5, "P", "PPL", 0),
            row(3, "High Pass", 30.62, 78.62, "T", "PASS", 0),
            row(4, "Old Quarter", 30.0, 78.01, "P", "PPLX", 0),
            row(5, "Some Hill", 30.7, 78.7, "T", "HLL", 0),
            row(6, "Blue Lake", 30.505, 78.505, "H", "LK", 0),
            row(7, "Cliff Temple", 30.9, 78.9, "S", "TMPL", 0),
            "garbage line\n".to_string(),
        ]
        .concat()
    }

    #[test]
    fn keeps_places_and_landmarks_only() {
        let kept: Vec<Place> = sample().lines().filter_map(parse_line).collect();
        let names: Vec<&str> = kept.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Bigtown",
                "Hamlet",
                "High Pass",
                "Blue Lake",
                "Cliff Temple"
            ]
        );
        assert!(!kept[1].landmark && kept[2].landmark);
        assert_eq!(kept[0].population, 150_000);
    }

    fn zip_of(code: &str, body: &str) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            w.start_file(format!("{code}.txt"), opts).unwrap();
            w.write_all(body.as_bytes()).unwrap();
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn installs_a_country_from_its_zip_and_replaces_it_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("data").join("places.db");
        let zip = dir.path().join("ZZ.zip");
        std::fs::write(&zip, zip_of("ZZ", &sample())).unwrap();

        assert_eq!(install_country_zip(&db, "ZZ", &zip).unwrap(), 5);
        // Again: replaced, not doubled.
        assert_eq!(install_country_zip(&db, "ZZ", &zip).unwrap(), 5);
        let got = installed(&db);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].code.as_str(), got[0].places), ("ZZ", 5));
        // Nothing left behind.
        let left: Vec<_> = std::fs::read_dir(db.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("places.db")]);

        let index = PlacesIndex::open(&db).unwrap();
        let lakes = index.within(30.5, 78.5, 2.0, true);
        assert_eq!(lakes.len(), 1);
        assert_eq!(lakes[0].name, "Blue Lake");
        let towns = index.towns_near(30.5, 78.5, 60.0);
        assert!(towns.iter().any(|t| t.name == "Hamlet" && t.km < 0.01));
    }

    #[test]
    fn a_broken_download_leaves_the_database_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("places.db");
        let good = dir.path().join("ZZ.zip");
        std::fs::write(&good, zip_of("ZZ", &sample())).unwrap();
        install_country_zip(&db, "ZZ", &good).unwrap();

        let bad = dir.path().join("YY.zip");
        std::fs::write(&bad, b"not a zip").unwrap();
        assert!(install_country_zip(&db, "YY", &bad).is_err());
        let wrong = dir.path().join("XX.zip");
        std::fs::write(&wrong, zip_of("QQ", &sample())).unwrap();
        assert!(install_country_zip(&db, "XX", &wrong).is_err());
        assert!(install_country_zip(&db, "../x", &good).is_err());

        let got: Vec<String> = installed(&db).into_iter().map(|c| c.code).collect();
        assert_eq!(got, ["ZZ"]);
        assert!(PlacesIndex::open(&db).is_some());
    }

    /// Bundled towns (Bigtown 150k, Midtown 20k, Smalltown 2k) and, for
    /// the same country, its villages and sights.
    fn naming_fixture(dir: &Path) -> (GeocodingService, PlacesIndex) {
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("country_codes.txt"), "ZZ\tZedland\n").unwrap();
        let towns = [
            row(1, "Bigtown", 30.0, 78.0, "P", "PPLA2", 150_000),
            row(10, "Midtown", 31.0, 78.0, "P", "PPL", 20_000),
            row(11, "Smalltown", 32.0, 79.0, "P", "PPL", 2_000),
        ]
        .concat();
        // The bundled database only counts as built with 1,000 towns in it.
        let filler: String = (100..1_101)
            .map(|id| row(id, "Faraway", -70.0, 0.001 * id as f64, "P", "PPL", 1_000))
            .collect();
        std::fs::write(data.join("cities1000.txt"), format!("{towns}{filler}")).unwrap();
        crate::db::geonames::build_geonames_db(dir).unwrap();
        let geo = GeocodingService::new(data.join("geonames.db")).unwrap();

        let country = [
            towns,
            // A village by a lake, a pass far from anyone, a temple in Midtown.
            row(20, "Lakeside", 32.30, 79.30, "P", "PPL", 0),
            row(21, "Blue Lake", 32.31, 79.30, "H", "LK", 0),
            row(22, "High Pass", 32.60, 79.60, "T", "PASS", 0),
            row(23, "Town Temple", 31.005, 78.0, "S", "TMPL", 0),
            row(24, "Suburb Pass", 30.05, 78.0, "T", "PASS", 0),
            row(25, "Outskirt", 31.06, 78.0, "P", "PPL", 0),
        ]
        .concat();
        let db = dir.join("places.db");
        let zip = dir.join("ZZ.zip");
        std::fs::write(&zip, zip_of("ZZ", &country)).unwrap();
        install_country_zip(&db, "ZZ", &zip).unwrap();
        (geo, PlacesIndex::open(&db).unwrap())
    }

    #[test]
    fn stops_are_named_after_the_city_the_sight_or_the_village() {
        let dir = tempfile::tempdir().unwrap();
        let (geo, places) = naming_fixture(dir.path());
        let name = |lat: f64, lon: f64| {
            geo.nearest_place_in(Some(&places), lat, lon, 60.0)
                .map(|p| (p.name, (p.km * 10.0).round() / 10.0))
        };
        // Near a big city: the city, even by a pass.
        assert_eq!(name(30.05, 78.0).unwrap().0, "Bigtown");
        // At a pass far from anyone: the pass.
        assert_eq!(name(32.601, 79.601).unwrap().0, "High Pass");
        // By the lake, nearer it than the village: the lake.
        assert_eq!(name(32.312, 79.30).unwrap().0, "Blue Lake");
        // Nearer the village than the lake: the village.
        assert_eq!(name(32.299, 79.30).unwrap().0, "Lakeside");
        // A sight inside a sizeable town: the town.
        assert_eq!(name(31.006, 78.0).unwrap().0, "Midtown");
        // Nearer a hamlet, but a known town is close: the town.
        assert_eq!(name(31.065, 78.0).unwrap().0, "Midtown");
        // Between the pass and the village, far from both sights: the
        // nearest place, with how far.
        let (n, km) = name(32.45, 79.45).unwrap();
        assert_eq!(n, "Lakeside");
        assert!(km > 15.0);
        // Nowhere near anything.
        assert!(name(-40.0, -100.0).is_none());
        // Without the places: as before.
        for (lat, lon) in [(32.601, 79.601), (32.312, 79.30), (30.05, 78.0)] {
            let a = geo.nearest_place_in(None, lat, lon, 60.0).map(|p| p.name);
            let b = geo.nearest_place(lat, lon, 60.0).map(|p| p.name);
            assert_eq!(a, b);
        }
        assert_eq!(
            geo.nearest_place(32.312, 79.30, 60.0).unwrap().name,
            "Smalltown"
        );
        assert!(geo.nearest_place(32.601, 79.601, 60.0).is_none());
        assert_eq!(geo.country_code_at(32.5, 79.5).as_deref(), Some("ZZ"));
    }

    /// Downloads a real country into the real places.db:
    /// `SMRITI_PLACES_FETCH=IN cargo test --lib fetch_for_real -- --ignored`
    #[test]
    #[ignore = "downloads from GeoNames"]
    fn fetch_for_real() {
        let Ok(code) = std::env::var("SMRITI_PLACES_FETCH") else {
            return;
        };
        let db = places_db_path();
        let n = fetch_country(&db, &code).unwrap();
        let size = std::fs::metadata(&db).unwrap().len();
        println!("{code}: {n} places, {} at {}", size, db.display());
    }

    #[test]
    fn no_database_no_index() {
        let dir = tempfile::tempdir().unwrap();
        assert!(PlacesIndex::open(&dir.path().join("places.db")).is_none());
        assert!(installed(&dir.path().join("places.db")).is_empty());
    }
}
