//! A memory told as a short story: an opening title, chapters as the days
//! and places change, and each photo held for as long as it deserves, with
//! a slow drift toward the faces in it.
//!
//! This decides the story (order, chapters, pacing, where to look); the
//! app plays it.

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use rusqlite::{params_from_iter, Connection, Result as SqliteResult};

use crate::services::story;

/// Photos a story keeps at most: about two and a half minutes.
pub const MAX_SHOTS: usize = 40;

const BASE_HOLD_MS: u32 = 3400;

/// One photo on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub photo_id: i64,
    pub hold_ms: u32,
    /// Where to drift toward, as fractions of the photo (the largest face,
    /// or a little above the middle).
    pub focus: (f32, f32),
}

/// A run of photos from one day and place.
#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    /// "Saturday, 12 October · Bern"; none when the story has one chapter.
    pub label: Option<String>,
    pub shots: Vec<Shot>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reel {
    pub title: String,
    /// When and where, for under the title: "October 2023 · Bern and Thun".
    pub subtitle: String,
    pub chapters: Vec<Chapter>,
}

struct Frame {
    id: i64,
    taken: Option<NaiveDateTime>,
    city: Option<String>,
    favorite: bool,
    taste: f32,
    face: Option<(f32, f32)>,
    faces: i64,
}

/// The story of these photos (a memory's, already curated), titled `title`.
/// Videos are left out.
pub fn build(conn: &Connection, photo_ids: &[i64], title: &str) -> SqliteResult<Reel> {
    let mut frames = load(conn, photo_ids)?;
    frames.sort_by_key(|f| (f.taken.is_none(), f.taken, f.id));
    let frames = keep_best(frames, MAX_SHOTS);

    let facts = story::Facts::gather(conn, &frames.iter().map(|f| f.id).collect::<Vec<_>>());
    let subtitle = subtitle(&frames, &facts);

    let days = distinct(frames.iter().map(|f| f.taken.map(|t| t.date())));
    let cities = distinct(frames.iter().map(|f| f.city.clone()));
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut last: Option<(Option<NaiveDate>, Option<String>)> = None;
    for f in &frames {
        let day = f.taken.map(|t| t.date());
        let here = (day, f.city.clone());
        let new_chapter = match &last {
            None => true,
            Some((d, c)) => {
                (days > 1 && *d != day) || (cities > 1 && *c != f.city && f.city.is_some())
            }
        };
        if new_chapter {
            let label = (days > 1 || cities > 1)
                .then(|| chapter_label(day, f.city.as_deref(), days > 1, cities > 1));
            chapters.push(Chapter {
                label: label.filter(|l| !l.is_empty()),
                shots: Vec::new(),
            });
        }
        last = Some(here);
        chapters
            .last_mut()
            .expect("a chapter was just pushed")
            .shots
            .push(shot(f));
    }
    // A chapter of one photo isn't worth a title card of its own.
    for c in &mut chapters {
        if c.shots.len() < 2 {
            c.label = None;
        }
    }
    Ok(Reel {
        title: title.to_string(),
        subtitle,
        chapters,
    })
}

fn shot(f: &Frame) -> Shot {
    let mut hold = BASE_HOLD_MS;
    if f.favorite {
        hold += 1400;
    }
    if f.taste > 0.5 {
        hold += 600;
    }
    if f.faces >= 3 {
        // Group shots take longer to take in.
        hold += 500;
    }
    Shot {
        photo_id: f.id,
        hold_ms: hold,
        focus: f.face.unwrap_or((0.5, 0.42)),
    }
}

/// At most `max` frames, in order, dropping the least loved first.
fn keep_best(frames: Vec<Frame>, max: usize) -> Vec<Frame> {
    if frames.len() <= max {
        return frames;
    }
    let mut order: Vec<usize> = (0..frames.len()).collect();
    order.sort_by(|&a, &b| {
        let key = |f: &Frame| (f.favorite, f.taste + 0.1 * f.faces.min(3) as f32);
        let (fa, fb) = (key(&frames[a]), key(&frames[b]));
        fb.0.cmp(&fa.0).then(fb.1.total_cmp(&fa.1)).then(a.cmp(&b))
    });
    let mut keep = vec![false; frames.len()];
    for &i in order.iter().take(max) {
        keep[i] = true;
    }
    frames
        .into_iter()
        .zip(keep)
        .filter_map(|(f, k)| k.then_some(f))
        .collect()
}

