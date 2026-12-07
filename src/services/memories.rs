//! Memories — "N years ago today" style rediscovery.
//!
//! Generators: OnThisDay, FallbackWindow, SeasonalRecap, PersonStory,
//! TogetherStory, PlaceStory, YearRecap — one ranker, one hero-selector, one block filter.
//! Memories are computed per-day from `photos` / `faces` / `memory_blocks`;
//! nothing is persisted except the user's block preferences.

use std::collections::{HashMap, HashSet};

use crate::services::collage_picks::{self, NOT_SCREENSHOT};
use crate::services::story;
use chrono::{Datelike, Duration, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension, Result as SqliteResult};

pub type MemoryId = String;

/// A bounded slowshow batch: sample days rather than photos so a huge
/// burst cannot dominate. Older days get more chances, not exclusivity.
pub fn surprise_photos(
    conn: &Connection,
    album_id: Option<i64>,
    exclude_ids: &[i64],
) -> SqliteResult<Vec<i64>> {
    let excluded = serde_json::to_string(&exclude_ids.iter().rev().take(256).collect::<Vec<_>>())
        .expect("integer IDs serialize");
    let mut stmt = conn.prepare(&format!(
        "WITH eligible AS MATERIALIZED (
          SELECT p.id, p.file_hash, p.phash, p.is_favorite,
                 COALESCE(p.width * p.height, 0) AS area,
                 COALESCE(substr(p.date_taken, 1, 10), 'undated:' || p.id) AS day
          FROM photos p
          WHERE p.is_trashed = FALSE AND p.media_type = 'photo'
            AND {NOT_SCREENSHOT}
            AND (p.date_taken IS NULL OR substr(p.date_taken, 1, 10) <= date('now'))
            AND (?1 IS NULL OR (?1 = -1 AND p.is_favorite = TRUE)
                 OR EXISTS (SELECT 1 FROM album_photos ap WHERE ap.album_id = ?1 AND ap.photo_id = p.id))
            AND p.id NOT IN (SELECT value FROM json_each(?2))
            AND NOT EXISTS (
              SELECT 1 FROM faces f JOIN memory_blocks mb
              ON mb.kind = 'person' AND mb.target_key = CAST(f.cluster_id AS TEXT)
              WHERE f.photo_id = p.id AND f.user_confirmed >= 0)
        ), days AS MATERIALIZED (
          SELECT day, ((random() & 2147483647) + 1) /
            CASE WHEN day < date('now', '-1 year') THEN 4 ELSE 1 END AS ticket
          FROM eligible GROUP BY day ORDER BY ticket LIMIT 12
        ), ranked AS (
          SELECT e.*, d.ticket, row_number() OVER (
            PARTITION BY e.day ORDER BY e.is_favorite DESC, e.area DESC, random()) AS rank
          FROM eligible e JOIN days d ON e.day = d.day
        )
        SELECT id, file_hash, phash, day,
          (SELECT group_id FROM duplicate_group_members WHERE photo_id = ranked.id LIMIT 1)
        FROM ranked WHERE rank <= 8 ORDER BY ticket, day, rank"
    ))?;
    let mut rows = stmt.query(params![album_id, excluded])?;
    let mut ids = Vec::new();
    let mut hashes = HashSet::new();
    let mut phashes: Vec<u64> = Vec::new();
    let mut groups = HashSet::new();
    let mut per_day = HashMap::<String, usize>::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let hash: String = row.get(1)?;
        let phash: Option<i64> = row.get(2)?;
        let day: String = row.get(3)?;
        let group: Option<i64> = row.get(4)?;
        let count = per_day.entry(day).or_default();
        if *count >= 3
            || hashes.contains(&hash)
            || group.is_some_and(|g| groups.contains(&g))
            || phash.is_some_and(|h| {
                phashes
                    .iter()
                    .any(|other| (*other ^ h as u64).count_ones() <= 4)
            })
        {
            continue;
        }
        *count += 1;
        hashes.insert(hash);
        if let Some(hash) = phash {
            phashes.push(hash as u64);
        }
        if let Some(group) = group {
            groups.insert(group);
        }
        ids.push(id);
    }
    Ok(ids)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    OnThisDay,
    FallbackWindow,
    SeasonalRecap,
    PersonStory,
    /// Two people who keep turning up together, year after year, named or
    /// not: siblings, a couple, best friends.
    TogetherStory,
    /// A confirmed birthday (see `circle`): the person across the years.
    Birthday,
    /// In December (and the first days of January): the year, month by month.
    YearInReview,
    PlaceStory,
    /// Ultimate fallback: surfaces "X years ago" with photos from a prior
    /// year when no other generator produced anything. Guarantees a sparse
    /// library still sees something if it has any history at all.
    YearRecap,
}

#[derive(Debug, Clone)]
pub struct Memory {
    pub id: MemoryId,
    pub kind: MemoryKind,
    pub title: String,
    pub photo_ids: Vec<i64>,
    pub hero_photo_id: i64,
    /// Relative thumbnail path for the chosen hero (set during hero
    /// selection). None if the hero photo hasn't had a thumbnail
    /// generated yet.
    pub hero_thumbnail_path: Option<String>,
    pub score: f32,
    pub year: i32,
    pub has_faces: bool,
    /// Favourites among the photos shown.
    pub favorites: usize,
    /// Someone the user has named appears in it.
    pub named_person: bool,
    /// What hiding this memory blocks: a day, month, year, person or place.
    pub hide_key: String,
}

#[derive(Debug, Clone)]
pub struct MemoryCard {
    pub id: MemoryId,
    /// What kind of memory this is; collage suggestions say why from it.
    pub kind: MemoryKind,
    pub title: String,
    pub hero_photo_id: i64,
    pub hero_thumbnail_path: Option<String>,
    pub photo_count: usize,
    pub photo_ids: Vec<i64>,
    pub hide_key: String,
    /// Where the cover's main face is, as fractions of the photo, so the
    /// card can frame it instead of cropping it off.
    pub hero_focus: Option<(f32, f32)>,
}

impl From<Memory> for MemoryCard {
    fn from(m: Memory) -> Self {
        Self {
            hide_key: m.hide_key,
            id: m.id,
            kind: m.kind,
            title: m.title,
            hero_photo_id: m.hero_photo_id,
            hero_thumbnail_path: m.hero_thumbnail_path,
            photo_count: m.photo_ids.len(),
            photo_ids: m.photo_ids,
            hero_focus: None,
        }
    }
}

/// Minimum library age before Memories surface. If the oldest non-trashed
/// photo is newer than this many months ago, hide the feature.
const MIN_LIBRARY_AGE_MONTHS: i64 = 3;

/// Minimum age (in months) for a photo to appear in memories. Photos newer
/// than this are too recent to be nostalgic.
const MIN_PHOTO_AGE_MONTHS: i64 = 3;

/// Maximum memory cards returned by the generator.
const MAX_CARDS: usize = 20;

/// SeasonalRecap threshold — month needs at least this many photos to
/// surface as a recap. Lowered from 10 so sparse libraries (a few dozen
/// photos a year) can still see monthly memories.
const SEASONAL_MIN_PHOTOS: i64 = 5;

/// Cap on photos per YearRecap card.
const YEAR_RECAP_MAX_PHOTOS: usize = 50;
/// Photos each generator considers per memory.
const MAX_MEMORY_PHOTOS: usize = 500;
/// Photos a memory shows: the best of each stretch of its time span. A
/// memory is a look back, not the whole camera roll of that day.
const MAX_SHOWN_PHOTOS: usize = 60;
/// Memories of one kind the user has hidden before that kind is shown less.
const HIDDEN_BEFORE_LESS: usize = 3;
const HIDE_BLOCK_KIND: &str = "memory";

