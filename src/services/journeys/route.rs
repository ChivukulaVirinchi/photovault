//! A journey as a route: where it stopped, how it got there, the track
//! to draw, how high it went, and its days as chapters.
//!
//! Nothing is invented. Between two photos far apart in space the route
//! is drawn straight and marked unknown. What was flown is a flight: one
//! straight way over the land from where it left to where it landed (the
//! map draws it rising over that), since where it flew isn't known, only
//! that it did. A photo without a location sits between its
//! neighbours, and one taken on a flight on the flight's line; both are
//! marked approximate.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{params_from_iter, Connection, Row};
use serde::Serialize;

use super::{parse_time, Journey, JourneyKind, Shot};
use crate::services::album_suggestions::haversine_km;
use crate::services::geocoding::GeocodingService;
use crate::services::places::PlacesIndex;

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
/// Nothing on the ground moves this fast: the slowest a plane flies.
const AIRBORNE_KMH: f64 = 200.0;
/// Two photos at least this far apart, at a plane's speed, with less
/// than this to spare had it flown between them at full speed, were both
/// taken from its window: there was no time to be on the ground.
const WINDOW_KM: f64 = 10.0;
const CRUISE_KMH: f64 = 900.0;
const SPARE_HOURS: f64 = 0.2;
/// Faster than a plane goes over the ground: a phone's place jumping.
const FASTEST_KMH: f64 = 1_200.0;
/// A way this long with no photos on it, to or from a place only passed
/// through where a flight began or ended, was flown too.
const CONNECTION_KM: f64 = 400.0;
/// Wrong fixes come one at a time, or a few within this long.
const BAD_FIX_MINUTES: i64 = 10;
/// How many pieces a flight's way is given in (so that a long one is the
/// same line however it is drawn), and how far it bows from the straight
/// way in a small flat sketch, as a part of its length.
const ARC_POINTS: usize = 32;
const BOW: f64 = 0.12;
/// From home to a first photo this far away (or from a last photo this far
/// back to home), with no photos between, was flown: a journey overland
/// leaves photos on the way.
const HOME_FLIGHT_KM: f64 = 700.0;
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
}

