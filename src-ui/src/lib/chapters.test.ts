import { describe, expect, it } from "vitest";
import { chapters } from "./chapters";

const at = (id: number, date: string | null, extra = {}) => ({ id, date_taken: date, ...extra });

describe("chapters", () => {
  it("splits years apart and opens each long one on a larger photo", () => {
    const photos = [
      ...[1, 2, 3, 4].map((i) => at(i, `2019-03-0${i} 10:00:00`)),
      ...[5, 6].map((i) => at(i, `2022-05-0${i} 10:00:00`)),
    ];
    const cs = chapters(photos);
    expect(cs.map((c) => c.heading)).toEqual(["2019", "2022"]);
    expect([...cs[0].featured]).toEqual([1]);
    expect(cs[1].featured.size).toBe(0);
  });

  it("reads a trip as days, and a favourite leads its day", () => {
    const photos = [
      at(1, "2024-03-14 09:00:00"),
      at(2, "2024-03-15 09:00:00"),
      at(3, "2024-03-15 10:00:00"),
      at(4, "2024-03-15 11:00:00"),
      at(5, "2024-03-15 12:00:00", { is_favorite: true }),
    ];
    const cs = chapters(photos);
    expect(cs.map((c) => c.heading)).toEqual(["Day 1", "Day 2"]);
    expect([...cs[1].featured]).toEqual([5]);
  });

  it("splits one day into parts only when each part has a few photos", () => {
    const morning = [1, 2, 3].map((i) => at(i, `2024-03-14 0${7 + i}:00:00`));
    const evening = [4, 5, 6].map((i) => at(i, `2024-03-14 1${4 + i}:30:00`));
    expect(chapters([...morning, ...evening]).map((c) => c.heading)).toEqual(["Morning", "Evening"]);
    // A lone later photo joins the moment rather than making a chapter.
    expect(chapters([...morning, at(9, "2024-03-14 20:00:00")]).map((c) => c.heading)).toEqual([null]);
  });

  it("tells a year month by month", () => {
    const photos = [at(1, "2026-01-05 10:00:00"), at(2, "2026-01-20 10:00:00"), at(3, "2026-06-01 10:00:00")];
    expect(chapters(photos).map((c) => c.photos.length)).toEqual([2, 1]);
    expect(chapters(photos)[0].heading).toMatch(/January|Jan/);
  });

  it("keeps undated photos with the photos before them", () => {
    const cs = chapters([at(1, "2019-01-01 10:00:00"), at(2, null), at(3, "2020-01-01 10:00:00")]);
    expect(cs.map((c) => c.photos.map((p) => p.id))).toEqual([[1, 2], [3]]);
  });
});
