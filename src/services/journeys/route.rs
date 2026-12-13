//! A journey as a route: where it stopped, how it got there, the track
//! to draw, how high it went, and its days as chapters.
//!
//! Nothing is invented. Between two photos far apart in space the route
//! is drawn straight and marked unknown; a hop too fast for the road is a
//! flight; a photo without a location sits between its neighbours and is
//! marked approximate.

use std::collections::{HashMap, HashSet};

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
/// A journey between homes names where it went on the way when that was
/// at least this far from where it ended.
const VIA_KM: f64 = 80.0;
/// Farther than this from a named place, a stop says how far.
const FAR_KM: f64 = 25.0;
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
    /// The photos to stop at while reliving it (indices into `photos`):
    /// the best of each place and day, 48 at most.
    pub moments: Vec<usize>,
    pub stats: Stats,
    /// Named people in it besides the user, most photos first: (id, photos).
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

    /// "Gangotri", "near Uttarkashi", or, far from anywhere named,
    /// "55 km from Uttarkashi".
    fn name(&self, at: (f64, f64)) -> Option<String> {
        let p = self.0.as_ref()?.nearest_place(at.0, at.1, NAME_KM)?;
        Some(if p.km <= AT_PLACE_KM {
            p.name
        } else if p.km <= FAR_KM {
            format!("near {}", p.name)
        } else {
            format!("{} km from {}", (p.km / 5.0).round() as i64 * 5, p.name)
        })
    }
}

