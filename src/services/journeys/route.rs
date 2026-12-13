//! A journey as a route: where it stopped, how it got there, the track
//! to draw, how high it went, and its days as chapters.
//!
//! Nothing is invented. Between two photos far apart in space the route
//! is drawn straight and marked unknown; a hop too fast for the road is a
//! flight; a photo without a location sits between its neighbours and is
//! marked approximate.

use std::collections::HashMap;

use rusqlite::{params_from_iter, Connection};
use serde::Serialize;

use super::{load_shots, Journey, JourneyKind, Shot};
use crate::services::album_suggestions::haversine_km;
use crate::services::geocoding::GeocodingService;

/// Photos within this of a stop's centre are at that stop.
const STOP_KM: f64 = 6.0;
/// Farther than this between two photos: the way between is unknown.
const UNKNOWN_KM: f64 = 30.0;
/// A hop at least this long and this fast was flown.
const FLIGHT_KM: f64 = 250.0;
const FLIGHT_KMH: f64 = 150.0;
/// A stop this short with this few photos was passed through.
const PASSING_MINUTES: i64 = 30;
const PASSING_PHOTOS: usize = 2;
/// Moving this fast between photos, they were taken in the air.
const AIRBORNE_KMH: f64 = 200.0;
/// Height changes smaller than this are a phone's altitude wandering,
/// not a climb.
const CLIMB_STEP_M: f64 = 30.0;
/// Places farther than this from any named place go unnamed.
const NAME_KM: f64 = 60.0;
/// Within this of a place, a stop is that place; farther, "near" it.
const AT_PLACE_KM: f64 = 8.0;
/// Track points closer than this to the line they'd be on are dropped.
const SIMPLIFY_M: f64 = 25.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopRole {
    /// Home, where it set out from or came back to.
    Home,
    Stop,
    /// Passed through: a photo or two, briefly.
    Passing,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stop {
    pub lat: f64,
    pub lon: f64,
    pub role: StopRole,
    /// "Gangotri", "near Uttarkashi"; none where nothing is named nearby.
    pub name: Option<String>,
    pub arrive: Option<String>,
    pub leave: Option<String>,
    pub photo_count: usize,
    /// Index into `photos` of its first photo.
    pub first_photo: Option<usize>,
    pub highest_m: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentMode {
    /// Photos close together: the way actually taken.
    Track,
    /// Far apart with nothing between: drawn straight, way unknown.
    Unknown,
    Flight,
}

/// A stretch of the route drawn one way. Points are `[lon, lat, alt]`
/// (alt 0 when unknown).
#[derive(Debug, Clone, Serialize)]
pub struct Segment {
    pub mode: SegmentMode,
    pub points: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoutePhoto {
    pub photo_id: i64,
    pub taken: String,
    pub lat: f64,
    pub lon: f64,
    pub alt: Option<f64>,
    /// No location of its own: placed between its neighbours.
    pub approximate: bool,
    /// 1 on the first day.
    pub day: i64,
    pub stop: Option<usize>,
    pub thumbnail_path: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub is_video: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Chapter {
    pub day: i64,
    pub date: String,
    pub label: Option<String>,
    pub first_photo: usize,
    pub photo_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub km: f64,
    pub days: i64,
    /// Named places stopped at (not passed through), counted once each.
    pub places: usize,
    pub highest_m: Option<f64>,
    pub highest_photo: Option<i64>,
    /// Total climb, from the cleaned altitudes.
    pub climb_m: Option<f64>,
    pub flights: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Route {
    pub id: String,
    pub kind: JourneyKind,
    pub title: String,
    pub origin_name: Option<String>,
    pub start: String,
    pub end: String,
    pub stops: Vec<Stop>,
    pub segments: Vec<Segment>,
    pub photos: Vec<RoutePhoto>,
    pub chapters: Vec<Chapter>,
    pub stats: Stats,
    /// Named people (and the user) in it, most photos first: (id, photos).
    pub people: Vec<(i64, usize)>,
    /// [west, south, east, north].
    pub bbox: [f64; 4],
}

/// A journey for a list: what it was, in a line, and a sketch of its path.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub id: String,
    pub kind: JourneyKind,
    pub title: String,
    pub start: String,
    pub end: String,
    pub days: i64,
    pub km: f64,
    pub highest_m: Option<f64>,
    pub photo_count: usize,
    pub cover_photo_id: Option<i64>,
    pub cover_thumbnail_path: Option<String>,
    /// A few dozen `[lon, lat]` points tracing it.
    pub sketch: Vec<[f64; 2]>,
    pub bbox: [f64; 4],
}

/// Altitudes as phones record them: sometimes absent, sometimes a wild
/// jump. Impossible values go; a value far from its neighbours' median is
/// replaced by it.
pub(crate) fn clean_altitudes(raw: &[Option<f64>]) -> Vec<Option<f64>> {
    let sane: Vec<Option<f64>> = raw
        .iter()
        .map(|a| a.filter(|a| (-450.0..=8_900.0).contains(a)))
        .collect();
    (0..sane.len())
        .map(|i| {
            let a = sane[i]?;
            let mut around: Vec<f64> = (i.saturating_sub(2)..(i + 3).min(sane.len()))
                .filter(|&j| j != i)
                .filter_map(|j| sane[j])
                .collect();
            if around.len() < 2 {
                return Some(a);
            }
            around.sort_by(f64::total_cmp);
            let median = around[around.len() / 2];
            Some(if (a - median).abs() > 800.0 {
                median
            } else {
                a
            })
        })
        .collect()
}

/// Total climb, counting a rise only once it's more than a phone's
/// altitude wanders.
pub(crate) fn climb_of(heights: &[f64]) -> f64 {
    let Some(&first) = heights.first() else {
        return 0.0;
    };
    let mut anchor = first;
    let mut total = 0.0;
    for &h in &heights[1..] {
        if h - anchor >= CLIMB_STEP_M {
            total += h - anchor;
            anchor = h;
        } else if anchor - h >= CLIMB_STEP_M {
            anchor = h;
        }
    }
    total
}

/// Douglas–Peucker on `[lon, lat, alt]`, in local metres.
fn simplify(points: &[[f64; 3]], tolerance_m: f64) -> Vec<[f64; 3]> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let lat0 = points[0][1].to_radians();
    let xy = |p: &[f64; 3]| (p[0] * 111_320.0 * lat0.cos(), p[1] * 110_540.0);
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (ax, ay) = xy(&points[a]);
        let (bx, by) = xy(&points[b]);
        let (dx, dy) = (bx - ax, by - ay);
        let len = (dx * dx + dy * dy).sqrt();
        let mut worst = (0.0, a);
        for (i, p) in points.iter().enumerate().take(b).skip(a + 1) {
            let (px, py) = xy(p);
            let d = if len < 1e-9 {
                ((px - ax).powi(2) + (py - ay).powi(2)).sqrt()
            } else {
                ((px - ax) * dy - (py - ay) * dx).abs() / len
            };
            if d > worst.0 {
                worst = (d, i);
            }
        }
        if worst.0 > tolerance_m {
            keep[worst.1] = true;
            stack.push((a, worst.1));
            stack.push((worst.1, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(p, _)| *p)
        .collect()
}

fn fmt(t: &chrono::NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// Names for places, when the place data is installed.
struct Namer(Option<GeocodingService>);

impl Namer {
    fn new() -> Namer {
        let path = crate::db::geonames::geonames_db_path();
        Namer(
            path.exists()
                .then(|| GeocodingService::new(&path).ok())
                .flatten(),
        )
    }

    fn name(&self, at: (f64, f64)) -> Option<String> {
        let p = self.0.as_ref()?.nearest_place(at.0, at.1, NAME_KM)?;
        Some(if p.km <= AT_PLACE_KM {
            p.name
        } else {
            format!("near {}", p.name)
        })
    }
}

/// The title: where it went, from where.
fn title(
    kind: JourneyKind,
    origin: Option<&str>,
    farthest: Option<&str>,
    start: &chrono::NaiveDateTime,
) -> String {
    let plain = |s: &str| s.strip_prefix("near ").unwrap_or(s).to_string();
    match (kind, origin.map(plain), farthest.map(plain)) {
        (JourneyKind::Move, _, Some(to)) => format!("Moving to {to}"),
        (_, Some(from), Some(to)) if from != to => format!("{from} to {to}"),
        (_, _, Some(to)) => format!("Away in {to}"),
        _ => format!("A journey, {}", start.format("%B %Y")),
    }
}

/// A photo placed on the route: its index among the journey's photos,
/// where (lat, lon, height), whether that's estimated, and its stop.
type Placed = (usize, f64, f64, Option<f64>, bool, Option<usize>);

struct Built {
    stops: Vec<Stop>,
    segments: Vec<Segment>,
    photos: Vec<Placed>,
    stats: Stats,
    bbox: [f64; 4],
    origin_name: Option<String>,
    farthest_name: Option<String>,
}

/// The route of a journey from its photos. `named` decides whether places
/// get names (lists name only what their titles need).
fn build(journey: &Journey, shots: &[&Shot], namer: &Namer, name_stops: bool) -> Built {
    let located: Vec<usize> = (0..shots.len())
        .filter(|&i| shots[i].at.is_some())
        .collect();
    // Photos taken from a plane: their height is the plane's, not the
    // land's, so it doesn't count.
    let airborne = |k: usize| -> bool {
        let at = |i: usize| shots[i].at.unwrap_or_default();
        let fast = |a: usize, b: usize| {
            let (pa, pb) = (at(a), at(b));
            let km = haversine_km(pa.0, pa.1, pb.0, pb.1);
            let hours = (shots[b].t - shots[a].t).num_seconds().abs() as f64 / 3600.0;
            km >= 20.0 && km / hours.max(1.0 / 60.0) >= AIRBORNE_KMH
        };
        (k > 0 && fast(located[k - 1], located[k]))
            || (k + 1 < located.len() && fast(located[k], located[k + 1]))
    };
    let raw: Vec<Option<f64>> = (0..located.len())
        .map(|k| shots[located[k]].alt.filter(|_| !airborne(k)))
        .collect();
    let alts = clean_altitudes(&raw);
    let alt_of: HashMap<usize, Option<f64>> =
        located.iter().copied().zip(alts.iter().copied()).collect();

    // Stops: consecutive located photos near one another.
    let mut stops: Vec<Stop> = Vec::new();
    let mut stop_of: HashMap<usize, usize> = HashMap::new();
    let mut sums: Vec<(f64, f64, usize)> = Vec::new();
    if let Some(origin) = journey.origin {
        stops.push(Stop {
            lat: origin.0,
            lon: origin.1,
            role: StopRole::Home,
            name: None,
            arrive: None,
            leave: None,
            photo_count: 0,
            first_photo: None,
            highest_m: None,
        });
        sums.push((origin.0, origin.1, 1));
    }
    for &i in &located {
        let at = shots[i].at.unwrap_or_default();
        let current = stops
            .len()
            .checked_sub(1)
            .filter(|&k| stops[k].role != StopRole::Home);
        let same = current.is_some_and(|k| {
            let (la, lo, n) = sums[k];
            haversine_km(la / n as f64, lo / n as f64, at.0, at.1) <= STOP_KM
        });
        if !same {
            stops.push(Stop {
                lat: at.0,
                lon: at.1,
                role: StopRole::Stop,
                name: None,
                arrive: Some(fmt(&shots[i].t)),
                leave: None,
                photo_count: 0,
                first_photo: Some(i),
                highest_m: None,
            });
            sums.push((0.0, 0.0, 0));
        }
        let k = stops.len() - 1;
        let s = &mut sums[k];
        s.0 += at.0;
        s.1 += at.1;
        s.2 += 1;
        let stop = &mut stops[k];
        stop.photo_count += 1;
        stop.leave = Some(fmt(&shots[i].t));
        stop.lat = s.0 / s.2 as f64;
        stop.lon = s.1 / s.2 as f64;
        if let Some(a) = alt_of.get(&i).copied().flatten() {
            stop.highest_m = Some(stop.highest_m.map_or(a, |h: f64| h.max(a)));
        }
        stop_of.insert(i, k);
    }
    for stop in stops.iter_mut().filter(|s| s.role == StopRole::Stop) {
        let minutes = match (&stop.arrive, &stop.leave) {
            (Some(a), Some(l)) => super::parse_time(l)
                .zip(super::parse_time(a))
                .map(|(l, a)| (l - a).num_minutes())
                .unwrap_or(0),
            _ => 0,
        };
        if stop.photo_count <= PASSING_PHOTOS && minutes < PASSING_MINUTES {
            stop.role = StopRole::Passing;
        }
    }
    if let Some(home) = journey.destination {
        stops.push(Stop {
            lat: home.0,
            lon: home.1,
            role: StopRole::Home,
            name: None,
            arrive: None,
            leave: None,
            photo_count: 0,
            first_photo: None,
            highest_m: None,
        });
    }

    // Track: home, every located photo, home again; split where the way
    // changes between taken, unknown and flown.
    let mut points: Vec<([f64; 3], chrono::NaiveDateTime)> = Vec::new();
    let point = |at: (f64, f64), alt: Option<f64>| [at.1, at.0, alt.unwrap_or(0.0)];
    if let Some(o) = journey.origin {
        points.push((point(o, None), journey.left.unwrap_or(journey.start)));
    }
    for &i in &located {
        points.push((
            point(shots[i].at.unwrap_or_default(), alt_of[&i]),
            shots[i].t,
        ));
    }
    if let Some(d) = journey.destination {
        points.push((point(d, None), journey.returned.unwrap_or(journey.end)));
    }
    let mut segments: Vec<Segment> = Vec::new();
    let mut km = 0.0;
    let mut flights = 0;
    for pair in points.windows(2) {
        let ((a, ta), (b, tb)) = (pair[0], pair[1]);
        let d = haversine_km(a[1], a[0], b[1], b[0]);
        km += d;
        let hours = (tb - ta).num_seconds() as f64 / 3600.0;
        let mode = if d >= FLIGHT_KM && hours > 0.0 && d / hours >= FLIGHT_KMH {
            SegmentMode::Flight
        } else if d > UNKNOWN_KM {
            SegmentMode::Unknown
        } else {
            SegmentMode::Track
        };
        match segments.last_mut() {
            Some(s) if s.mode == mode && mode == SegmentMode::Track => s.points.push(b),
            _ => {
                if mode == SegmentMode::Flight {
                    flights += 1;
                }
                segments.push(Segment {
                    mode,
                    points: vec![a, b],
                })
            }
        }
    }
    for s in segments.iter_mut().filter(|s| s.mode == SegmentMode::Track) {
        s.points = simplify(&s.points, SIMPLIFY_M);
    }

    // Every photo placed: its own location, or between its neighbours.
    let mut photos = Vec::with_capacity(shots.len());
    for i in 0..shots.len() {
        if let Some(at) = shots[i].at {
            photos.push((i, at.0, at.1, alt_of[&i], false, stop_of.get(&i).copied()));
            continue;
        }
        let before = located.iter().rev().find(|&&j| j < i).copied();
        let after = located.iter().find(|&&j| j > i).copied();
        let (lat, lon, alt, stop) = match (before, after) {
            (Some(b), Some(a)) => {
                let (pb, pa) = (
                    shots[b].at.unwrap_or_default(),
                    shots[a].at.unwrap_or_default(),
                );
                let span = (shots[a].t - shots[b].t).num_seconds().max(1) as f64;
                let f = ((shots[i].t - shots[b].t).num_seconds() as f64 / span).clamp(0.0, 1.0);
                let near = if f < 0.5 { b } else { a };
                (
                    pb.0 + (pa.0 - pb.0) * f,
                    pb.1 + (pa.1 - pb.1) * f,
                    alt_of[&near],
                    stop_of.get(&near).copied(),
                )
            }
            (Some(j), None) | (None, Some(j)) => {
                let p = shots[j].at.unwrap_or_default();
                (p.0, p.1, alt_of[&j], stop_of.get(&j).copied())
            }
            (None, None) => continue,
        };
        photos.push((i, lat, lon, alt, true, stop));
    }

    let mut bbox = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (p, _) in &points {
        bbox[0] = bbox[0].min(p[0]);
        bbox[1] = bbox[1].min(p[1]);
        bbox[2] = bbox[2].max(p[0]);
        bbox[3] = bbox[3].max(p[1]);
    }

    let cleaned: Vec<f64> = alts.iter().flatten().copied().collect();
    let highest = located
        .iter()
        .filter_map(|&i| alt_of[&i].map(|a| (a, shots[i].id)))
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let climb = (cleaned.len() >= 2).then(|| climb_of(&cleaned));

    // Names: every stop for the route, or only what a title needs.
    let origin_name = journey.origin.and_then(|o| namer.name(o));
    let farthest_name = namer.name(journey.farthest);
    if name_stops {
        for stop in stops.iter_mut().filter(|s| s.role != StopRole::Passing) {
            stop.name = namer.name((stop.lat, stop.lon));
        }
    }
    let places = {
        let mut seen: Vec<String> = stops
            .iter()
            .filter(|s| s.role == StopRole::Stop)
            .filter_map(|s| s.name.as_deref())
            .map(|n| n.strip_prefix("near ").unwrap_or(n).to_string())
            .collect();
        seen.sort();
        seen.dedup();
        seen.len()
    };

    Built {
        stops,
        segments,
        photos,
        stats: Stats {
            km,
            days: journey.days,
            places,
            highest_m: highest.map(|h| h.0),
            highest_photo: highest.map(|h| h.1),
            climb_m: climb,
            flights,
        },
        bbox,
        origin_name,
        farthest_name,
    }
}

fn shots_of<'a>(all: &'a [Shot], journey: &Journey) -> Vec<&'a Shot> {
    let by_id: HashMap<i64, &Shot> = all.iter().map(|s| (s.id, s)).collect();
    journey
        .photo_ids
        .iter()
        .filter_map(|id| by_id.get(id).copied())
        .collect()
}

/// Per photo: thumbnail, size, and whether it's a video.
type PhotoInfo = (Option<String>, Option<i64>, Option<i64>, bool);

fn photo_info(conn: &Connection, ids: &[i64]) -> HashMap<i64, PhotoInfo> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT id, thumbnail_path, width, height, COALESCE(media_type, 'photo') = 'video'
               FROM photos WHERE id IN ({marks})"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
        };
        let rows = stmt.query_map(params_from_iter(chunk), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                (r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, bool>(4)?),
            ))
        });
        if let Ok(rows) = rows {
            out.extend(rows.flatten());
        }
    }
    out
}

