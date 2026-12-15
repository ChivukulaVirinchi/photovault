//! Lives of many shapes, built day by day, and the journeys found in them.

use super::route::{build_for_test, Segment, SegmentMode, StopRole};
use super::*;
use chrono::{Duration, NaiveDate};

const VIZAG: (f64, f64) = (17.69, 83.22);
const BENGALURU: (f64, f64) = (12.97, 77.59);
const DEHRADUN: (f64, f64) = (30.32, 78.03);
const UTTARKASHI: (f64, f64) = (30.73, 78.44);
/// High in a valley, far from any big town.
const HIGH_VALLEY: (f64, f64) = (31.04, 78.80);
const GOA: (f64, f64) = (15.30, 74.12);
const DELHI: (f64, f64) = (28.61, 77.21);
const PARIS: (f64, f64) = (48.86, 2.35);

struct Life {
    shots: Vec<Shot>,
    next: i64,
    /// Everyday photos at home, which a trip's days replace.
    everyday: std::collections::HashSet<i64>,
}

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

impl Life {
    fn new() -> Life {
        Life {
            shots: Vec::new(),
            next: 1,
            everyday: Default::default(),
        }
    }

    fn shot(&mut self, t: NaiveDateTime, at: Option<(f64, f64)>, alt: Option<f64>) -> i64 {
        let id = self.next;
        self.next += 1;
        self.shots.push(Shot {
            id,
            t,
            at,
            alt,
            people: Vec::new(),
        });
        id
    }

    /// Everyday life at a place: a photo every `every` days.
    fn live(&mut self, at: (f64, f64), from: NaiveDate, to: NaiveDate, every: i64) {
        let mut day = from;
        while day <= to {
            let id = self.shot(day.and_hms_opt(18, 0, 0).unwrap(), Some(at), Some(30.0));
            self.everyday.insert(id);
            day += Duration::days(every);
        }
    }

    /// `per_day` photos a day at a place, for `days` days from `from`.
    fn stay(
        &mut self,
        at: (f64, f64),
        from: NaiveDate,
        days: i64,
        per_day: u32,
        alt: Option<f64>,
    ) -> Vec<i64> {
        let last = from + Duration::days(days - 1);
        let everyday = std::mem::take(&mut self.everyday);
        self.shots
            .retain(|s| !(everyday.contains(&s.id) && s.t.date() >= from && s.t.date() <= last));
        self.everyday = everyday;
        let mut ids = Vec::new();
        for k in 0..days {
            for h in 0..per_day {
                let t = (from + Duration::days(k)).and_hms_opt(9 + h, 0, 0).unwrap();
                // A few hundred metres of wandering around the place.
                let jitter = (h as f64) * 0.002;
                ids.push(self.shot(t, Some((at.0 + jitter, at.1 + jitter)), alt));
            }
        }
        ids
    }

    fn found(&mut self, home: Option<(f64, f64)>) -> Vec<Journey> {
        self.shots
            .sort_by(|a, b| a.t.cmp(&b.t).then(a.id.cmp(&b.id)));
        find(&self.shots, home)
    }
}

/// The journeys in a line each, for failures.
fn brief(found: &[Journey]) -> String {
    found
        .iter()
        .map(|j| {
            format!(
                "\n{:?} {} .. {} ({} days, {} photos, {} located, {:.0} km out)",
                j.kind,
                j.start,
                j.end,
                j.days,
                j.photo_ids.len(),
                j.located,
                j.farthest_km
            )
        })
        .collect()
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    haversine_km(a.0, a.1, b.0, b.1) < 40.0
}

