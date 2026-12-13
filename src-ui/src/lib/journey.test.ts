import { describe, expect, it } from "vitest";
import { altitudeLabel, distanceLabel, journeyDates, pathFeatures, stepDuration } from "./journey";

describe("journey labels", () => {
  it("gives heights in metres and feet", () => {
    expect(altitudeLabel(3677.4)).toMatch(/^3,?677 m \(12,?060 ft\)$/);
  });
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
    const f = pathFeatures(pts);
    expect(f.map((x) => x.properties.mode)).toEqual(["track", "unknown", "track"]);
    expect(f[0].geometry.coordinates).toHaveLength(3);
  });
});

describe("playing", () => {
  it("keeps short journeys unhurried and long ones to a few minutes", () => {
    expect(stepDuration(20)).toBe(2600);
    expect(stepDuration(10_000)).toBe(650);
  });
});

import { buildPlan, frameAt, turn } from "./journey";
import type { Journey } from "./api/all";

function trip(): Journey {
  // Home, then three places up a valley, a photo every half hour.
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
  return {
    id: "j1", kind: "round_trip", title: "t", origin_name: null, start: photos[0].taken, end: photos[29].taken,
    stops: [{ lat: 28.6, lon: 77.2, role: "home", name: null, arrive: null, leave: null, photo_count: 0, first_photo: null, highest_m: null },
      { lat: 28.6, lon: 77.2, role: "home", name: null, arrive: null, leave: null, photo_count: 0, first_photo: null, highest_m: null }],
    segments: [], photos,
    chapters: [0, 1, 2].map((d) => ({ day: d + 1, date: `2024-06-0${d + 1}`, label: null, first_photo: d * 10, photo_count: 10 })),
    moments: [2, 14, 25],
    stats: { km: 0, days: 3, places: 3, highest_m: 3100, highest_photo: 30, climb_m: null, flights: 0 },
    bbox: [77.2, 28.6, 78.6, 30.9], people_named: [],
  };
}

describe("the flyover", () => {
  it("stops at every moment, in order, and ends back home", () => {
    const plan = buildPlan(trip(), { zoom: 12.5 });
    expect(plan.holds.map((h) => h.photo)).toEqual([2, 14, 25]);
    for (let k = 1; k < plan.holds.length; k++) expect(plan.holds[k].t0).toBeGreaterThan(plan.holds[k - 1].t1 - 1e-9);
    const end = plan.frames.at(-1)!;
    expect(Math.abs(end.lat - 28.6)).toBeLessThan(0.01);
  });
  it("never turns the camera faster than it can follow", () => {
    const plan = buildPlan(trip(), { zoom: 12.5 });
    for (let k = 1; k < plan.frames.length; k++) {
      expect(Math.abs(turn(plan.frames[k - 1].bearing, plan.frames[k].bearing))).toBeLessThanOrEqual(1.61);
    }
  });
  it("pulls back for long legs and comes down for the moments", () => {
    const plan = buildPlan(trip(), { zoom: 12.5 });
    const first = plan.holds[0];
    const midway = frameAt(plan, first.t0 / 2);
    expect(midway.zoom).toBeLessThan(10);
    expect(frameAt(plan, first.t0 + 0.1).zoom).toBeGreaterThanOrEqual(12.5);
  });
  it("knows when each day begins", () => {
    const plan = buildPlan(trip(), { zoom: 12.5 });
    expect(plan.days.map((d) => d.day)).toEqual([1, 2, 3]);
    expect(plan.days[1].t).toBeGreaterThan(plan.days[0].t);
  });
  it("turns the short way round", () => {
    expect(turn(350, 10)).toBe(20);
    expect(turn(10, 350)).toBe(-20);
  });
});
