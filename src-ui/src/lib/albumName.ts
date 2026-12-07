/// An album name as shown where its dates already are (the grid's date
/// line, a collage's eyebrow): older versions named albums from ideas as
/// "A day in Prayagraj · Feb 01, 2025", which said the date twice. The
/// stored name is left as it is.
const TRAILING_DATE =
  /\s+·\s+[A-Z][a-z]{2,8}\.? \d{1,2}(?:\s*[–-]\s*(?:[A-Z][a-z]{2,8}\.? )?\d{1,2})?,\s*\d{4}\s*$/;

export function shownAlbumName(name: string): string {
  const shown = name.replace(TRAILING_DATE, "").trim();
  return shown || name;
}