#[test]
fn a_mountain_trip_is_one_journey_even_where_nothing_has_a_name() {
    let mut life = Life::new();
    life.live(VIZAG, d(2021, 1, 1), d(2022, 12, 31), 3);
    let start = d(2022, 5, 28);
    life.stay(DEHRADUN, start, 2, 6, Some(700.0));
    life.stay(UTTARKASHI, start + Duration::days(2), 1, 6, Some(1_150.0));
    let high = life.stay(HIGH_VALLEY, start + Duration::days(3), 3, 8, Some(3_500.0));
    life.stay(DEHRADUN, start + Duration::days(6), 2, 6, Some(700.0));
    let found = life.found(None);
    let trips: Vec<&Journey> = found.iter().filter(|j| j.start.date() >= start).collect();
    assert_eq!(trips.len(), 1, "{}", brief(&found));
    let trip = trips[0];
    assert_eq!(trip.kind, JourneyKind::RoundTrip);
    assert!(high.iter().all(|id| trip.photo_ids.contains(id)));
    assert!(near(trip.origin.unwrap(), VIZAG));
    assert!(near(trip.farthest, HIGH_VALLEY));
    assert_eq!(trip.days, 8);

    let (stops, segments, stats) = build_for_test(trip, &life.shots);
    assert_eq!(stops.first().unwrap().role, StopRole::Home);
    assert_eq!(stops.last().unwrap().role, StopRole::Home);
    assert!(stats.highest_m.unwrap() >= 3_500.0);
    // Vizag to Dehradun is far: flown (same evening) or unknown, never a
    // drawn road.
    assert!(segments.iter().any(|s| s.mode != SegmentMode::Track));
}

#[test]
fn a_move_is_a_move_and_the_new_city_becomes_home() {
    let mut life = Life::new();
    life.live(VIZAG, d(2022, 1, 1), d(2023, 3, 1), 2);
    // Two days on the road, photos along the way.
    life.stay((16.5, 80.6), d(2023, 3, 3), 1, 4, None);
    life.stay((14.4, 79.0), d(2023, 3, 4), 1, 4, None);
    life.live(BENGALURU, d(2023, 3, 5), d(2024, 6, 1), 2);
    // A weekend in Goa from the new home.
    life.stay(GOA, d(2024, 2, 10), 3, 6, None);
    let found = life.found(None);
    let moved: Vec<&Journey> = found
        .iter()
        .filter(|j| j.kind == JourneyKind::Move)
        .collect();
    assert_eq!(moved.len(), 1, "{}", brief(&found));
    assert!(near(moved[0].destination.unwrap(), BENGALURU));
    let goa: Vec<&Journey> = found.iter().filter(|j| near(j.farthest, GOA)).collect();
    assert_eq!(goa.len(), 1, "{}", brief(&found));
    assert_eq!(goa[0].kind, JourneyKind::RoundTrip);
    assert!(near(goa[0].origin.unwrap(), BENGALURU));
    // Months of life in Bengaluru are home, not one long trip.
    assert!(found.iter().all(|j| j.days < 30), "{}", brief(&found));
}

#[test]
fn living_away_from_family_both_places_are_home() {
    let mut life = Life::new();
    // College in Bengaluru most weeks; home to Vizag for two weeks every
    // couple of months.
    let mut day = d(2022, 1, 1);
    while day < d(2024, 1, 1) {
        life.live(BENGALURU, day, day + Duration::days(45), 3);
        life.live(VIZAG, day + Duration::days(46), day + Duration::days(60), 2);
        day += Duration::days(61);
    }
    life.stay(GOA, d(2023, 4, 20), 4, 5, None);
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    assert!(near(found[0].farthest, GOA));
}

#[test]
fn days_without_location_stay_in_the_journey() {
    let mut life = Life::new();
    life.live(VIZAG, d(2023, 1, 1), d(2024, 12, 31), 3);
    let start = d(2024, 8, 15);
    life.stay((23.18, 79.99), start, 4, 5, None);
    // Ten days up in the hills with location off (and nobody at home
    // taking photos meanwhile).
    let quiet_days = start + Duration::days(4)..start + Duration::days(16);
    let everyday = life.everyday.clone();
    life.shots
        .retain(|s| !(everyday.contains(&s.id) && quiet_days.contains(&s.t.date())));
    let mut quiet = Vec::new();
    for k in 0..10 {
        let t = (start + Duration::days(5 + k))
            .and_hms_opt(11, 0, 0)
            .unwrap();
        quiet.push(life.shot(t, None, None));
    }
    let found = life.found(None);
    let trip = found
        .iter()
        .find(|j| j.start.date() == start)
        .expect("the trip");
    assert!(
        quiet.iter().all(|id| trip.photo_ids.contains(id)),
        "{trip:#?}"
    );
}

