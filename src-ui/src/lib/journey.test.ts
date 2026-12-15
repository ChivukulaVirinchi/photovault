import { describe, expect, it } from "vitest";
import { distanceLabel, journeyDates, pathFeatures } from "./journey";

describe("journey labels", () => {
  it("rounds long distances", () => {
    expect(distanceLabel(3497.46)).toMatch(/^3,?497 km$/);
    expect(distanceLabel(4.24)).toBe("4.2 km");
  });
  it("names a year once when a journey stays within it", () => {
    expect(journeyDates("2022-05-28T09:00:00", "2022-06-06T18:00:00").match(/2022/g)).toHaveLength(1);
    expect(journeyDates("2023-12-30T09:00:00", "2024-01-02T18:00:00")).toMatch(/2023.*2024/);
  });
});

describe("the drawn path", () => {
  it("draws gaps it can't trace as their own straight lines", () => {
    const pts: [number, number][] = [[78.0, 30.0], [78.01, 30.01], [78.02, 30.0], [80.0, 25.0], [80.01, 25.01]];
    const f = pathFeatures({ points: pts, cum: cumulative(pts), flights: [] });
    expect(f.map((x) => x.properties.mode)).toEqual(["track", "unknown", "track"]);
    expect(f[0].geometry.coordinates).toHaveLength(3);
  });
  it("draws a flight as a flight, however long its pieces", () => {
    const pts: [number, number][] = [[78.0, 30.0], [78.01, 30.01], [79.0, 28.5], [80.0, 27.0], [80.01, 27.01]];
    const cum = cumulative(pts);
    const f = pathFeatures({ points: pts, cum, flights: [[cum[1], cum[3]]] });
    expect(f.map((x) => x.properties.mode)).toEqual(["track", "flight", "track"]);
    expect(f[1].geometry.coordinates).toHaveLength(3);
  });
});

import { approachPose, approachSeconds, buildPlan, frameAt, MAX_TURN, restZoom, routeBetween, turn, withWays } from "./journey";
import type { Journey } from "./api/all";

function trip(): Journey {
  // Home, then three places up a valley, a night at each, a photo every half hour.
  const photos = Array.from({ length: 30 }, (_, k) => {
    const place = Math.floor(k / 10);
    return {
      photo_id: k + 1,
      taken: `2024-06-0${1 + place}T${String(8 + (k % 10)).padStart(2, "0")}:00:00`,
      lat: 30.3 + place * 0.3 + (k % 10) * 0.001,
      lon: 78.0 + place * 0.3,
      alt: 700 + place * 1200,
      approximate: false,
      day: 1 + place,
      stop: place + 1,
      thumbnail_path: null,
      width: null,
      height: null,
      is_video: false,
    };
  });
  const home = { lat: 28.6, lon: 77.2, role: "home" as const, name: null, arrive: null, leave: null, photo_count: 0 };
  const place = (k: number) => ({
    lat: 30.3 + k * 0.3, lon: 78.0 + k * 0.3, role: "stop" as const, name: `Place ${k + 1}`,
    arrive: `2024-06-0${1 + k}T08:00:00`, leave: `2024-06-0${1 + k}T18:00:00`, photo_count: 10,
  });
  return {
    id: "j1", kind: "round_trip", title: "t", origin_name: null, start: photos[0].taken, end: photos[29].taken,
    stops: [home, place(0), place(1), place(2), home],
    flights: [], photos,
    chapters: [0, 1, 2].map((d) => ({ day: d + 1, date: `2024-06-0${d + 1}`, label: null, first_photo: d * 10, photo_count: 10 })),
    moments: [2, 14, 25],
    stats: { km: 0, days: 3, places: 3, highest_m: 3100, highest_photo: 30, flights: 0 },
    bbox: [77.2, 28.6, 78.6, 30.9], people: [],
  };
}

/** The same, but the middle place was only driven through. */
function tripPassing(): Journey {
  const j = trip();
  j.stops[2] = { ...j.stops[2], role: "passing", arrive: null, leave: null, photo_count: 1 };
  return j;
}

