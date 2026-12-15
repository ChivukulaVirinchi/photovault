// Small helpers for showing journeys: labels, and the drawn path.
import type { Journey, JourneyRoad } from "./api/all";

/** How high a journey went, where that says something: "5,355 m". */
export function peakLabel(m: number | null | undefined): string | null {
  return m != null && m >= 1000 ? `${Math.round(m).toLocaleString()} m` : null;
}

export function distanceLabel(km: number): string {
  if (km < 10) return `${km.toFixed(1)} km`;
  return `${Math.round(km).toLocaleString()} km`;
}

/** Land worth seeing in 3D: high, or rising a lot along the way. */
export function isHilly(j: Journey): boolean {
  const known = j.photos.map((p) => p.alt).filter((a): a is number => a != null);
  if (known.length < 5) return false;
  const hi = Math.max(...known);
  const lo = Math.min(...known);
  return hi >= 1200 || hi - lo >= 600;
}

/** "3 – 10 Jun 2024", "28 May – 6 Jun 2022", "30 Dec 2023 – 2 Jan 2024". */
export function journeyDates(start: string, end: string): string {
  const a = new Date(start.slice(0, 10) + "T12:00:00");
  const b = new Date(end.slice(0, 10) + "T12:00:00");
  const day = (d: Date) => d.toLocaleDateString(undefined, { day: "numeric", month: "short" });
  const full = (d: Date) => d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  if (a.toDateString() === b.toDateString()) return full(a);
  if (a.getFullYear() !== b.getFullYear()) return `${full(a)} – ${full(b)}`;
  return `${day(a)} – ${full(b)}`;
}

const R = Math.PI / 180;
/** Km between two [lon, lat] points. */
export function kmBetween(a: [number, number], b: [number, number]): number {
  const dLat = (b[1] - a[1]) * R;
  const dLon = (b[0] - a[0]) * R;
  const h = Math.sin(dLat / 2) ** 2 + Math.cos(a[1] * R) * Math.cos(b[1] * R) * Math.sin(dLon / 2) ** 2;
  return 12742 * Math.asin(Math.sqrt(h));
}

/** A straight stretch of the route longer than this is a way not known. */
const GAP_KM = 30;

/**
 * The route as lines to draw: the way taken where photos are close
 * together ("track"), a straight line across each gap where the way
 * between isn't known ("unknown"), and the arc of each flight ("flight").
 */
export function pathFeatures({ points, cum, flights }: Pick<Plan, "points" | "cum" | "flights">) {
  const features: { type: "Feature"; properties: { mode: string }; geometry: { type: "LineString"; coordinates: [number, number][] } }[] = [];
  for (let k = 1; k < points.length; k++) {
    const mid = (cum[k - 1] + cum[k]) / 2;
    const mode = flights.some(([a, b]) => mid > a && mid < b) ? "flight" : cum[k] - cum[k - 1] > GAP_KM ? "unknown" : "track";
    const last = features.at(-1);
    if (last && last.properties.mode === mode && mode !== "unknown") last.geometry.coordinates.push(points[k]);
    else features.push({ type: "Feature", properties: { mode }, geometry: { type: "LineString", coordinates: [points[k - 1], points[k]] } });
  }
  return features;
}

// ---------------------------------------------------------------------------
// The line: one way travelled, drawn and flown alike.
// ---------------------------------------------------------------------------

/** Every point on `pts` within `tol` km of the chord is dropped, except
 *  the ones in `keep` (Douglas–Peucker, on a flat local projection). */
function simplify(pts: [number, number][], keep: Set<number>, tol: number): number[] {
  const out = new Set<number>([0, pts.length - 1, ...keep]);
  const cos = Math.cos((pts[0]?.[1] ?? 0) * R);
  const xy = (p: [number, number]) => [p[0] * 111.32 * cos, p[1] * 110.57] as const;
  const fixed = [...out].sort((x, y) => x - y);
  const stack = fixed.slice(1).map((b, k): [number, number] => [fixed[k], b]);
  while (stack.length) {
    const [a, b] = stack.pop()!;
    if (b - a < 2) continue;
    const [ax, ay] = xy(pts[a]);
    const [bx, by] = xy(pts[b]);
    const dx = bx - ax;
    const dy = by - ay;
    const len2 = dx * dx + dy * dy;
    let worst = -1;
    let at = -1;
    for (let i = a + 1; i < b; i++) {
      const [px, py] = xy(pts[i]);
      const u = len2 > 0 ? Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / len2)) : 0;
      const d = Math.hypot(px - ax - u * dx, py - ay - u * dy);
      if (d > worst) { worst = d; at = i; }
    }
    if (worst > tol) { out.add(at); stack.push([a, at], [at, b]); }
  }
  return [...out].sort((x, y) => x - y);
}

/**
 * The places of a journey's photos (in time order) as one line someone
 * could have travelled: a phone's fixes wander round a spot and now and
 * then leap somewhere wrong, and a straight line through every fix reads
 * as zigzags. Points in `anchors` (the moments) always stay.
 */
