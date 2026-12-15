//! Journeys: the times someone left the places they live and went
//! somewhere, found from their photos alone and told as a route.
//!
//! Everything works from coordinates, never from place names: a mountain
//! valley or a beach far from any big town has coordinates like anywhere
//! else. Names are only for labels ([`route`]).
//!
//! **Home moves.** A place is home (a *base*) while the photos keep coming
//! back to it: several weeks of photos within a few months, either on
//! separate visits or in one long stay. So a new city becomes home a few
//! weeks after a move, a hostel or job city counts as well as the family
//! home, and a long holiday (one stay of a few weeks) never does.
//!
//! **A journey** starts with the first photo away from every base and ends
//! on the first photo back at one, or on a long silence. It can be:
//! a round trip, a move (ending at a new home that the old one stops
//! being), travel between two homes, or open (no photo back home yet).
//! Photos without a location belong to it while they keep coming, day by
//! day, so days in places where the phone had no fix aren't lost.
//!
//! The library this runs on is anyone's: tests build lives of many shapes
//! (moves, living away, flights, days without GPS, day trips) rather than
//! tuning to one.

pub mod roads;
pub mod route;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::{NaiveDate, NaiveDateTime};
use rusqlite::Connection;
use serde::Serialize;

use crate::services::album_suggestions::haversine_km;
use crate::services::story::parse_time;

/// Photos this close together are one place when finding homes.
const PLACE_KM: f64 = 25.0;
/// Within this of a home, a photo is at home (a city and its suburbs).
const HOME_KM: f64 = 40.0;
/// How far around a day to look when deciding where home was then.
const HOME_WINDOW_WEEKS: i64 = 17;
/// Weeks with photos, within the window, for a place to be home...
const HOME_MIN_WEEKS: usize = 5;
/// ...on separate visits, or in one stay at least this long.
const HOME_LONG_STAY_WEEKS: i64 = 10;
/// Without enough photos to tell, the place lived in that year.
const HOME_SPARSE_WINDOW_WEEKS: i64 = 52;
const HOME_SPARSE_MIN_WEEKS: usize = 3;

/// Silence (no located photo away) that ends a journey...
const SILENCE_DAYS: i64 = 10;
/// ...or a shorter one, unless the same people are on both sides.
const SILENCE_WITHOUT_PEOPLE_DAYS: i64 = 4;
/// Photos without a location keep a journey going while they come at
/// least this often...
const UNLOCATED_STEP_DAYS: i64 = 2;
/// ...for at most this long after the last located photo.
const UNLOCATED_MAX_DAYS: i64 = 14;
/// A photo back home this soon after the journey's last photo means the
/// traveller came back there.
const RETURN_DAYS: i64 = 3;

/// A photo home during a journey is only a return once nothing away
/// follows for this long...
const BLIP_HOURS: i64 = 36;
/// ...unless the journey goes on this far from home...
const BLIP_FAR_KM: f64 = 200.0;
/// ...and this close to where it was.
const BLIP_SAME_KM: f64 = 150.0;

/// Fewest located photos away for a journey.
const MIN_AWAY_PHOTOS: usize = 5;
/// A single day away counts when it went at least this far.
const DAY_TRIP_KM: f64 = 80.0;

/// What kind of journey it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JourneyKind {
    /// Left home and came back to it.
    RoundTrip,
    /// Left home for a new one, and the old one stopped being home.
    Move,
    /// From one home to another (a hostel to the family home, say).
    BetweenHomes,
    /// No photo back at a home yet.
    Open,
}

/// One journey, found from the photos.
#[derive(Debug, Clone, Serialize)]
pub struct Journey {
    /// Stable while the journey's first photo and start stay the same.
    pub id: String,
    pub kind: JourneyKind,
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    /// The last photo at home before it, and the first one back, when
    /// they're close enough in time to say when it left and got back.
    pub left: Option<NaiveDateTime>,
    pub returned: Option<NaiveDateTime>,
    /// Every photo of it, in time order, located or not.
    pub photo_ids: Vec<i64>,
    /// How many of those have a location.
    pub located: usize,
    /// Where it set out from, and where it ended (a home), when known.
    pub origin: Option<(f64, f64)>,
    pub destination: Option<(f64, f64)>,
    /// The located photo farthest from where it set out.
    pub farthest: (f64, f64),
    pub farthest_km: f64,
    /// Calendar days from first photo to last.
    pub days: i64,
}

/// A photo as journeys see it.
#[derive(Debug, Clone)]
pub(crate) struct Shot {
    pub id: i64,
    pub t: NaiveDateTime,
    pub at: Option<(f64, f64)>,
    pub alt: Option<f64>,
    pub people: Vec<i64>,
}