#[test]
fn a_far_day_out_counts_and_a_local_one_does_not() {
    let mut life = Life::new();
    life.live(DELHI, d(2023, 1, 1), d(2024, 12, 31), 2);
    // Agra and back in a day: 180 km.
    let agra = life.stay((27.18, 78.01), d(2024, 3, 9), 1, 8, None);
    // Across town: 20 km.
    life.stay((28.45, 77.03), d(2024, 4, 13), 1, 8, None);
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    assert!(agra.iter().all(|id| found[0].photo_ids.contains(id)));
}

#[test]
fn a_hop_too_fast_for_the_road_is_a_flight() {
    let mut life = Life::new();
    life.live(DELHI, d(2023, 1, 1), d(2024, 12, 31), 2);
    let day = d(2024, 5, 1);
    life.shot(day.and_hms_opt(6, 0, 0).unwrap(), Some(DELHI), None);
    life.stay(PARIS, day, 5, 6, None);
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    let (_, segments, stats) = build_for_test(&found[0], &life.shots);
    assert!(stats.flights >= 1, "{segments:#?}");
}

#[test]
fn far_from_home_with_no_photos_on_the_way_was_flown_there_and_back() {
    // No photo at home that day, so no time to judge speed by: a first
    // photo 1,300 km away with nothing between was a flight, as was the
    // way back.
    let mut life = Life::new();
    life.live(VIZAG, d(2023, 1, 1), d(2024, 4, 20), 2);
    life.stay(DELHI, d(2024, 5, 1), 4, 6, None);
    life.live(VIZAG, d(2024, 5, 12), d(2024, 12, 31), 2);
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    let (_, segments, stats) = build_for_test(&found[0], &life.shots);
    assert_eq!(stats.flights, 2, "{segments:#?}");
}

#[test]
fn a_phone_jumping_away_and_back_is_neither_a_flight_nor_a_place() {
    let mut life = Life::new();
    life.live(DEHRADUN, d(2023, 1, 1), d(2024, 12, 31), 2);
    let day = d(2024, 5, 1);
    life.stay(UTTARKASHI, day, 3, 6, None);
    // A bad fix 9 km off, seconds after a photo, and back for the next.
    let t = day.and_hms_opt(12, 0, 30).unwrap();
    life.shot(t, Some((UTTARKASHI.0 + 0.08, UTTARKASHI.1)), None);
    let found = life.found(None);
    let (stops, segments, stats) = build_for_test(&found[0], &life.shots);
    assert_eq!(stats.flights, 0, "{segments:#?}");
    let far = |p: &[f64; 2]| p[1] > UTTARKASHI.0 + 0.05;
    assert!(
        !segments.iter().flat_map(|s| &s.points).any(far),
        "{segments:#?}"
    );
    assert!(
        stops.iter().all(|s| s.lat < UTTARKASHI.0 + 0.05),
        "{stops:#?}"
    );
}

#[test]
fn a_few_bad_fixes_together_are_no_place_either() {
    let mut life = Life::new();
    life.live(DEHRADUN, d(2023, 1, 1), d(2024, 12, 31), 2);
    let day = d(2024, 5, 1);
    life.stay(UTTARKASHI, day, 3, 6, None);
    for s in [20, 30, 40] {
        let t = day.and_hms_opt(12, 0, s).unwrap();
        life.shot(t, Some((UTTARKASHI.0 + 0.08, UTTARKASHI.1)), None);
    }
    let found = life.found(None);
    let (stops, segments, stats) = build_for_test(&found[0], &life.shots);
    assert_eq!(stats.flights, 0, "{segments:#?}");
    assert!(
        stops.iter().all(|s| s.lat < UTTARKASHI.0 + 0.05),
        "{stops:#?}"
    );
}

/// Where each flight is drawn from and to, as (lat, lon).
fn flights(segments: &[Segment]) -> Vec<((f64, f64), (f64, f64))> {
    let place = |p: &[f64; 2]| (p[1], p[0]);
    segments
        .iter()
        .filter(|s| s.mode == SegmentMode::Flight)
        .map(|s| (place(&s.points[0]), place(s.points.last().unwrap())))
        .collect()
}

