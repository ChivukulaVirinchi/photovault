//! The way a journey went. Where photos are close together, they are the
//! way: a trail walked, a town wandered, a road with a photo every few
//! minutes. Between photos far apart the way isn't known, and a straight
//! line cuts across hills and fields; when the user turns road tracing on,
//! the OpenStreetMap route service is asked for the road across each such
//! gap, and the answer is kept with the library's caches so it's asked
//! once.
//!
//! What leaves the computer is only the two ends of each gap, rounded to
//! two decimal places (about a kilometre), never a photo, a time or a
//! name. Flights are never sent.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::route::{Route, Segment, SegmentMode};
use crate::services::album_suggestions::haversine_km;

/// The FOSSGIS-run OSRM car router behind openstreetmap.org's directions.
pub const SERVICE: &str = "https://routing.openstreetmap.de/routed-car/route/v1/driving/";
/// Places at least this far apart (km) leave a gap a road should fill;
/// closer, the photos are the way.
const GAP_KM: f64 = 3.0;
/// A road this much longer than the gap isn't the way taken: a trek with
/// no road, or the far side of a river. The gap stays straight.
const DETOUR_FACTOR: f64 = 2.5;
const DETOUR_EXTRA_KM: f64 = 8.0;
/// Waypoints per request: a long trip is asked in a few calm requests.
const PER_REQUEST: usize = 60;
/// Out to a waypoint and straight back along the same road, shorter than
/// this (km), is the router reaching a rounded point, not the way taken.
const SPUR_KM: f64 = 4.0;
const SAME_SPOT_KM: f64 = 0.03;
/// Roads kept to within this, metres.
const SIMPLIFY_M: f64 = 12.0;

type LonLat = [f64; 2];

/// Rounded to about a kilometre: enough to find the road, no more.
fn rounded(p: LonLat) -> LonLat {
    [
        (p[0] * 100.0).round() / 100.0,
        (p[1] * 100.0).round() / 100.0,
    ]
}

fn km(a: LonLat, b: LonLat) -> f64 {
    haversine_km(a[1], a[0], b[1], b[0])
}

/// The gaps on the ground: consecutive places at least `GAP_KM` apart.
/// Flights are flown, not driven, and aren't among them.
fn gaps(segments: &[Segment]) -> Vec<(LonLat, LonLat)> {
    segments
        .iter()
        .filter(|s| s.mode != SegmentMode::Flight)
        .flat_map(|s| s.points.windows(2))
        .map(|w| (w[0], w[1]))
        .filter(|&(a, b)| km(a, b) >= GAP_KM)
        .collect()
}

/// What is asked: each gap's two ends, rounded.
fn asked(gaps: &[(LonLat, LonLat)]) -> Vec<(LonLat, LonLat)> {
    gaps.iter()
        .map(|&(a, b)| (rounded(a), rounded(b)))
        .collect()
}

/// The way along a road with spurs cut out: where the router drove out
/// to a rounded waypoint and came straight back the same way.
fn cut_spurs(line: &[LonLat]) -> Vec<LonLat> {
    let mut out: Vec<LonLat> = Vec::with_capacity(line.len());
    for &p in line {
        out.push(p);
        let mut walked = 0.0;
        let mut cut: Option<usize> = None;
        let mut k = out.len() - 1;
        while k > 0 {
            walked += km(out[k - 1], out[k]);
            if walked > SPUR_KM {
                break;
            }
            if walked > 0.1 && km(out[k - 1], p) < SAME_SPOT_KM {
                cut = Some(k - 1);
            }
            k -= 1;
        }
        if let Some(i) = cut {
            out.truncate(i + 1);
        }
    }
    out
}

#[derive(Deserialize)]
struct Reply {
    code: String,
    #[serde(default)]
    routes: Vec<ReplyRoute>,
}
#[derive(Deserialize)]
struct ReplyRoute {
    legs: Vec<Leg>,
}
#[derive(Deserialize)]
struct Leg {
    steps: Vec<Step>,
}
#[derive(Deserialize)]
struct Step {
    geometry: Geometry,
}
#[derive(Deserialize)]
struct Geometry {
    coordinates: Vec<LonLat>,
}

/// The road between each pair of consecutive waypoints, asked a few dozen
/// waypoints at a time.
fn roads_between(
    client: &reqwest::blocking::Client,
    stops: &[LonLat],
) -> Result<Vec<Vec<LonLat>>, String> {
    let mut legs: Vec<Vec<LonLat>> = Vec::new();
    let mut start = 0;
    while start + 1 < stops.len() {
        if start > 0 {
            // The service asks for no more than one request a second.
            std::thread::sleep(std::time::Duration::from_millis(1100));
        }
        let end = (start + PER_REQUEST).min(stops.len());
        let coords = stops[start..end]
            .iter()
            .map(|p| format!("{:.2},{:.2}", p[0], p[1]))
            .collect::<Vec<_>>()
            .join(";");
        let url = format!("{SERVICE}{coords}?overview=false&steps=true&geometries=geojson");
        let reply: Reply = client
            .get(&url)
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json())
            .map_err(|e| format!("route service: {e}"))?;
        if reply.code != "Ok" {
            return Err(format!("route service: {}", reply.code));
        }
        let route = reply
            .routes
            .into_iter()
            .next()
            .ok_or("route service: no route")?;
        for leg in route.legs {
            let mut way: Vec<LonLat> = leg
                .steps
                .into_iter()
                .flat_map(|s| s.geometry.coordinates)
                .collect();
            way.dedup();
            legs.push(way);
        }
        start = end - 1;
    }
    Ok(legs)
}