/// Named people (and the user) in these photos, most photos first.
fn people(conn: &Connection, ids: &[i64]) -> Vec<(i64, usize)> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT f.cluster_id, COUNT(DISTINCT f.photo_id)
               FROM faces f JOIN face_clusters c ON c.id = f.cluster_id
              WHERE f.photo_id IN ({marks})
                AND (TRIM(COALESCE(c.name, '')) != ''
                     OR EXISTS (SELECT 1 FROM person_marks pm WHERE pm.cluster_id = c.id AND pm.is_you = 1))
                AND NOT EXISTS (SELECT 1 FROM person_marks pm WHERE pm.cluster_id = c.id AND pm.set_aside = 1)
              GROUP BY f.cluster_id"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
        };
        let rows = stmt.query_map(params_from_iter(chunk), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as usize))
        });
        if let Ok(rows) = rows {
            for (id, n) in rows.flatten() {
                *counts.entry(id).or_default() += n;
            }
        }
    }
    let mut out: Vec<(i64, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.truncate(8);
    out
}

/// The full route of one journey.
pub fn route(conn: &Connection, journey: &Journey) -> Route {
    let all = load_shots(conn);
    let shots = shots_of(&all, journey);
    let namer = Namer::new();
    let built = build(journey, &shots, &namer, true);
    let info = photo_info(conn, &journey.photo_ids);
    let start_day = journey.start.date();

    let photos: Vec<RoutePhoto> = built
        .photos
        .iter()
        .map(|&(i, lat, lon, alt, approximate, stop)| {
            let s = shots[i];
            let (thumb, w, h, video) = info
                .get(&s.id)
                .cloned()
                .unwrap_or((None, None, None, false));
            RoutePhoto {
                photo_id: s.id,
                taken: fmt(&s.t),
                lat,
                lon,
                alt,
                approximate,
                day: (s.t.date() - start_day).num_days() + 1,
                stop,
                thumbnail_path: thumb,
                width: w,
                height: h,
                is_video: video,
            }
        })
        .collect();

    // Stops point at their first photo in `photos`, not in the shots.
    let mut stops = built.stops;
    for stop in stops.iter_mut() {
        stop.first_photo = stop.first_photo.and_then(|i| {
            let id = shots[i].id;
            photos.iter().position(|p| p.photo_id == id)
        });
    }

    let mut chapters: Vec<Chapter> = Vec::new();
    for (k, p) in photos.iter().enumerate() {
        match chapters.last_mut() {
            Some(c) if c.day == p.day => c.photo_count += 1,
            _ => chapters.push(Chapter {
                day: p.day,
                date: p.taken[..10].to_string(),
                label: None,
                first_photo: k,
                photo_count: 1,
            }),
        }
    }
    for c in chapters.iter_mut() {
        let mut by_stop: HashMap<usize, usize> = HashMap::new();
        for p in &photos[c.first_photo..c.first_photo + c.photo_count] {
            if let Some(s) = p.stop.filter(|&s| stops[s].role == StopRole::Stop) {
                *by_stop.entry(s).or_default() += 1;
            }
        }
        c.label = by_stop
            .into_iter()
            .max_by_key(|(s, n)| (*n, std::cmp::Reverse(*s)))
            .and_then(|(s, _)| stops[s].name.clone());
    }

    Route {
        id: journey.id.clone(),
        kind: journey.kind,
        title: title(
            journey.kind,
            built.origin_name.as_deref(),
            built.farthest_name.as_deref(),
            &journey.start,
        ),
        origin_name: built.origin_name,
        start: fmt(&journey.start),
        end: fmt(&journey.end),
        stops,
        segments: built.segments,
        photos,
        chapters,
        stats: built.stats,
        people: people(conn, &journey.photo_ids),
        bbox: built.bbox,
    }
}