/** An afternoon on foot: six photos a few hundred metres apart. */
function walk(): Journey {
  const j = trip();
  j.photos = Array.from({ length: 6 }, (_, k) => ({
    ...j.photos[0], photo_id: k + 1, taken: `2024-06-01T${String(14 + k).padStart(2, "0")}:00:00`,
    lat: 30.3 + k * 0.003, lon: 78.0 + (k % 2) * 0.002, alt: 700, day: 1, stop: 1,
  }));
  j.stops = [j.stops[1]];
  j.chapters = [{ day: 1, date: "2024-06-01", label: null, first_photo: 0, photo_count: 6 }];
  j.moments = [0, 1, 2, 3, 4, 5];
  j.kind = "open";
  return j;
}

describe("the flyover", () => {
  it("stops at every moment, in order, and ends back home", () => {
    const plan = buildPlan(trip());
    expect(plan.holds.map((h) => h.photo)).toEqual([2, 14, 25]);
    for (let k = 1; k < plan.holds.length; k++) expect(plan.holds[k].t0).toBeGreaterThan(plan.holds[k - 1].t1 - 1e-9);
    const end = plan.frames.at(-1)!;
    expect(Math.abs(end.lat - 28.6)).toBeLessThan(0.01);
    expect(plan.duration).toBeCloseTo((plan.frames.length - 1) / plan.fps, 9);
  });
  it("never turns the camera faster than it can follow", () => {
    for (const j of [trip(), tripPassing(), walk()]) {
      const plan = buildPlan(j, { tilt: true });
      for (let k = 1; k < plan.frames.length; k++) {
        expect(Math.abs(turn(plan.frames[k - 1].bearing, plan.frames[k].bearing))).toBeLessThanOrEqual(MAX_TURN / plan.fps + 0.01);
      }
    }
  });
  it("follows the road only across gaps, and the photos' own way between", () => {
    const j = trip();
    const home: [number, number] = [77.2, 28.6];
    const first: [number, number] = [j.photos[0].lon, j.photos[0].lat];
    // The road out, bending well east of the straight line.
    const way: [number, number][] = [];
    for (let k = 0; k <= 50; k++) way.push([77.2 + 0.8 * (k / 50) + 0.2 * Math.sin((Math.PI * k) / 50), 28.6 + 1.7 * (k / 50)]);
    const plan = buildPlan(j, { tilt: true, roads: [{ from: home, to: first, way }] });
    // The bend is in the line.
    expect(plan.points.some((p) => p[0] > 77.85 && p[1] < 29.6)).toBe(true);
    // Each moment is shown on the spot.
    for (const h of plan.holds) {
      const p = j.photos[h.photo];
      const f = frameAt(plan, (h.t0 + h.t1) / 2);
      const dx = (f.lon - p.lon) * 111.32 * Math.cos((p.lat * Math.PI) / 180);
      const dy = (f.lat - p.lat) * 110.57;
      expect(Math.hypot(dx, dy)).toBeLessThan(2.5);
    }
    // The photos' own way (a walk round each place) is still there.
    const walk = withWays([first, [78.0, 30.301], [78.0, 30.302]], new Set(), [{ from: home, to: first, way }]);
    expect(walk.pts).toHaveLength(3);
  });
  it("flies a flight as one line, passing the photos taken on it from high up", () => {
    const j = trip();
    const home: [number, number] = [77.2, 28.6];
    const land: [number, number] = [j.photos[0].lon, j.photos[0].lat];
    // The flight's way over the land, straight; two photos from the window on it.
    const arc = (f: number): [number, number] => [home[0] + (land[0] - home[0]) * f, home[1] + (land[1] - home[1]) * f];
    const fromWindow = [0.4, 0.6].map((f, k) => ({
      ...j.photos[0], photo_id: 100 + k, taken: `2024-06-01T0${6 + k}:00:00`, lon: arc(f)[0], lat: arc(f)[1], alt: null, approximate: true, stop: null,
    }));
    j.photos = [...fromWindow, ...j.photos];
    j.chapters = j.chapters.map((c, d) => ({ ...c, first_photo: d === 0 ? 0 : c.first_photo + 2, photo_count: c.photo_count + (d === 0 ? 2 : 0) }));
    j.moments = [0, ...j.moments.map((m) => m + 2)];
    j.flights = [{ from: null, to: 2, way: Array.from({ length: 33 }, (_, k) => arc(k / 32)) }];
    const plan = buildPlan(j, { tilt: true });
    // One flight, from home to where it landed; the line between is its way.
    expect(plan.flights).toHaveLength(1);
    expect(plan.flights[0][0]).toBe(0);
    expect(plan.flights[0][1]).toBeCloseTo(plan.photoS[2], 6);
    expect(pathFeatures(plan)[0].properties.mode).toBe("flight");
    // The photo from the window goes by in the air, from well above
    // where the camera rests; the first place after it is landed at.
    const h = plan.holds[0];
    const f = frameAt(plan, (h.t0 + h.t1) / 2);
    expect(h.kind).toBe("pass");
    expect(f.flying).toBe(true);
    expect(f.zoom).toBeLessThan(plan.zoom - 2);
    expect(plan.holds[1].kind).toBe("stay");
  });
  it("keeps to the lie of a winding road: the line turns, the camera doesn't", () => {
    // The way to the first place, swinging three kilometres to either
    // side every twenty, all the way there.
    const road: [number, number][] = [];
    for (let k = 0; k <= 400; k++) {
      const f = k / 400;
      const wave = 0.03 * Math.sin(f * Math.PI * 20);
      road.push([77.2 + 0.8 * f + wave * 1.06, 28.6 + 1.7 * f - wave * 0.38]);
    }
    const plan = buildPlan(trip(), { tilt: true, roads: [{ from: [77.2, 28.6], to: [78.0, 30.3], way: road }] });
    const first = plan.holds[0];
    const ref = frameAt(plan, first.t0 * 0.3).bearing;
    let lo = Infinity;
    let hi = -Infinity;
    let winds = 0;
    let leans = 0;
    for (let t = first.t0 * 0.3; t <= first.t0 * 0.7; t += 1 / plan.fps) {
      const a = frameAt(plan, t);
      const b = frameAt(plan, t + 1 / plan.fps);
      const faces = turn(ref, a.bearing);
      lo = Math.min(lo, faces);
      hi = Math.max(hi, faces);
      const goes = (Math.atan2((b.lon - a.lon) * Math.cos((a.lat * Math.PI) / 180), b.lat - a.lat) * 180) / Math.PI;
      winds = Math.max(winds, Math.abs(turn(ref, goes)));
      leans = Math.max(leans, Math.abs(a.roll));
    }
    expect(winds).toBeGreaterThan(25);
    expect(hi - lo).toBeLessThan(6);
    expect(leans).toBeLessThan(1);
  });
  it("turns about a place it stops at no further than to face the way on", () => {
    for (const j of [trip(), tripPassing()]) {
      const plan = buildPlan(j, { tilt: true });
      for (const h of plan.holds) {
        if (h.kind !== "stay") continue;
        // Settled there, it is level, and turning slowly if at all.
        for (let t = h.t0 + 3; t < h.t1 - 0.1; t += 0.25) {
          const a = frameAt(plan, t);
          const b = frameAt(plan, t + 1 / plan.fps);
          expect(Math.abs(turn(a.bearing, b.bearing)) * plan.fps).toBeLessThan(8.5);
          expect(Math.abs(a.roll)).toBeLessThan(1);
        }
      }
    }
  });
  it("rises for a long way and comes down to land where the journey stayed", () => {
    const plan = buildPlan(trip());
    const first = plan.holds[0];
    expect(first.kind).toBe("stay");
    const midway = frameAt(plan, first.t0 / 2);
    expect(midway.zoom).toBeLessThan(10);
    expect(frameAt(plan, first.t0 + 0.6).zoom).toBeGreaterThanOrEqual(plan.zoom - 0.06);
    // Landed, it stays over the place, turning slowly about it.
    const a = frameAt(plan, first.t0 + 1);
    const b = frameAt(plan, first.t1 - 0.2);
    expect(b.s).toBeCloseTo(a.s, 6);
    expect(Math.abs(turn(a.bearing, b.bearing))).toBeGreaterThan(1);
  });
  it("climbs once on a leg and comes down once: no going back up", () => {
    for (const j of [trip(), tripPassing()]) {
      const plan = buildPlan(j, { tilt: true });
      for (const leg of plan.legs) {
        const zs = plan.frames.slice(Math.round(leg.t0 * plan.fps), Math.round(leg.t1 * plan.fps) + 1).map((f) => f.zoom);
        const low = zs.indexOf(Math.min(...zs));
        for (let k = 1; k <= low; k++) expect(zs[k]).toBeLessThanOrEqual(zs[k - 1] + 1e-3);
        for (let k = low + 1; k < zs.length; k++) expect(zs[k]).toBeGreaterThanOrEqual(zs[k - 1] - 1e-3);
      }
    }
  });
  it("never jumps: place, height and tilt change a little at a time", () => {
    for (const j of [trip(), tripPassing(), walk()]) {
      for (const tilt of [false, true]) {
        const plan = buildPlan(j, { tilt });
        for (let k = 1; k < plan.frames.length; k++) {
          const a = plan.frames[k - 1];
          const b = plan.frames[k];
          expect(Math.abs(b.zoom - a.zoom)).toBeLessThan(0.09);
          expect(Math.abs(b.pitch - a.pitch)).toBeLessThan(0.6);
          expect(Math.abs(b.roll - a.roll)).toBeLessThan(0.6);
        }
      }
    }
  });
  it("climbs no higher than its speed asks, and looks further ahead when high", () => {
    const plan = buildPlan(trip(), { tilt: true });
    // The last hop between moments is 40-odd km: a modest climb.
    const leg = plan.legs.find((l) => l.t0 >= plan.holds[1].t1 - 1e-6)!;
    expect(leg.low).toBeGreaterThan(8);
    expect(leg.low).toBeLessThan(12);
    const high = plan.frames.reduce((a, b) => (b.zoom < a.zoom ? b : a));
    expect(high.pitch).toBeGreaterThan(frameAt(plan, plan.holds[0].t0 + 1).pitch + 5);
  });
  it("flies a short way low: no rising and coming down again for a few km", () => {
    const j = trip();
    // Two places 4 km apart.
    j.photos.forEach((p, k) => { if (k >= 20) { p.lat = j.photos[10].lat + 0.036 + (k % 10) * 0.001; p.lon = j.photos[10].lon; } });
    const plan = buildPlan(j, { tilt: true });
    const leg = plan.legs.find((l) => l.t0 >= plan.holds[1].t1 - 1e-6)!;
    expect(frameAt(plan, leg.t1).s - frameAt(plan, leg.t0).s).toBeLessThan(6);
    expect(leg.low).toBeGreaterThan(plan.zoom - 0.3);
  });
  it("keeps going past a place that was only passed", () => {
    const plan = buildPlan(tripPassing(), { tilt: true });
    expect(plan.holds.map((h) => h.kind)).toEqual(["stay", "pass", "stay"]);
    const pass = plan.holds[1];
    for (let t = pass.t0; t <= pass.t1; t += 0.1) {
      const f = frameAt(plan, t);
      expect(frameAt(plan, t + 0.05).s).toBeGreaterThan(f.s);
      expect(f.zoom).toBeLessThan(plan.zoom - 0.5);
      expect(f.moment).toBe(1);
    }
    // It is at the place half way through showing it.
    const mid = frameAt(plan, (pass.t0 + pass.t1) / 2);
    expect(Math.abs(mid.s - plan.photoS[pass.photo])).toBeLessThan(0.5);
    // And a film with nowhere stayed at still lands somewhere.
    const j = tripPassing();
    j.stops = j.stops.map((s) => (s.role === "stop" ? { ...s, role: "passing" as const, arrive: null, leave: null, photo_count: 1 } : s));
    expect(buildPlan(j, {}).holds.filter((h) => h.kind === "stay")).toHaveLength(1);
  });
  it("keeps moments taken in the same spot as one scene", () => {
    const j = trip();
    j.moments = [2, 3, 14, 25];
    const plan = buildPlan(j);
    expect(plan.holds.map((h) => h.scene)).toEqual([0, 0, 1, 2]);
    // The second photo follows the first without the camera going anywhere.
    expect(plan.holds[1].t0).toBeCloseTo(plan.holds[0].t1, 9);
    expect(plan.holds[1].t1 - plan.holds[1].t0).toBeLessThan(plan.holds[0].t1 - plan.holds[0].t0);
  });
  it("rests closer when the places are close together", () => {
    expect(restZoom(20, 13.2)).toBe(13.2);
    expect(restZoom(null, 13.2)).toBe(13.2);
    expect(restZoom(0.4, 13.2)).toBeGreaterThan(15);
    const far = buildPlan(trip(), { tilt: true });
    const near = buildPlan(walk(), { tilt: true });
    expect(far.zoom).toBe(13.2);
    expect(near.zoom).toBeGreaterThan(14.5);
    // A walk is still a film: a couple of seconds from one photo to the next.
    expect(near.legs.every((l) => l.t1 - l.t0 >= 2)).toBe(true);
    expect(near.holds).toHaveLength(6);
  });
  it("knows when each day begins", () => {
    const plan = buildPlan(trip());
    expect(plan.days.map((d) => d.day)).toEqual([1, 2, 3]);
    expect(plan.days[0].t).toBe(0);
    expect(plan.days[1].t).toBeGreaterThan(plan.holds[0].t1);
    expect(plan.days[1].t).toBeLessThanOrEqual(plan.holds[1].t0);
    // Days spent in one place begin as their photos come up.
    const j = trip();
    j.photos.forEach((p) => { p.lat = 30.3; p.lon = 78; });
    const stay = buildPlan(j, {});
    expect(stay.holds.map((h) => h.scene)).toEqual([0, 0, 0]);
    expect(stay.days[1].t).toBeCloseTo(stay.holds[1].t0, 1);
    expect(stay.days[2].t).toBeCloseTo(stay.holds[2].t0, 1);
  });
  it("turns the short way round", () => {
    expect(turn(350, 10)).toBe(20);
    expect(turn(10, 350)).toBe(-20);
  });
  it("cuts the route anywhere along it", () => {
    const plan = buildPlan(trip());
    const total = plan.cum.at(-1)!;
    const whole = routeBetween(plan, 0, total);
    expect(whole[0]).toEqual(plan.points[0]);
    expect(whole.at(-1)).toEqual(plan.points.at(-1));
    const a = routeBetween(plan, 10, 20);
    const b = routeBetween(plan, 20, 35);
    expect(a.at(-1)![0]).toBeCloseTo(b[0][0], 9);
    expect(a.at(-1)![1]).toBeCloseTo(b[0][1], 9);
    expect(cumulative(a).at(-1)!).toBeCloseTo(10, 1);
    expect(routeBetween(plan, 5, 5)).toHaveLength(1);
  });
});