/// The part `f` of the straight way from `a` to `b`.
fn on_the_way(a: (f64, f64), b: (f64, f64), f: f64) -> (f64, f64) {
    (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
}

#[test]
fn photos_from_the_window_are_part_of_the_flight() {
    let mut life = Life::new();
    life.live(VIZAG, d(2023, 1, 1), d(2024, 12, 31), 2);
    let day = d(2024, 5, 2);
    let at = |h, m| day.and_hms_opt(h, m, 0).unwrap();
    // Three out of the window on the way, then a few days in Delhi.
    for (t, f) in [(at(9, 0), 0.5), (at(9, 1), 0.51), (at(9, 20), 0.7)] {
        life.shot(t, Some(on_the_way(VIZAG, DELHI, f)), Some(10_400.0));
    }
    life.stay(DELHI, day + Duration::days(1), 4, 6, Some(220.0));
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    assert_eq!(found[0].start, at(9, 0));
    let (stops, segments, stats) = build_for_test(&found[0], &life.shots);
    // There and back: each one line, from where it left to where it landed.
    let flown = flights(&segments);
    assert_eq!(stats.flights, 2, "{segments:#?}");
    assert!(near(flown[0].0, VIZAG) && near(flown[0].1, DELHI));
    assert!(segments.iter().all(
        |s| s.mode == SegmentMode::Flight || s.points.iter().all(|p| near((p[1], p[0]), DELHI))
    ));
    // Nowhere in the air is a place, nor the highest it went.
    let on_the_ground =
        |s: &route::Stop| near((s.lat, s.lon), VIZAG) || near((s.lat, s.lon), DELHI);
    assert!(stops.iter().all(on_the_ground), "{stops:#?}");
    assert!(stats.highest_m.unwrap() < 1_000.0);
}

#[test]
fn a_flight_that_lands_on_the_way_is_two() {
    let mut life = Life::new();
    life.live(VIZAG, d(2023, 1, 1), d(2024, 12, 31), 2);
    let day = d(2024, 5, 2);
    let at = |h, m| day.and_hms_opt(h, m, 0).unwrap();
    // From the window on the way to Bengaluru; then, hours later, as it
    // takes off from there for Delhi.
    life.shot(at(9, 0), Some(on_the_way(VIZAG, BENGALURU, 0.6)), None);
    life.shot(at(9, 2), Some(on_the_way(VIZAG, BENGALURU, 0.63)), None);
    life.shot(at(11, 30), Some(BENGALURU), None);
    life.shot(at(11, 31), Some(on_the_way(BENGALURU, DELHI, 0.004)), None);
    life.shot(at(11, 32), Some(on_the_way(BENGALURU, DELHI, 0.01)), None);
    life.stay(DELHI, day + Duration::days(1), 4, 6, None);
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    assert_eq!(found[0].start, at(9, 0));
    let (_, segments, stats) = build_for_test(&found[0], &life.shots);
    let flown = flights(&segments);
    assert_eq!(stats.flights, 3, "{segments:#?}");
    assert!(near(flown[0].0, VIZAG) && near(flown[0].1, BENGALURU));
    assert!(near(flown[1].0, BENGALURU) && near(flown[1].1, DELHI));
    assert!(near(flown[2].0, DELHI) && near(flown[2].1, VIZAG));
}

#[test]
fn a_long_way_to_where_a_flight_left_from_was_flown_too() {
    // Days in Goa, one photo in Delhi the day after, then home, far off:
    // nobody drives 1,500 km to an airport without a photo on the way.
    let trip = |in_delhi: u32| {
        let mut life = Life::new();
        life.live(VIZAG, d(2023, 1, 1), d(2024, 4, 20), 2);
        life.stay(GOA, d(2024, 5, 1), 4, 6, None);
        life.stay(DELHI, d(2024, 5, 5), 1, in_delhi, None);
        life.live(VIZAG, d(2024, 5, 12), d(2024, 12, 31), 2);
        let found = life.found(None);
        assert_eq!(found.len(), 1, "{}", brief(&found));
        build_for_test(&found[0], &life.shots).2.flights
    };
    assert_eq!(trip(1), 3);
    // Having stayed in Delhi, how it got there from Goa isn't known.
    assert_eq!(trip(6), 2);
}

#[test]
fn a_long_holiday_is_not_mistaken_for_home() {
    let mut life = Life::new();
    life.live(VIZAG, d(2023, 1, 1), d(2024, 12, 31), 3);
    // Six weeks in Goa, every day.
    life.stay(GOA, d(2024, 3, 1), 42, 3, None);
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    assert_eq!(found[0].kind, JourneyKind::RoundTrip);
    assert!(found[0].days >= 40);
}

#[test]
fn photos_only_from_travels_give_no_journeys_without_a_home() {
    // A camera that only comes out on trips: without a home, away can't
    // be told from home, so nothing is claimed.
    let mut life = Life::new();
    life.stay(GOA, d(2023, 1, 5), 4, 6, None);
    life.stay(PARIS, d(2024, 6, 5), 6, 6, None);
    assert!(life.found(None).is_empty());
    // With home set in Settings, they're journeys.
    assert_eq!(life.found(Some(DELHI)).len(), 2);
}

#[test]
fn going_and_staying_is_open_until_a_photo_comes_back_home() {
    let mut life = Life::new();
    life.live(VIZAG, d(2023, 1, 1), d(2024, 6, 30), 3);
    // Leaves, travels a week, and the library ends there.
    life.stay(DEHRADUN, d(2024, 7, 3), 3, 5, None);
    life.stay(HIGH_VALLEY, d(2024, 7, 6), 3, 5, None);
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    assert_eq!(found[0].kind, JourneyKind::Open);
}

#[test]
fn another_phone_at_home_does_not_cut_a_trip_in_two() {
    let mut life = Life::new();
    life.live(VIZAG, d(2023, 1, 1), d(2024, 12, 31), 3);
    let start = d(2024, 6, 3);
    life.stay(DEHRADUN, start, 2, 5, None);
    life.stay(HIGH_VALLEY, start + Duration::days(2), 6, 5, None);
    // Someone at home keeps taking photos into the same library.
    for k in 0..8 {
        let t = (start + Duration::days(k)).and_hms_opt(20, 30, 0).unwrap();
        life.shot(t, Some(VIZAG), None);
    }
    let found = life.found(None);
    let trips: Vec<&Journey> = found.iter().filter(|j| j.start.date() >= start).collect();
    assert_eq!(trips.len(), 1, "{}", brief(&found));
    assert_eq!(trips[0].located, 40);
}

#[test]
fn coming_home_and_leaving_again_is_two_journeys() {
    let mut life = Life::new();
    life.live(DELHI, d(2023, 1, 1), d(2024, 12, 31), 2);
    life.stay(GOA, d(2024, 2, 1), 4, 5, None);
    life.stay(DELHI, d(2024, 2, 5), 3, 3, None);
    life.stay(GOA, d(2024, 2, 8), 4, 5, None);
    assert_eq!(life.found(None).len(), 2);
}

#[test]
fn a_trip_that_goes_quiet_ends_at_home_when_the_next_photo_is_home() {
    let mut life = Life::new();
    life.live(DELHI, d(2023, 1, 1), d(2024, 12, 31), 2);
    life.stay(GOA, d(2024, 2, 1), 5, 5, None);
    // Nothing for three weeks after, then life at home again.
    let quiet = d(2024, 2, 6)..d(2024, 2, 27);
    let everyday = life.everyday.clone();
    life.shots
        .retain(|s| !(everyday.contains(&s.id) && quiet.contains(&s.t.date())));
    let found = life.found(None);
    assert_eq!(found.len(), 1, "{}", brief(&found));
    assert_eq!(found[0].kind, JourneyKind::RoundTrip);
    assert_eq!(found[0].returned, None);
}

#[test]
fn heights_from_a_plane_window_are_not_the_highest_point() {
    let mut life = Life::new();
    life.live(DELHI, d(2023, 1, 1), d(2024, 12, 31), 2);
    let day = d(2024, 5, 1);
    // Photos out of the window on the way.
    for (k, (lat, lon)) in [(26.0, 76.0), (23.0, 75.0), (20.0, 74.5)]
        .iter()
        .enumerate()
    {
        let t = day.and_hms_opt(8, 10 * k as u32, 0).unwrap();
        life.shot(t, Some((*lat, *lon)), Some(10_500.0 - 3_000.0 * k as f64));
    }
    life.stay(GOA, day, 4, 5, Some(40.0));
    let found = life.found(None);
    let (_, _, stats) = build_for_test(&found[0], &life.shots);
    assert!(stats.highest_m.unwrap_or(0.0) < 100.0, "{stats:?}");
}

#[test]
fn altitudes_lose_impossible_values_and_spikes() {
    let raw = [
        Some(3_400.0),
        Some(3_420.0),
        Some(9_999.0),
        Some(3_450.0),
        Some(120.0),
        Some(3_470.0),
        None,
        Some(0.0),
        Some(0.0),
        Some(0.0),
    ];
    let clean = route::clean_altitudes(&raw);
    assert_eq!(clean[2], None);
    assert!((clean[4].unwrap() - 3_450.0).abs() < 50.0, "{clean:?}");
    assert_eq!(clean[6..], [None; 4], "a bare zero is no height");
}

#[test]
fn stored_dates_of_every_shape_are_read() {
    for raw in [
        "2024-07-13T10:00:00",
        "2024-07-13 10:00:00",
        "2024-07-13T10:00:00Z",
        "2024-07-13T10:00:00.123+05:30",
        "2024-07-13",
    ] {
        assert!(parse_time(raw).is_some(), "{raw}");
    }
    assert!(parse_time("bad").is_none());
}

fn route_photo(id: i64, day: i64, hour: u32, at: (f64, f64)) -> route::RoutePhoto {
    route::RoutePhoto {
        photo_id: id,
        taken: format!("2024-06-{:02}T{hour:02}:00:00", day),
        lat: at.0,
        lon: at.1,
        alt: None,
        approximate: false,
        day,
        stop: None,
        thumbnail_path: None,
        width: None,
        height: None,
        is_video: false,
    }
}

#[test]
fn moments_cover_every_day_skip_what_is_left_out_and_stay_few() {
    // Five days, forty photos a day in four places, one photo an hour.
    let mut photos = Vec::new();
    let mut scores = std::collections::HashMap::new();
    for day in 1..=5 {
        for h in 0..10u32 {
            for place in 0..4 {
                let id = photos.len() as i64 + 1;
                let at = (30.0 + day as f64 * 0.5 + place as f64 * 0.1, 78.0);
                let mut p = route_photo(id, day, 6 + h, at);
                p.taken = format!("2024-06-{day:02}T{:02}:{:02}:00", 6 + h, place * 14);
                photos.push(p);
                // Day 3's photos are all videos or clutter except one.
                if day != 3 || (h == 4 && place == 2) {
                    scores.insert(id, (id % 7) as f64);
                }
            }
        }
    }
    let moments = route::pick_moments(&photos, &scores, None);
    let days: std::collections::BTreeSet<i64> = moments.iter().map(|&k| photos[k].day).collect();
    assert_eq!(days.len(), 5, "{moments:?}");
    assert!(moments
        .iter()
        .all(|&k| scores.contains_key(&photos[k].photo_id)));
    assert!(
        moments.len() <= 48 && moments.len() >= 6,
        "{}",
        moments.len()
    );
    assert!(moments.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn far_off_places_are_named_by_the_place_they_belong_to() {
    assert_eq!(route::place_of("near Uttarkashi"), "Uttarkashi");
    assert_eq!(route::place_of("beyond Uttarkashi"), "Uttarkashi");
    assert_eq!(route::place_of("55 km from Ukhimath"), "Ukhimath");
    assert_eq!(route::place_of("Leh"), "Leh");
}

#[test]
fn a_detour_is_far_off_the_way_between_homes() {
    let jabalpur = (23.18, 79.95);
    let vizag = (17.69, 83.22);
    // Varanasi is far north of the way; a town just past Vizag is not.
    assert!(route::off_line_km((25.32, 82.97), jabalpur, vizag) > 300.0);
    assert!(route::off_line_km((18.3, 83.9), jabalpur, vizag) < 120.0);
}