/// Every journey, for a list, newest first.
pub fn summaries(conn: &Connection, journeys: &[Journey]) -> Vec<Summary> {
    let all = load_shots(conn);
    let namer = Namer::new();
    let mut out: Vec<Summary> = journeys
        .iter()
        .map(|j| {
            let shots = shots_of(&all, j);
            let built = build(j, &shots, &namer, false);
            let mut sketch: Vec<[f64; 2]> = built
                .segments
                .iter()
                .flat_map(|s| s.points.iter().map(|p| [p[0], p[1]]))
                .collect();
            if sketch.len() > 64 {
                let step = sketch.len() as f64 / 64.0;
                sketch = (0..64)
                    .map(|k| sketch[(k as f64 * step) as usize])
                    .collect();
            }
            let cover = crate::services::album_suggestions::pick_cover(conn, &j.photo_ids);
            let cover_thumbnail_path = cover.and_then(|id| {
                conn.query_row(
                    "SELECT thumbnail_path FROM photos WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .ok()
                .flatten()
            });
            Summary {
                id: j.id.clone(),
                kind: j.kind,
                title: title(
                    j.kind,
                    built.origin_name.as_deref(),
                    built.farthest_name.as_deref(),
                    &j.start,
                ),
                start: fmt(&j.start),
                end: fmt(&j.end),
                days: j.days,
                km: built.stats.km,
                highest_m: built.stats.highest_m,
                photo_count: j.photo_ids.len(),
                cover_photo_id: cover,
                cover_thumbnail_path,
                sketch,
                bbox: built.bbox,
            }
        })
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
pub(crate) fn build_for_test(
    journey: &Journey,
    shots: &[Shot],
) -> (Vec<Stop>, Vec<Segment>, Stats) {
    let refs = shots_of(shots, journey);
    let b = build(journey, &refs, &Namer(None), true);
    (b.stops, b.segments, b.stats)
}