impl Stop {
    fn new(at: (f64, f64), role: StopRole) -> Stop {
        Stop {
            lat: at.0,
            lon: at.1,
            role,
            name: None,
            arrive: None,
            leave: None,
            photo_count: 0,
        }
    }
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

/// A stretch of the route drawn one way. Points are `[lon, lat]`.
#[derive(Debug, Clone, Serialize)]
pub struct Segment {
    pub mode: SegmentMode,
    pub points: Vec<[f64; 2]>,
}

/// A flight, from one place on the ground to the next.
#[derive(Debug, Clone, Serialize)]
pub struct Flight {
    /// The photos it was between (indices into the route's photos); none
    /// where it left from or came back to home. The photos between the
    /// two were taken on it.
    pub from: Option<usize>,
    pub to: Option<usize>,
    /// The line it is drawn as, `[lon, lat]`.
    pub way: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoutePhoto {
    pub photo_id: i64,
    pub taken: String,
    pub lat: f64,
    pub lon: f64,
    pub alt: Option<f64>,
    /// Not where it was taken: a photo with no location of its own is
    /// placed between its neighbours, one from a plane on its flight's line.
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
    pub flights: usize,
}

/// A named person in a journey besides the user.
#[derive(Debug, Clone, Serialize)]
pub struct Person {
    pub id: i64,
    pub name: String,
    pub photo_count: usize,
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
    /// The lines of it, for tracing roads and sketching it.
    #[serde(skip)]
    pub segments: Vec<Segment>,
    pub flights: Vec<Flight>,
    pub photos: Vec<RoutePhoto>,
    pub chapters: Vec<Chapter>,
    /// The photos to stop at while reliving it (indices into `photos`):
    /// the best of each place and day, 48 at most.
    pub moments: Vec<usize>,
    pub stats: Stats,
    /// Named people in it besides the user, most photos first.
    pub people: Vec<Person>,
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

/// Altitudes as phones record them: sometimes absent (or a bare zero,
/// which is how many write "not known"), sometimes a wild jump. Those and
/// impossible values go; a value far from its neighbours' median is
/// replaced by it.
pub(crate) fn clean_altitudes(raw: &[Option<f64>]) -> Vec<Option<f64>> {
    let sane: Vec<Option<f64>> = raw
        .iter()
        .map(|a| a.filter(|a| *a != 0.0 && (-450.0..=8_900.0).contains(a)))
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

/// Douglas–Peucker on `[lon, lat]`, in local metres.
pub(crate) fn simplify(points: &[[f64; 2]], tolerance_m: f64) -> Vec<[f64; 2]> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let lat0 = points[0][1].to_radians();
    let xy = |p: &[f64; 2]| (p[0] * 111_320.0 * lat0.cos(), p[1] * 110_540.0);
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

/// Names for places, when the place data is installed: the bundled towns,
/// and the villages, passes and lakes of countries downloaded since.
struct Namer(Option<GeocodingService>, Option<PlacesIndex>);

impl Namer {
    fn new() -> Namer {
        let path = crate::db::geonames::geonames_db_path();
        Namer(
            path.exists()
                .then(|| GeocodingService::new(&path).ok())
                .flatten(),
            PlacesIndex::open_default(),
        )
    }

    /// "Gangotri", "near Uttarkashi", or, far from anywhere named,
    /// "55 km from Uttarkashi".
    fn name(&self, at: (f64, f64)) -> Option<String> {
        self.label(self.1.as_ref(), at)
    }

    /// The same from the towns everyone knows only (the bundled list, not
    /// the villages, passes and lakes of a country's full file): for
    /// titles, which should read "to Leh", not "to Hundar".
    fn known(&self, at: (f64, f64)) -> Option<String> {
        self.label(None, at)
    }

    fn label(&self, places: Option<&PlacesIndex>, at: (f64, f64)) -> Option<String> {
        let p = self
            .0
            .as_ref()?
            .nearest_place_in(places, at.0, at.1, NAME_KM)?;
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
    flights: Vec<Flight>,
    photos: Vec<Placed>,
    stats: Stats,
    bbox: [f64; 4],
    origin_name: Option<String>,
    farthest_name: Option<String>,
    /// Where a journey between homes went on the way.
    via_name: Option<String>,
}
/// A photo's place, unless the phone's fix was wrong: a photo (or a few,
/// minutes apart at most) that leaps away from the one before and
/// straight back, faster than anything on the ground, was never there.
/// It's placed between its neighbours, like one taken without a place.
fn without_bad_fixes(shots: &[&Shot]) -> Vec<Option<(f64, f64)>> {
    let mut at: Vec<Option<(f64, f64)>> = shots.iter().map(|s| s.at).collect();
    let located: Vec<usize> = (0..shots.len()).filter(|&i| at[i].is_some()).collect();
    let km = |x: usize, y: usize| {
        let (p, q) = (
            shots[x].at.unwrap_or_default(),
            shots[y].at.unwrap_or_default(),
        );
        haversine_km(p.0, p.1, q.0, q.1)
    };
    let kmh = |x: usize, y: usize| {
        km(x, y) / ((shots[y].t - shots[x].t).num_seconds().max(1) as f64 / 3600.0)
    };
    let mut k = 0;
    while k + 2 < located.len() {
        let (a, out) = (located[k], located[k + 1]);
        // The first photo back where `a` was, after the leap away.
        let back = (k + 2..located.len())
            .take_while(|&c| {
                (shots[located[c - 1]].t - shots[out].t).num_minutes() <= BAD_FIX_MINUTES
            })
            .find(|&c| {
                let (last, c) = (located[c - 1], located[c]);
                let (away, home) = (km(a, out), km(last, c));
                away > 1.0
                    && home > 1.0
                    && km(a, c) < 0.25 * (away + home)
                    && (kmh(a, out) >= AIRBORNE_KMH || kmh(last, c) >= AIRBORNE_KMH)
            });
        match back {
            Some(c) => {
                for &i in &located[k + 1..c] {
                    at[i] = None;
                }
                k = c;
            }
            None => k += 1,
        }
    }
    at
}

/// A place on the way: home, or a photo with a place.
struct Point {
    /// `[lon, lat]`.
    at: [f64; 2],
    /// None for home when the hour it was left or come back to isn't known.
    t: Option<chrono::NaiveDateTime>,
    /// Which of the journey's photos; none for home.
    shot: Option<usize>,
}

/// The flights of a way: the first and the last point of each. Every
/// point between the two was in the air. `stayed` marks the points that
/// can't have been: home, and places stayed at.
fn flights(points: &[Point], stayed: &[bool]) -> Vec<(usize, usize)> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let km = |i: usize, j: usize| {
        let (a, b) = (points[i].at, points[j].at);
        haversine_km(a[1], a[0], b[1], b[0])
    };
    let hours = |i: usize, j: usize| -> Option<f64> {
        let h = (points[j].t? - points[i].t?).num_seconds() as f64 / 3600.0;
        (h > 0.0).then_some(h)
    };
    // Hop k is from point k to the next.
    let mut flown = vec![false; n - 1];
    let mut aloft = vec![false; n];
    for i in 0..n - 1 {
        for j in i + 1..n {
            if let Some(h) = hours(i, j) {
                let d = km(i, j);
                // Too far too fast for the ground: flown, and any photos
                // between the two were taken on the way.
                if d >= FLIGHT_KM && d / h >= FLIGHT_KMH {
                    flown[i..j].fill(true);
                    aloft[i + 1..j].fill(true);
                }
                // Two photos at a plane's speed, with no time between them
                // to have been on the ground: both from its window. (Not
                // home, which is only somewhere near where it set out.)
                if d >= WINDOW_KM
                    && (AIRBORNE_KMH..=FASTEST_KMH).contains(&(d / h))
                    && h - d / CRUISE_KMH < SPARE_HOURS
                    && points[i].shot.is_some()
                    && points[j].shot.is_some()
                {
                    flown[i..j].fill(true);
                    aloft[i..=j].fill(true);
                }
            }
            // No flight goes on through a place stayed at.
            if stayed[j] {
                break;
            }
        }
    }
    // From home to a first photo far away (or from a last photo far back
    // to home) with none between: a journey overland leaves photos.
    if points[0].shot.is_none() && km(0, 1) >= HOME_FLIGHT_KM {
        flown[0] = true;
    }
    if points[n - 1].shot.is_none() && km(n - 2, n - 1) >= HOME_FLIGHT_KM {
        flown[n - 2] = true;
    }
    for p in 0..n {
        aloft[p] &= !stayed[p];
    }
    // Two photos from the air with half an hour more between them than
    // the slowest flight would take: it landed, and the later one is on
    // the ground again.
    let landed: Vec<usize> = (1..n)
        .filter(|&p| aloft[p - 1] && aloft[p])
        .filter(|&p| {
            hours(p - 1, p)
                .is_some_and(|h| h - km(p - 1, p) / AIRBORNE_KMH >= PASSING_MINUTES as f64 / 60.0)
        })
        .collect();
    for p in landed {
        aloft[p] = false;
    }
    // A plane doesn't stop in the air: the way to a photo taken from one,
    // and the way on from it, were flown.
    for p in (0..n).filter(|&p| aloft[p]) {
        if p > 0 {
            flown[p - 1] = true;
        }
        if p < n - 1 {
            flown[p] = true;
        }
    }
    // A long way with no photos, to or from a place only passed through
    // on the way to a flight or off one, was flown too: a connection.
    for k in (0..n - 1).chain((0..n - 1).rev()) {
        let joins =
            (k > 0 && flown[k - 1] && !stayed[k]) || (k + 2 < n && flown[k + 1] && !stayed[k + 1]);
        if !flown[k] && joins && km(k, k + 1) >= CONNECTION_KM {
            flown[k] = true;
        }
    }
    // One flight until it comes down.
    let mut out = Vec::new();
    let mut k = 0;
    while k < n - 1 {
        if flown[k] {
            let from = k;
            while k + 2 < n && flown[k + 1] && aloft[k + 1] {
                k += 1;
            }
            out.push((from, k + 1));
        }
        k += 1;
    }
    out
}

/// The part `f` (0 to 1) of the straight way from `a` to `b` (`[lon, lat]`).
fn between(a: [f64; 2], b: [f64; 2], f: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
}

/// The same part of a flight in a flat sketch, drawn the way flights are
/// there: a curve, bowing to the left of the way flown, so that there and
/// back are two lines.
fn arc(a: [f64; 2], b: [f64; 2], f: f64) -> [f64; 2] {
    let k = ((a[1] + b[1]) / 2.0).to_radians().cos().max(1e-6);
    let (dx, dy) = ((b[0] - a[0]) * k, b[1] - a[1]);
    let bow = 4.0 * BOW * f * (1.0 - f);
    [a[0] + (f * dx - bow * dy) / k, a[1] + f * dy + bow * dx]
}

/// How far along the straight way from `a` to `b` the point `p` is, 0 to 1.
fn along(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let k = ((a[1] + b[1]) / 2.0).to_radians().cos();
    let (dx, dy) = ((b[0] - a[0]) * k, b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return 0.0;
    }
    ((((p[0] - a[0]) * k) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
}

/// How long a stop lasted.
fn minutes(stop: &Stop) -> i64 {
    let time = |t: &Option<String>| t.as_deref().and_then(parse_time);
    time(&stop.leave)
        .zip(time(&stop.arrive))
        .map_or(0, |(l, a)| (l - a).num_minutes())
}

/// The stops of a way (home, each run of photos near one another, home
/// again), and the stop of each photo. Photos `aloft` are at none.
fn stops_of(
    journey: &Journey,
    shots: &[&Shot],
    at_of: &[Option<(f64, f64)>],
    aloft: &[bool],
) -> (Vec<Stop>, Vec<Option<usize>>) {
    let mut stop_of: Vec<Option<usize>> = vec![None; shots.len()];
    let mut stops: Vec<Stop> = Vec::new();
    let mut sums: Vec<(f64, f64, usize)> = Vec::new();
    if let Some(origin) = journey.origin {
        stops.push(Stop::new(origin, StopRole::Home));
        sums.push((origin.0, origin.1, 1));
    }
    for (i, at) in at_of.iter().enumerate() {
        let Some(at) = at.filter(|_| !aloft[i]) else {
            continue;
        };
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
                arrive: Some(fmt(&shots[i].t)),
                ..Stop::new(at, StopRole::Stop)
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
        stop_of[i] = Some(k);
    }
    for stop in stops.iter_mut().filter(|s| s.role == StopRole::Stop) {
        if stop.photo_count <= PASSING_PHOTOS && minutes(stop) < PASSING_MINUTES {
            stop.role = StopRole::Passing;
        }
    }
    if let Some(home) = journey.destination {
        stops.push(Stop::new(home, StopRole::Home));
    }
    (stops, stop_of)
}

/// The route of a journey from its photos, with its stops named.
fn build(journey: &Journey, shots: &[&Shot], namer: &Namer) -> Built {
    let mut at_of = without_bad_fixes(shots);
    let located: Vec<usize> = (0..shots.len()).filter(|&i| at_of[i].is_some()).collect();

    // The way: home, every photo with a place, home again.
    let home = |at: (f64, f64), t| Point {
        at: [at.1, at.0],
        t,
        shot: None,
    };
    let mut points: Vec<Point> = Vec::new();
    points.extend(journey.origin.map(|o| home(o, journey.left)));
    points.extend(located.iter().map(|&i| Point {
        shot: Some(i),
        ..home(at_of[i].unwrap_or_default(), Some(shots[i].t))
    }));
    points.extend(journey.destination.map(|d| home(d, journey.returned)));
    let km: f64 = points
        .windows(2)
        .map(|w| haversine_km(w[0].at[1], w[0].at[0], w[1].at[1], w[1].at[0]))
        .sum();

    // What was flown. Photos taken from the air aren't at any place: they
    // sit on the flight's line, as far along it as they were on the way.
    let mut aloft = vec![false; shots.len()];
    let (found, ways) = {
        let (stops, stop_of) = stops_of(journey, shots, &at_of, &aloft);
        let stayed: Vec<bool> = points
            .iter()
            .map(|p| {
                p.shot.is_none_or(|i| {
                    stop_of[i].is_some_and(|s| minutes(&stops[s]) >= PASSING_MINUTES)
                })
            })
            .collect();
        let found = flights(&points, &stayed);
        let mut ways: Vec<Vec<[f64; 2]>> = Vec::new();
        for &(a, b) in &found {
            let (from, to) = (points[a].at, points[b].at);
            let mut f = 0.0_f64;
            for p in &mut points[a + 1..b] {
                f = f.max(along(p.at, from, to));
                p.at = between(from, to, f);
                if let Some(i) = p.shot {
                    aloft[i] = true;
                    at_of[i] = Some((p.at[1], p.at[0]));
                }
            }
            ways.push(
                (0..=ARC_POINTS)
                    .map(|k| between(from, to, k as f64 / ARC_POINTS as f64))
                    .collect(),
            );
        }
        (found, ways)
    };

    // Per photo (by index into `shots`): its cleaned height (a plane's
    // height isn't the land's), and its stop.
    let raw: Vec<Option<f64>> = located
        .iter()
        .map(|&i| shots[i].alt.filter(|_| !aloft[i]))
        .collect();
    let mut alt_of: Vec<Option<f64>> = vec![None; shots.len()];
    for (&i, a) in located.iter().zip(clean_altitudes(&raw)) {
        alt_of[i] = a;
    }
    let (mut stops, stop_of) = stops_of(journey, shots, &at_of, &aloft);

    // The lines to draw: each flight its straight way; between flights the photos'
    // own way, split where they're too far apart to know it.
    let mut segments: Vec<Segment> = Vec::new();
    let mut k = 0;
    while k + 1 < points.len() {
        if let Some(f) = found.iter().position(|f| f.0 == k) {
            segments.push(Segment {
                mode: SegmentMode::Flight,
                points: ways[f].clone(),
            });
            k = found[f].1;
            continue;
        }
        let (a, b) = (points[k].at, points[k + 1].at);
        let known = haversine_km(a[1], a[0], b[1], b[0]) <= UNKNOWN_KM;
        match segments.last_mut() {
            Some(s) if known && s.mode == SegmentMode::Track => s.points.push(b),
            _ => segments.push(Segment {
                mode: if known {
                    SegmentMode::Track
                } else {
                    SegmentMode::Unknown
                },
                points: vec![a, b],
            }),
        }
        k += 1;
    }
    for s in segments.iter_mut().filter(|s| s.mode == SegmentMode::Track) {
        s.points = simplify(&s.points, SIMPLIFY_M);
    }
    // (Every photo of a journey with any located photo is placed below, so
    // a photo's index among `shots` is its index among the route's photos.)
    let flights: Vec<Flight> = found
        .iter()
        .zip(ways)
        .map(|(&(a, b), way)| Flight {
            from: points[a].shot,
            to: points[b].shot,
            way,
        })
        .collect();

    // Every photo placed: its own location, or between its neighbours.
    let mut photos = Vec::with_capacity(shots.len());
    for i in 0..shots.len() {
        if let Some(at) = at_of[i] {
            photos.push((i, at.0, at.1, alt_of[i], aloft[i], stop_of[i]));
            continue;
        }
        let next = located.partition_point(|&j| j < i);
        let before = next.checked_sub(1).map(|k| located[k]);
        let after = located.get(next).copied();
        let (lat, lon, alt, stop) = match (before, after) {
            (Some(b), Some(a)) => {
                let (pb, pa) = (at_of[b].unwrap_or_default(), at_of[a].unwrap_or_default());
                let span = (shots[a].t - shots[b].t).num_seconds().max(1) as f64;
                let f = ((shots[i].t - shots[b].t).num_seconds() as f64 / span).clamp(0.0, 1.0);
                // Taken on a flight: on its line, between the two.
                let p = next + usize::from(journey.origin.is_some());
                if let Some(&(x, y)) = found.iter().find(|w| w.0 < p && p <= w.1) {
                    let (from, to) = (points[x].at, points[y].at);
                    let (fb, fa) = (
                        along(points[p - 1].at, from, to),
                        along(points[p].at, from, to),
                    );
                    let on = between(from, to, fb + (fa - fb) * f);
                    photos.push((i, on[1], on[0], None, true, None));
                    continue;
                }
                let near = if f < 0.5 { b } else { a };
                (
                    pb.0 + (pa.0 - pb.0) * f,
                    pb.1 + (pa.1 - pb.1) * f,
                    alt_of[near],
                    stop_of[near],
                )
            }
            (Some(j), None) | (None, Some(j)) => {
                let p = at_of[j].unwrap_or_default();
                (p.0, p.1, alt_of[j], stop_of[j])
            }
            (None, None) => continue,
        };
        photos.push((i, lat, lon, alt, true, stop));
    }

    let mut bbox = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let drawn = segments.iter().flat_map(|s| s.points.iter().copied());
    for p in points.iter().map(|p| p.at).chain(drawn) {
        bbox[0] = bbox[0].min(p[0]);
        bbox[1] = bbox[1].min(p[1]);
        bbox[2] = bbox[2].max(p[0]);
        bbox[3] = bbox[3].max(p[1]);
    }

    let highest = located
        .iter()
        .filter_map(|&i| alt_of[i].map(|a| (a, shots[i].id)))
        .max_by(|a, b| a.0.total_cmp(&b.0));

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
    // Titles name the towns everyone knows; the stops keep finer names.
    let origin_name = match stops.first() {
        Some(s) if s.role == StopRole::Home => namer.known((s.lat, s.lon)),
        _ => journey.origin.and_then(|o| namer.known(o)),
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
            .and_then(|s| namer.known((s.lat, s.lon)))
            .or_else(|| namer.known(journey.farthest))
    };
    let (farthest_name, via_name) = match (journey.kind, journey.destination) {
        (JourneyKind::Move | JourneyKind::BetweenHomes, Some(to)) => match namer.known(to) {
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
            flights: flights.len(),
        },
        flights,
        bbox,
        origin_name,
        farthest_name,
        via_name,
    }
}

/// The journey's photos among `all` (in time order).
fn shots_of<'a>(all: &'a [Shot], journey: &Journey) -> Vec<&'a Shot> {
    // They're among those taken from its first photo to its last.
    let from = all.partition_point(|s| s.t < journey.start);
    let to = all.partition_point(|s| s.t <= journey.end).max(from);
    let by_id: HashMap<i64, &Shot> = all[from..to].iter().map(|s| (s.id, s)).collect();
    journey
        .photo_ids
        .iter()
        .filter_map(|id| by_id.get(id).copied())
        .collect()
}

/// Rows of `sql` for these photos, asked 500 at a time: `{ids}` in it
/// stands for their ids.
fn for_ids<T>(
    conn: &Connection,
    ids: &[i64],
    sql: &str,
    mut row: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Vec<T> {
    let mut out = Vec::new();
    for chunk in ids.chunks(500) {
        let sql = sql.replace("{ids}", &vec!["?"; chunk.len()].join(","));
        let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
        };
        let Ok(rows) = stmt.query_map(params_from_iter(chunk), &mut row) else {
            continue;
        };
        out.extend(rows.flatten());
    }
    out
}

/// Per photo: thumbnail, size, and whether it's a video.
type PhotoInfo = (Option<String>, Option<i64>, Option<i64>, bool);

fn photo_info(conn: &Connection, ids: &[i64]) -> HashMap<i64, PhotoInfo> {
    for_ids(
        conn,
        ids,
        "SELECT id, thumbnail_path, width, height, COALESCE(media_type, 'photo') = 'video'
           FROM photos WHERE id IN ({ids})",
        |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))),
    )
    .into_iter()
    .collect()
}

/// The named people in these photos besides the user, most photos first.
fn people(conn: &Connection, ids: &[i64]) -> Vec<Person> {
    let mut found: HashMap<i64, Person> = HashMap::new();
    let rows = for_ids(
        conn,
        ids,
        "SELECT f.cluster_id, TRIM(c.name), COUNT(DISTINCT f.photo_id)
           FROM faces f JOIN face_clusters c ON c.id = f.cluster_id
          WHERE f.photo_id IN ({ids})
            AND TRIM(COALESCE(c.name, '')) != ''
            AND NOT EXISTS (SELECT 1 FROM person_marks pm WHERE pm.cluster_id = c.id AND pm.is_you = 1)
            AND NOT EXISTS (SELECT 1 FROM person_marks pm WHERE pm.cluster_id = c.id AND pm.set_aside = 1)
          GROUP BY f.cluster_id",
        |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as usize)),
    );
    for (id, name, n) in rows {
        found
            .entry(id)
            .or_insert(Person {
                id,
                name,
                photo_count: 0,
            })
            .photo_count += n;
    }
    let mut out: Vec<Person> = found.into_values().collect();
    out.sort_by(|a, b| b.photo_count.cmp(&a.photo_count).then(a.id.cmp(&b.id)));
    out.truncate(8);
    out
}