/// Top entry point: full pipeline. Runs the generators, scores, filters
/// blocks, picks heroes, returns cards.
pub fn generate_for_today(conn: &Connection, today: NaiveDate) -> Result<Vec<MemoryCard>, String> {
    let current_year = today.year();

    let mut all: Vec<Memory> = Vec::new();

    let on_this_day_results = on_this_day(conn, today, current_year)
        .map_err(|e| format!("OnThisDay query failed: {}", e))?;
    let had_exact = !on_this_day_results.is_empty();
    all.extend(on_this_day_results);

    if !had_exact {
        let fb = fallback_window(conn, today, current_year)
            .map_err(|e| format!("FallbackWindow query failed: {}", e))?;
        all.extend(fb);
    }

    let seasonal = seasonal_recap(conn, today, current_year)
        .map_err(|e| format!("SeasonalRecap query failed: {}", e))?;
    all.extend(seasonal);

    if let Some(person) =
        person_story(conn, today).map_err(|e| format!("PersonStory query failed: {e}"))?
    {
        all.push(person);
    }
    if let Some(pair) =
        together_story(conn, today).map_err(|e| format!("TogetherStory query failed: {e}"))?
    {
        all.push(pair);
    }
    all.extend(birthday_story(conn, today).map_err(|e| format!("Birthday query failed: {e}"))?);
    all.extend(year_in_review(conn, today).map_err(|e| format!("Year in review failed: {e}"))?);
    if let Some(place) =
        place_story(conn, today).map_err(|e| format!("PlaceStory query failed: {e}"))?
    {
        all.push(place);
    }

    // Ultimate fallback. Only fires when no specific anniversary or season
    // qualifies; surfaces "X years ago" cards from prior years so a sparse
    // library still has something to show.
    if all.is_empty() {
        let recaps = year_recap(conn, today, current_year)
            .map_err(|e| format!("YearRecap query failed: {}", e))?;
        all.extend(recaps);
    }

    if all.is_empty() {
        return Ok(Vec::new());
    }

    let blocks = load_person_blocks(conn).map_err(|e| format!("Block load failed: {}", e))?;
    if !blocks.is_empty() {
        filter_blocked(conn, &mut all, &blocks)
            .map_err(|e| format!("Block filter failed: {}", e))?;
    }

    let scores = curate_photos(conn, &mut all).map_err(|e| format!("Curation failed: {e}"))?;
    let taste = populate_hero_and_faces(conn, &mut all, &scores)
        .map_err(|e| format!("Hero selection failed: {}", e))?;
    let hidden = load_hidden(conn).map_err(|e| format!("Hidden load failed: {e}"))?;
    all.retain(|m| !hidden.contains(&m.hide_key));
    rank(&mut all, current_year, &hidden, &taste);

    if all.len() > MAX_CARDS {
        all.truncate(MAX_CARDS);
    }
    spread_covers(conn, &mut all, &scores).map_err(|e| format!("Cover selection failed: {e}"))?;

    // Titles last, so only the cards shown pay for the lookups.
    let home =
        crate::services::album_suggestions::home(conn).map(|(city, country, _, _)| (city, country));
    let mut written: Vec<String> = Vec::new();
    let budget = crate::services::title_writer::Budget::new(std::time::Duration::from_millis(2500));
    for memory in &mut all {
        retitle(conn, memory, today, &home);
        // A title written for these photos, when the title model is
        // installed and one of its drafts is true to them.
        if let Some(t) = crate::services::title_writer::title_for(
            conn,
            writer_kind(memory.kind),
            &memory.photo_ids,
            today,
            &memory.id,
            &written,
            &budget,
        ) {
            memory.title = t;
        }
        written.push(memory.title.clone());
    }
    // Two cards with the same title each say when.
    let dates: Vec<Option<NaiveDate>> = all.iter().map(|m| first_day(conn, &m.photo_ids)).collect();
    let mut titles: Vec<String> = all.iter().map(|m| m.title.clone()).collect();
    story::distinguish(&mut titles, &dates);
    for (m, t) in all.iter_mut().zip(titles) {
        m.title = t;
    }

    let focus = hero_focus(conn, &all).map_err(|e| format!("Cover focus failed: {e}"))?;
    Ok(all
        .into_iter()
        .map(|m| {
            let mut card = MemoryCard::from(m);
            card.hero_focus = focus.get(&card.hero_photo_id).copied();
            card
        })
        .collect())
}

/// No two cards with the same cover: a memory whose cover a higher card
/// already shows takes its own best photo not shown yet.
fn spread_covers(
    conn: &Connection,
    memories: &mut [Memory],
    scores: &HashMap<i64, f32>,
) -> SqliteResult<()> {
    let mut used = HashSet::new();
    for m in memories.iter_mut() {
        if used.insert(m.hero_photo_id) {
            continue;
        }
        let other = m
            .photo_ids
            .iter()
            .copied()
            .filter(|id| !used.contains(id))
            .filter_map(|id| scores.get(&id).map(|s| (id, *s)))
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
        if let Some((id, _)) = other {
            used.insert(id);
            m.hero_photo_id = id;
            m.hero_thumbnail_path = conn
                .query_row(
                    "SELECT thumbnail_path FROM photos WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
        }
    }
    Ok(())
}

/// Each cover's largest face centre, as fractions of the photo.
fn hero_focus(conn: &Connection, memories: &[Memory]) -> SqliteResult<HashMap<i64, (f32, f32)>> {
    let mut out = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT bbox_x + bbox_width / 2, bbox_y + bbox_height / 2 FROM faces
         WHERE photo_id = ?1 AND user_confirmed >= 0
         ORDER BY bbox_width * bbox_height DESC LIMIT 1",
    )?;
    for m in memories {
        if let Some((x, y)) = stmt
            .query_row([m.hero_photo_id], |r| {
                Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?))
            })
            .optional()?
        {
            out.insert(
                m.hero_photo_id,
                (x.clamp(0.0, 1.0) as f32, y.clamp(0.0, 1.0) as f32),
            );
        }
    }
    Ok(out)
}

/// Swap a generic title for one that says where or who, when the photos
/// make that clear: "Three years ago today, in Bern", "Bern, October 2023".
fn retitle(
    conn: &Connection,
    memory: &mut Memory,
    today: NaiveDate,
    home: &Option<(String, String)>,
) {
    let facts = || story::Facts::gather_with_home(conn, &memory.photo_ids, home.clone());
    memory.title = match memory.kind {
        MemoryKind::OnThisDay | MemoryKind::FallbackWindow => {
            story::looking_back(&story::spelled(&memory.title), &facts())
        }
        MemoryKind::SeasonalRecap => {
            story::month_back(story::month_name(today.month()), memory.year, &facts())
        }
        MemoryKind::YearRecap => story::year_back(memory.year, &facts()),
        MemoryKind::PersonStory
        | MemoryKind::TogetherStory
        | MemoryKind::PlaceStory
        | MemoryKind::Birthday
        | MemoryKind::YearInReview => return,
    };
}

/// The kind of moment the title model knows a memory as.
fn writer_kind(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::OnThisDay | MemoryKind::FallbackWindow => "on_this_day",
        MemoryKind::SeasonalRecap => "month_back",
        MemoryKind::YearRecap | MemoryKind::YearInReview => "year",
        MemoryKind::PersonStory => "person_story",
        MemoryKind::TogetherStory => "together",
        MemoryKind::PlaceStory => "place_story",
        MemoryKind::Birthday => "birthday",
    }
}

/// [`generate_for_today`], reused while the library is unchanged. Memories,
/// a memory's detail page and the suggested collages all need today's cards,
/// and building them scans the whole library, so they're built once and
/// rebuilt only when the day or the library changes.
pub fn generate_for_today_cached(
    conn: &Connection,
    today: NaiveDate,
) -> Result<Vec<MemoryCard>, String> {
    static CACHE: std::sync::Mutex<Option<(String, Vec<MemoryCard>)>> = std::sync::Mutex::new(None);
    let key = cache_key(conn, today).map_err(|e| format!("Memories cache key failed: {e}"))?;
    if let Some((cached_key, cards)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *cached_key == key {
            return Ok(cards.clone());
        }
    }
    let cards = generate_for_today(conn, today)?;
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, cards.clone()));
    Ok(cards)
}

/// Changes whenever anything memories are built from changes: photos
/// (added, trashed, favourited, dated, placed), faces and their people,
/// names, and hidden people.
fn cache_key(conn: &Connection, today: NaiveDate) -> SqliteResult<String> {
    let fingerprint: String = conn.query_row(
        r#"SELECT
             (SELECT count(*) || ':' || ifnull(max(id), 0) || ':' || total(is_trashed) || ':'
                     || total(is_favorite) || ':' || count(location_city) || ':' || count(date_taken)
              FROM photos)
             -- Only faces that belong to someone shape memories. Counting
             -- every face made each one found mid-scan rebuild them all.
             || '|' || (SELECT count(*) || ':' || total(cluster_id) || ':' || total(id)
                        FROM faces WHERE cluster_id IS NOT NULL)
             || '|' || (SELECT ifnull(group_concat(id || '=' || name), '') FROM face_clusters
                        WHERE name IS NOT NULL)
             || '|' || (SELECT count(*) || ':' || ifnull(max(id), 0) FROM memory_blocks)
             || '|' || ifnull((SELECT value FROM library_meta WHERE key = 'taste.key'), '')
             || '|' || (SELECT count(*) FROM photo_quality)
             || '|' || (SELECT count(*) FROM photo_scenes)
             || '|' || (SELECT count(*) FROM photo_concepts)
             || '|' || (SELECT count(*) FROM written_titles)
             || '|' || (SELECT ifnull(group_concat(cluster_id || ':' || set_aside || is_you
                                                   || ifnull(birthday, '')), '')
                        FROM person_marks)"#,
        [],
        |row| row.get(0),
    )?;
    Ok(format!(
        "{}|{today}|{fingerprint}|{:?}",
        conn.path().unwrap_or(""),
        crate::services::album_suggestions::home_override()
    ))
}