impl Shot {
    fn day(&self) -> i64 {
        self.t.date().signed_duration_since(epoch()).num_days()
    }
}

fn epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default()
}

fn valid(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
        && !(lat.abs() < 1e-3 && lon.abs() < 1e-3)
}

/// Every dated photo, in time order. Libraries from older versions (or
/// tests) may lack altitude or faces; those are then simply absent.
pub(crate) fn load_shots(conn: &Connection) -> Vec<Shot> {
    let full = "SELECT p.id, p.date_taken, p.gps_latitude, p.gps_longitude, p.gps_altitude,
                       (SELECT GROUP_CONCAT(DISTINCT f.cluster_id) FROM faces f
                         WHERE f.photo_id = p.id AND f.cluster_id IS NOT NULL)
                  FROM photos p
                 WHERE p.is_trashed = FALSE AND p.date_taken IS NOT NULL
                 ORDER BY p.date_taken, p.id";
    let bare = "SELECT p.id, p.date_taken, p.gps_latitude, p.gps_longitude, NULL, NULL
                  FROM photos p
                 WHERE p.is_trashed = FALSE AND p.date_taken IS NOT NULL
                 ORDER BY p.date_taken, p.id";
    let read = |sql: &str| -> rusqlite::Result<Vec<Shot>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<f64>>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, Option<f64>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, date, lat, lon, alt, people) = row?;
            let Some(t) = parse_time(&date) else { continue };
            out.push(Shot {
                id,
                t,
                at: lat.zip(lon).filter(|(a, o)| valid(*a, *o)),
                alt: alt.filter(|a| a.is_finite()),
                people: people
                    .as_deref()
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|v| v.parse().ok())
                    .collect(),
            });
        }
        // Stored dates come in a few shapes; order by the parsed time.
        out.sort_by(|a, b| a.t.cmp(&b.t).then(a.id.cmp(&b.id)));
        Ok(out)
    };
    read(full).or_else(|_| read(bare)).unwrap_or_default()
}

/// A grid cell's photos: how many, the sums of their coordinates, and
/// the weeks they were taken in.
type Cell = (usize, f64, f64, BTreeSet<i64>);

/// Places photos were taken: located photos grouped on a grid, the
/// busiest cells first, each cell joining a place within [`PLACE_KM`].
struct Places {
    centres: Vec<(f64, f64)>,
    /// Weeks (days since 1970 / 7) with photos, per place.
    weeks: Vec<BTreeSet<i64>>,
}

impl Places {
    fn find(shots: &[Shot]) -> Places {
        let cell =
            |(lat, lon): (f64, f64)| ((lat * 4.0).floor() as i64, (lon * 4.0).floor() as i64);
        let mut cells: HashMap<(i64, i64), Cell> = HashMap::new();
        for s in shots {
            let Some(at) = s.at else { continue };
            let c = cells.entry(cell(at)).or_default();
            c.0 += 1;
            c.1 += at.0;
            c.2 += at.1;
            c.3.insert(s.day().div_euclid(7));
        }
        let mut cells: Vec<_> = cells.into_values().collect();
        cells.sort_by_key(|c| std::cmp::Reverse(c.0));
        let mut places = Places {
            centres: Vec::new(),
            weeks: Vec::new(),
        };
        // Places by whole degree, to look only at the ones nearby.
        let mut near: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (n, lat, lon, weeks) in cells {
            let centre = (lat / n as f64, lon / n as f64);
            let key = (centre.0.floor() as i64, centre.1.floor() as i64);
            let found = (-1..=1)
                .flat_map(|dy| (-1..=1).map(move |dx| (key.0 + dy, key.1 + dx)))
                .filter_map(|k| near.get(&k))
                .flatten()
                .copied()
                .map(|p| {
                    (
                        p,
                        haversine_km(centre.0, centre.1, places.centres[p].0, places.centres[p].1),
                    )
                })
                .filter(|(_, km)| *km <= PLACE_KM)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(p, _)| p);
            match found {
                Some(p) => places.weeks[p].extend(weeks),
                None => {
                    near.entry(key).or_default().push(places.centres.len());
                    places.centres.push(centre);
                    places.weeks.push(weeks);
                }
            }
        }
        places
    }
}