/// The full route of one journey.
pub fn route(conn: &Connection, journey: &Journey, avoid: &HashSet<i64>) -> Route {
    let all = super::shots(conn);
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

    let title = title(journey.kind, &built, &journey.start);
    let stops = built.stops;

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
    // A day is where it went: "Salur → Kondagaon", or one place. The
    // first day set out from home, and the last came back to it; a day
    // that stopped nowhere (on the road, in the air) went from where the
    // journey last was to where it was next.
    let place = |p: &RoutePhoto| {
        p.stop
            .map(|s| &stops[s])
            .filter(|s| s.role == StopRole::Stop)
            .and_then(|s| s.name.as_deref())
            .map(place_of)
    };
    fn home(s: Option<&Stop>) -> Option<&str> {
        s.filter(|s| s.role == StopRole::Home)
            .and_then(|s| s.name.as_deref())
            .map(place_of)
    }
    let last = chapters.len().saturating_sub(1);
    for (k, c) in chapters.iter_mut().enumerate() {
        let (from, to) = (c.first_photo, c.first_photo + c.photo_count);
        let mut here = photos[from..to].iter().filter_map(place);
        let first = here.next();
        let (left, back) = (home(stops.first()), home(stops.last()));
        let start = left
            .filter(|_| k == 0)
            .or(first)
            .or_else(|| photos[..from].iter().rev().find_map(place))
            .or(left);
        let end = back
            .filter(|_| k == last)
            .or_else(|| here.next_back().or(first))
            .or_else(|| photos[to..].iter().find_map(place))
            .or(back);
        c.label = match (start, end) {
            (Some(a), Some(b)) if a != b => Some(format!("{a} → {b}")),
            // Out and back in a day, or a day in one place: that place.
            _ => first.map(str::to_string),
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
        flights: built.flights,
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
    let all = super::shots(conn);
    let namer = Namer::new();
    let mut out: Vec<Summary> = journeys
        .iter()
        .map(|j| {
            let shots = shots_of(&all, j);
            let built = build(j, &shots, &namer);
            // Its shape, to a hundredth of its size: flights bowed.
            let drawn: Vec<[f64; 2]> = built
                .segments
                .iter()
                .flat_map(|s| {
                    let last = s.points.len().saturating_sub(1).max(1) as f64;
                    s.points
                        .iter()
                        .enumerate()
                        .map(move |(k, &p)| match s.mode {
                            SegmentMode::Flight => {
                                arc(s.points[0], s.points[s.points.len() - 1], k as f64 / last)
                            }
                            _ => p,
                        })
                })
                .collect();
            let [w, s, e, n] = built.bbox;
            let sketch = simplify(&drawn, 10.0 * haversine_km(s, w, n, e));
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
    let rows = for_ids(
        conn,
        ids,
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
           FROM photos p WHERE p.id IN ({ids})",
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, bool>(6)?,
            ))
        },
    );
    let mut out = HashMap::new();
    for (id, favourite, taste, sharpness, named, wide, left_out) in rows {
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
    let times: Vec<_> = photos.iter().map(|p| parse_time(&p.taken)).collect();
    let time = |k: usize| times[k];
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
    let mut chosen: BTreeSet<usize> = BTreeSet::new();
    let far_enough = |chosen: &BTreeSet<usize>, k: usize| {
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
            chosen.insert(best);
        }
    }
    if let Some(top) = highest.and_then(|id| photos.iter().position(|p| p.photo_id == id)) {
        if scores.contains_key(&photos[top].photo_id) {
            chosen.insert(top);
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
                chosen.insert(k);
            }
        }
    }
    chosen.into_iter().collect()
}

#[cfg(test)]
pub(crate) fn build_for_test(
    journey: &Journey,
    shots: &[Shot],
) -> (Vec<Stop>, Vec<Segment>, Stats) {
    let refs = shots_of(shots, journey);
    let b = build(journey, &refs, &Namer(None, None));
    (b.stops, b.segments, b.stats)
}
