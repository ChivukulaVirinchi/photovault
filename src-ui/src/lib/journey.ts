// Small helpers for showing journeys: labels, and the drawn path.
import type { Journey } from "./api/all";

/** Metres, with feet for the many who think of heights that way. */
export function altitudeLabel(m: number): string {
  const metres = Math.round(m).toLocaleString();
  const feet = Math.round(m * 3.28084 / 10) * 10;
  return `${metres} m (${feet.toLocaleString()} ft)`;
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
function km(a: [number, number], b: [number, number]): number {
  const dLat = (b[1] - a[1]) * R;
  const dLon = (b[0] - a[0]) * R;
  const h = Math.sin(dLat / 2) ** 2 + Math.cos(a[1] * R) * Math.cos(b[1] * R) * Math.sin(dLon / 2) ** 2;
  return 12742 * Math.asin(Math.sqrt(h));
}

/**
 * The path so far as lines: the way taken where photos are close
 * together, and a dashed straight line across gaps where the way between
 * isn't known.
 */
export function pathFeatures(points: [number, number][], gapKm = 30) {
  const features: { type: "Feature"; properties: { mode: string }; geometry: { type: "LineString"; coordinates: [number, number][] } }[] = [];
  let run: [number, number][] = [];
  const flush = () => {
    if (run.length >= 2) features.push({ type: "Feature", properties: { mode: "track" }, geometry: { type: "LineString", coordinates: run } });
  };
  for (let k = 0; k < points.length; k++) {
    const p = points[k];
    const prev = points[k - 1];
    if (prev && km(prev, p) > gapKm) {
      flush();
      features.push({ type: "Feature", properties: { mode: "unknown" }, geometry: { type: "LineString", coordinates: [prev, p] } });
      run = [p];
    } else {
      run.push(p);
    }
  }
  flush();
  return features;
}

/** How long each photo shows while playing: a whole journey in a few minutes. */
export function stepDuration(photoCount: number): number {
  return Math.round(Math.min(2600, Math.max(650, 210_000 / Math.max(1, photoCount))));
}

// ---------------------------------------------------------------------------
// The flyover: a journey as a camera path in time, worked out once so it
// plays smoothly and can be scrubbed to any moment.
// ---------------------------------------------------------------------------

export interface Frame {
  lon: number;
  lat: number;
  zoom: number;
  bearing: number;
  /** Distance along the route, km. */
  s: number;
  /** Height of the land here, when known. */
  alt: number | null;
  /** The moment being shown (index into `moments`), or -1 while moving. */
  moment: number;
}

export interface Hold {
  moment: number;
  /** Index into `photos`. */
  photo: number;
  t0: number;
  t1: number;
}

export interface Plan {
  frames: Frame[];
  fps: number;
  duration: number;
  holds: Hold[];
  /** When each day begins, in seconds. */
  days: { day: number; t: number }[];
  /** The route as drawn: [lon, lat] for every point, and km along it. */
  points: [number, number][];
  cum: number[];
}

export interface PlanOptions {
  /** Zoom when arriving at a moment. */
  zoom: number;
  /** Seconds a moment stays on screen. */
  hold?: number;
}

const FPS = 20;

function easeInOut(u: number): number {
  return u < 0.5 ? 4 * u * u * u : 1 - Math.pow(-2 * u + 2, 3) / 2;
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

/** How long the camera takes to travel `km` along the route. */
export function travelSeconds(km: number): number {
  if (km < 0.05) return 0.8;
  return Math.min(7, Math.max(1.2, 1.3 + 1.05 * Math.log2(1 + km / 2)));
}

/** How long each moment stays: shorter when there are many. */
export function holdSeconds(moments: number): number {
  return Math.min(4.6, Math.max(3, 4.8 - moments * 0.035));
}

export function buildPlan(j: Journey, opts: PlanOptions): Plan {
  const homeFirst = j.stops[0]?.role === "home" ? j.stops[0] : null;
  const last = j.stops.at(-1);
  const homeLast = j.stops.length > 1 && last?.role === "home" ? last : null;
  const points: [number, number][] = [];
  const alts: (number | null)[] = [];
  if (homeFirst) { points.push([homeFirst.lon, homeFirst.lat]); alts.push(null); }
  const pointOf: number[] = [];
  for (const p of j.photos) {
    pointOf.push(points.length);
    points.push([p.lon, p.lat]);
    alts.push(p.alt);
  }
  if (homeLast) { points.push([homeLast.lon, homeLast.lat]); alts.push(null); }
  const cum: number[] = [0];
  for (let k = 1; k < points.length; k++) cum.push(cum[k - 1] + km(points[k - 1], points[k]));
  const total = cum.at(-1) ?? 0;

  /** Where on the route `s` km along is, and the height there. */
  const at = (s: number): { p: [number, number]; alt: number | null } => {
    if (points.length === 0) return { p: [0, 0], alt: null };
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
    const a0 = alts[lo];
    const a1 = alts[b];
    return {
      p: [points[lo][0] + (points[b][0] - points[lo][0]) * f, points[lo][1] + (points[b][1] - points[lo][1]) * f],
      alt: a0 != null && a1 != null ? a0 + (a1 - a0) * f : (a0 ?? a1),
    };
  };
  /** A steadier position: phones' fixes wander, the camera shouldn't. */
  const steady = (s: number, zoom: number): [number, number] => {
    const r = 0.35 * Math.pow(2, 12 - zoom);
    let lon = 0;
    let lat = 0;
    const w = [1, 2, 3, 2, 1];
    for (let k = 0; k < 5; k++) {
      const q = at(s + r * (k - 2) / 2).p;
      lon += q[0] * w[k];
      lat += q[1] * w[k];
    }
    return [lon / 9, lat / 9];
  };

  const moments = j.moments.length > 0 ? j.moments : j.photos.length > 0 ? [0] : [];
  const hold = opts.hold ?? holdSeconds(moments.length);
  // Where the camera stops, in km along the route.
  const stopsAt = moments.map((m) => cum[pointOf[m]] ?? 0);
  const legs: { s0: number; s1: number; moment: number }[] = [];
  let s = 0;
  moments.forEach((m, i) => {
    legs.push({ s0: s, s1: stopsAt[i], moment: i });
    s = stopsAt[i];
  });
  legs.push({ s0: s, s1: total, moment: -1 });

  const frames: Frame[] = [];
  const holds: Hold[] = [];
  let t = 0;
  let bearing: number | null = null;
  const push = (pos: [number, number], zoom: number, target: number | null, sNow: number, moment: number) => {
    if (bearing == null) bearing = target ?? 0;
    else if (target != null) {
      const d = turn(bearing, target);
      bearing = (bearing + Math.max(-1.6, Math.min(1.6, d * 0.07)) + 360) % 360;
    }
    frames.push({ lon: pos[0], lat: pos[1], zoom, bearing, s: sNow, alt: at(sNow).alt, moment });
  };
  for (const leg of legs) {
    const d = Math.abs(leg.s1 - leg.s0);
    const dur = travelSeconds(d);
    const low = Math.max(4.5, opts.zoom - 0.95 * Math.log2(1 + d / 3));
    const n = Math.max(1, Math.round(dur * FPS));
    for (let i = 0; i < n; i++) {
      const u = easeInOut(i / n);
      const sNow = leg.s0 + (leg.s1 - leg.s0) * u;
      const zoom = opts.zoom - (opts.zoom - low) * Math.sin(Math.PI * u);
      const here = steady(sNow, zoom);
      const look = Math.max(0.4, 2 * Math.pow(2, 12 - zoom));
      const ahead = steady(Math.min(total, sNow + look), zoom);
      const target = km(here, ahead) > 0.05 ? bearingOf(here, ahead) : null;
      push(here, zoom, target, sNow, -1);
    }
    t += n / FPS;
    if (leg.moment >= 0) {
      const m = moments[leg.moment];
      const pos = steady(leg.s1, opts.zoom);
      const h = Math.round(hold * FPS);
      holds.push({ moment: leg.moment, photo: m, t0: t, t1: t + h / FPS });
      for (let i = 0; i < h; i++) {
        // A slow drift round the spot while the photo is up.
        const target = ((bearing ?? 0) + 2.4) % 360;
        push(pos, opts.zoom + 0.35 * (i / h), target, leg.s1, leg.moment);
      }
      t += h / FPS;
    }
  }
  // A last frame where the route ends.
  const end = at(total).p;
  push(end, opts.zoom, null, total, -1);

  // When each day starts: the first frame past its first photo.
  const days: { day: number; t: number }[] = [];
  for (const c of j.chapters) {
    const sDay = cum[pointOf[c.first_photo]] ?? 0;
    const f = frames.findIndex((fr) => fr.s >= sDay - 1e-6);
    days.push({ day: c.day, t: Math.max(0, f) / FPS });
  }
  return { frames, fps: FPS, duration: (frames.length - 1) / FPS, holds, days, points, cum };
}

/** The camera at time `t`, between the frames either side. */
export function frameAt(plan: Plan, t: number): Frame {
  const x = Math.max(0, Math.min(plan.duration, t)) * plan.fps;
  const i = Math.floor(x);
  const a = plan.frames[i];
  const b = plan.frames[Math.min(i + 1, plan.frames.length - 1)];
  const f = x - i;
  return {
    lon: a.lon + (b.lon - a.lon) * f,
    lat: a.lat + (b.lat - a.lat) * f,
    zoom: a.zoom + (b.zoom - a.zoom) * f,
    bearing: (a.bearing + turn(a.bearing, b.bearing) * f + 360) % 360,
    s: a.s + (b.s - a.s) * f,
    alt: a.alt,
    moment: a.moment,
  };
}

/** The route up to `s` km along it, as lines (see `pathFeatures`). */
export function routeSoFar(plan: Plan, s: number) {
  const pts: [number, number][] = [];
  for (let k = 0; k < plan.points.length && plan.cum[k] <= s; k++) pts.push(plan.points[k]);
  const k = pts.length;
  if (k > 0 && k < plan.points.length) {
    const span = plan.cum[k] - plan.cum[k - 1];
    const f = span > 1e-9 ? (s - plan.cum[k - 1]) / span : 0;
    const a = plan.points[k - 1];
    const b = plan.points[k];
    pts.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
  }
  return pathFeatures(pts);
}