export function cleanLine(pts: [number, number][], anchors: Set<number> = new Set()): [number, number][] {
  if (pts.length < 3) return pts.slice();
  // A fix that leaps away and straight back is a bad fix.
  let idx = pts.map((_, i) => i);
  for (let pass = 0; pass < 3; pass++) {
    const next: number[] = [];
    for (let k = 0; k < idx.length; k++) {
      const a = pts[idx[k - 1]];
      const b = pts[idx[k]];
      const c = pts[idx[k + 1]];
      if (a && c && !anchors.has(idx[k])) {
        const ab = kmBetween(a, b);
        const bc = kmBetween(b, c);
        if (ab > 0.4 && bc > 0.4 && kmBetween(a, c) < 0.25 * (ab + bc) && Math.max(ab, bc) < 60) continue;
      }
      next.push(idx[k]);
    }
    if (next.length === idx.length) break;
    idx = next;
  }
  // Wander round a spot: only the fixes that move the line on.
  const kept: number[] = [];
  for (const i of idx) {
    const last = kept.at(-1);
    if (last == null || anchors.has(i) || kmBetween(pts[last], pts[i]) > 0.15) kept.push(i);
  }
  const sub = kept.map((i) => pts[i]);
  const subAnchors = new Set(kept.flatMap((i, k) => (anchors.has(i) ? [k] : [])));
  const simple = simplify(sub, subAnchors, 0.08).map((k) => sub[k]);
  return roundCorners(simple);
}

/** Corners rounded off, a few hundred metres at most, so turns read as
 *  turns and long straight gaps stay straight. */
function roundCorners(pts: [number, number][]): [number, number][] {
  let cur = pts;
  for (let pass = 0; pass < 2; pass++) {
    if (cur.length < 3) return cur;
    const out: [number, number][] = [cur[0]];
    for (let k = 0; k < cur.length - 1; k++) {
      const a = cur[k];
      const b = cur[k + 1];
      const d = kmBetween(a, b);
      if (d < 1e-6) continue;
      const f = Math.min(0.25, 0.4 / d);
      if (k > 0) out.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
      if (k < cur.length - 2) out.push([a[0] + (b[0] - a[0]) * (1 - f), a[1] + (b[1] - a[1]) * (1 - f)]);
    }
    out.push(cur[cur.length - 1]);
    cur = out;
  }
  return cur;
}

/** Km along a line at each point. */
export function cumulative(line: [number, number][]): number[] {
  const cum = [0];
  for (let k = 1; k < line.length; k++) cum.push(cum[k - 1] + kmBetween(line[k - 1], line[k]));
  return cum;
}

/** Within this of the line, a place is on it. */
const ON_LINE_KM = 0.5;

/**
 * Where along `line` each of `pts` (in time order) was: the nearest point
 * on the line that is not behind the one before, so a return along the
 * same road lands on the way back, not the way out. And the first such
 * point, where the line comes back to the same place later: a photo on
 * the line is where the line first reaches it.
 */
export function placeAlong(line: [number, number][], cum: number[], pts: [number, number][]): number[] {
  const out: number[] = [];
  let seg = 0;
  let s = 0;
  let prev: [number, number] | null = null;
  for (const p of pts) {
    // How far ahead to look: as far as it is from the last place, and more.
    const reach = s + 2 * (prev ? kmBetween(prev, p) : Infinity) + 5;
    let best = Infinity;
    let bestS = s;
    let bestSeg = seg;
    const cos = Math.cos(p[1] * R);
    for (let k = seg; k < line.length - 1 && cum[k] <= reach; k++) {
      if (cum[k + 1] < s) continue;
      if (best < ON_LINE_KM && cum[k] > bestS + 1) break;
      const a = line[k];
      const b = line[k + 1];
      const ax = (a[0] - p[0]) * 111.32 * cos;
      const ay = (a[1] - p[1]) * 110.57;
      const dx = (b[0] - a[0]) * 111.32 * cos;
      const dy = (b[1] - a[1]) * 110.57;
      const len2 = dx * dx + dy * dy;
      let u = len2 > 0 ? Math.max(0, Math.min(1, -(ax * dx + ay * dy) / len2)) : 0;
      // Never behind the last place.
      const sHere = cum[k] + u * (cum[k + 1] - cum[k]);
      if (sHere < s) u = cum[k + 1] > cum[k] ? Math.min(1, (s - cum[k]) / (cum[k + 1] - cum[k])) : 0;
      const d = Math.hypot(ax + u * dx, ay + u * dy);
      if (d < best - 1e-9) { best = d; bestS = Math.max(s, cum[k] + u * (cum[k + 1] - cum[k])); bestSeg = k; }
    }
    if (line.length === 1) bestS = 0;
    out.push(bestS);
    s = bestS;
    seg = bestSeg;
    prev = p;
  }
  return out;
}

// ---------------------------------------------------------------------------
// Light: the time of day a place was seen in.
// ---------------------------------------------------------------------------

/** A photo's clock time as milliseconds, read as written (local time). */
export function clockMs(taken: string): number {
  return new Date(taken.length === 10 ? `${taken}T12:00:00` : taken.slice(0, 19)).getTime();
}

/**
 * The sun's height above the horizon in degrees, for a latitude and a
 * local clock time. Clock time stands in for solar time (they differ by
 * up to an hour or so), which is plenty for the colour of the light.
 */
export function sunElevation(lat: number, ms: number): number {
  const d = new Date(ms);
  const start = new Date(d.getFullYear(), 0, 0).getTime();
  const day = (ms - start) / 86_400_000;
  const decl = 23.44 * Math.sin((2 * Math.PI * (284 + day)) / 365) * R;
  const hours = d.getHours() + d.getMinutes() / 60;
  const ha = (hours - 12) * 15 * R;
  const phi = lat * R;
  return Math.asin(Math.sin(phi) * Math.sin(decl) + Math.cos(phi) * Math.cos(decl) * Math.cos(ha)) / R;
}

export interface Light {
  /** 0 full day .. 1 deep night. */
  night: number;
  /** 0 .. 1: the low warm light round sunrise and sunset. */
  golden: number;
  /** Morning (true) or evening light. */
  morning: boolean;
}