/// Check whether the library has enough history to justify Memories.
pub fn library_is_old_enough(conn: &Connection, today: NaiveDate) -> bool {
    let oldest: Option<String> = conn
        .query_row(
            "SELECT MIN(date_taken) FROM photos WHERE is_trashed = FALSE AND date_taken IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .ok()
        .flatten();

    let Some(oldest_str) = oldest else {
        return false;
    };

    // Parse "YYYY-MM-DD HH:MM:SS" or "YYYY-MM-DD" prefix.
    let parsed = chrono::NaiveDateTime::parse_from_str(&oldest_str, "%Y-%m-%d %H:%M:%S")
        .map(|dt| dt.date())
        .or_else(|_| {
            NaiveDate::parse_from_str(&oldest_str[..oldest_str.len().min(10)], "%Y-%m-%d")
        });

    let Ok(oldest_date) = parsed else {
        return false;
    };

    let age_days = today.signed_duration_since(oldest_date).num_days();
    age_days >= MIN_LIBRARY_AGE_MONTHS * 30
}

fn memory_id(kind: MemoryKind, year: i32, today: NaiveDate) -> MemoryId {
    format!(
        "{}-{}-{:02}-{:02}",
        match kind {
            MemoryKind::OnThisDay => "otd",
            MemoryKind::FallbackWindow => "fw",
            MemoryKind::SeasonalRecap => "sr",
            MemoryKind::PersonStory => "person",
            MemoryKind::TogetherStory => "together",
            MemoryKind::Birthday => "birthday",
            MemoryKind::PlaceStory => "place",
            MemoryKind::YearRecap => "yr",
            MemoryKind::YearInReview => "review",
        },
        year,
        today.month(),
        today.day()
    )
}

fn parse_ids(csv: &str) -> Vec<i64> {
    csv.split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect()
}

// ---------- Generators ----------

fn on_this_day(
    conn: &Connection,
    today: NaiveDate,
    _current_year: i32,
) -> SqliteResult<Vec<Memory>> {
    let today_md = format!("{:02}-{:02}", today.month(), today.day());
    // Include same-year photos as long as they're old enough (>= MIN_PHOTO_AGE_MONTHS).
    // The cutoff date excludes photos from the recent N months.
    let cutoff = today - Duration::days(MIN_PHOTO_AGE_MONTHS * 30);
    let cutoff_str = cutoff.format("%Y-%m-%d").to_string();
    let mut stmt = conn.prepare(&format!(
        r#"
        WITH matched AS (
            SELECT id,
                   CAST(strftime('%Y', date_taken) AS INTEGER) AS yr,
                   ROW_NUMBER() OVER (
                       PARTITION BY CAST(strftime('%Y', date_taken) AS INTEGER)
                       ORDER BY date_taken DESC, id DESC
                   ) AS rn
            FROM photos p
            WHERE is_trashed = FALSE
              AND {NOT_SCREENSHOT}
              AND date_taken IS NOT NULL
              AND strftime('%m-%d', date_taken) = ?1
              AND date_taken < ?2
        )
        SELECT yr, GROUP_CONCAT(id) AS photo_ids
        FROM matched
        WHERE rn <= ?3
        GROUP BY yr
        ORDER BY yr DESC
        LIMIT 10
        "#,
    ))?;

    let rows = stmt.query_map(
        params![today_md, cutoff_str, MAX_MEMORY_PHOTOS as i64],
        |row| Ok((row.get::<_, i32>(0)?, row.get::<_, String>(1)?)),
    )?;

    let mut out = Vec::new();
    for row in rows {
        let (yr, csv) = row?;
        let photo_ids = parse_ids(&csv);
        if photo_ids.is_empty() {
            continue;
        }
        let photo_date = NaiveDate::from_ymd_opt(yr, today.month(), today.day())
            .unwrap_or(NaiveDate::from_ymd_opt(yr, 1, 1).unwrap());
        let title = format!("{} today", age_label(photo_date, today));
        out.push(Memory {
            id: memory_id(MemoryKind::OnThisDay, yr, today),
            kind: MemoryKind::OnThisDay,
            title,
            photo_ids,
            hero_photo_id: 0,
            hero_thumbnail_path: None,
            score: 0.0,
            year: yr,
            has_faces: false,
            favorites: 0,
            named_person: false,
            hide_key: String::new(),
        });
    }
    Ok(out)
}

fn fallback_window(
    conn: &Connection,
    today: NaiveDate,
    _current_year: i32,
) -> SqliteResult<Vec<Memory>> {
    let mds: Vec<String> = (-3..=3)
        .map(|offset| {
            let d = today + Duration::days(offset);
            format!("{:02}-{:02}", d.month(), d.day())
        })
        .collect();

    let cutoff = today - Duration::days(MIN_PHOTO_AGE_MONTHS * 30);
    let cutoff_str = cutoff.format("%Y-%m-%d").to_string();

    let mut stmt = conn.prepare(&format!(
        r#"
        WITH matched AS (
            SELECT id,
                   CAST(strftime('%Y', date_taken) AS INTEGER) AS yr,
                   ROW_NUMBER() OVER (
                       PARTITION BY CAST(strftime('%Y', date_taken) AS INTEGER)
                       ORDER BY date_taken DESC, id DESC
                   ) AS rn
            FROM photos p
            WHERE is_trashed = FALSE
              AND {NOT_SCREENSHOT}
              AND date_taken IS NOT NULL
              AND strftime('%m-%d', date_taken) IN (?1, ?2, ?3, ?4, ?5, ?6, ?7)
              AND date_taken < ?8
        )
        SELECT yr, GROUP_CONCAT(id) AS photo_ids
        FROM matched
        WHERE rn <= ?9
        GROUP BY yr
        ORDER BY yr DESC
        LIMIT 10
        "#,
    ))?;

    let rows = stmt.query_map(
        params![
            mds[0],
            mds[1],
            mds[2],
            mds[3],
            mds[4],
            mds[5],
            mds[6],
            cutoff_str,
            MAX_MEMORY_PHOTOS as i64
        ],
        |row| Ok((row.get::<_, i32>(0)?, row.get::<_, String>(1)?)),
    )?;

    let mut out = Vec::new();
    for row in rows {
        let (yr, csv) = row?;
        let photo_ids = parse_ids(&csv);
        if photo_ids.is_empty() {
            continue;
        }
        let photo_date = NaiveDate::from_ymd_opt(yr, today.month(), today.day())
            .unwrap_or(NaiveDate::from_ymd_opt(yr, 1, 1).unwrap());
        let title = format!("{} this week", age_label(photo_date, today));
        out.push(Memory {
            id: memory_id(MemoryKind::FallbackWindow, yr, today),
            kind: MemoryKind::FallbackWindow,
            title,
            photo_ids,
            hero_photo_id: 0,
            hero_thumbnail_path: None,
            score: 0.0,
            year: yr,
            has_faces: false,
            favorites: 0,
            named_person: false,
            hide_key: String::new(),
        });
    }
    Ok(out)
}

fn seasonal_recap(
    conn: &Connection,
    today: NaiveDate,
    _current_year: i32,
) -> SqliteResult<Vec<Memory>> {
    let month = format!("{:02}", today.month());
    let cutoff = today - Duration::days(MIN_PHOTO_AGE_MONTHS * 30);
    let cutoff_str = cutoff.format("%Y-%m-%d").to_string();

    let mut stmt = conn.prepare(&format!(
        r#"
        WITH matched AS (
            SELECT id,
                   CAST(strftime('%Y', date_taken) AS INTEGER) AS yr,
                   COUNT(*) OVER (
                       PARTITION BY CAST(strftime('%Y', date_taken) AS INTEGER)
                   ) AS total_count,
                   ROW_NUMBER() OVER (
                       PARTITION BY CAST(strftime('%Y', date_taken) AS INTEGER)
                       ORDER BY date_taken DESC, id DESC
                   ) AS rn
            FROM photos p
            WHERE is_trashed = FALSE
              AND {NOT_SCREENSHOT}
              AND date_taken IS NOT NULL
              AND strftime('%m', date_taken) = ?1
              AND date_taken < ?2
        )
        SELECT yr, GROUP_CONCAT(id) AS photo_ids
        FROM matched
        WHERE rn <= ?4
        GROUP BY yr
        HAVING MAX(total_count) >= ?3
        ORDER BY yr DESC
        LIMIT 5
        "#,
    ))?;

    let rows = stmt.query_map(
        params![
            month,
            cutoff_str,
            SEASONAL_MIN_PHOTOS,
            MAX_MEMORY_PHOTOS as i64
        ],
        |row| Ok((row.get::<_, i32>(0)?, row.get::<_, String>(1)?)),
    )?;

    let month_name = month_name(today.month());
    let mut out = Vec::new();
    for row in rows {
        let (yr, csv) = row?;
        let photo_ids = parse_ids(&csv);
        if photo_ids.is_empty() {
            continue;
        }
        out.push(Memory {
            id: memory_id(MemoryKind::SeasonalRecap, yr, today),
            kind: MemoryKind::SeasonalRecap,
            title: format!("{} {}, worth another look", month_name, yr),
            photo_ids,
            hero_photo_id: 0,
            hero_thumbnail_path: None,
            score: 0.0,
            year: yr,
            has_faces: false,
            favorites: 0,
            named_person: false,
            hide_key: String::new(),
        });
    }
    Ok(out)
}

/// Rotate one named person with a real history through the library. Requiring
/// three separate years keeps this personal without turning every face cluster
/// into a card.
fn person_story(conn: &Connection, today: NaiveDate) -> SqliteResult<Option<Memory>> {
    let mut stmt = conn.prepare(&format!(
        r#"
        WITH appearances AS (
            SELECT DISTINCT f.cluster_id, fc.name, p.id AS photo_id,
                   CAST(strftime('%Y', p.date_taken) AS INTEGER) AS yr,
                   p.date_taken, p.is_favorite
            FROM faces f
            JOIN face_clusters fc ON fc.id = f.cluster_id
            JOIN photos p ON p.id = f.photo_id
            LEFT JOIN memory_blocks mb
              ON mb.kind = 'person' AND mb.target_key = CAST(f.cluster_id AS TEXT)
            WHERE p.is_trashed = FALSE
              AND f.user_confirmed >= 0
              AND p.date_taken IS NOT NULL
              AND fc.name IS NOT NULL AND TRIM(fc.name) != ''
              AND mb.id IS NULL
              AND NOT EXISTS (SELECT 1 FROM person_marks pm
                              WHERE pm.cluster_id = f.cluster_id AND pm.set_aside = 1)
              AND {prominent}
        ),
        ranked AS (
            SELECT *,
                   ROW_NUMBER() OVER (
                       PARTITION BY cluster_id, yr
                       ORDER BY is_favorite DESC, date_taken DESC, photo_id DESC
                   ) AS rn
            FROM appearances
        )
        SELECT cluster_id, name, GROUP_CONCAT(photo_id), MIN(yr), MAX(yr),
               COUNT(DISTINCT yr) AS year_count, COUNT(*) AS photo_count
        FROM ranked
        WHERE rn <= 8
        GROUP BY cluster_id, name
        HAVING year_count >= 3 AND photo_count >= 9
        ORDER BY year_count DESC, photo_count DESC, name
        LIMIT 24
        "#,
        prominent = crate::services::circle::PROMINENT,
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i32>(3)?,
            row.get::<_, i32>(4)?,
        ))
    })?;
    let candidates = rows.collect::<SqliteResult<Vec<_>>>()?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let index = today.ordinal0() as usize % candidates.len();
    let (cluster_id, name, ids, first_year, last_year) = &candidates[index];
    Ok(Some(Memory {
        id: format!(
            "person-{cluster_id}-{}-{:03}",
            today.year(),
            today.ordinal()
        ),
        kind: MemoryKind::PersonStory,
        title: if crate::services::circle::you(conn)? == Some(*cluster_id) {
            "You, through the years".to_string()
        } else {
            format!("{name}, through the years")
        },
        photo_ids: parse_ids(ids),
        hero_photo_id: 0,
        hero_thumbnail_path: None,
        score: 0.0,
        year: *first_year.min(last_year),
        has_faces: true,
        favorites: 0,
        named_person: false,
        hide_key: String::new(),
    }))
}