describe("the way in", () => {
  const whole = { lon: 80.5, lat: 24, zoom: 4.6, bearing: 354, pitch: 42 };
  const to = { lon: 78, lat: 30, zoom: 13, bearing: 40, pitch: 57 };
  it("starts from the whole journey in view and ends where the film begins", () => {
    const top = approachPose(whole, to, 0);
    expect(top).toMatchObject(whole);
    const end = approachPose(whole, to, 1);
    expect(end).toMatchObject(to);
    const nearly = approachPose(whole, to, 0.999);
    expect(nearly.lon).toBeCloseTo(to.lon, 4);
    expect(nearly.zoom).toBeCloseTo(to.zoom, 2);
    expect(nearly.pitch).toBeCloseTo(to.pitch, 2);
  });
  it("is one move: only ever closer, the place only ever nearer the middle, and a soft arrival", () => {
    const secs = approachSeconds(whole, to);
    let last = approachPose(whole, to, 0);
    let lastOff = Infinity;
    let fastest = 0;
    for (let tau = 0.05; tau <= secs + 1e-9; tau += 0.05) {
      const p = approachPose(whole, to, tau / secs);
      expect(p.depth).toBeGreaterThanOrEqual(last.depth);
      expect(p.zoom).toBeGreaterThanOrEqual(last.zoom - 1e-9);
      // How far from the middle of the screen the place is.
      const off = Math.hypot(p.lon - to.lon, p.lat - to.lat) * 2 ** p.zoom;
      expect(off).toBeLessThanOrEqual(lastOff + 1e-6);
      lastOff = off;
      fastest = Math.max(fastest, (p.zoom - last.zoom) / 0.05);
      last = p;
    }
    expect(fastest).toBeLessThan(4);
    expect(to.zoom - approachPose(whole, to, 1 - 0.3 / secs).zoom).toBeLessThan(0.25);
  });
  it("takes as long as it is far: a moment for a day out, longer from across a country", () => {
    const region = { ...whole, lon: 78.2, lat: 30.1, zoom: 11.4 };
    expect(approachSeconds(region, to)).toBeLessThan(3.2);
    expect(approachSeconds(whole, to)).toBeGreaterThan(6);
    expect(approachSeconds({ ...whole, zoom: 1 }, to)).toBeLessThanOrEqual(8.5);
  });
});

