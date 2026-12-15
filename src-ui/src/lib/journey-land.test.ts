import { describe, expect, it } from "vitest";
import { despike, pointMetres } from "./journey-land";

/** A gentle slope, `side` square, a metre a point. */
function slope(side: number): Int32Array {
  const h = new Int32Array(side * side);
  for (let y = 0; y < side; y++) for (let x = 0; x < side; x++) h[y * side + x] = 400 + x + y;
  return h;
}

describe("needles in the elevation", () => {
  const side = 16;
  const metres = 150; // a point of a tile at about zoom 10

  it("takes out a point standing far above the land round it", () => {
    const h = slope(side);
    h[5 * side + 7] = 1900;
    expect(despike(h, side, metres)).toHaveLength(1);
    expect(Math.abs(h[5 * side + 7] - (400 + 7 + 5))).toBeLessThanOrEqual(1);
  });

  it("takes out two side by side, a pit, and one on the edge", () => {
    const h = slope(side);
    h[3 * side + 3] = 2400;
    h[3 * side + 4] = 2300;
    h[10 * side + 10] = -900;
    h[0 * side + 8] = 1700;
    expect(despike(h, side, metres)).toHaveLength(4);
    for (const i of [3 * side + 3, 3 * side + 4, 10 * side + 10, 8]) expect(Math.abs(h[i] - slope(side)[i])).toBeLessThanOrEqual(2);
  });

  it("leaves ordinary ground exactly as it was", () => {
    const h = slope(side);
    expect(despike(h, side, metres)).toHaveLength(0);
    expect(Array.from(h)).toEqual(Array.from(slope(side)));
  });

  it("leaves a summit with shoulders, a ridge and a gorge", () => {
    const h = slope(side);
    // A steep peak: 45 degrees all round.
    for (let y = 0; y < side; y++) for (let x = 0; x < side; x++) h[y * side + x] += Math.max(0, 600 - 150 * Math.hypot(x - 8, y - 8));
    // A knife ridge and a gorge, one point wide, running the width.
    for (let x = 0; x < side; x++) { h[2 * side + x] += 900; h[13 * side + x] -= 900; }
    const before = h.slice();
    expect(despike(h, side, metres)).toHaveLength(0);
    expect(Array.from(h)).toEqual(Array.from(before));
  });

  it("knows how wide a point of a tile is", () => {
    // At the equator, zoom 0, a 256-point tile spans the Earth.
    expect(pointMetres(0, 0, 256)).toBeGreaterThan(100000);
    const eq = pointMetres(10, 511, 256);
    expect(eq).toBeGreaterThan(150);
    expect(eq).toBeLessThan(154);
    // Narrower toward the poles.
    expect(pointMetres(10, 200, 256)).toBeLessThan(eq * 0.6);
  });
});