/// Two people photographed together, as the photo's main subjects (three
/// faces at most), in at least three different years. Names aren't needed:
/// faces are enough to see that two people keep turning up side by side.
/// One pair a day, rotating, the pairs with the most years first.
/// Through December and the first week of January, the year that's ending:
/// its best photos, which the memory page shows month by month.
fn year_in_review(conn: &Connection, today: NaiveDate) -> SqliteResult<Vec<Memory>> {
    let year = match (today.month(), today.day()) {
        (12, _) => today.year(),
        (1, d) if d <= 7 => today.year() - 1,
        _ => return Ok(Vec::new()),
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT id FROM photos p
          WHERE is_trashed = FALSE AND {NOT_SCREENSHOT}
            AND date_taken >= ?1 AND date_taken < ?2
          ORDER BY date_taken"
    ))?;
    let ids: Vec<i64> = stmt
        .query_map(
            params![format!("{year}-01-01"), format!("{}-01-01", year + 1)],
            |r| r.get(0),
        )?
        .collect::<SqliteResult<_>>()?;
    // A year worth looking back on: photos in at least four months.
    let months: HashSet<String> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT substr(date_taken, 1, 7) FROM photos
              WHERE is_trashed = FALSE AND date_taken >= ?1 AND date_taken < ?2",
        )?;
        let rows = stmt.query_map(
            params![format!("{year}-01-01"), format!("{}-01-01", year + 1)],
            |r| r.get(0),
        )?;
        rows.collect::<SqliteResult<_>>()?
    };
    if ids.len() < MIN_GOOD_PHOTOS * 4 || months.len() < 4 {
        return Ok(Vec::new());
    }
    Ok(vec![Memory {
        id: memory_id(MemoryKind::YearInReview, year, today),
        kind: MemoryKind::YearInReview,
        title: format!("Your {year}"),
        photo_ids: ids,
        hero_photo_id: 0,
        hero_thumbnail_path: None,
        score: 0.0,
        year,
        has_faces: true,
        favorites: 0,
        named_person: false,
        hide_key: String::new(),
    }])
}

/// On a birthday the user confirmed, that person across the years: the
/// photos they're front and centre in, the best of which curation keeps.
fn birthday_story(conn: &Connection, today: NaiveDate) -> SqliteResult<Vec<Memory>> {
    let mut out = Vec::new();
    let you = crate::services::circle::you(conn)?;
    for (cluster, name) in
        crate::services::circle::birthdays_on(conn, &today.format("%m-%d").to_string())?
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT DISTINCT p.id, CAST(strftime('%Y', p.date_taken) AS INTEGER)
               FROM faces f JOIN photos p ON p.id = f.photo_id
              WHERE f.cluster_id = ?1 AND p.is_trashed = FALSE AND p.date_taken IS NOT NULL
                AND COALESCE(f.user_confirmed, 0) >= 0 AND {}
              ORDER BY p.is_favorite DESC, p.date_taken DESC
              LIMIT 400",
            crate::services::circle::PROMINENT
        ))?;
        let rows: Vec<(i64, i32)> = stmt
            .query_map([cluster], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<SqliteResult<_>>()?;
        if rows.len() < MIN_GOOD_PHOTOS {
            continue;
        }
        let year = rows.iter().map(|r| r.1).min().unwrap_or(today.year());
        out.push(Memory {
            id: format!("birthday-{cluster}-{}-{:03}", today.year(), today.ordinal()),
            kind: MemoryKind::Birthday,
            title: if you == Some(cluster) {
                "Happy birthday to you".to_string()
            } else {
                format!("Happy birthday, {name}")
            },
            photo_ids: rows.into_iter().map(|r| r.0).collect(),
            hero_photo_id: 0,
            hero_thumbnail_path: None,
            score: 0.0,
            year,
            has_faces: true,
            favorites: 0,
            named_person: true,
            hide_key: String::new(),
        });
    }
    Ok(out)
}

fn together_story(conn: &Connection, today: NaiveDate) -> SqliteResult<Option<Memory>> {
    let mut stmt = conn.prepare(&format!(
        r#"
        WITH people AS (
            SELECT DISTINCT f.photo_id, f.cluster_id,
                   CAST(strftime('%Y', p.date_taken) AS INTEGER) AS yr,
                   p.date_taken, p.is_favorite
            FROM faces f
            JOIN photos p ON p.id = f.photo_id
            JOIN face_clusters fc ON fc.id = f.cluster_id
            WHERE p.is_trashed = FALSE
              AND f.user_confirmed >= 0
              AND p.date_taken IS NOT NULL
              AND fc.face_count >= 5
              AND NOT EXISTS (SELECT 1 FROM memory_blocks mb
                              WHERE mb.kind = 'person' AND mb.target_key = CAST(f.cluster_id AS TEXT))
              AND NOT EXISTS (SELECT 1 FROM person_marks pm
                              WHERE pm.cluster_id = f.cluster_id AND pm.set_aside = 1)
              AND {prominent}
              AND (SELECT COUNT(*) FROM faces g
                   WHERE g.photo_id = p.id AND g.user_confirmed >= 0 AND g.cluster_id IS NOT NULL) <= 3
        ),
        pairs AS (
            SELECT a.cluster_id AS ca, b.cluster_id AS cb, a.photo_id, a.yr, a.date_taken, a.is_favorite
            FROM people a JOIN people b ON a.photo_id = b.photo_id AND a.cluster_id < b.cluster_id
        ),
        ranked AS (
            SELECT *, ROW_NUMBER() OVER (
                PARTITION BY ca, cb, yr ORDER BY is_favorite DESC, date_taken DESC, photo_id DESC
            ) AS rn
            FROM pairs
        )
        SELECT ca, cb, GROUP_CONCAT(photo_id), MIN(yr), MAX(yr),
               COUNT(DISTINCT yr) AS year_count, COUNT(*) AS photo_count
        FROM ranked
        WHERE rn <= 6
        GROUP BY ca, cb
        HAVING year_count >= 3 AND photo_count >= 8
        ORDER BY year_count DESC, photo_count DESC, ca, cb
        LIMIT 12
        "#,
        prominent = crate::services::circle::PROMINENT,
    ),
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i32>(3)?,
        ))
    })?;
    let candidates = rows.collect::<SqliteResult<Vec<_>>>()?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let (a, b, ids, first_year) = &candidates[today.ordinal0() as usize % candidates.len()];
    let name = |id: i64| -> SqliteResult<Option<String>> {
        Ok(conn
            .query_row("SELECT name FROM face_clusters WHERE id = ?1", [id], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty()))
    };
    let (name_a, name_b) = (name(*a)?, name(*b)?);
    let named_person = name_a.is_some() || name_b.is_some();
    // Told which person is them, the user is "you", never their own name.
    let you = crate::services::circle::you(conn)?;
    let (name_a, name_b) = match you {
        Some(y) if y == *a => (Some("You".to_string()), name_b),
        Some(y) if y == *b => (Some("You".to_string()), name_a),
        _ => (name_a, name_b),
    };
    let title = match (name_a, name_b) {
        (Some(x), Some(y)) => format!("{x} and {y}, through the years"),
        (Some(x), None) | (None, Some(x)) => format!("{x} and a familiar face, over the years"),
        (None, None) => "Side by side, through the years".to_string(),
    };
    Ok(Some(Memory {
        id: format!("together-{a}_{b}-{}-{:03}", today.year(), today.ordinal()),
        kind: MemoryKind::TogetherStory,
        title,
        photo_ids: parse_ids(ids),
        hero_photo_id: 0,
        hero_thumbnail_path: None,
        score: 0.0,
        year: *first_year,
        has_faces: true,
        favorites: 0,
        named_person,
        hide_key: String::new(),
    }))
}

/// Rotate one non-home place photographed in at least three different years.
fn place_story(conn: &Connection, today: NaiveDate) -> SqliteResult<Option<Memory>> {
    // The same home the trips and titles use.
    let home_city = crate::services::album_suggestions::home(conn).map(|(city, _, _, _)| city);
    let mut stmt = conn.prepare(&format!(
        r#"
        WITH ranked AS (
            SELECT id, location_city AS city,
                   CAST(strftime('%Y', date_taken) AS INTEGER) AS yr,
                   ROW_NUMBER() OVER (
                       PARTITION BY location_city, CAST(strftime('%Y', date_taken) AS INTEGER)
                       ORDER BY is_favorite DESC, date_taken DESC, id DESC
                   ) AS rn
            FROM photos p
            WHERE is_trashed = FALSE
              AND {NOT_SCREENSHOT}
              AND date_taken IS NOT NULL
              AND location_city IS NOT NULL AND location_city != ''
              AND (?1 IS NULL OR location_city != ?1)
        )
        SELECT city, GROUP_CONCAT(id), MIN(yr), MAX(yr),
               COUNT(DISTINCT yr) AS year_count, COUNT(*) AS photo_count
        FROM ranked
        WHERE rn <= 8
        GROUP BY city
        HAVING year_count >= 3 AND photo_count >= 9
        ORDER BY year_count DESC, photo_count DESC, city
        LIMIT 24
        "#,
    ))?;
    let rows = stmt.query_map(params![home_city], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i32>(2)?,
            row.get::<_, i32>(3)?,
        ))
    })?;
    let candidates = rows.collect::<SqliteResult<Vec<_>>>()?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let index = (today.ordinal0() as usize / 3) % candidates.len();
    let (city, ids, first_year, last_year) = &candidates[index];
    Ok(Some(Memory {
        id: format!(
            "place-{}-{}-{:03}",
            stable_text_id(city),
            today.year(),
            today.ordinal()
        ),
        kind: MemoryKind::PlaceStory,
        title: format!("Back to {city}, through the years"),
        photo_ids: parse_ids(ids),
        hero_photo_id: 0,
        hero_thumbnail_path: None,
        score: 0.0,
        year: *first_year.min(last_year),
        has_faces: false,
        favorites: 0,
        named_person: false,
        hide_key: String::new(),
    }))
}