/// Visits (runs of weeks with at most one week missing) and the longest
/// one's length in weeks.
fn visits(weeks: &[i64]) -> (usize, i64) {
    let mut runs = 0;
    let mut longest = 0;
    let mut start = None;
    let mut last = i64::MIN;
    for &w in weeks {
        if start.is_none() || w - last > 2 {
            runs += 1;
            start = Some(w);
        }
        last = w;
        longest = longest.max(w - start.unwrap_or(w) + 1);
    }
    (runs, longest)
}

/// Where home was, day by day.
struct Homes {
    places: Places,
    /// Places with enough weeks overall to be home at some time.
    candidates: Vec<usize>,
    /// A home the user set in Settings, home throughout.
    set: Option<(f64, f64)>,
    cache: HashMap<i64, Vec<(f64, f64)>>,
}

impl Homes {
    fn new(shots: &[Shot], set: Option<(f64, f64)>) -> Homes {
        let places = Places::find(shots);
        let candidates = (0..places.centres.len())
            .filter(|&p| places.weeks[p].len() >= HOME_SPARSE_MIN_WEEKS)
            .collect();
        Homes {
            places,
            candidates,
            set,
            cache: HashMap::new(),
        }
    }

    /// The homes on a day (days since 1970).
    fn on(&mut self, day: i64) -> &[(f64, f64)] {
        if !self.cache.contains_key(&day) {
            let found = self.find(day);
            self.cache.insert(day, found);
        }
        &self.cache[&day]
    }

    fn find(&self, day: i64) -> Vec<(f64, f64)> {
        let week = day.div_euclid(7);
        let within = |p: usize, span: i64| -> Vec<i64> {
            self.places.weeks[p]
                .range(week - span..=week + span)
                .copied()
                .collect()
        };
        // Enough weeks, on separate visits or in one long stay.
        let lived_in = |weeks: &[i64], min_weeks: usize| {
            let (runs, longest) = visits(weeks);
            weeks.len() >= min_weeks && (runs >= 2 || longest >= HOME_LONG_STAY_WEEKS)
        };
        let mut homes: Vec<(f64, f64)> = self
            .candidates
            .iter()
            .copied()
            .filter(|&p| lived_in(&within(p, HOME_WINDOW_WEEKS), HOME_MIN_WEEKS))
            .map(|p| self.places.centres[p])
            .collect();
        if homes.is_empty() {
            // Few photos around then: the place of most weeks that year,
            // if it was more than one stay.
            homes.extend(
                self.candidates
                    .iter()
                    .copied()
                    .map(|p| (p, within(p, HOME_SPARSE_WINDOW_WEEKS)))
                    .filter(|(_, w)| lived_in(w, HOME_SPARSE_MIN_WEEKS))
                    .max_by_key(|(_, w)| w.len())
                    .map(|(p, _)| self.places.centres[p]),
            );
        }
        homes.extend(self.set);
        homes
    }