fn distinct<T: PartialEq>(items: impl Iterator<Item = Option<T>>) -> usize {
    let mut seen: Vec<T> = Vec::new();
    for item in items.flatten() {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    seen.len()
}

fn chapter_label(
    day: Option<NaiveDate>,
    city: Option<&str>,
    by_day: bool,
    by_place: bool,
) -> String {
    let day = by_day.then(|| {
        day.map(|d| {
            format!(
                "{}, {} {}",
                d.format("%A"),
                d.day(),
                story::month_name(d.month())
            )
        })
    });
    let city = by_place.then_some(city).flatten();
    match (day.flatten(), city) {
        (Some(d), Some(c)) => format!("{d} · {c}"),
        (Some(d), None) => d,
        (None, Some(c)) => c.to_string(),
        (None, None) => String::new(),
    }
}

fn subtitle(frames: &[Frame], facts: &story::Facts) -> String {
    let dates: Vec<NaiveDate> = frames
        .iter()
        .filter_map(|f| f.taken.map(|t| t.date()))
        .collect();
    let when = match (dates.iter().min(), dates.iter().max()) {
        (Some(a), Some(b)) if a == b => {
            format!("{} {} {}", a.day(), story::month_name(a.month()), a.year())
        }
        (Some(a), Some(b)) if (a.year(), a.month()) == (b.year(), b.month()) => {
            format!("{} {}", story::month_name(a.month()), a.year())
        }
        (Some(a), Some(b)) if a.year() == b.year() => format!(
            "{} – {} {}",
            story::month_name(a.month()),
            story::month_name(b.month()),
            a.year()
        ),
        (Some(a), Some(b)) => format!("{} – {}", a.year(), b.year()),
        _ => String::new(),
    };
    let places: Vec<&str> = facts
        .places
        .iter()
        .take(2)
        .map(|p| p.city.as_str())
        .collect();
    let where_ = match places.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} and {b}"),
        _ => unreachable!(),
    };
    match (when.is_empty(), where_.is_empty()) {
        (false, false) => format!("{when} · {where_}"),
        (false, true) => when,
        (true, false) => where_,
        (true, true) => String::new(),
    }
}

fn load(conn: &Connection, ids: &[i64]) -> SqliteResult<Vec<Frame>> {
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT p.id, p.date_taken, p.location_city, COALESCE(p.is_favorite, FALSE),
                    (SELECT score FROM photo_taste WHERE photo_id = p.id),
                    (SELECT (f.bbox_x + f.bbox_width / 2) || ',' || (f.bbox_y + f.bbox_height / 2)
                       FROM faces f WHERE f.photo_id = p.id AND f.user_confirmed >= 0
                       ORDER BY f.bbox_width * f.bbox_height DESC LIMIT 1),
                    (SELECT COUNT(*) FROM faces f WHERE f.photo_id = p.id AND f.user_confirmed >= 0)
             FROM photos p
             WHERE p.id IN ({marks}) AND p.is_trashed = FALSE AND p.media_type = 'photo'"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk), |row| {
            let taken: Option<String> = row.get(1)?;
            let face: Option<String> = row.get(5)?;
            Ok(Frame {
                id: row.get(0)?,
                taken: taken.as_deref().and_then(parse_taken),
                city: row
                    .get::<_, Option<String>>(2)?
                    .filter(|c| !c.trim().is_empty()),
                favorite: row.get(3)?,
                taste: row.get::<_, Option<f64>>(4)?.unwrap_or(0.0) as f32,
                face: face.as_deref().and_then(parse_point),
                faces: row.get(6)?,
            })
        })?;
        for row in rows {
            out.push(row?);
        }
    }
    // Keep the caller's set but in a stable order for equal timestamps.
    let index: HashMap<i64, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    out.sort_by_key(|f| index.get(&f.id).copied().unwrap_or(usize::MAX));
    Ok(out)
}

