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