export function lightAt(lat: number, ms: number): Light {
  const e = sunElevation(lat, ms);
  const night = Math.max(0, Math.min(1, (2 - e) / 10));
  const golden = e > -6 && e < 14 ? Math.max(0, 1 - Math.abs(e - 3) / 11) : 0;
  return { night, golden, morning: new Date(ms).getHours() < 12 };
}

// ---------------------------------------------------------------------------
// Tiles: which map squares the camera will want, to fetch them early.
// ---------------------------------------------------------------------------

/** The tiles round a point at a zoom: the one under it and `r` each way. */
export function tilesAround(lon: number, lat: number, z: number, r: number): { z: number; x: number; y: number }[] {
  const n = 2 ** z;
  const x = Math.floor(((lon + 180) / 360) * n);
  const la = Math.max(-85.05, Math.min(85.05, lat)) * R;
  const y = Math.floor(((1 - Math.log(Math.tan(la) + 1 / Math.cos(la)) / Math.PI) / 2) * n);
  const out: { z: number; x: number; y: number }[] = [];
  for (let dy = -r; dy <= r; dy++) {
    for (let dx = -r; dx <= r; dx++) {
      const ty = y + dy;
      if (ty < 0 || ty >= n) continue;
      out.push({ z, x: (((x + dx) % n) + n) % n, y: ty });
    }
  }
  return out;
}

// ---------------------------------------------------------------------------
// The flyover: a journey as a camera path in time, worked out once so it
// plays smoothly and can be scrubbed to any moment.
//
// It is planned the way a film of the journey would be shot, and every
// choice comes from the journey itself:
//
//  - How close the camera rests depends on how far apart the moments are:
//    a walk round a town is seen from lower than a drive across a country.
//  - A place that was stayed at is landed at: the camera comes down and
//    settles into a slow turn about it (ending up facing the way on)
//    while the photos taken there follow one another.
//  - A place only passed through is passed through: the camera comes
//    lower and slows, the photo shows, and it is already moving on.
//  - Between places it flies with weight: it gathers speed quickly and
//    takes a long time to settle, and it climbs only when its speed asks.
//    A short way is flown low and fast; only a long one rises, once, and
//    comes down once. It looks further toward the horizon the higher it
//    is, and leans into its turns.
// ---------------------------------------------------------------------------

export interface Frame {
  lon: number;
  lat: number;
  zoom: number;
  bearing: number;
  /** Tilt of the camera, degrees from straight down. */
  pitch: number;
  /** Distance along the route, km. */
  s: number;
  /** Height of the land here, when known. */
  alt: number | null;
  /** The moment being shown (index into `moments`), or -1 between them. */
  moment: number;
  /** The local clock time here, ms (see `clockMs`). */
  ms: number;
  /** Sideways lean into a turn, degrees. */
  roll: number;
  /** In the air: a flight between two places. */
  flying: boolean;
}

export interface Hold {
  moment: number;
  /** Index into `photos`. */
  photo: number;
  t0: number;
  t1: number;
  /** Moments taken in the same spot, one after another, share a scene. */
  scene: number;
  /** A place stayed at (the camera lands and turns about it), or one only
   *  passed through (it slows, and keeps going). */
  kind: "stay" | "pass";
}

/** One stretch of travel between two places. */
export interface Leg {
  t0: number;
  t1: number;
  /** The lowest zoom reached: how high the camera climbs. */
  low: number;
  flying: boolean;
}

export interface Plan {
  frames: Frame[];
  fps: number;
  duration: number;
  holds: Hold[];
  legs: Leg[];
  /** When each day begins, in seconds. */
  days: { day: number; t: number }[];
  /** The route as drawn: [lon, lat] for every point, and km along it. */
  points: [number, number][];
  cum: number[];
  /** Km along the route of each photo. */
  photoS: number[];
  /** Km along the route where each flight leaves and lands. */
  flights: [number, number][];
  /** The zoom the camera rests at over a place. */
  zoom: number;
}

export interface PlanOptions {
  /** The roads across the gaps between places far apart (see `withWays`). */
  roads?: JourneyRoad[] | null;
  /** The land stands up in 3D: tilt further, toward the horizon. */
  tilt?: boolean;
}

const FPS = 30;
/** The fastest the camera turns, degrees a second: a slow pan, however
 *  sharply the road turns under it. */
export const MAX_TURN = 14;
/** How quickly a turn may gather, and ease, degrees a second each second. */
const TURN_EASE = 9;
/** How fast the land may go by under the camera, in screen pixels a second
 *  (for a screen about a thousand pixels tall): above this it climbs. */
const FLOW = 480;
/** Zoom levels a second the camera may climb, and come down. */
const CLIMB = 2.3;
const DESCEND = 1.7;
/** How far above its resting height the camera stays over a place it
 *  only passes, in zoom levels; and for a photo taken on a flight. */
const PASS_LIFT = 1.1;
const AIR_LIFT = 3;

function clamp(x: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, x));
}

/** 0..1, eased in and out (smootherstep). */
export function smooth(u: number): number {
  const x = clamp(u, 0, 1);
  return x * x * x * (x * (x * 6 - 15) + 10);
}

function bearingOf(a: [number, number], b: [number, number]): number {
  const y = Math.sin((b[0] - a[0]) * R) * Math.cos(b[1] * R);
  const x = Math.cos(a[1] * R) * Math.sin(b[1] * R) - Math.sin(a[1] * R) * Math.cos(b[1] * R) * Math.cos((b[0] - a[0]) * R);
  return (Math.atan2(y, x) / R + 360) % 360;
}

