import { beforeEach, describe, expect, it } from "vitest";

import { browseContext } from "./browseContext.svelte";

beforeEach(() => {
  browseContext.clear();
});

describe("browseContext", () => {
  it("returns the next id after the current one", () => {
    browseContext.set("timeline", [10, 20, 30]);
    expect(browseContext.next(10)).toBe(20);
    expect(browseContext.next(20)).toBe(30);
  });

  it("returns the previous id before the current one", () => {
    browseContext.set("timeline", [10, 20, 30]);
    expect(browseContext.prev(30)).toBe(20);
    expect(browseContext.prev(20)).toBe(10);
  });

  it("returns null when there is no neighbour", () => {
    browseContext.set("timeline", [10, 20, 30]);
    expect(browseContext.prev(10)).toBeNull();
    expect(browseContext.next(30)).toBeNull();
  });

  it("returns null for ids it doesn't know about", () => {
    browseContext.set("timeline", [10, 20, 30]);
    expect(browseContext.prev(99)).toBeNull();
    expect(browseContext.next(99)).toBeNull();
  });

  it("extend dedupes ids already in the list", () => {
    browseContext.set("timeline", [10, 20, 30]);
    browseContext.extend([20, 30, 40, 50]);
    expect(browseContext.ids).toEqual([10, 20, 30, 40, 50]);
  });

  it("position reports 1-indexed location + total", () => {
    browseContext.set("timeline", [10, 20, 30]);
    expect(browseContext.position(20)).toEqual({ index: 2, total: 3 });
  });

  it("position returns null for unknown ids", () => {
    browseContext.set("timeline", [10, 20, 30]);
    expect(browseContext.position(99)).toBeNull();
  });

  it("clear drops every id and forgets the source", () => {
    browseContext.set("timeline", [10, 20, 30]);
    browseContext.clear();
    expect(browseContext.ids).toEqual([]);
    expect(browseContext.source).toBeNull();
  });
});

describe("paging past what was loaded", () => {
  it("fetches the next page near the edge and counts the whole source", async () => {
    browseContext.set("timeline", [1, 2, 3]);
    const pages: Record<string, { ids: number[]; next: string | null; hasMore: boolean }> = {
      a: { ids: [4, 5], next: "b", hasMore: true },
      b: { ids: [6], next: null, hasMore: false },
    };
    browseContext.page(6, "a", true, async (cursor) => pages[cursor!]);
    expect(browseContext.position(1)).toEqual({ index: 1, total: 6 });
    await browseContext.ensureAfter(3, 1);
    expect(browseContext.next(3)).toBe(4);
    await browseContext.ensureAfter(5, 1);
    expect(browseContext.ids).toEqual([1, 2, 3, 4, 5, 6]);
    await browseContext.ensureAfter(6, 1); // nothing more
    expect(browseContext.ids.length).toBe(6);
  });

  it("forgets the paging when another source takes over", async () => {
    browseContext.set("timeline", [1]);
    browseContext.page(10, "a", true, async () => ({ ids: [2], next: null, hasMore: false }));
    browseContext.set("album", [7, 8]);
    await browseContext.ensureAfter(8, 1);
    expect(browseContext.ids).toEqual([7, 8]);
  });
});