fn parse_taken(s: &str) -> Option<NaiveDateTime> {
    let s = s.get(..19).unwrap_or(s);
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S"))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(12, 0, 0))
        })
}

fn parse_point(s: &str) -> Option<(f32, f32)> {
    let (x, y) = s.split_once(',')?;
    let (x, y): (f32, f32) = (x.trim().parse().ok()?, y.trim().parse().ok()?);
    (x.is_finite() && y.is_finite()).then_some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(id: i64, day: u32, city: &str, favorite: bool) -> Frame {
        Frame {
            id,
            taken: NaiveDate::from_ymd_opt(2023, 10, day)
                .and_then(|d| d.and_hms_opt(10, 0, id as u32)),
            city: Some(city.into()),
            favorite,
            taste: 0.0,
            face: None,
            faces: 0,
        }
    }

    #[test]
    fn favourites_survive_trimming_and_order_is_kept() {
        let frames: Vec<Frame> = (0..10).map(|i| frame(i, 1, "Bern", i % 3 == 0)).collect();
        let kept = keep_best(frames, 4);
        assert_eq!(
            kept.iter().map(|f| f.id).collect::<Vec<_>>(),
            vec![0, 3, 6, 9]
        );
    }

    #[test]
    fn favourites_and_groups_are_held_longer() {
        let mut f = frame(1, 1, "Bern", false);
        assert_eq!(shot(&f).hold_ms, BASE_HOLD_MS);
        f.favorite = true;
        f.faces = 4;
        assert_eq!(shot(&f).hold_ms, BASE_HOLD_MS + 1400 + 500);
        assert_eq!(shot(&f).focus, (0.5, 0.42));
    }

    #[test]
    fn chapter_labels_say_what_changed() {
        let d = NaiveDate::from_ymd_opt(2023, 10, 14);
        assert_eq!(
            chapter_label(d, Some("Bern"), true, true),
            "Saturday, 14 October · Bern"
        );
        assert_eq!(chapter_label(d, Some("Bern"), false, true), "Bern");
        assert_eq!(chapter_label(d, None, true, false), "Saturday, 14 October");
    }

    #[test]
    fn a_memory_with_faces_becomes_chapters_with_focus() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open_for_drive(dir.path()).unwrap();
        crate::db::create_schema(&db.conn).unwrap();
        crate::db::migrations::run_migrations(&db.conn).unwrap();
        let conn = &db.conn;
        for (id, day, city) in [
            (1, "2019-12-05 10:00:00", "Kyoto"),
            (2, "2019-12-05 11:00:00", "Kyoto"),
            (3, "2019-12-06 09:00:00", "Osaka"),
            (4, "2019-12-06 10:00:00", "Osaka"),
        ] {
            conn.execute(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, date_taken, location_city)
                 VALUES (?1, ?2, ?2, ?2, 1, ?3, ?4)",
                rusqlite::params![id, format!("p{id}.jpg"), day, city],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height, embedding, confidence)
             VALUES (2, 0.6, 0.2, 0.2, 0.3, zeroblob(2048), 0.9)",
            [],
        )
        .unwrap();
        let reel = build(conn, &[1, 2, 3, 4], "A trip").unwrap();
        assert_eq!(reel.chapters.len(), 2);
        assert!(reel.chapters[0].label.as_deref().unwrap().contains("Kyoto"));
        let shot = &reel.chapters[0].shots[1];
        assert_eq!(shot.photo_id, 2);
        assert!((shot.focus.0 - 0.7).abs() < 1e-4 && (shot.focus.1 - 0.35).abs() < 1e-4);
        assert!(reel.subtitle.contains("December 2019"), "{}", reel.subtitle);
    }

    #[test]
    fn points_parse_and_clamp() {
        assert_eq!(parse_point("0.25,0.4"), Some((0.25, 0.4)));
        assert_eq!(parse_point("1.4,-0.1"), Some((1.0, 0.0)));
        assert_eq!(parse_point("x,1"), None);
    }
}