/** The signed turn from angle a to angle b, in (-180, 180]. */
export function turn(a: number, b: number): number {
  let d = ((b - a) % 360 + 540) % 360 - 180;
  if (d === -180) d = 180;
  return d;
}

/** Metres of ground to a screen pixel at a zoom and latitude. */
export function metresPerPixel(zoom: number, lat: number): number {
  return (78271.517 * Math.cos(lat * R)) / 2 ** zoom;
}

/** A table of a curve given by its rate of change: where it has got to
 *  (0..1) at each fraction of the time. */
function profile(rate: (u: number) => number, n = 240) {
  const r = new Float64Array(n + 1);
  const c = new Float64Array(n + 1);
  for (let k = 0; k <= n; k++) r[k] = rate(k / n);
  let sum = 0;
  for (let k = 1; k <= n; k++) { sum += (r[k - 1] + r[k]) / 2; c[k] = sum; }
  for (let k = 0; k <= n; k++) c[k] /= sum;
  return (u: number): number => {
    const x = clamp(u, 0, 1) * n;
    const i = Math.min(n - 1, Math.floor(x));
    return c[i] + (c[i + 1] - c[i]) * (x - i);
  };
}

/** A leg's travel: away briskly, fastest two fifths of the way through,
 *  then a long glide in. */
const glide = profile((u) => u * u * (1 - u) ** 3);

/** How long the camera takes to travel `km` along the route. `scale` is
 *  how much closer than usual the camera rests (1: a journey by road;
 *  smaller for one on foot), so a walk isn't over in a blink. */
function travelSeconds(km: number, flying = false, scale = 1): number {
  const t = 1.6 + 1.25 * Math.log2(1 + km / (1.5 * scale));
  return clamp(t, 2, flying ? 10 : 8.5);
}

/** The resting zoom that suits a journey whose places are typically
 *  `gapKm` apart: from `base` for places kilometres apart, to a couple of
 *  levels closer for a walk. */
export function restZoom(gapKm: number | null, base: number): number {
  if (gapKm == null || !(gapKm > 0)) return base;
  return base + clamp(Math.log2(3 / gapKm), 0, 2.2);
}

/**
 * The photos' places with the road put in across each gap it was traced
 * for, and each flight's line from where it left to where it landed
 * (`flights`: between which of `raw`). Where photos are close together
 * they are the way (a trail walked, a town wandered); a road is only the
 * way between places far apart. Its points are kept as they are; the
 * photos placed between its ends only in passing are left to it, as the
 * photos taken on a flight are to its line.
 */
export function withWays(
  raw: [number, number][], anchors: Set<number>, roads: JourneyRoad[],
  flights: { from: number; to: number; way: [number, number][] }[] = [],
) {
  const key = (p: [number, number]) => `${p[0]},${p[1]}`;
  const from = new Map<string, JourneyRoad[]>();
  for (const r of roads) from.set(key(r.from), [...(from.get(key(r.from)) ?? []), r]);
  const air = new Map(flights.map((f) => [f.from, f]));
  const keys = raw.map(key);
  const pts: [number, number][] = [];
  const kept = new Set<number>();
  for (let i = 0; i < raw.length; i++) {
    if (anchors.has(i)) kept.add(pts.length);
    pts.push(raw[i]);
    const flight = air.get(i);
    if (flight && flight.to > i) {
      // Both its ends stay, and everything between is its line.
      kept.add(pts.length - 1);
      for (const p of flight.way.slice(1, -1)) { kept.add(pts.length); pts.push(p); }
      kept.add(pts.length);
      i = flight.to - 1;
      continue;
    }
    const road = from.get(keys[i])?.[0];
    if (!road) continue;
    const to = key(road.to);
    let e = i + 1;
    while (e < raw.length && keys[e] !== to) e++;
    if (e === raw.length) continue;
    from.get(keys[i])!.shift();
    for (const p of road.way) { kept.add(pts.length); pts.push(p); }
    i = e - 1;
  }
  return { pts, kept };
}

interface Scene {
  /** Km along the route. */
  s: number;
  /** Indices into `moments`. */
  moments: number[];
  stay: boolean;
  /** Km the camera keeps moving while a passed place's photo shows. */
  creep: number;
  /** How far above its resting height the camera is here, in zoom levels. */
  lift: number;
}