/// The road across one gap between two photos far apart: `from` and `to`
/// are the photos' own places, `way` the road between them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Road {
    pub from: LonLat,
    pub to: LonLat,
    pub way: Vec<LonLat>,
}

/// What's kept on disk: what was asked, and the roads found.
#[derive(Serialize, Deserialize)]
struct Kept {
    asked: Vec<(LonLat, LonLat)>,
    roads: Vec<Road>,
}

fn kept_path(dir: &Path, journey_id: &str) -> PathBuf {
    let safe: String = journey_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    dir.join(format!("road-{safe}.json"))
}

/// The roads across the journey's gaps, as long as they were traced for
/// the same gaps (a journey that changed is traced again).
pub fn kept(dir: &Path, journey_id: &str, route: &Route) -> Option<Vec<Road>> {
    let text = std::fs::read_to_string(kept_path(dir, journey_id)).ok()?;
    let k: Kept = serde_json::from_str(&text).ok()?;
    (k.asked == asked(&gaps(&route.segments))).then_some(k.roads)
}

/// The road found for a gap, if it is the way taken: one the service
/// routes the long way round (a trek with no road, the far bank of a
/// river) is not, and the gap stays straight.
fn road_across(from: LonLat, to: LonLat, found: &[LonLat]) -> Option<Road> {
    let long: f64 = found.windows(2).map(|w| km(w[0], w[1])).sum();
    if found.len() < 2 || long > DETOUR_FACTOR * km(from, to) + DETOUR_EXTRA_KM {
        return None;
    }
    let way = super::route::simplify(&cut_spurs(found), SIMPLIFY_M);
    Some(Road { from, to, way })
}

/// Trace the journey's gaps with the route service and keep the answer.
pub fn trace(dir: &Path, journey_id: &str, route: &Route) -> Result<Vec<Road>, String> {
    let gaps = gaps(&route.segments);
    let asked = asked(&gaps);
    let mut roads = Vec::new();
    if !gaps.is_empty() {
        // Every gap's ends in order, each gap one leg between them; the
        // legs from one gap to the next are thrown away.
        let mut stops: Vec<LonLat> = Vec::new();
        let mut leg_of: Vec<usize> = Vec::new();
        for (a, b) in &asked {
            if stops.last() != Some(a) {
                stops.push(*a);
            }
            leg_of.push(stops.len() - 1);
            stops.push(*b);
        }
        let client = reqwest::blocking::Client::builder()
            .user_agent(concat!(
                "Smriti/",
                env!("CARGO_PKG_VERSION"),
                " (photo library; journeys)"
            ))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        let legs = roads_between(&client, &stops)?;
        for (&(from, to), &l) in gaps.iter().zip(&leg_of) {
            if let Some(r) = legs.get(l).and_then(|found| road_across(from, to, found)) {
                roads.push(r);
            }
        }
    }
    let kept = Kept { asked, roads };
    let _ = std::fs::create_dir_all(dir);
    if let (Ok(text), Ok(mut file)) = (
        serde_json::to_vec(&kept),
        tempfile::NamedTempFile::new_in(dir),
    ) {
        if file.write_all(&text).is_ok() {
            let _ = file.persist(kept_path(dir, journey_id));
        }
    }
    Ok(kept.roads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(mode: SegmentMode, pts: &[LonLat]) -> Segment {
        Segment {
            mode,
            points: pts.to_vec(),
        }
    }

    #[test]
    fn rounds_to_about_a_kilometre() {
        assert_eq!(rounded([78.94321, 30.98765]), [78.94, 30.99]);
    }

    #[test]
    fn asks_only_about_gaps_on_the_ground() {
        let segments = vec![
            // A walk: photos a few hundred metres apart.
            seg(
                SegmentMode::Track,
                &[[78.0, 30.0], [78.003, 30.0], [78.006, 30.001]],
            ),
            // A drive with a photo every 10 km.
            seg(
                SegmentMode::Track,
                &[[78.006, 30.001], [78.1, 30.0], [78.2, 30.0]],
            ),
            seg(SegmentMode::Flight, &[[78.2, 30.0], [72.0, 19.0]]),
        ];
        assert_eq!(
            gaps(&segments),
            vec![
                ([78.006, 30.001], [78.1, 30.0]),
                ([78.1, 30.0], [78.2, 30.0])
            ]
        );
    }

    #[test]
    fn a_road_the_long_way_round_is_not_the_way() {
        let (a, b) = ([78.0, 30.0], [78.1, 30.0]); // ~10 km
        let near = vec![a, [78.05, 30.01], b];
        assert_eq!(road_across(a, b, &near).map(|r| r.way), Some(near));
        assert_eq!(road_across(a, b, &[a, [79.0, 31.0], b]), None);
    }

    #[test]
    fn cuts_out_and_back_spurs_but_keeps_the_way() {
        let line = vec![
            [78.0, 30.0],
            [78.01, 30.0],
            [78.01, 30.009],
            [78.01, 30.0],
            [78.02, 30.0],
        ];
        assert_eq!(
            cut_spurs(&line),
            vec![[78.0, 30.0], [78.01, 30.0], [78.02, 30.0]]
        );
        let long = vec![
            [78.0, 30.0],
            [78.05, 30.0],
            [78.05, 30.05],
            [78.05, 30.0],
            [78.1, 30.0],
        ];
        assert_eq!(cut_spurs(&long).len(), long.len());
    }
}