import { cleanLine, cumulative, lightAt, placeAlong, sunElevation, tilesAround } from "./journey";
import { flightPoint } from "./journey-flights";

describe("a flight's line", () => {
  // East along the equator, a thousand kilometres or so.
  const [a, b]: [number, number][] = [[70, 0], [79, 0]];
  it("leaves the ground where it took off and comes down where it landed", () => {
    for (const f of [0, 1]) {
      const [x, , lx, ly, up] = flightPoint(a, b, f);
      expect(x).toBeCloseTo((f ? 79 : 70) / 360 + 0.5, 9);
      expect(Math.hypot(lx, ly, up)).toBeLessThan(1e-3);
    }
  });
  it("rises over the straight way, highest in the middle, leaning left of the way flown", () => {
    const [x, y, lx, ly, up] = flightPoint(a, b, 0.5);
    expect([x, y]).toEqual([74.5 / 360 + 0.5, 0.5]);
    expect(up).toBeGreaterThan(150_000);
    expect(up).toBeGreaterThan(flightPoint(a, b, 0.2)[4]);
    // Flying east, left is north: up the map's square.
    expect(lx).toBeCloseTo(0, 9);
    expect(ly).toBeLessThan(0);
    // And back, the other side.
    expect(flightPoint(b, a, 0.5)[3]).toBeGreaterThan(0);
  });
});