export function buildPlan(j: Journey, opts: PlanOptions = {}): Plan {
  const homeFirst = j.stops[0]?.role === "home" ? j.stops[0] : null;
  const last = j.stops.at(-1);
  const homeLast = j.stops.length > 1 && last?.role === "home" ? last : null;
  const moments = j.moments.length > 0 ? j.moments : j.photos.length > 0 ? [0] : [];

  // The photos' places in order, home at either end.
  const raw: [number, number][] = [];
  const anchors = new Set<number>();
  if (homeFirst) { raw.push([homeFirst.lon, homeFirst.lat]); anchors.add(0); }
  const offset = raw.length;
  for (const p of j.photos) raw.push([p.lon, p.lat]);
  for (const m of moments) anchors.add(offset + m);
  if (homeLast) { raw.push([homeLast.lon, homeLast.lat]); anchors.add(raw.length - 1); }

  // Each flight, as between which of them.
  const air = j.flights.map((f) => ({ from: f.from == null ? 0 : offset + f.from, to: f.to == null ? raw.length - 1 : offset + f.to, way: f.way }));
  const { pts, kept } = withWays(raw, anchors, opts.roads ?? [], air);
  let points = cleanLine(pts, kept);
  if (points.length === 0) points = [[0, 0]];
  const cum = cumulative(points);
  const total = cum.at(-1) ?? 0;
  const along = placeAlong(points, cum, raw);
  const photoS = j.photos.map((_, i) => along[offset + i]);

  // Height and clock time along the route, from the photos.
  const altS: number[] = [];
  const altV: number[] = [];
  const timeS: number[] = [];
  const timeV: number[] = [];
  j.photos.forEach((p, i) => {
    if (p.alt != null) { altS.push(photoS[i]); altV.push(p.alt); }
    timeS.push(photoS[i]);
    timeV.push(clockMs(p.taken));
  });
  const lerpAt = (xs: number[], ys: number[], x: number): number | null => {
    if (xs.length === 0) return null;
    if (x <= xs[0]) return ys[0];
    if (x >= xs[xs.length - 1]) return ys[ys.length - 1];
    let lo = 0;
    let hi = xs.length - 1;
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1;
      if (xs[mid] <= x) lo = mid; else hi = mid;
    }
    const span = xs[hi] - xs[lo];
    return span > 1e-9 ? ys[lo] + ((ys[hi] - ys[lo]) * (x - xs[lo])) / span : ys[hi];
  };

  const flights = air.map((f): [number, number] => [along[f.from], along[f.to]]);
  const flyingAt = (s: number) => flights.some(([a, b]) => s > a + 1e-6 && s < b - 1e-6);

  /** Where on the route `s` km along is. */
  const at = (s: number): [number, number] => {
    const x = Math.min(Math.max(s, 0), total);
    let lo = 0;
    let hi = cum.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (cum[mid] <= x) lo = mid; else hi = mid - 1;
    }
    const b = Math.min(lo + 1, points.length - 1);
    const span = cum[b] - cum[lo];
    const f = span > 1e-9 ? (x - cum[lo]) / span : 0;
    return [points[lo][0] + (points[b][0] - points[lo][0]) * f, points[lo][1] + (points[b][1] - points[lo][1]) * f];
  };
  /** A steadier position: phones' fixes wander, the camera shouldn't. */
  const steady = (s: number, zoom: number): [number, number] => {
    const r = 0.35 * Math.pow(2, 12 - zoom);
    let lon = 0;
    let lat = 0;
    const w = [1, 2, 3, 2, 1];
    for (let k = 0; k < 5; k++) {
      const q = at(s + r * (k - 2) / 2);
      lon += q[0] * w[k];
      lat += q[1] * w[k];
    }
    return [lon / 9, lat / 9];
  };

  // ---- the scale of it: how close to rest, from how far apart its places are ----
  const stopsAt = moments.map((m) => photoS[m] ?? 0);
  const base = opts.tilt ? 13.2 : 13.9;
  const apart: number[] = [];
  for (let i = 1; i < stopsAt.length; i++) {
    const d = Math.abs(stopsAt[i] - stopsAt[i - 1]);
    if (d >= 0.03) apart.push(d);
  }
  apart.sort((a, b) => a - b);
  const rest = restZoom(apart.length >= 2 ? apart[apart.length >> 1] : null, base);
  /** How much closer than a road journey this one is seen: 1, or less. */
  const scale = Math.min(1, 2 ** (base - rest));
  const pitchRest = opts.tilt ? 57 : 40;
  const pitchHigh = opts.tilt ? 70 : 54;
  const lat0 = at(total / 2)[1];
  const mpp = metresPerPixel(rest, lat0);
  /** Km a second that needs no climb. */
  const cruise = (FLOW * mpp) / 1000;

  // ---- the scenes: moments in one spot, and whether it was a stay ----
  const sameSpot = 0.12 * scale;
  const scenes: Scene[] = [];
  moments.forEach((_, i) => {
    const prev = scenes.at(-1);
    if (prev && Math.abs(stopsAt[i] - prev.s) < sameSpot) prev.moments.push(i);
    else scenes.push({ s: stopsAt[i], moments: [i], stay: true, creep: 0, lift: 0 });
  });
  const room = 12 * scale;
  scenes.forEach((sc, k) => {
    const before = sc.s - (k > 0 ? scenes[k - 1].s : 0);
    const after = (k + 1 < scenes.length ? scenes[k + 1].s : total) - sc.s;
    const p = j.photos[moments[sc.moments[0]]];
    const stop = p?.stop != null ? j.stops[p.stop] : null;
    const hours = stop?.arrive && stop.leave ? (clockMs(stop.leave) - clockMs(stop.arrive)) / 3_600_000 : 0;
    const brief = !stop || stop.role === "passing" || (hours < 1 && stop.photo_count < 8);
    // Passing needs somewhere to have come from and to be going. A photo
    // taken on a flight is only ever passed, from the height of the flight.
    const aloft = flyingAt(sc.s);
    sc.stay = !aloft && (sc.moments.length > 1 || !brief || before < room || after < room);
    if (!sc.stay) {
      sc.lift = aloft ? AIR_LIFT : PASS_LIFT;
      // About a fifth of the screen goes by while the photo shows.
      sc.creep = Math.min((0.2 * 900 * mpp * 2 ** sc.lift) / 1000, 0.3 * before, 0.3 * after);
    }
  });
  // A film that only ever passes has nowhere it went: land where it turned back.
  if (scenes.every((sc) => !sc.stay)) {
    let far: Scene | undefined;
    for (const sc of scenes) {
      if (sc.lift !== AIR_LIFT && (!far || Math.min(sc.s, total - sc.s) > Math.min(far.s, total - far.s))) far = sc;
    }
    if (far) Object.assign(far, { stay: true, creep: 0, lift: 0 });
  }

  // ---- the timeline: legs of travel and holds over moments, frame by frame ----
  interface Span { i0: number; i1: number }
  const legSpans: (Span & { flying: boolean })[] = [];
  const holdSpans: (Span & { moment: number; scene: number; stay: boolean; lift: number })[] = [];
  const speedAt: number[] = []; // km a second, through each frame
  const holdOf: number[] = []; // which hold each frame is in, or -1
  const bumps: { i0: number; i1: number; km: number }[] = [];
  const addLeg = (d: number) => {
    if (d < 1e-4) return;
    const flying = flyingAt(cursor + d / 2);
    const n = Math.max(2, Math.round(travelSeconds(d, flying, scale) * FPS));
    const i0 = speedAt.length;
    for (let i = 0; i < n; i++) {
      speedAt.push((glide((i + 1) / n) - glide(i / n)) * d * FPS);
      holdOf.push(-1);
    }
    legSpans.push({ i0, i1: i0 + n, flying });
    cursor += d;
  };
  let cursor = 0;
  const many = moments.length;
  scenes.forEach((sc, k) => {
    addLeg(Math.max(0, sc.s - sc.creep / 2 - cursor));
    const i0 = speedAt.length;
    sc.moments.forEach((mi, n) => {
      // An arrival is looked at longest; the photos after it at the same
      // place follow more quickly, the more of them there are.
      const final = k === scenes.length - 1 && n === sc.moments.length - 1 ? 0.6 : 0;
      const secs = !sc.stay ? 3
        : n === 0 ? (many > 30 ? 3.8 : 4.2) + final
        : clamp(3.1 - 0.07 * sc.moments.length, 2.2, 3.1) + final;
      const frames = Math.max(2, Math.round(secs * FPS));
      const h0 = speedAt.length;
      for (let i = 0; i < frames; i++) { speedAt.push(0); holdOf.push(holdSpans.length); }
      holdSpans.push({ i0: h0, i1: h0 + frames, moment: mi, scene: k, stay: sc.stay, lift: sc.lift });
    });
    if (!sc.stay && sc.creep > 0) bumps.push({ i0, i1: speedAt.length, km: sc.creep });
    cursor = sc.s + sc.creep / 2;
  });
  addLeg(Math.max(0, total - cursor));
  if (speedAt.length === 0) { speedAt.push(0); holdOf.push(-1); }
  const n = speedAt.length;
  // Passing: the camera never stops. Its slow way past the place begins
  // as it comes in and is still going as it leaves.
  for (const b of bumps) {
    const reach = Math.round(1.1 * FPS);
    const edge = reach + Math.round(0.5 * FPS);
    const a = Math.max(0, b.i0 - reach);
    const z = Math.min(n, b.i1 + reach);
    const shape = new Float64Array(z - a);
    let sum = 0;
    for (let i = a; i < z; i++) {
      shape[i - a] = smooth((i + 0.5 - (b.i0 - reach)) / edge) * smooth((b.i1 + reach - (i + 0.5)) / edge);
      sum += shape[i - a];
    }
    if (sum > 0) for (let i = a; i < z; i++) speedAt[i] += (shape[i - a] / sum) * b.km * FPS;
  }
  const sAt = new Float64Array(n + 1);
  for (let i = 0; i < n; i++) sAt[i + 1] = Math.min(total, sAt[i] + speedAt[i] / FPS);

  // How low it may come: all the way down where it lands, not quite over
  // a place only passed, hardly at all for a photo taken on a flight, and
  // on the way between two places from the one height to the other
  // (never down and up again).
  const capAt = new Float64Array(n + 1).fill(rest);
  const capOf = (h: number) => rest - (h >= 0 ? holdSpans[h].lift : 0);
  for (const h of holdSpans) for (let i = h.i0; i < h.i1; i++) capAt[i] = capOf(holdOf[i]);
  for (const l of legSpans) {
    const a = capOf(l.i0 > 0 ? holdOf[l.i0 - 1] : -1);
    const b = capOf(l.i1 < n ? holdOf[l.i1] : -1);
    for (let i = l.i0; i < l.i1; i++) {
      // Told early that it needn't come down; let down late.
      const u = (i - l.i0 + 1) / (l.i1 - l.i0);
      capAt[i] = a + (b - a) * smooth(b < a ? u / 0.4 : (u - 0.6) / 0.4);
    }
  }
  // How high: as the speed asks (nothing, until the land goes by faster
  // than the eye likes; then enough to keep it at that).
  const zAt = new Float64Array(n + 1);
  for (let i = 0; i <= n; i++) {
    const e = speedAt[Math.min(i, n - 1)] / cruise;
    zAt[i] = Math.max(3.2, Math.min(capAt[Math.min(i, n - 1)], rest - 0.25 * Math.log2(1 + e ** 4)));
  }
  // It can only climb so fast (it leaves a little low and fast), and only
  // come down so fast (it starts down early enough to arrive).
  for (let i = 1; i <= n; i++) zAt[i] = Math.max(zAt[i], zAt[i - 1] - CLIMB / FPS);
  for (let i = n - 1; i >= 0; i--) zAt[i] = Math.max(zAt[i], zAt[i + 1] - DESCEND / FPS);
  // And never with a jolt: the corners rounded off, twice over.
  const soften = (src: Float64Array, half: number) => {
    const out = new Float64Array(src.length);
    let sum = 0;
    for (let i = -half; i <= half; i++) sum += src[clamp(i, 0, src.length - 1)];
    for (let i = 0; i < src.length; i++) {
      out[i] = sum / (2 * half + 1);
      sum += src[clamp(i + half + 1, 0, src.length - 1)] - src[clamp(i - half, 0, src.length - 1)];
    }
    return out;
  };
  const zoomAt = soften(soften(zAt, 7), 7);

  // ---- the camera itself, a frame at a time: where it looks, how it leans ----
  const frames: Frame[] = [];
  let bearing: number | null = null;
  let spin = 0; // degrees a second
  let roll = 0;
  let pitch = pitchRest;
  let orbit = 0;
  let orbitScene = -1;
  // The way the camera faces: not the bend the road is in, but where the
  // road lies as a whole, from a little behind to well ahead (the next
  // six seconds of the film, and no less than two or three screens of
  // land: so further, the higher and faster it flies; and past the next
  // place or two, where places come close together). Then evened out over the
  // seconds either side, so that it begins to come round before a turn
  // and not after it. The line may wind under it; the camera keeps to
  // the lie of the journey.
  const wayRaw = new Float64Array(n + 1);
  let wayFrom = -1;
  for (let i = 0, last = 0; i <= n; i++) {
    const s = sAt[i];
    const zoom = zoomAt[i];
    const here = steady(s, zoom);
    const reach = Math.max(0.4 * scale, 2.5 * metresPerPixel(zoom, here[1]));
    const s0 = Math.max(0, Math.min(sAt[Math.max(0, i - 2 * FPS)], s - 0.2 * reach));
    const s1 = Math.min(total, Math.max(sAt[Math.min(n, i + 6 * FPS)], s + reach));
    const from = steady(s0, zoom);
    const parts = 12;
    let lon = 0;
    let lat = 0;
    for (let k = 1; k <= parts; k++) {
      const q = at(s + ((s1 - s) * k) / parts);
      lon += q[0];
      lat += q[1];
    }
    const to: [number, number] = [lon / parts, lat / parts];
    if (kmBetween(from, to) > Math.max(0.05 * scale, 0.04 * reach)) {
      const b = bearingOf(from, to);
      last = wayFrom < 0 ? b : last + turn(last, b);
      if (wayFrom < 0) wayFrom = i;
    }
    // (Where there is no telling, as it was.)
    wayRaw[i] = last;
  }
  for (let i = 0; i < wayFrom; i++) wayRaw[i] = wayRaw[wayFrom];
  const wayAt = soften(soften(wayRaw, Math.round(1.5 * FPS)), Math.round(1.5 * FPS));
  const facing = (i: number) => ((wayAt[clamp(i, 0, n)] % 360) + 360) % 360;
  for (let i = 0; i <= n; i++) {
    const s = sAt[i];
    const zoom = zoomAt[i];
    const h = holdOf[Math.min(i, n - 1)];
    const held = h >= 0 ? holdSpans[h] : null;
    const pos = held?.stay ? steady(scenes[held.scene].s, rest) : steady(s, zoom);
    const high = smooth((rest - zoom) / 2.6);
    if (held?.stay) {
      if (orbitScene !== held.scene) {
        // Turn slowly about the place, to face the way on from it by the
        // time it leaves (or as near as a slow turn gets): no further.
        orbitScene = held.scene;
        const sc = scenes[held.scene];
        const end = holdSpans.findLast((x) => x.scene === held.scene)?.i1 ?? held.i1;
        const secs = Math.max(1, (end - i) / FPS);
        const onward = sc.s < total - 0.05 * scale ? facing(end) : null;
        const need = onward != null && bearing != null ? turn(bearing, onward) : 0;
        orbit = Math.sign(need) * Math.min(8, Math.abs(need) / secs);
      }
      spin += (orbit - spin) * 0.045;
    } else {
      orbitScene = -1;
      const target = facing(i);
      if (bearing == null) bearing = target;
      // Brought round to it unhurriedly, and slower still from high up.
      // A few degrees off is let be: that is the road winding, not the
      // journey turning.
      const off = turn(bearing, target);
      const want = (off * off * off) / (off * off + 25);
      const quick = 1.1 - 0.4 * high;
      spin += clamp(quick * quick * want - 2 * quick * spin, -TURN_EASE, TURN_EASE) / FPS;
    }
    if (bearing == null) bearing = 0;
    const most = MAX_TURN * (1 - 0.35 * high);
    spin = clamp(spin, -most, most);
    bearing = (bearing + spin / FPS + 360) % 360;
    // Lean into a real turn like a glider, less the higher it is; level
    // when straight, through anything slight, and turning about a place
    // it has stopped at.
    const lean = held?.stay ? 0 : -Math.sign(spin) * Math.min(8, 0.9 * Math.max(0, Math.abs(spin) - 4)) * smooth((zoom - 7) / 3.5);
    roll += (lean - roll) * 0.04;
    pitch += (pitchRest + (pitchHigh - pitchRest) * high - pitch) * 0.06;
    const photo = held ? j.photos[moments[held.moment]] : null;
    frames.push({
      lon: pos[0], lat: pos[1], zoom, bearing, pitch, s, alt: lerpAt(altS, altV, s),
      moment: held ? held.moment : -1,
      ms: photo ? clockMs(photo.taken) : lerpAt(timeS, timeV, s) ?? 0,
      roll, flying: flyingAt(s),
    });
  }

  const holds: Hold[] = holdSpans.map((h) => ({
    moment: h.moment, photo: moments[h.moment], t0: h.i0 / FPS, t1: h.i1 / FPS,
    scene: h.scene, kind: h.stay ? "stay" : "pass",
  }));
  const legs: Leg[] = legSpans.map((l) => {
    let low = rest;
    for (let i = l.i0; i <= l.i1; i++) low = Math.min(low, zoomAt[i]);
    return { t0: l.i0 / FPS, t1: l.i1 / FPS, low, flying: l.flying };
  });
  // When each day starts: when the clock of the film first reaches it
  // (on the way somewhere, or between two photos of one place).
  let f = 0;
  const days = j.chapters.map((c) => {
    const from = new Date(`${c.date.slice(0, 10)}T00:00:00`).getTime();
    while (f < frames.length && frames[f].ms < from) f++;
    return { day: c.day, t: Math.min(f, frames.length - 1) / FPS };
  });
  return { frames, fps: FPS, duration: n / FPS, holds, legs, days, points, cum, photoS, flights, zoom: rest };
}