/// FNV-1a: the same for a name in every build, so a hidden place stays
/// hidden after an update (std's hasher makes no such promise).
fn stable_text_id(value: &str) -> u64 {
    value.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn year_recap(
    conn: &Connection,
    today: NaiveDate,
    _current_year: i32,
) -> SqliteResult<Vec<Memory>> {
    let cutoff = today - Duration::days(MIN_PHOTO_AGE_MONTHS * 30);
    let cutoff_str = cutoff.format("%Y-%m-%d").to_string();

    let mut stmt = conn.prepare(&format!(
        r#"
        WITH matched AS (
            SELECT id,
                   CAST(strftime('%Y', date_taken) AS INTEGER) AS yr,
                   ROW_NUMBER() OVER (
                       PARTITION BY CAST(strftime('%Y', date_taken) AS INTEGER)
                       ORDER BY date_taken DESC, id DESC
                   ) AS rn
            FROM photos p
            WHERE is_trashed = FALSE
              AND {NOT_SCREENSHOT}
              AND date_taken IS NOT NULL
              AND date_taken < ?1
        )
        SELECT yr, GROUP_CONCAT(id) AS photo_ids
        FROM matched
        WHERE rn <= ?2
        GROUP BY yr
        ORDER BY yr DESC
        LIMIT 5
        "#,
    ))?;

    let rows = stmt.query_map(params![cutoff_str, YEAR_RECAP_MAX_PHOTOS as i64], |row| {
        Ok((row.get::<_, i32>(0)?, row.get::<_, String>(1)?))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (yr, csv) = row?;
        let photo_ids = parse_ids(&csv);
        if photo_ids.is_empty() {
            continue;
        }

        // Use July 1 of that year as a reasonable midpoint for age calculation.
        let photo_date =
            NaiveDate::from_ymd_opt(yr, 7, 1).unwrap_or(NaiveDate::from_ymd_opt(yr, 1, 1).unwrap());
        let title = age_label(photo_date, today);
        out.push(Memory {
            id: memory_id(MemoryKind::YearRecap, yr, today),
            kind: MemoryKind::YearRecap,
            title,
            photo_ids,
            hero_photo_id: 0,
            hero_thumbnail_path: None,
            score: 0.0,
            year: yr,
            has_faces: false,
            favorites: 0,
            named_person: false,
            hide_key: String::new(),
        });
    }
    Ok(out)
}

fn month_name(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

/// Human-readable age string from a photo date to today.
/// Uses months when < 24 months; years otherwise.
fn age_label(photo_date: NaiveDate, today: NaiveDate) -> String {
    if photo_date >= today {
        return "Recent".to_string();
    }

    let mut months = (today.year() - photo_date.year()) * 12
        + (today.month() as i32 - photo_date.month() as i32);
    if today.day() < photo_date.day() {
        months -= 1;
    }
    let months = months.max(0);

    if months < 12 {
        match months {
            0 => "Recent".to_string(),
            1 => "1 month ago".to_string(),
            _ => format!("{} months ago", months),
        }
    } else {
        let years = months / 12;
        if years == 1 {
            "1 year ago".to_string()
        } else {
            format!("{} years ago", years)
        }
    }
}

// ---------- Curation ----------

/// Keep only each memory's photos worth looking back at (see
/// [`collage_picks::curate`]) and drop memories left with none. Returns each
/// kept photo's quality score; videos are left out of it, so they're never
/// a memory's cover.
fn curate_photos(conn: &Connection, memories: &mut Vec<Memory>) -> SqliteResult<HashMap<i64, f32>> {
    let mut scores = HashMap::new();
    for memory in memories.iter_mut() {
        let curated = collage_picks::curate(conn, &memory.photo_ids, MAX_SHOWN_PHOTOS, true)?;
        memory.photo_ids = curated.iter().map(|c| c.id).collect();
        scores.extend(curated.iter().filter(|c| !c.video).map(|c| (c.id, c.score)));
    }
    let mut keep = Vec::with_capacity(memories.len());
    for m in memories.iter() {
        keep.push(worth_showing(conn, &m.photo_ids)?);
    }
    let mut keep = keep.into_iter();
    memories.retain(|_| keep.next().unwrap_or(false));
    Ok(scores)
}

/// Good photos a memory needs before it's shown. One blurry photo of a
/// Tuesday is not a memory; four good ones of it might be.
pub const MIN_GOOD_PHOTOS: usize = 4;

/// Whether a memory's (already curated) photos are enough to show: at
/// least [`MIN_GOOD_PHOTOS`], or any photo the user marked a favourite.
pub fn worth_showing(conn: &Connection, ids: &[i64]) -> SqliteResult<bool> {
    if ids.len() >= MIN_GOOD_PHOTOS {
        return Ok(true);
    }
    if ids.is_empty() {
        return Ok(false);
    }
    let marks = vec!["?"; ids.len()].join(",");
    conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM photos WHERE id IN ({marks}) AND is_favorite = TRUE)"
        ),
        rusqlite::params_from_iter(ids),
        |row| row.get(0),
    )
}

// ---------- Hero selection ----------

/// Pick each memory's cover and fill in what ranking and hiding need, via
/// one batched query over all its photos. The cover is the best photo by
/// `scores` (favourites and faces first), nudged toward wide shots, which
/// fill a card, and ones whose thumbnail is ready. Returns how close each
/// memory is to the user's taste: the mean of its five closest photos.
fn populate_hero_and_faces(
    conn: &Connection,
    memories: &mut [Memory],
    scores: &HashMap<i64, f32>,
) -> SqliteResult<HashMap<MemoryId, f32>> {
    let mut taste_by_memory = HashMap::new();
    // Collect all unique photo ids.
    let mut all_ids: HashSet<i64> = HashSet::new();
    for m in memories.iter() {
        all_ids.extend(m.photo_ids.iter().copied());
    }
    if all_ids.is_empty() {
        for mem in memories.iter_mut() {
            mem.hero_photo_id = 0;
            mem.hero_thumbnail_path = None;
            mem.has_faces = false;
        }
        return Ok(taste_by_memory);
    }

    let ids_list: Vec<String> = all_ids.iter().map(|i| i.to_string()).collect();
    let in_clause = ids_list.join(",");
    let sql = format!(
        r#"
        SELECT p.id,
               COALESCE(p.orientation, 1) AS orientation,
               COALESCE(p.width, 0) AS width,
               COALESCE(p.height, 0) AS height,
               COALESCE((SELECT COUNT(*) FROM faces WHERE photo_id = p.id AND user_confirmed >= 0), 0),
               p.thumbnail_path,
               COALESCE(p.is_favorite, FALSE),
               EXISTS (SELECT 1 FROM faces f JOIN face_clusters fc ON fc.id = f.cluster_id
                       WHERE f.photo_id = p.id AND f.user_confirmed >= 0
                         AND fc.name IS NOT NULL AND TRIM(fc.name) != ''),
               substr(p.date_taken, 1, 10),
               (SELECT score FROM photo_taste WHERE photo_id = p.id)
        FROM photos p
        WHERE p.id IN ({}) AND p.is_trashed = FALSE
        "#,
        in_clause
    );

    #[derive(Clone)]
    struct PhotoMeta {
        orientation: i32,
        width: i32,
        height: i32,
        face_count: i64,
        thumbnail_path: Option<String>,
        favorite: bool,
        named_person: bool,
        day: Option<String>,
        taste: Option<f32>,
    }

    let mut stmt = conn.prepare(&sql)?;
    let mut meta: HashMap<i64, PhotoMeta> = HashMap::new();
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            PhotoMeta {
                orientation: row.get(1)?,
                width: row.get(2)?,
                height: row.get(3)?,
                face_count: row.get(4)?,
                thumbnail_path: row.get(5)?,
                favorite: row.get(6)?,
                named_person: row.get(7)?,
                day: row.get(8)?,
                taste: row.get::<_, Option<f64>>(9)?.map(|t| t as f32),
            },
        ))
    })?;
    for row in rows {
        let (id, m) = row?;
        meta.insert(id, m);
    }

    for mem in memories.iter_mut() {
        let Some(mut best_id) = mem.photo_ids.first().copied() else {
            mem.hero_photo_id = 0;
            mem.hero_thumbnail_path = None;
            mem.has_faces = false;
            continue;
        };
        let mut best_score = f32::MIN;
        let mut days: HashMap<&str, usize> = HashMap::new();
        let mut tastes: Vec<f32> = Vec::new();
        mem.has_faces = false;
        mem.favorites = 0;
        mem.named_person = false;

        for pid in &mem.photo_ids {
            let Some(m) = meta.get(pid) else { continue };
            mem.has_faces |= m.face_count > 0;
            mem.favorites += usize::from(m.favorite);
            mem.named_person |= m.named_person;
            if let Some(day) = &m.day {
                *days.entry(day.as_str()).or_default() += 1;
            }
            tastes.extend(m.taste);

            // Videos have no score: a cover only when there's nothing else.
            let mut score = scores.get(pid).copied().unwrap_or(-10.0);
            // Landscape orientations are 1 (unrotated wide) and 3 (180).
            // 6/8 are rotated portraits. Treat width >= height as landscape too.
            if matches!(m.orientation, 1 | 3) && m.width >= m.height && m.width > 0 {
                score += 0.3;
            }
            // Prefer photos that already have a thumbnail — avoids
            // an empty card while on-demand generation runs in the
            // background.
            if m.thumbnail_path.is_some() {
                score += 0.5;
            }
            // Tie-breaker toward smaller id (stable).
            score -= (*pid as f32) * 1e-9;

            if score > best_score {
                best_score = score;
                best_id = *pid;
            }
        }

        // The day most of its photos are from, earliest on a tie.
        let main_day = days
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
            .map(|(day, _)| day.to_string());
        mem.hide_key = hide_key(mem, main_day.as_deref());
        if !tastes.is_empty() {
            tastes.sort_by(|a, b| b.total_cmp(a));
            let top = &tastes[..tastes.len().min(5)];
            taste_by_memory.insert(mem.id.clone(), top.iter().sum::<f32>() / top.len() as f32);
        }
        mem.hero_photo_id = best_id;
        mem.hero_thumbnail_path = meta.get(&best_id).and_then(|m| m.thumbnail_path.clone());
    }

    Ok(taste_by_memory)
}