describe("the line", () => {
  it("drops a fix that leaps away and straight back", () => {
    const pts: [number, number][] = [[78, 30], [78.01, 30], [78.3, 30.2], [78.02, 30], [78.03, 30]];
    const line = cleanLine(pts);
    expect(line.every(([lon]) => lon < 78.1)).toBe(true);
  });
  it("keeps the moments even when they wander", () => {
    const pts: [number, number][] = [[78, 30], [78.01, 30], [78.3, 30.2], [78.02, 30], [78.03, 30]];
    const line = cleanLine(pts, new Set([2]));
    expect(line.some(([lon]) => lon > 78.2)).toBe(true);
  });
  it("takes the wander out of a stay", () => {
    // Forty fixes jittering round one spot, then a drive away.
    const pts: [number, number][] = Array.from({ length: 40 }, (_, k) => [78 + ((k * 7) % 5) * 0.0004, 30 + ((k * 3) % 4) * 0.0004] as [number, number]);
    pts.push([78.2, 30.1], [78.4, 30.2]);
    const jitter = cumulative(pts.slice(0, 40)).at(-1)!;
    const raw = cumulative(pts).at(-1)!;
    expect(jitter).toBeGreaterThan(1);
    expect(cumulative(cleanLine(pts)).at(-1)!).toBeLessThan(raw - 0.8 * jitter);
  });
  it("places a return along the same road on the way back", () => {
    const line: [number, number][] = [[78, 30], [78.5, 30], [78, 30.0001]];
    const cum = cumulative(line);
    const s = placeAlong(line, cum, [[78, 30], [78.5, 30], [78.25, 30]]);
    expect(s[2]).toBeGreaterThan(s[1]);
  });
  it("places a photo where the line first reaches it, not where it comes back", () => {
    // Out to a place, on, and back through it: the return passes nearer.
    const line: [number, number][] = [[78, 30], [78.2, 30.001], [78.5, 30], [78.2, 30], [78, 30]];
    const s = placeAlong(line, cumulative(line), [[78.2, 30]]);
    expect(s[0]).toBeLessThan(25);
  });
});

describe("light", () => {
  it("is day at noon and night at midnight", () => {
    expect(sunElevation(30, new Date(2022, 5, 1, 12).getTime())).toBeGreaterThan(70);
    expect(sunElevation(30, new Date(2022, 5, 1, 0).getTime())).toBeLessThan(-30);
    expect(lightAt(30, new Date(2022, 5, 1, 0).getTime()).night).toBe(1);
    expect(lightAt(30, new Date(2022, 5, 1, 12).getTime()).night).toBe(0);
    expect(lightAt(30, new Date(2022, 5, 1, 18, 45).getTime()).golden).toBeGreaterThan(0.3);
  });
});

describe("tiles", () => {
  it("finds the square under a point and its neighbours", () => {
    const t = tilesAround(0.0001, 0.0001, 1, 1);
    expect(t).toContainEqual({ z: 1, x: 1, y: 0 });
    expect(t.every((x) => x.y >= 0 && x.y < 2)).toBe(true);
  });
});
