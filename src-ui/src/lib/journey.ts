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
