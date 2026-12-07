import { describe, expect, it } from "vitest";
import { shownAlbumName } from "./albumName";

describe("shownAlbumName", () => {
  it("drops a trailing date the date line already shows", () => {
    expect(shownAlbumName("A day in Prayagraj · Feb 01, 2025")).toBe("A day in Prayagraj");
    expect(shownAlbumName("A journey through India · Jun 3 – 6, 2022")).toBe("A journey through India");
    expect(shownAlbumName("Goa · Dec 30 – Jan 2, 2024")).toBe("Goa");
  });
  it("leaves other names alone", () => {
    expect(shownAlbumName("bangalore")).toBe("bangalore");
    expect(shownAlbumName("Mum · Dad")).toBe("Mum · Dad");
    expect(shownAlbumName("Photos for summit")).toBe("Photos for summit");
  });
});
