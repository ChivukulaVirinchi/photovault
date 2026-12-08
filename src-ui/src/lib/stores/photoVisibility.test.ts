import { beforeEach, expect, it } from "vitest";
import { libraryStore } from "./library.svelte";
import { photoVisibility } from "./photoVisibility.svelte";

beforeEach(() => {
  libraryStore.session = 2;
  libraryStore.photoCount = 10;
  photoVisibility.clear();
});

it("ignores a completed mutation from an old library session", () => {
  photoVisibility.apply([1], true, 1, 100);
  expect(libraryStore.photoCount).toBe(10);
  expect(photoVisibility.trashedIds.size).toBe(0);
});

it("uses the committed count and the exact changed IDs", () => {
  photoVisibility.apply([3], true, 2, 8);
  expect(libraryStore.photoCount).toBe(8);
  expect([...photoVisibility.trashedIds]).toEqual([3]);
  photoVisibility.apply([3], false, 2, 9);
  expect(libraryStore.photoCount).toBe(9);
  expect(photoVisibility.trashedIds.size).toBe(0);
});