    fn nearest(&mut self, day: i64, at: (f64, f64)) -> Option<((f64, f64), f64)> {
        self.on(day)
            .iter()
            .map(|h| (*h, haversine_km(at.0, at.1, h.0, h.1)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// A journey while it's being found.
#[derive(Default)]
struct Open {
    shots: Vec<usize>,
    located: Vec<usize>,
    people: HashSet<i64>,
    origin: Option<(f64, f64)>,
    left: Option<NaiveDateTime>,
}

/// Find every journey in the photos. `home` is a home set in Settings
/// (its centre), home throughout; otherwise homes come from the photos.
pub(crate) fn find(shots: &[Shot], home: Option<(f64, f64)>) -> Vec<Journey> {
    let mut homes = Homes::new(shots, home);
    let mut out = Vec::new();
    let mut open: Option<Open> = None;
    // The last located photo at a home: where a journey sets out from.
    let mut last_home: Option<((f64, f64), NaiveDateTime)> = None;

    // Journeys that went quiet away from home, until the next photo says
    // where the traveller was by then.
    let mut unsure: Vec<usize> = Vec::new();
    let close = |open: Open,
                 back: Option<(usize, (f64, f64))>,
                 homes: &mut Homes,
                 out: &mut Vec<Journey>,
                 unsure: &mut Vec<usize>| {
        if let Some(j) = settle(shots, open, back, homes) {
            if j.kind == JourneyKind::Open {
                unsure.push(out.len());
            }
            out.push(j);
        }
    };

    // A photo back home while away, not yet trusted: another phone at
    // home (a family library) shouldn't cut a trip in two.
    let mut back: Option<Back> = None;

    for (i, s) in shots.iter().enumerate() {
        // Home long enough: the journey ended when the traveller got back.
        if back
            .as_ref()
            .is_some_and(|b| (s.t - shots[b.at].t).num_hours() > BLIP_HOURS)
        {
            if let (Some(o), Some(b)) = (open.take(), back.take()) {
                close(o, Some((b.at, b.home)), &mut homes, &mut out, &mut unsure);
            }
        }
        let Some(at) = s.at else {
            // No location: part of the journey while photos keep coming.
            if let Some(b) = back.as_mut() {
                b.held.push(i);
            } else if let Some(o) = open.as_mut() {
                let last = &shots[*o.shots.last().unwrap_or(&i)];
                let last_located = &shots[*o.located.last().unwrap_or(&i)];
                if (s.t - last.t).num_days() <= UNLOCATED_STEP_DAYS
                    && (s.t - last_located.t).num_days() <= UNLOCATED_MAX_DAYS
                {
                    o.shots.push(i);
                }
            }
            continue;
        };
        let day = s.day();
        if homes.on(day).is_empty() {
            // Can't tell home from away here.
            if let Some(o) = open.take() {
                close(
                    o,
                    back.take().map(|b| (b.at, b.home)),
                    &mut homes,
                    &mut out,
                    &mut unsure,
                );
            }
            continue;
        }
        let (home_here, km) = homes.nearest(day, at).unwrap_or((at, 0.0));
        if km <= HOME_KM {
            // Journeys that went quiet end where the next photo is: home.
            for k in unsure.drain(..) {
                if let Some(j) = out.get_mut(k) {
                    j.kind = kind_of(j.origin, home_here, s.day(), &mut homes);
                    j.destination = Some(home_here);
                }
            }
            if open.is_some() && back.is_none() {
                back = Some(Back {
                    at: i,
                    home: home_here,
                    held: Vec::new(),
                });
            }
            last_home = Some((home_here, s.t));
            continue;
        }
        // Away.
        if let (Some(o), Some(b)) = (open.as_mut(), back.as_ref()) {
            // Straight back out to where the trip was, far from home: it
            // never came home. Otherwise it did.
            let was = shots[*o.located.last().unwrap_or(&i)].at.unwrap_or(at);
            let blip = haversine_km(at.0, at.1, b.home.0, b.home.1) > BLIP_FAR_KM
                && haversine_km(at.0, at.1, was.0, was.1) <= BLIP_SAME_KM;
            if blip {
                o.shots
                    .extend(back.take().map(|b| b.held).unwrap_or_default());
            } else if let (Some(o), Some(b)) = (open.take(), back.take()) {
                close(o, Some((b.at, b.home)), &mut homes, &mut out, &mut unsure);
            }
        }
        if let Some(o) = open.as_ref() {
            let last = &shots[*o.located.last().unwrap_or(&i)];
            let gap = (s.t - last.t).num_days();
            let same_people = s.people.iter().any(|p| o.people.contains(p));
            if gap > SILENCE_DAYS || (gap > SILENCE_WITHOUT_PEOPLE_DAYS && !same_people) {
                if let Some(o) = open.take() {
                    close(o, None, &mut homes, &mut out, &mut unsure);
                }
            }
        }
        if open.is_none() {
            // Off again before any photo home: where the last one ended
            // stays unknown.
            unsure.clear();
        }
        let o = open.get_or_insert_with(|| Open {
            origin: last_home
                .map(|(h, _)| h)
                .or_else(|| homes.nearest(day, at).map(|(h, _)| h)),
            left: last_home
                .map(|(_, t)| t)
                .filter(|t| (s.t - *t).num_days() <= RETURN_DAYS),
            ..Open::default()
        });
        o.shots.push(i);
        o.located.push(i);
        o.people.extend(s.people.iter().copied());
    }
    if let Some(o) = open.take() {
        close(
            o,
            back.map(|b| (b.at, b.home)),
            &mut homes,
            &mut out,
            &mut unsure,
        );
    }
    out
}

/// A photo at home during a journey, and photos without a location after
/// it, held until it's clear whether the journey went on.
struct Back {
    at: usize,
    home: (f64, f64),
    held: Vec<usize>,
}

/// Turn a found stretch away into a journey, if it is one.
fn settle(
    shots: &[Shot],
    open: Open,
    back: Option<(usize, (f64, f64))>,
    homes: &mut Homes,
) -> Option<Journey> {
    if open.located.len() < MIN_AWAY_PHOTOS {
        return None;
    }
    let first = &shots[*open.shots.first()?];
    let last = &shots[*open.shots.last()?];
    let days = (last.t.date() - first.t.date()).num_days() + 1;
    let from = open.origin.or_else(|| shots[open.located[0]].at)?;
    let (farthest, farthest_km) = open
        .located
        .iter()
        .filter_map(|&i| shots[i].at)
        .map(|at| (at, haversine_km(from.0, from.1, at.0, at.1)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    if days < 2 && farthest_km < DAY_TRIP_KM {
        return None;
    }
    // Came back to a home soon after: where, and was it the one it left?
    let back = back.filter(|(i, _)| (shots[*i].t - last.t).num_days() <= RETURN_DAYS);
    let kind = match back {
        None => JourneyKind::Open,
        Some((i, home)) => kind_of(open.origin, home, shots[i].day(), homes),
    };
    let photo_ids: Vec<i64> = open.shots.iter().map(|&i| shots[i].id).collect();
    Some(Journey {
        id: format!("j{}-{}", first.t.and_utc().timestamp(), first.id),
        kind,
        start: first.t,
        end: last.t,
        left: open.left,
        returned: back.map(|(i, _)| shots[i].t),
        located: open.located.len(),
        photo_ids,
        origin: open.origin,
        destination: back.map(|(_, h)| h),
        farthest,
        farthest_km,
        days,
    })
}

/// Back at `home` on `day`, having left `origin`: home again, a move, or
/// a journey between two homes.
fn kind_of(
    origin: Option<(f64, f64)>,
    home: (f64, f64),
    day: i64,
    homes: &mut Homes,
) -> JourneyKind {
    let Some(o) = origin else {
        return JourneyKind::RoundTrip;
    };
    if haversine_km(o.0, o.1, home.0, home.1) <= HOME_KM {
        return JourneyKind::RoundTrip;
    }
    // A move when the home it left isn't home any more a couple of
    // months on.
    let still_home = homes
        .on(day + 60)
        .iter()
        .any(|h| haversine_km(o.0, o.1, h.0, h.1) <= HOME_KM);
    if still_home {
        JourneyKind::BetweenHomes
    } else {
        JourneyKind::Move
    }
}

/// What journeys depend on, to know when to look again.
fn signature(conn: &Connection) -> String {
    // Bumped by any change to a photo's date, place or trash, and to people.
    let revision: i64 = conn
        .query_row(
            "SELECT revision FROM memories_revision WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    format!("{}:{revision}", conn.path().unwrap_or_default())
}

/// The library's photos and the journeys found in them with a home.
#[derive(Clone)]
struct Found {
    signature: String,
    home: Option<(f64, f64)>,
    shots: Arc<Vec<Shot>>,
    journeys: Arc<Vec<Journey>>,
}
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// What was found last, if the library hasn't changed since.
fn found(signature: &str) -> Option<Found> {
    FOUND
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|f| f.signature == signature)
}

/// Every journey in the library, oldest first. Found once and kept until
/// photos are added, removed or located, or home changes.
pub fn all(conn: &Connection) -> Arc<Vec<Journey>> {
    let home = crate::services::album_suggestions::home_override().and_then(|city| {
        crate::services::album_suggestions::detect_home_city(conn, Some(&city)).map(|h| (h.2, h.3))
    });
    let signature = signature(conn);
    let shots = match found(&signature) {
        Some(f) if f.home == home => return f.journeys,
        Some(f) => f.shots,
        None => Arc::new(load_shots(conn)),
    };
    let journeys = Arc::new(find(&shots, home));
    *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some(Found {
        signature,
        home,
        shots,
        journeys: journeys.clone(),
    });
    journeys
}

/// Every dated photo: those [`all`] read, while the library is unchanged.
pub(crate) fn shots(conn: &Connection) -> Arc<Vec<Shot>> {
    found(&signature(conn))
        .map(|f| f.shots)
        .unwrap_or_else(|| Arc::new(load_shots(conn)))
}

/// Journeys found with a given home (or none), for album suggestions.
pub fn find_with_home(conn: &Connection, home: Option<(f64, f64)>) -> Vec<Journey> {
    find(&load_shots(conn), home)
}

/// The journey these photos are mostly from (an album, a memory), if any.
pub fn for_photos(conn: &Connection, photo_ids: &[i64]) -> Option<Journey> {
    let wanted: HashSet<i64> = photo_ids.iter().copied().collect();
    if wanted.is_empty() {
        return None;
    }
    all(conn)
        .iter()
        .map(|j| {
            (
                j,
                j.photo_ids.iter().filter(|id| wanted.contains(id)).count(),
            )
        })
        .filter(|(_, n)| *n >= 5 && *n as f64 >= 0.6 * wanted.len() as f64)
        .max_by_key(|(_, n)| *n)
        .map(|(j, _)| j.clone())
}

#[cfg(test)]
mod tests;