// ---------- Hiding ----------

/// What a hidden memory stays hidden as. Unlike the memory's id, which is
/// per day, this names the moment itself, so "hide" holds next year and for
/// the neighbouring days' versions of the same memory: a day for anniversary
/// cards, a month, a year, a person or a place.
fn hide_key(memory: &Memory, main_day: Option<&str>) -> String {
    match memory.kind {
        MemoryKind::OnThisDay | MemoryKind::FallbackWindow => match main_day {
            Some(day) => format!("day:{day}"),
            None => format!("year:{}", memory.year),
        },
        MemoryKind::SeasonalRecap => match main_day {
            Some(day) => format!("month:{}", &day[..day.len().min(7)]),
            None => format!("year:{}", memory.year),
        },
        MemoryKind::YearRecap => format!("year:{}", memory.year),
        MemoryKind::YearInReview => format!("review:{}", memory.year),
        // "person-<cluster>-<year>-<day>" / "together-<a>_<b>-<year>-<day>" /
        // "place-<hash>-<year>-<day>".
        MemoryKind::PersonStory
        | MemoryKind::TogetherStory
        | MemoryKind::PlaceStory
        | MemoryKind::Birthday => memory
            .id
            .rsplitn(3, '-')
            .nth(2)
            .map(|subject| subject.replacen('-', ":", 1))
            .unwrap_or_else(|| memory.id.clone()),
    }
}

fn load_hidden(conn: &Connection) -> SqliteResult<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT target_key FROM memory_blocks WHERE kind = ?1")?;
    let rows = stmt.query_map([HIDE_BLOCK_KIND], |row| row.get(0))?;
    rows.collect()
}

/// Hide one of today's memories for good. `hide_key` comes from its card.
pub fn hide(conn: &Connection, hide_key: &str) -> SqliteResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO memory_blocks (kind, target_key) VALUES (?1, ?2)",
        params![HIDE_BLOCK_KIND, hide_key],
    )?;
    Ok(())
}

/// Undo [`hide`].
pub fn unhide(conn: &Connection, hide_key: &str) -> SqliteResult<()> {
    conn.execute(
        "DELETE FROM memory_blocks WHERE kind = ?1 AND target_key = ?2",
        params![HIDE_BLOCK_KIND, hide_key],
    )?;
    Ok(())
}

// ---------- Ranking ----------

/// Order memories by how much they're likely to mean: favourites and named
/// people count most, then a little for age and size (capped, so the
/// biggest dump of photos doesn't win by bulk). Memories close to what the
/// user treasures (`taste`) rise. Kinds the user keeps hiding sink, and kinds
/// alternate so the page isn't five anniversaries in a row.
fn rank(
    memories: &mut Vec<Memory>,
    current_year: i32,
    hidden: &HashSet<String>,
    taste: &HashMap<MemoryId, f32>,
) {
    let hidden_of = |prefix: &str| hidden.iter().filter(|k| k.starts_with(prefix)).count();
    for m in memories.iter_mut() {
        let years_ago = (current_year - m.year).clamp(0, 10) as f32;
        let count_factor = ((m.photo_ids.len() as f32) + 1.0).log2().min(5.0);
        let age_factor = 1.0 + 0.15 * years_ago;
        let favorite_factor = 1.0 + 0.3 * m.favorites.min(5) as f32;
        let people_factor = if m.named_person {
            1.3
        } else if m.has_faces {
            1.1
        } else {
            1.0
        };
        let kind_factor = match m.kind {
            MemoryKind::SeasonalRecap => 1.5,
            MemoryKind::PersonStory | MemoryKind::PlaceStory => 1.8,
            // The kind people stop scrolling for.
            MemoryKind::TogetherStory => 2.0,
            // Today is the day: nothing else comes first.
            MemoryKind::Birthday => 4.0,
            // The season for it.
            MemoryKind::YearInReview => 3.0,
            _ => 1.0,
        };
        let less = if hidden_of(kind_prefix(m.kind)) >= HIDDEN_BEFORE_LESS {
            0.5
        } else {
            1.0
        };
        let taste_factor = 1.0 + 0.35 * taste.get(&m.id).copied().unwrap_or(0.0).clamp(-1.0, 1.0);
        m.score = count_factor
            * age_factor
            * favorite_factor
            * people_factor
            * kind_factor
            * less
            * taste_factor;
    }
    memories.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Never two of a kind in a row while another kind is waiting.
    let mut rest = std::mem::take(memories);
    while !rest.is_empty() {
        let last = memories.last().map(|m: &Memory| kind_prefix(m.kind));
        let next = rest
            .iter()
            .position(|m| Some(kind_prefix(m.kind)) != last)
            .unwrap_or(0);
        memories.push(rest.remove(next));
    }
}

/// The day the earliest of `ids` was taken.
fn first_day(conn: &Connection, ids: &[i64]) -> Option<NaiveDate> {
    let marks = vec!["?"; ids.len().min(500)].join(",");
    if marks.is_empty() {
        return None;
    }
    let day: Option<String> = conn
        .query_row(
            &format!("SELECT substr(MIN(date_taken), 1, 10) FROM photos WHERE id IN ({marks})"),
            rusqlite::params_from_iter(ids.iter().take(500)),
            |r| r.get(0),
        )
        .ok()
        .flatten();
    day.and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok())
}

/// The [`hide_key`] prefix memories of this kind are hidden under.
fn kind_prefix(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::OnThisDay | MemoryKind::FallbackWindow => "day:",
        MemoryKind::SeasonalRecap => "month:",
        MemoryKind::YearRecap => "year:",
        MemoryKind::YearInReview => "review:",
        MemoryKind::PersonStory => "person:",
        MemoryKind::TogetherStory => "together:",
        MemoryKind::Birthday => "birthday:",
        MemoryKind::PlaceStory => "place:",
    }
}

// ---------- Block filter ----------

fn load_person_blocks(conn: &Connection) -> SqliteResult<HashSet<i64>> {
    let mut stmt = conn.prepare("SELECT target_key FROM memory_blocks WHERE kind = 'person'")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut out = HashSet::new();
    for row in rows {
        if let Ok(id) = row?.parse::<i64>() {
            out.insert(id);
        }
    }
    Ok(out)
}

