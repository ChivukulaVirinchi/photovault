<script lang="ts">
  /** Every journey found in the photos, newest first, by year. */
  import { commandErrorMessage } from "../lib/api";
  import { journeys, places } from "../lib/api/all";
  import { events } from "../lib/api/events";
  import type { JourneySummary } from "../lib/api/all";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { thumbUrl } from "../lib/thumbnail";
  import { thumbnailOnVisible } from "../lib/thumbnailRequest";
  import { distanceLabel, journeyDates, peakLabel } from "../lib/journey";
  import { countOf } from "../lib/format";
  import DetailHeader from "../lib/components/DetailHeader.svelte";

  let list = $state<JourneySummary[] | null>(null);
  let error = $state<string | null>(null);
  let covers = $state<Record<number, string>>({});

  $effect(() => {
    void libraryStore.driveRoot;
    journeys.list().then((l) => (list = l)).catch((e) => (error = commandErrorMessage(e)));
  });

  $effect(() => {
    // Finer place names (villages, passes, lakes) for the countries the
    // photos are in: fetched once, in the background; the journeys are
    // named again as each arrives.
    void libraryStore.driveRoot;
    places.ensure().catch(() => {});
    const off = events.onPlacesInstalled(() => {
      journeys.list().then((l) => (list = l)).catch(() => {});
    });
    return () => { void off.then((u) => u()); };
  });

  const years = $derived.by(() => {
    const out: { year: string; items: JourneySummary[] }[] = [];
    for (const j of list ?? []) {
      const year = j.start.slice(0, 4);
      if (out.at(-1)?.year !== year) out.push({ year, items: [] });
      out.at(-1)!.items.push(j);
    }
    return out;
  });

  /// The route's shape, fitted into a small box, and where it starts.
  function sketch(j: JourneySummary): { d: string; x: string; y: string } {
    const [w, s, e, n] = j.bbox;
    const lat = ((s + n) / 2) * (Math.PI / 180);
    const spanX = Math.max(1e-6, (e - w) * Math.cos(lat));
    const spanY = Math.max(1e-6, n - s);
    const scale = 88 / Math.max(spanX, spanY);
    const ox = (100 - spanX * scale) / 2;
    const oy = (100 - spanY * scale) / 2;
    const pts = j.sketch.map(([lon, la]) => [(ox + (lon - w) * Math.cos(lat) * scale).toFixed(1), (100 - oy - (la - s) * scale).toFixed(1)]);
    return { d: pts.map(([x, y], k) => `${k ? "L" : "M"}${x},${y}`).join(""), x: pts[0][0], y: pts[0][1] };
  }
</script>

<DetailHeader backHref="#/map" backLabel="Map">
  {#snippet title()}<h1>Journeys</h1>{/snippet}
  {#snippet subtitle()}
    {#if list}<span>{countOf(list.length, "journey")}, found from where and when your photos were taken</span>{/if}
  {/snippet}
</DetailHeader>

{#if error}<p class="error" style="padding: var(--s-3) var(--s-7)">{error}</p>{/if}

<div class="page-scroll">
  {#if list && list.length === 0}
    <p class="empty">
      No journeys yet. They're found from photos with a location: times you went somewhere
      and came back (or stayed). Once there are photos from home over a few weeks and from
      somewhere else, they'll show up here.
    </p>
  {/if}
  {#each years as y (y.year)}
    <section>
      <h2>{y.year}</h2>
      <div class="cards">
        {#each y.items as j (j.id)}
          <a class="card" href="#/journey?id={encodeURIComponent(j.id)}">
            <div
              class="cover"
              use:thumbnailOnVisible={{
                id: j.cover_photo_id ?? 0,
                thumbnailPath: j.cover_thumbnail_path,
                mediaType: "photo",
                onReady: (path) => { if (j.cover_photo_id) covers = { ...covers, [j.cover_photo_id]: path }; },
              }}
            >
              {#if j.cover_photo_id && (covers[j.cover_photo_id] ?? j.cover_thumbnail_path)}
                <img src={thumbUrl(libraryStore.driveRoot, covers[j.cover_photo_id] ?? j.cover_thumbnail_path) ?? ""} alt="" loading="lazy" />
              {/if}
              <div class="shade"></div>
              {#if j.sketch.length >= 2}
                {@const sk = sketch(j)}
                <svg class="sketch" viewBox="0 0 100 100" aria-hidden="true">
                  <path class="under" d={sk.d} />
                  <path d={sk.d} />
                  <circle cx={sk.x} cy={sk.y} r="5" />
                </svg>
              {/if}
              <div class="text">
                <p class="dates">{journeyDates(j.start, j.end)}{#if j.kind === "move"}{" "}· Moved{/if}</p>
                <h3>{j.title}</h3>
                <p class="facts">
                  {countOf(j.days, "day")} · {distanceLabel(j.km)}{#if peakLabel(j.highest_m)}{" "}· ▲ {peakLabel(j.highest_m)}{/if}
                </p>
              </div>
            </div>
          </a>
        {/each}
      </div>
    </section>
  {/each}
</div>

<style>
  .page-scroll { flex: 1; overflow-y: auto; padding: var(--s-4) var(--s-7) var(--s-8); }
  section + section { margin-top: var(--s-6); }
  h2 { font-size: 1rem; font-weight: 600; margin: 0 0 var(--s-3); color: var(--ink-2); }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 230px));
    gap: var(--s-4);
  }
  .card {
    display: block;
    border-radius: 14px;
    overflow: hidden;
    color: #fff;
    text-decoration: none;
    box-shadow: 0 4px 14px rgba(0, 0, 0, 0.14);
    transition: transform 0.18s, box-shadow 0.18s;
  }
  .card:hover { transform: translateY(-3px); box-shadow: 0 12px 28px rgba(0, 0, 0, 0.22); }
  .cover { position: relative; aspect-ratio: 4 / 5; background: #3a332c; }
  .cover img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; display: block; }
  .shade {
    position: absolute;
    inset: 0;
    background: linear-gradient(to top, rgba(10, 8, 6, 0.82) 0%, rgba(10, 8, 6, 0.35) 38%, rgba(10, 8, 6, 0) 60%);
  }
  .sketch {
    position: absolute;
    right: 10px;
    top: 10px;
    width: 58px;
    height: 58px;
    padding: 5px;
    border-radius: 10px;
    background: rgba(20, 16, 12, 0.45);
    backdrop-filter: blur(6px);
  }
  .sketch path { fill: none; stroke: #ffb55c; stroke-width: 4; stroke-linecap: round; stroke-linejoin: round; }
  .sketch path.under { stroke: rgba(0, 0, 0, 0.4); stroke-width: 8; }
  .sketch circle { fill: #fff; }
  .text { position: absolute; left: 0; right: 0; bottom: 0; padding: 14px 16px 16px; }
  .text, .text h3, .text p { color: #fff; }
  h3 { margin: 2px 0 0; font-size: 1.12rem; line-height: 1.25; font-weight: 650; text-shadow: 0 1px 6px rgba(0, 0, 0, 0.4); }
  .dates { margin: 0; font-size: 0.74rem; letter-spacing: 0.05em; text-transform: uppercase; opacity: 0.85; }
  .facts { margin: 6px 0 0; font-size: 0.8rem; opacity: 0.9; }
  .empty { max-width: 46ch; color: var(--ink-2); line-height: 1.5; }
</style>