/// How far `p` is from the straight line between `a` and `b` (flat-earth
/// approximation, fine at trip scale).
pub(crate) fn off_line_km(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let k = (a.0.to_radians().cos() + b.0.to_radians().cos()) / 2.0;
    let xy = |q: (f64, f64)| (q.1 * k * 111.32, q.0 * 110.57);
    let (p, a, b) = (xy(p), xy(a), xy(b));
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (cx, cy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt()
}

/// A name that only says how far a spot is from somewhere.
fn is_far(label: &str) -> bool {
    label.contains(" km from ")
}

/// The place in a stop's name: "Uttarkashi" from "near Uttarkashi",
/// "beyond Uttarkashi" or "55 km from Uttarkashi".
pub fn place_of(label: &str) -> &str {
    let label = label.strip_prefix("near ").unwrap_or(label);
    let label = label.strip_prefix("beyond ").unwrap_or(label);
    match label.split_once(" km from ") {
        Some((km, place)) if km.chars().all(|c| c.is_ascii_digit()) => place,
        _ => label,
    }
}

/// The title: where it went, from where.
fn title(kind: JourneyKind, b: &Built, start: &chrono::NaiveDateTime) -> String {
    let plain = |s: &Option<String>| s.as_deref().map(|s| place_of(s).to_string());
    let via = plain(&b.via_name)
        .map(|v| format!(", via {v}"))
        .unwrap_or_default();
    match (kind, plain(&b.origin_name), plain(&b.farthest_name)) {
        (JourneyKind::Move, _, Some(to)) => format!("Moving to {to}{via}"),
        (_, Some(from), Some(to)) if from != to => format!("{from} to {to}{via}"),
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
    /// Where a journey between homes went on the way.
    via_name: Option<String>,
}

/// The route of a journey from its photos, with its stops named.
fn build(journey: &Journey, shots: &[&Shot], namer: &Namer) -> Built {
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

    // Names for the stops. A spot far from any named place whose nearest
    // town the journey never went through (over a ridge, across a bay)
    // takes the last place it did go through: "beyond Uttarkashi".
    for stop in stops.iter_mut().filter(|s| s.role != StopRole::Passing) {
        stop.name = namer.name((stop.lat, stop.lon));
    }
    let passed: HashSet<String> = stops
        .iter()
        .filter_map(|s| s.name.as_deref())
        .filter(|n| !is_far(n))
        .map(|n| place_of(n).to_string())
        .collect();
    let mut last_passed: Option<String> = None;
    for stop in stops.iter_mut() {
        let Some(name) = stop.name.clone() else {
            continue;
        };
        if !is_far(&name) {
            last_passed = Some(place_of(&name).to_string());
        } else if !passed.contains(place_of(&name)) {
            if let Some(p) = &last_passed {
                stop.name = Some(format!("beyond {p}"));
            }
        }
    }
    let origin_name = match stops.first() {
        Some(s) if s.role == StopRole::Home => s.name.clone(),
        _ => journey.origin.and_then(|o| namer.name(o)),
    };
    // Where it went: the stop at the farthest point of a round trip, but
    // the new home of a move or of travel between homes.
    let at_farthest = {
        let (lat, lon) = journey.farthest;
        stops
            .iter()
            .filter(|s| s.role != StopRole::Home && s.name.is_some())
            .min_by(|a, b| {
                haversine_km(a.lat, a.lon, lat, lon)
                    .total_cmp(&haversine_km(b.lat, b.lon, lat, lon))
            })
            .and_then(|s| s.name.clone())
            .or_else(|| namer.name(journey.farthest))
    };
    let (farthest_name, via_name) = match (journey.kind, journey.destination) {
        (JourneyKind::Move | JourneyKind::BetweenHomes, Some(to)) => match namer.name(to) {
            Some(home) => {
                // "via" only for a real detour: well off the straight way
                // between the two homes, not just past either end.
                let detour = journey.origin.is_some_and(|from| {
                    let leg = haversine_km(from.0, from.1, to.0, to.1);
                    off_line_km(journey.farthest, from, to) > VIA_KM.max(0.25 * leg)
                });
                let via = at_farthest.filter(|f| detour && place_of(f) != place_of(&home));
                (Some(home), via)
            }
            None => (at_farthest, None),
        },
        _ => (at_farthest, None),
    };
    let places = {
        let mut seen: Vec<String> = stops
            .iter()
            .filter(|s| s.role == StopRole::Stop)
            .filter_map(|s| s.name.as_deref())
            .map(|n| place_of(n).to_string())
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
        via_name,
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

/// The named people in these photos besides the user, most photos first.
fn people(conn: &Connection, ids: &[i64]) -> Vec<(i64, usize)> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT f.cluster_id, COUNT(DISTINCT f.photo_id)
               FROM faces f JOIN face_clusters c ON c.id = f.cluster_id
              WHERE f.photo_id IN ({marks})
                AND TRIM(COALESCE(c.name, '')) != ''
                AND NOT EXISTS (SELECT 1 FROM person_marks pm WHERE pm.cluster_id = c.id AND pm.is_you = 1)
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
pub fn route(conn: &Connection, journey: &Journey, avoid: &HashSet<i64>) -> Route {
    let all = load_shots(conn);
    let shots = shots_of(&all, journey);
    let namer = Namer::new();
    let built = build(journey, &shots, &namer);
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
    let title = title(journey.kind, &built, &journey.start);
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
    // A day is where it went: "Salur → Kondagaon", or one place.
    for c in chapters.iter_mut() {
        let places: Vec<&str> = photos[c.first_photo..c.first_photo + c.photo_count]
            .iter()
            .filter_map(|p| p.stop)
            .filter(|&s| stops[s].role == StopRole::Stop)
            .filter_map(|s| stops[s].name.as_deref())
            .map(place_of)
            .collect();
        c.label = match (places.first(), places.last()) {
            (Some(a), Some(b)) if a != b => Some(format!("{a} → {b}")),
            (Some(a), _) => Some(a.to_string()),
            _ => None,
        };
    }
    let scores = photo_scores(conn, &journey.photo_ids, avoid);
    let moments = pick_moments(&photos, &scores, built.stats.highest_photo);

    Route {
        id: journey.id.clone(),
        kind: journey.kind,
        title,
        origin_name: built.origin_name,
        start: fmt(&journey.start),
        end: fmt(&journey.end),
        stops,
        segments: built.segments,
        photos,
        chapters,
        moments,
        stats: built.stats,
        people: people(conn, &journey.photo_ids),
        bbox: built.bbox,
    }
}

/// Every journey, for a list, newest first.
pub fn summaries(conn: &Connection, journeys: &[Journey], avoid: &HashSet<i64>) -> Vec<Summary> {
    let all = load_shots(conn);
    let namer = Namer::new();
    let mut out: Vec<Summary> = journeys
        .iter()
        .map(|j| {
            let shots = shots_of(&all, j);
            let built = build(j, &shots, &namer);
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
            let scores = photo_scores(conn, &j.photo_ids, avoid);
            let cover = j
                .photo_ids
                .iter()
                .filter_map(|id| scores.get(id).map(|s| (*id, *s)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(id, _)| id)
                .or_else(|| crate::services::album_suggestions::pick_cover(conn, &j.photo_ids));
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
                title: title(j.kind, &built, &j.start),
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

/// How good each photo is to show while reliving a journey: favourites
/// and the user's taste first, then sharpness, people they know, and
/// wide shots. Videos, the spare shots of a burst, and `avoid` (clutter:
/// screenshots, notes) are left out.
fn photo_scores(conn: &Connection, ids: &[i64], avoid: &HashSet<i64>) -> HashMap<i64, f64> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let full = format!(
            "SELECT p.id, COALESCE(p.is_favorite, 0),
                    COALESCE((SELECT t.score FROM photo_taste t WHERE t.photo_id = p.id), 0),
                    (SELECT q.sharpness FROM photo_quality q WHERE q.photo_id = p.id),
                    (SELECT COUNT(*) FROM faces f JOIN face_clusters c ON c.id = f.cluster_id
                      WHERE f.photo_id = p.id AND TRIM(COALESCE(c.name, '')) != ''),
                    COALESCE(p.width, 0) >= COALESCE(p.height, 0),
                    COALESCE(p.media_type, 'photo') = 'video'
                     OR EXISTS (SELECT 1 FROM photo_stack_members psm
                                  JOIN photo_stacks ps ON ps.id = psm.stack_id
                                 WHERE psm.photo_id = p.id AND ps.dismissed = FALSE
                                   AND psm.is_cover = FALSE)
               FROM photos p WHERE p.id IN ({marks})"
        );
        let Ok(mut stmt) = conn.prepare(&full) else {
            continue;
        };
        let rows = stmt.query_map(params_from_iter(chunk), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, bool>(6)?,
            ))
        });
        let Ok(rows) = rows else { continue };
        for (id, favourite, taste, sharpness, named, wide, left_out) in rows.flatten() {
            if left_out || avoid.contains(&id) {
                continue;
            }
            let sharp = match sharpness {
                Some(s) if s < f64::from(crate::services::quality::BLURRY) => -6.0,
                Some(s) if s < f64::from(crate::services::quality::SOFT) => -1.0,
                _ => 0.0,
            };
            let score = 3.0 * f64::from(u8::from(favourite))
                + 2.0 * taste
                + sharp
                + 0.5 * named.min(2) as f64
                + 0.3 * f64::from(u8::from(wide));
            out.insert(id, score);
        }
    }
    out
}

/// The most moments a journey stops at.
const MAX_MOMENTS: usize = 48;
/// Photos within this long and this far of each other are one scene.
const SCENE_MINUTES: i64 = 25;
const SCENE_KM: f64 = 3.0;
/// At most this many moments from one scene, this far apart in time.
const SCENE_MOMENTS: usize = 4;
const MOMENT_SPACING_SECONDS: i64 = 90;

/// The moments of a journey: the best photo of every day and of as many
/// scenes as fit, then more from the bigger scenes, a few dozen in all
/// (more for journeys with more photos), in time order. The highest
/// point is always one.
pub(crate) fn pick_moments(
    photos: &[RoutePhoto],
    scores: &HashMap<i64, f64>,
    highest: Option<i64>,
) -> Vec<usize> {
    let eligible: Vec<usize> = (0..photos.len())
        .filter(|&k| scores.contains_key(&photos[k].photo_id))
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }
    // A few minutes to watch: ~16 moments for 100 photos, 48 at most.
    let target = ((1.6 * (eligible.len() as f64).sqrt()).round() as usize)
        .clamp(eligible.len().min(6), MAX_MOMENTS);
    let time = |k: usize| super::parse_time(&photos[k].taken);
    // Scenes, in time order.
    let mut scenes: Vec<Vec<usize>> = Vec::new();
    for &k in &eligible {
        let starts_new = scenes.last().and_then(|s| s.first()).is_none_or(|&first| {
            let last = *scenes.last().and_then(|s| s.last()).unwrap_or(&first);
            let gap = time(last)
                .zip(time(k))
                .map(|(a, b)| (b - a).num_minutes())
                .unwrap_or(i64::MAX);
            let (a, b) = (&photos[first], &photos[k]);
            gap > SCENE_MINUTES || haversine_km(a.lat, a.lon, b.lat, b.lon) > SCENE_KM
        });
        if starts_new {
            scenes.push(Vec::new());
        }
        if let Some(s) = scenes.last_mut() {
            s.push(k);
        }
    }
    let score = |k: usize| scores[&photos[k].photo_id];
    for s in scenes.iter_mut() {
        s.sort_by(|&a, &b| score(b).total_cmp(&score(a)).then(a.cmp(&b)));
    }
    let mut chosen: Vec<usize> = Vec::new();
    let far_enough = |chosen: &[usize], k: usize| {
        chosen.iter().all(|&c| {
            time(c)
                .zip(time(k))
                .map(|(a, b)| (b - a).num_seconds().abs() >= MOMENT_SPACING_SECONDS)
                .unwrap_or(true)
        })
    };
    // Every day once.
    let mut days: Vec<i64> = eligible.iter().map(|&k| photos[k].day).collect();
    days.dedup();
    for day in days {
        if let Some(best) = scenes
            .iter()
            .filter_map(|s| s.first().copied())
            .filter(|&k| photos[k].day == day)
            .max_by(|&a, &b| score(a).total_cmp(&score(b)))
        {
            chosen.push(best);
        }
    }
    if let Some(top) = highest.and_then(|id| photos.iter().position(|p| p.photo_id == id)) {
        if scores.contains_key(&photos[top].photo_id) && !chosen.contains(&top) {
            chosen.push(top);
        }
    }
    // Then by rounds: the best of each scene, bigger scenes first, then
    // seconds from scenes big enough for them.
    for round in 0..SCENE_MOMENTS {
        let mut order: Vec<&Vec<usize>> = scenes.iter().filter(|s| s.len() > round * 4).collect();
        order.sort_by(|a, b| {
            let key = |s: &Vec<usize>| (s.len() as f64).sqrt() + 0.3 * score(s[0]);
            key(b).total_cmp(&key(a))
        });
        for s in order {
            if chosen.len() >= target {
                break;
            }
            let taken = s.iter().filter(|k| chosen.contains(k)).count();
            if taken > round {
                continue;
            }
            if let Some(&k) = s
                .iter()
                .find(|&&k| !chosen.contains(&k) && far_enough(&chosen, k))
            {
                chosen.push(k);
            }
        }
    }
    chosen.sort_unstable();
    chosen.dedup();
    chosen
}

#[cfg(test)]
pub(crate) fn build_for_test(
    journey: &Journey,
    shots: &[Shot],
) -> (Vec<Stop>, Vec<Segment>, Stats) {
    let refs = shots_of(shots, journey);
    let b = build(journey, &refs, &Namer(None));
    (b.stops, b.segments, b.stats)
}