/// Keep people hidden from memories out of them, without losing photos of
/// everyone else. A photo is *about* a hidden person when they're
/// prominent in it ([`circle::PROMINENT`]) and nobody else is: a cousin at
/// the edge of a family photo doesn't make it theirs. Photos about them
/// leave every memory; a memory left mostly without its photos goes.
fn filter_blocked(
    conn: &Connection,
    memories: &mut Vec<Memory>,
    blocks: &HashSet<i64>,
) -> SqliteResult<()> {
    if memories.is_empty() || blocks.is_empty() {
        return Ok(());
    }

    let mut all_ids: HashSet<i64> = HashSet::new();
    for m in memories.iter() {
        all_ids.extend(m.photo_ids.iter().copied());
    }
    let ids_list: Vec<String> = all_ids.iter().map(|i| i.to_string()).collect();
    let blocks_list: Vec<String> = blocks.iter().map(|i| i.to_string()).collect();
    let blocked = blocks_list.join(",");

    let sql = format!(
        "SELECT DISTINCT f.photo_id FROM faces f
          WHERE f.cluster_id IN ({blocked}) AND f.photo_id IN ({ids})
            AND COALESCE(f.user_confirmed, 0) >= 0 AND {prominent}
            AND NOT EXISTS (
                SELECT 1 FROM faces o
                 WHERE o.photo_id = f.photo_id AND o.id != f.id
                   AND o.cluster_id IS NOT NULL AND o.cluster_id NOT IN ({blocked})
                   AND COALESCE(o.user_confirmed, 0) >= 0
                   AND o.bbox_width * o.bbox_height * 4.0 >= f.bbox_width * f.bbox_height)",
        ids = ids_list.join(","),
        prominent = crate::services::circle::PROMINENT,
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
    let about_them: HashSet<i64> = rows.collect::<SqliteResult<HashSet<_>>>()?;

    memories.retain_mut(|m| {
        let before = m.photo_ids.len();
        m.photo_ids.retain(|id| !about_them.contains(id));
        !m.photo_ids.is_empty() && m.photo_ids.len() * 2 >= before
    });

    Ok(())
}

// ---------- Tests ----------

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn fresh_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        conn
    }

    fn insert_photo(conn: &Connection, id: i64, date: &str) {
        conn.execute(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, date_taken, width, height, orientation) \
             VALUES (?1, ?2, ?3, 'h' || ?1, 1, ?4, 1920, 1080, 1)",
            rusqlite::params![
                id,
                format!("photo{}.jpg", id),
                format!("photo{}.jpg", id),
                date,
            ],
        )
        .unwrap();
    }

    #[test]
    fn empty_library_returns_empty() {
        let conn = fresh_db();
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert!(cards.is_empty());
    }

    #[test]
    fn surprise_respects_scope_exclusions_and_safety_filters() {
        let conn = fresh_db();
        for id in 1..=7 {
            insert_photo(&conn, id, "2017-11-12T12:00:00Z");
        }
        conn.execute_batch(
            "UPDATE photos SET file_hash = CAST(id AS TEXT);
             UPDATE photos SET is_trashed=TRUE WHERE id=2;
             UPDATE photos SET media_type='video' WHERE id=3;
             UPDATE photos SET file_name='Screenshot_2017-11-12.jpg' WHERE id=4;
             INSERT INTO albums(id,name) VALUES(1,'Trip');
             INSERT INTO album_photos(album_id,photo_id) VALUES(1,1),(1,2),(1,3),(1,4),(1,5);
             UPDATE photos SET is_favorite=TRUE WHERE id=1;
             INSERT INTO face_clusters(id,name) VALUES(1,'Blocked');
             INSERT INTO faces(photo_id,bbox_x,bbox_y,bbox_width,bbox_height,confidence,embedding,cluster_id)
             VALUES(5,0,0,1,1,0.9,zeroblob(16),1);
             INSERT INTO memory_blocks(kind,target_key) VALUES('person','1');"
        ).unwrap();
        assert_eq!(surprise_photos(&conn, Some(1), &[]).unwrap(), vec![1]);
        assert!(surprise_photos(&conn, Some(1), &[1]).unwrap().is_empty());
        assert_eq!(surprise_photos(&conn, Some(-1), &[]).unwrap(), vec![1]);
        assert!(surprise_photos(&conn, Some(999), &[]).unwrap().is_empty());
    }

    #[test]
    fn surprise_limits_moments_and_suppresses_duplicates() {
        let conn = fresh_db();
        for id in 1..=30 {
            insert_photo(&conn, id, "2017-11-12T12:00:00Z");
        }
        conn.execute_batch("UPDATE photos SET file_hash=CAST(id AS TEXT)")
            .unwrap();
        let ids = surprise_photos(&conn, None, &[]).unwrap();
        assert_eq!(ids.len(), 3);
        conn.execute_batch("UPDATE photos SET file_hash='identical'")
            .unwrap();
        assert_eq!(surprise_photos(&conn, None, &[]).unwrap().len(), 1);
        conn.execute_batch("UPDATE photos SET file_hash=CAST(id AS TEXT), phash=0")
            .unwrap();
        assert_eq!(surprise_photos(&conn, None, &[]).unwrap().len(), 1);
    }

    #[test]
    fn cached_cards_follow_library_changes() {
        let conn = fresh_db();
        for id in 1..=4 {
            insert_photo(&conn, id, "2022-04-15 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        assert_eq!(generate_for_today_cached(&conn, today).unwrap().len(), 1);
        conn.execute("UPDATE photos SET is_trashed = TRUE WHERE id = 1", [])
            .unwrap();
        assert!(generate_for_today_cached(&conn, today).unwrap().is_empty());
    }

    #[test]
    fn hero_selection_tolerates_empty_memory_photo_ids() {
        let conn = fresh_db();
        let mut memories = vec![Memory {
            id: "empty".into(),
            kind: MemoryKind::FallbackWindow,
            title: "Empty".into(),
            photo_ids: Vec::new(),
            hero_photo_id: 99,
            hero_thumbnail_path: Some("stale.jpg".into()),
            score: 0.0,
            year: 2020,
            has_faces: true,
            favorites: 0,
            named_person: false,
            hide_key: String::new(),
        }];

        populate_hero_and_faces(&conn, &mut memories, &HashMap::new()).unwrap();

        assert_eq!(memories[0].hero_photo_id, 0);
        assert!(memories[0].hero_thumbnail_path.is_none());
        assert!(!memories[0].has_faces);
    }

    #[test]
    fn on_this_day_matches_prior_year() {
        let conn = fresh_db();
        for id in 1..=4 {
            insert_photo(&conn, id, "2022-04-15 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].kind, MemoryKind::OnThisDay);
        assert_eq!(cards[0].photo_count, 4);
    }

    #[test]
    fn dense_memory_day_shows_the_best_of_its_photos() {
        let conn = fresh_db();
        for id in 1..=(MAX_MEMORY_PHOTOS as i64 + 25) {
            insert_photo(&conn, id, "2022-04-15 10:00:00");
        }

        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        let on_this_day = cards
            .iter()
            .find(|card| card.kind == MemoryKind::OnThisDay)
            .unwrap();

        assert_eq!(on_this_day.photo_ids.len(), MAX_SHOWN_PHOTOS);
        assert_eq!(on_this_day.photo_count, MAX_SHOWN_PHOTOS);
    }

    #[test]
    fn junk_stays_out_and_favourites_lead() {
        let conn = fresh_db();
        for id in 1..=4 {
            insert_photo(&conn, id, &format!("2022-04-15 1{id}:00:00"));
        }
        conn.execute_batch(
            "UPDATE photos SET file_name = 'Screenshot_20220415.png' WHERE id = 1;
             UPDATE photos SET width = 320, height = 240 WHERE id = 2;
             UPDATE photos SET is_favorite = TRUE WHERE id = 4;",
        )
        .unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let card = generate_for_today(&conn, today).unwrap().remove(0);
        assert_eq!(card.photo_ids, vec![3, 4]);
        assert_eq!(card.hero_photo_id, 4);
    }

    #[test]
    fn a_memory_of_only_junk_is_not_shown() {
        let conn = fresh_db();
        insert_photo(&conn, 1, "2022-04-15 10:00:00");
        conn.execute("UPDATE photos SET file_name = 'Screen Shot 1.png'", [])
            .unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        assert!(generate_for_today(&conn, today).unwrap().is_empty());
    }

    #[test]
    fn a_hidden_memory_stays_hidden_on_later_days() {
        let conn = fresh_db();
        for id in 1..=4 {
            insert_photo(&conn, id, "2022-04-15 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let card = generate_for_today(&conn, today).unwrap().remove(0);
        assert_eq!(card.hide_key, "day:2022-04-15");
        hide(&conn, &card.hide_key).unwrap();
        assert!(generate_for_today(&conn, today).unwrap().is_empty());
        // Two days later the same day returns as "this week": still hidden.
        let later = NaiveDate::from_ymd_opt(2026, 4, 17).unwrap();
        assert!(generate_for_today(&conn, later).unwrap().is_empty());
    }

    #[test]
    fn story_hide_keys_name_the_person_or_place() {
        let memory = |kind, id: &str| Memory {
            id: id.into(),
            kind,
            title: String::new(),
            photo_ids: vec![1],
            hero_photo_id: 1,
            hero_thumbnail_path: None,
            score: 0.0,
            year: 2021,
            has_faces: false,
            favorites: 0,
            named_person: false,
            hide_key: String::new(),
        };
        let person = memory(MemoryKind::PersonStory, "person-7-2026-105");
        assert_eq!(hide_key(&person, Some("2021-06-01")), "person:7");
        let place = memory(MemoryKind::PlaceStory, "place-123-2026-105");
        assert_eq!(hide_key(&place, None), "place:123");
        let recap = memory(MemoryKind::SeasonalRecap, "sr-2021-04-15");
        assert_eq!(hide_key(&recap, Some("2021-04-09")), "month:2021-04");
        assert_eq!(stable_text_id("Goa"), stable_text_id("Goa"));
        assert_eq!(stable_text_id("Goa"), 16_933_378_578_193_846_910);
    }

    #[test]
    fn ranking_alternates_kinds_and_sinks_kinds_the_user_hides() {
        let memory = |kind, year, photos: usize| Memory {
            id: format!("{kind:?}-{year}"),
            kind,
            title: String::new(),
            photo_ids: (0..photos as i64).collect(),
            hero_photo_id: 0,
            hero_thumbnail_path: None,
            score: 0.0,
            year,
            has_faces: false,
            favorites: 0,
            named_person: false,
            hide_key: String::new(),
        };
        let mut memories = vec![
            memory(MemoryKind::OnThisDay, 2016, 40),
            memory(MemoryKind::OnThisDay, 2017, 40),
            memory(MemoryKind::SeasonalRecap, 2020, 10),
        ];
        rank(&mut memories, 2026, &HashSet::new(), &HashMap::new());
        let kinds: Vec<_> = memories.iter().map(|m| m.kind).collect();
        assert_eq!(kinds[1], MemoryKind::SeasonalRecap);

        let hidden: HashSet<String> = ["day:2001-01-01", "day:2002-01-01", "day:2003-01-01"]
            .into_iter()
            .map(String::from)
            .collect();
        rank(&mut memories, 2026, &hidden, &HashMap::new());
        assert_eq!(memories[0].kind, MemoryKind::SeasonalRecap);
    }

    #[test]
    fn seasonal_recap_respects_threshold() {
        let conn = fresh_db();
        // 4 photos in April 2020 — below SEASONAL_MIN_PHOTOS (5).
        for i in 0..4 {
            insert_photo(&conn, 100 + i, "2020-04-03 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert!(cards.iter().all(|c| c.kind != MemoryKind::SeasonalRecap));
    }

    #[test]
    fn seasonal_recap_surfaces_above_threshold() {
        let conn = fresh_db();
        // 5 photos in April 2020 — exactly at threshold.
        for i in 0..5 {
            insert_photo(&conn, 200 + i, "2020-04-03 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert!(cards.iter().any(|c| c.kind == MemoryKind::SeasonalRecap));
    }

    #[test]
    fn fallback_only_when_on_this_day_empty() {
        let conn = fresh_db();
        // 3 days before, NOT today
        for id in 1..=4 {
            insert_photo(&conn, id, "2023-04-13 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].kind, MemoryKind::FallbackWindow);
    }

    #[test]
    fn fallback_skipped_if_on_this_day_present() {
        let conn = fresh_db();
        insert_photo(&conn, 1, "2022-04-15 10:00:00"); // exact today
        insert_photo(&conn, 2, "2023-04-13 10:00:00"); // ±3 window
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert!(cards.iter().all(|c| c.kind != MemoryKind::FallbackWindow));
    }

    #[test]
    fn year_recap_fires_when_nothing_else_qualifies() {
        let conn = fresh_db();
        // Sparse library: 5 photos all on Jan 5, 2022 - won't match today's
        // exact date, won't fill the ±3 day window of today (April 15), won't
        // hit the seasonal threshold for April. YearRecap should still fire.
        for i in 0..5 {
            insert_photo(&conn, 300 + i, "2022-01-05 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert!(cards.iter().any(|c| c.kind == MemoryKind::YearRecap));
        // And no on-this-day / fallback / seasonal should be present.
        assert!(cards.iter().all(|c| c.kind == MemoryKind::YearRecap));
    }

    #[test]
    fn year_recap_does_not_fire_when_others_qualify() {
        let conn = fresh_db();
        // Photos from today's date 4 years ago — on_this_day will fire.
        for id in 1..=4 {
            insert_photo(&conn, id, "2022-04-15 10:00:00");
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        assert!(cards.iter().any(|c| c.kind == MemoryKind::OnThisDay));
        assert!(cards.iter().all(|c| c.kind != MemoryKind::YearRecap));
    }

    #[test]
    fn library_age_gate() {
        let conn = fresh_db();
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();

        // No photos → not old enough.
        assert!(!library_is_old_enough(&conn, today));

        // Photo from 2 months ago → still not old enough.
        insert_photo(&conn, 1, "2026-02-15 10:00:00");
        assert!(!library_is_old_enough(&conn, today));

        // Photo from 1 year ago → old enough.
        insert_photo(&conn, 2, "2025-04-15 10:00:00");
        assert!(library_is_old_enough(&conn, today));
    }

    #[test]
    fn memory_id_is_stable() {
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let a = memory_id(MemoryKind::OnThisDay, 2022, today);
        let b = memory_id(MemoryKind::OnThisDay, 2022, today);
        assert_eq!(a, b);
        let c = memory_id(MemoryKind::OnThisDay, 2021, today);
        assert_ne!(a, c);
    }

    #[test]
    fn named_person_across_three_years_becomes_a_personal_story() {
        let conn = fresh_db();
        conn.execute(
            "INSERT INTO face_clusters (id, name, is_user_named) VALUES (7, 'Asha', TRUE)",
            [],
        )
        .unwrap();
        let mut id = 1_i64;
        for year in 2021..=2023 {
            for day in 1..=3 {
                insert_photo(&conn, id, &format!("{year}-06-{day:02} 10:00:00"));
                conn.execute(
                    r#"INSERT INTO faces
                       (id, photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                        embedding, cluster_id, confidence)
                       VALUES (?1, ?1, 0.1, 0.1, 0.3, 0.3, X'00', 7, 0.99)"#,
                    [id],
                )
                .unwrap();
                id += 1;
            }
        }

        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        let story = cards
            .iter()
            .find(|card| card.kind == MemoryKind::PersonStory)
            .unwrap();
        assert_eq!(story.title, "Asha, through the years");
        assert_eq!(story.photo_count, 9);
    }

    #[test]
    fn recurring_place_story_excludes_the_inferred_home_city() {
        let conn = fresh_db();
        let mut id = 1_i64;
        for year in 2021..=2023 {
            for month in 1..=4 {
                insert_photo(&conn, id, &format!("{year}-{month:02}-01 10:00:00"));
                conn.execute(
                    "UPDATE photos SET location_city = 'Delhi', gps_latitude = 28.6,
                            gps_longitude = 77.2 WHERE id = ?1",
                    [id],
                )
                .unwrap();
                id += 1;
            }
            for day in 1..=3 {
                insert_photo(&conn, id, &format!("{year}-08-{day:02} 10:00:00"));
                conn.execute(
                    "UPDATE photos SET location_city = 'Goa', gps_latitude = 15.5,
                            gps_longitude = 73.8 WHERE id = ?1",
                    [id],
                )
                .unwrap();
                id += 1;
            }
        }

        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let cards = generate_for_today(&conn, today).unwrap();
        let story = cards
            .iter()
            .find(|card| card.kind == MemoryKind::PlaceStory)
            .unwrap();
        assert_eq!(story.title, "Back to Goa, through the years");
    }

    #[test]
    fn a_memory_needs_four_good_photos_or_a_favourite() {
        let conn = fresh_db();
        for id in 1..=4 {
            insert_photo(&conn, id, "2022-05-01 10:00:00");
        }
        assert!(!worth_showing(&conn, &[]).unwrap());
        assert!(!worth_showing(&conn, &[1, 2, 3]).unwrap());
        assert!(worth_showing(&conn, &[1, 2, 3, 4]).unwrap());
        conn.execute("UPDATE photos SET is_favorite = TRUE WHERE id = 2", [])
            .unwrap();
        assert!(worth_showing(&conn, &[2]).unwrap());
    }

    fn insert_face(conn: &Connection, photo: i64, cluster: i64) {
        conn.execute(
            "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height, confidence, embedding, cluster_id)
             VALUES (?1, 0.3, 0.3, 0.2, 0.2, 0.9, zeroblob(16), ?2)",
            rusqlite::params![photo, cluster],
        )
        .unwrap();
    }

    #[test]
    fn two_people_together_across_years_make_a_memory_without_names() {
        let conn = fresh_db();
        conn.execute_batch(
            "INSERT INTO face_clusters (id, face_count, photo_count) VALUES (1, 9, 9), (2, 9, 9), (3, 9, 9);",
        )
        .unwrap();
        let mut id = 0;
        for year in [2015, 2018, 2022] {
            for month in 1..=3 {
                id += 1;
                insert_photo(&conn, id, &format!("{year}-0{month}-10 10:00:00"));
                insert_face(&conn, id, 1);
                insert_face(&conn, id, 2);
            }
        }
        // A crowd photo with the third person doesn't count as "together".
        id += 1;
        insert_photo(&conn, id, "2019-01-01 10:00:00");
        for cluster in [1, 3, 3, 3] {
            insert_face(&conn, id, cluster);
        }
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let story = together_story(&conn, today).unwrap().expect("a pair");
        assert_eq!(story.kind, MemoryKind::TogetherStory);
        assert_eq!(story.title, "Side by side, through the years");
        assert_eq!(story.photo_ids.len(), 9);
        assert!(story.id.starts_with("together-1_2-"));
        assert_eq!(hide_key(&story, None), "together:1_2");

        conn.execute("UPDATE face_clusters SET name = 'Asha' WHERE id = 1", [])
            .unwrap();
        conn.execute("UPDATE face_clusters SET name = 'Ravi' WHERE id = 2", [])
            .unwrap();
        let named = together_story(&conn, today).unwrap().unwrap();
        assert_eq!(named.title, "Asha and Ravi, through the years");

        // Hidden from memories: no pair with them.
        conn.execute(
            "INSERT INTO memory_blocks (kind, target_key) VALUES ('person', '2')",
            [],
        )
        .unwrap();
        assert!(together_story(&conn, today).unwrap().is_none());
    }

    #[test]
    fn a_hidden_person_takes_only_their_own_photos_out() {
        let conn = fresh_db();
        conn.execute_batch(
            "INSERT INTO face_clusters (id, name) VALUES (1, 'Me'), (2, 'Uncle');
             INSERT INTO memory_blocks (kind, target_key) VALUES ('person', '2');",
        )
        .unwrap();
        let face = |photo: i64, cluster: i64, side: f64| {
            conn.execute(
                "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height, confidence, embedding, cluster_id)
                 VALUES (?1, 0.1, 0.1, ?3, ?3, 0.9, zeroblob(16), ?2)",
                params![photo, cluster, side],
            )
            .unwrap();
        };
        for id in 1..=6 {
            insert_photo(&conn, id, "2022-04-15 10:00:00");
        }
        face(1, 2, 0.3); // a portrait of him
        face(2, 2, 0.3); // and another
        face(3, 1, 0.3); // the family photo: him too, but not his photo
        face(3, 2, 0.25);
        face(4, 1, 0.3); // him far behind
        face(4, 2, 0.03);
        let mut memories = vec![Memory {
            id: "m".into(),
            kind: MemoryKind::OnThisDay,
            title: "t".into(),
            photo_ids: (1..=6).collect(),
            hero_photo_id: 0,
            hero_thumbnail_path: None,
            score: 0.0,
            year: 2022,
            has_faces: true,
            favorites: 0,
            named_person: true,
            hide_key: String::new(),
        }];
        filter_blocked(&conn, &mut memories, &HashSet::from([2])).unwrap();
        assert_eq!(memories[0].photo_ids, vec![3, 4, 5, 6]);
    }
}
