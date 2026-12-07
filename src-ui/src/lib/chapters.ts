// A memory read as a story: its photos in chapters where time moves on
// (a year, a day of a trip, a part of the day), each opening on a larger
// photo, instead of one even grid.

export interface ChapterPhoto {
  id: number;
  date_taken: string | null;
  is_favorite?: boolean;
  width?: number | null;
  height?: number | null;
}

export interface Chapter<T extends ChapterPhoto> {
  /** "2019", "Day 2", "Evening"; null when the memory is one moment. */
  heading: string | null;
  /** "Saturday, 14 March", "March – May"; null when there's nothing to add. */
  detail: string | null;
  photos: T[];
  /** Photo ids shown larger. */
  featured: Set<number>;
}

/** A gap this long within one day starts a new part of it. */
const GAP_MS = 2 * 60 * 60 * 1000;

function when(p: ChapterPhoto): Date | null {
  if (!p.date_taken) return null;
  const d = new Date(p.date_taken.replace(" ", "T"));
  return Number.isNaN(d.getTime()) ? null : d;
}

function dayKey(d: Date): string {
  return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
}

function partOfDay(d: Date): string {
  const h = d.getHours();
  if (h < 5) return "Late at night";
  if (h < 12) return "Morning";
  if (h < 17) return "Afternoon";
  if (h < 21) return "Evening";
  return "Night";
}

function monthSpan(dates: Date[]): string | null {
  if (dates.length === 0) return null;
  const month = (d: Date) => d.toLocaleDateString(undefined, { month: "long" });
  const first = month(dates[0]);
  const last = month(dates[dates.length - 1]);
  return first === last ? first : `${first} – ${last}`;
}

function fullDay(d: Date): string {
  return d.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" });
}

/** The photos to show larger: each chapter opens on one, and long chapters
 *  get another (a favourite if there is one, else a wide photo). */
function feature<T extends ChapterPhoto>(photos: T[]): Set<number> {
  const out = new Set<number>();
  if (photos.length < 4) return out;
  const lead = photos.find((p) => p.is_favorite) ?? photos[0];
  out.add(lead.id);
  if (photos.length >= 10) {
    const half = photos.slice(Math.floor(photos.length / 2));
    const second =
      half.find((p) => p.is_favorite && p.id !== lead.id) ??
      half.find((p) => (p.width ?? 0) > (p.height ?? 0) && p.id !== lead.id);
    if (second) out.add(second.id);
  }
  return out;
}

function chapter<T extends ChapterPhoto>(heading: string | null, detail: string | null, photos: T[]): Chapter<T> {
  return { heading, detail, photos, featured: feature(photos) };
}

/** Split `photos` (in the order shown) into chapters. */
export function chapters<T extends ChapterPhoto>(photos: T[]): Chapter<T>[] {
  if (photos.length === 0) return [];
  const dated = photos.map((p) => ({ p, d: when(p) }));
  const dates = dated.map((x) => x.d).filter((d): d is Date => d !== null);
  if (dates.length === 0) return [chapter(null, null, photos)];

  const years = new Set(dates.map((d) => d.getFullYear()));
  const days = new Set(dates.map(dayKey));
  const spanDays = (dates[dates.length - 1].getTime() - dates[0].getTime()) / 86_400_000;
  // Months apart (a year looked back on): a chapter a month.
  const byMonth = years.size === 1 && spanDays > 45;

  // Undated photos stay with whatever came before them.
  const groups: { key: string; items: { p: T; d: Date | null }[] }[] = [];
  const keyOf = (d: Date) =>
    years.size > 1 ? String(d.getFullYear())
    : byMonth ? String(d.getMonth())
    : days.size > 1 ? dayKey(d) : "";
  let lastTime: number | null = null;
  let part = 0;
  for (const x of dated) {
    let key = groups.at(-1)?.key ?? "";
    if (x.d) {
      key = keyOf(x.d);
      if (years.size === 1 && days.size === 1) {
        if (lastTime !== null && x.d.getTime() - lastTime >= GAP_MS) part += 1;
        key = String(part);
      }
      lastTime = x.d.getTime();
    }
    const current = groups.at(-1);
    if (current && current.key === key) current.items.push(x);
    else groups.push({ key, items: [x] });
  }

  if (years.size > 1) {
    return groups.map((g) => {
      const ds = g.items.map((x) => x.d).filter((d): d is Date => d !== null);
      return chapter(g.key, monthSpan(ds), g.items.map((x) => x.p));
    });
  }
  if (byMonth) {
    return groups.map((g) => {
      const d = g.items.find((x) => x.d)?.d ?? dates[0];
      return chapter(d.toLocaleDateString(undefined, { month: "long" }), null, g.items.map((x) => x.p));
    });
  }
  if (days.size > 1) {
    const first = dates[0];
    const last = dates[dates.length - 1];
    const span = Math.round((last.getTime() - first.getTime()) / 86_400_000);
    // A trip reads as Day 1, Day 2; days far apart just say the date.
    return groups.map((g) => {
      const d = g.items.find((x) => x.d)?.d ?? first;
      const n = Math.round((new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()
        - new Date(first.getFullYear(), first.getMonth(), first.getDate()).getTime()) / 86_400_000) + 1;
      return span <= 14
        ? chapter(`Day ${n}`, fullDay(d), g.items.map((x) => x.p))
        : chapter(fullDay(d), null, g.items.map((x) => x.p));
    });
  }
  // One day: parts of it, but only when there's more than one and each has
  // a few photos; otherwise it's one moment.
  const merged: typeof groups = [];
  for (const g of groups) {
    if (merged.length > 0 && g.items.length < 3) merged[merged.length - 1].items.push(...g.items);
    else merged.push(g);
  }
  if (merged.length > 1 && merged[0].items.length < 3) {
    merged[1].items.unshift(...merged[0].items);
    merged.shift();
  }
  if (merged.length <= 1) return [chapter(null, null, photos)];
  const names = merged.map((g) => partOfDay(g.items.find((x) => x.d)?.d ?? dates[0]));
  return merged.map((g, i) =>
    // Two parts of the day can share a name ("Evening", then later "Evening").
    chapter(names.indexOf(names[i]) === i ? names[i] : "Later", null, g.items.map((x) => x.p)),
  );
}
