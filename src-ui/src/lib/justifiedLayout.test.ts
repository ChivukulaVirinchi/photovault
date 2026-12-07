import { describe, expect, it } from "vitest";
import { centerX, displayAspect, indexAtX, justifyRows, packGroups } from "./justifiedLayout";

const photo = (width: number | null, height: number | null, orientation = 1) => ({ width, height, orientation });

describe("displayAspect", () => {
  it("uses width / height and swaps for rotated orientations", () => {
    expect(displayAspect(photo(4000, 3000))).toBeCloseTo(4 / 3);
    expect(displayAspect(photo(4000, 3000, 6))).toBeCloseTo(3 / 4);
  });
  it("renders unknown sizes square and clamps extremes", () => {
    expect(displayAspect(photo(null, null))).toBe(1);
    expect(displayAspect(photo(10000, 1000))).toBe(2.5);
    expect(displayAspect(photo(100, 1000))).toBe(0.5);
  });
});

describe("justifyRows", () => {
  it("fills full rows exactly to the container width", () => {
    const items = Array.from({ length: 10 }, (_, i) => photo(i % 2 ? 3000 : 4000, i % 2 ? 4000 : 3000));
    const rows = justifyRows(items, 1000, 200, 4);
    const full = rows.slice(0, -1);
    expect(full.length).toBeGreaterThan(0);
    for (const row of full) {
      const total = row.widths.reduce((s, w) => s + w, 0) + 4 * (row.widths.length - 1);
      expect(total).toBe(1000);
      expect(row.height).toBeGreaterThan(100);
      expect(row.height).toBeLessThanOrEqual(200);
    }
    expect(rows.flatMap((r) => r.items)).toHaveLength(10);
  });

  it("leaves the last row at the target height without stretching", () => {
    const rows = justifyRows([photo(4000, 3000)], 1000, 200, 4);
    expect(rows).toHaveLength(1);
    expect(rows[0].height).toBe(200);
    expect(rows[0].widths[0]).toBe(Math.round((4 / 3) * 200));
  });

  it("returns nothing for empty input or no width", () => {
    expect(justifyRows([], 1000, 200, 4)).toEqual([]);
    expect(justifyRows([photo(1, 1)], 0, 200, 4)).toEqual([]);
  });
});

describe("keyboard geometry", () => {
  it("finds the item under a horizontal position", () => {
    const widths = [100, 200, 100];
    expect(indexAtX(widths, 4, 50)).toBe(0);
    expect(indexAtX(widths, 4, 150)).toBe(1);
    expect(indexAtX(widths, 4, 1000)).toBe(2);
    expect(centerX(widths, 4, 1)).toBe(100 + 4 + 100);
  });
});

describe("packGroups", () => {
  const photo = (w = 400, h = 300) => ({ width: w, height: h, orientation: 1 });

  it("puts small days side by side, each under its label", () => {
    const groups = [
      { label: "Mon", items: [photo()] },
      { label: "Sun", items: [photo(), photo()] },
      { label: "Sat", items: [photo()] },
    ];
    const out = packGroups(groups, 1000, 150, 4, 16);
    expect(out).toHaveLength(1);
    const line = out[0];
    expect(line.kind).toBe("shared");
    if (line.kind !== "shared") return;
    expect(line.groups.map((g) => g.label)).toEqual(["Mon", "Sun", "Sat"]);
    expect(line.groups.map((g) => g.start)).toEqual([0, 1, 3]);
    expect(line.items).toHaveLength(4);
    expect(line.groups[1].x).toBe(200 + 16);
  });

  it("gives a big day its own justified rows and wraps when a line is full", () => {
    const big = { label: "Big", items: Array.from({ length: 10 }, () => photo()) };
    const out = packGroups([{ label: "A", items: [photo()] }, big, { label: "B", items: [photo()] }], 1000, 150, 4, 16);
    expect(out.map((l) => l.kind)).toEqual(["own", "own", "own"]);
    const wide = Array.from({ length: 6 }, (_, i) => ({ label: `d${i}`, items: [photo(), photo()] }));
    const lines = packGroups(wide, 1000, 150, 4, 16);
    expect(lines.length).toBeGreaterThan(1);
    for (const l of lines) {
      if (l.kind === "shared") expect(l.widths.reduce((a, b) => a + b, 0)).toBeLessThanOrEqual(1000);
    }
  });
});
