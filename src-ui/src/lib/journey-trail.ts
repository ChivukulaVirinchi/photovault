/**
 * The way travelled so far, drawn on the map as the film plays.
 *
 * The line is kept as many short pieces rather than one long one. Moving
 * its end forward then changes one small piece, and the map only has to
 * redraw the ground right under it; replacing one long line (a road trace
 * can be tens of thousands of points) would have it redraw every piece of
 * ground the journey has crossed, many times a second.
 *
 * What was flown isn't drawn on the ground: its line is in the air
 * (`FlightLines`), and is told here how far the journey has come.
 */
import type { GeoJSONSource } from "maplibre-gl";
import { routeBetween, type Plan } from "./journey";
import type { FlightLines } from "./journey-flights";

type Piece = GeoJSON.Feature<GeoJSON.LineString>;

export class Trail {
  private readonly total: number;
  private readonly step: number;
  /** Km drawn so far, and the last piece that exists (-1: none). */
  private s = 0;
  private top = -1;

  constructor(private source: GeoJSONSource, private plan: Plan, private air: FlightLines | null = null) {
    air?.set(plan);
    this.total = plan.cum.at(-1) ?? 0;
    // Short enough that a piece sits on a few map squares; few enough
    // pieces that a long journey stays light.
    this.step = Math.min(12, Math.max(1.5, this.total / 350));
    this.source.setData({ type: "FeatureCollection", features: [] });
  }

  private piece(k: number, s: number): Piece | null {
    let [s0, s1] = [k * this.step, Math.min((k + 1) * this.step, s)];
    for (const [a, b] of this.plan.flights) {
      if (s0 >= a && s0 < b) s0 = b;
      if (s1 > a && s1 <= b) s1 = a;
    }
    const coordinates = s1 > s0 ? routeBetween(this.plan, s0, s1) : [];
    if (coordinates.length < 2) return null;
    return { type: "Feature", id: k, properties: {}, geometry: { type: "LineString", coordinates } };
  }

  /** Draw the way up to `s` km along (Infinity: all of it). */
  to(s: number) {
    const next = Math.min(this.total, Math.max(0, s));
    this.air?.to(next);
    if (next === this.s) return;
    const k1 = Math.min(Math.floor(next / this.step), Math.max(0, Math.ceil(this.total / this.step) - 1));
    if (next < this.s || this.top < 0 || k1 - this.top > 40) {
      // Back, or a long way on: lay it all out again.
      const features: Piece[] = [];
      for (let k = 0; k <= k1; k++) {
        const p = this.piece(k, next);
        if (p) features.push(p);
      }
      this.top = features.length ? (features[features.length - 1].id as number) : -1;
      this.s = next;
      this.source.setData({ type: "FeatureCollection", features });
      return;
    }
    const add: Piece[] = [];
    const update: { id: number; newGeometry: GeoJSON.LineString }[] = [];
    for (let k = Math.max(0, Math.floor(this.s / this.step)); k <= k1; k++) {
      const p = this.piece(k, next);
      if (!p) continue;
      if (k <= this.top) update.push({ id: k, newGeometry: p.geometry });
      else { add.push(p); this.top = k; }
    }
    this.s = next;
    if (add.length || update.length) this.source.updateData({ add, update });
  }
}