/** The camera at time `t`, between the frames either side. */
export function frameAt(plan: Plan, t: number): Frame {
  const x = Math.max(0, Math.min(plan.duration, t)) * plan.fps;
  const i = Math.min(Math.floor(x), plan.frames.length - 1);
  const a = plan.frames[i];
  const b = plan.frames[Math.min(i + 1, plan.frames.length - 1)];
  const f = x - i;
  return {
    lon: a.lon + (b.lon - a.lon) * f,
    lat: a.lat + (b.lat - a.lat) * f,
    zoom: a.zoom + (b.zoom - a.zoom) * f,
    bearing: (a.bearing + turn(a.bearing, b.bearing) * f + 360) % 360,
    pitch: a.pitch + (b.pitch - a.pitch) * f,
    s: a.s + (b.s - a.s) * f,
    alt: a.alt,
    moment: a.moment,
    ms: a.ms + (b.ms - a.ms) * f,
    roll: a.roll + (b.roll - a.roll) * f,
    flying: a.flying,
  };
}

/** The route's points from `s0` to `s1` km along it, ends included. */
export function routeBetween(plan: Plan, s0: number, s1: number): [number, number][] {
  const { points, cum } = plan;
  const total = cum.at(-1) ?? 0;
  const a = clamp(s0, 0, total);
  const b = clamp(s1, a, total);
  const pointAt = (s: number, k: number): [number, number] => {
    // `k` is the first point at or past `s`.
    if (k <= 0) return points[0];
    if (k >= points.length) return points[points.length - 1];
    const span = cum[k] - cum[k - 1];
    const f = span > 1e-9 ? (s - cum[k - 1]) / span : 0;
    return [points[k - 1][0] + (points[k][0] - points[k - 1][0]) * f, points[k - 1][1] + (points[k][1] - points[k - 1][1]) * f];
  };
  // First point at or past `a` (binary search).
  let lo = 0;
  let hi = points.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (cum[mid] < a) lo = mid + 1; else hi = mid;
  }
  const out: [number, number][] = [pointAt(a, lo)];
  let k = lo;
  if (k < points.length && cum[k] <= a + 1e-9) k++;
  for (; k < points.length && cum[k] < b - 1e-9; k++) out.push(points[k]);
  if (b > a) out.push(pointAt(b, k));
  return out;
}

// ---------------------------------------------------------------------------
// The way in, and the way out: one move between seeing the whole journey
// and being where it starts (or ends). However far that is: a long fall
// from where the Earth curves, for a journey across a country; a short
// lean in, for an afternoon's walk.
// ---------------------------------------------------------------------------

export interface Pose {
  lon: number;
  lat: number;
  zoom: number;
  bearing: number;
  pitch: number;
}

/** Zoom less the widening of the map toward the poles: the size the land
 *  is seen at. */
export function sizeOf(p: { zoom: number; lat: number }): number {
  return p.zoom - Math.log2(Math.max(0.05, Math.cos(p.lat * R)));
}

/** How long the way in takes, seconds: longer the further down it is. */
export function approachSeconds(from: Pose, to: Pose): number {
  return clamp(1.4 + 0.78 * Math.abs(sizeOf(to) - sizeOf(from)), 2.4, 8.5);
}

/** The way down: gently off, fastest a little past half way, and a soft
 *  arrival. */
const fall = profile((u) => (0.05 + 6 * u * u) * (1 - u) ** 1.6);

/**
 * The camera a fraction `u` (0..1) of the way from `from` (the whole
 * journey in view) to `to` (the place). One move: the place slides to the
 * middle of the view as it grows, and the camera levels out and turns to
 * face the way only as the ground comes up. `depth` is how far down it
 * has come (0..1). Run backwards (1 - u), it is the way back out.
 */
export function approachPose(from: Pose, to: Pose, u: number): Pose & { depth: number } {
  const x = clamp(u, 0, 1);
  if (x <= 0) return { ...from, depth: 0 };
  if (x >= 1) return { ...to, depth: 1 };
  const depth = fall(x);
  const s0 = sizeOf(from);
  const s1 = sizeOf(to);
  const size = s0 + (s1 - s0) * depth;
  // Where the place sits on screen shrinks to nothing well before the
  // end, so the last of the way is straight at it.
  const off = (1 - smooth(x / 0.7)) / 2 ** Math.max(0, size - s0);
  const lat = to.lat + (from.lat - to.lat) * off;
  const lon = to.lon + (from.lon - to.lon) * off;
  const level = smooth((depth - 0.3) / 0.7);
  return {
    lon,
    lat,
    zoom: size + Math.log2(Math.max(0.05, Math.cos(lat * R))),
    bearing: (from.bearing + turn(from.bearing, to.bearing) * level + 360) % 360,
    pitch: from.pitch + (to.pitch - from.pitch) * level,
    depth,
  };
}
