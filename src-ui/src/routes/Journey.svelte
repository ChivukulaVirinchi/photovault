<script lang="ts">
  /**
   * Relive a journey: the route on a map (in 3D where the land rises), the
   * photos day by day beside it. Scrolling the photos moves along the
   * route; Play moves along it by itself, and any touch hands control back.
   *
   * Elevation for 3D comes from public terrain tiles, fetched once and then
   * kept in the map cache like the map itself. Without them (offline, or a
   * slow graphics chip) the map stays flat and everything else works.
   */
  import { onDestroy, tick } from "svelte";
  import type { Map as MapInstance, Marker, GeoJSONSource } from "maplibre-gl";
  import "maplibre-gl/dist/maplibre-gl.css";
  import { commandErrorMessage } from "../lib/api";
  import { journeys } from "../lib/api/all";
  import type { Journey, JourneyPhoto } from "../lib/api/all";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { browseContext } from "../lib/stores/browseContext.svelte";
  import { thumbUrl } from "../lib/thumbnail";
  import { thumbnailOnVisible } from "../lib/thumbnailRequest";
  import { ensureTileCache, loadMapLibre } from "../lib/tile-cache";
  import { countOf } from "../lib/format";
  import DetailHeader from "../lib/components/DetailHeader.svelte";
  import Play from "lucide-svelte/icons/play";
  import Pause from "lucide-svelte/icons/pause";
  import Mountain from "lucide-svelte/icons/mountain";
  import Plane from "lucide-svelte/icons/plane";
  import {
    altitudeLabel,
    distanceLabel,
    isHilly,
    journeyDates,
    pathFeatures,
    stepDuration,
  } from "../lib/journey";

  interface Props { id: string }
  let { id }: Props = $props();

  let journey = $state<Journey | null>(null);
  let error = $state<string | null>(null);
  let current = $state(0);
  let playing = $state(false);
  let threeD = $state(false);
  let terrainNote = $state<string | null>(null);
  let container = $state<HTMLDivElement | undefined>(undefined);
  let column = $state<HTMLDivElement | undefined>(undefined);
  let thumbs = $state<Record<number, string>>({});

  let map: MapInstance | null = null;
  let marker: Marker | null = null;
  let markerImg: HTMLImageElement | null = null;
  let stopMarkers: Marker[] = [];
  let cells: HTMLElement[] = [];
  let playTimer: ReturnType<typeof setTimeout> | null = null;
  let scrollingByCode = 0;
  let destroyed = false;
  let loadSeq = 0;

  const reduceMotion =
    typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

  const photos = $derived(journey?.photos ?? []);
  const here = $derived<JourneyPhoto | null>(photos[current] ?? null);
  const heights = $derived(photos.map((p) => p.alt));
  const hasHeights = $derived.by(() => {
    const known = heights.filter((h): h is number => h != null);
    if (known.length < 5) return false;
    return Math.max(...known) - Math.min(...known) >= 60;
  });
  const chapterOf = $derived.by(() => {
    const out: number[] = [];
    journey?.chapters.forEach((c, ci) => {
      for (let k = 0; k < c.photo_count; k++) out[c.first_photo + k] = ci;
    });
    return out;
  });

  async function load() {
    const seq = ++loadSeq;
    error = null;
    try {
      const j = await journeys.get(id);
      if (destroyed || seq !== loadSeq) return;
      journey = j;
      current = 0;
      threeD = isHilly(j) && !reduceMotion;
      await tick();
      await buildMap(j);
    } catch (e) {
      if (!destroyed && seq === loadSeq) error = commandErrorMessage(e);
    }
  }

  $effect(() => { void id; load(); });

  onDestroy(() => {
    destroyed = true;
    stopPlay();
    map?.remove();
    map = null;
  });

  // ---------- the map ----------

  const TERRAIN_TILES = "cached://https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png";

  async function buildMap(j: Journey) {
    if (!container) return;
    const [lib] = await Promise.all([loadMapLibre(), ensureTileCache()]);
    if (destroyed || !container) return;
    map?.remove();
    const m = new lib.Map({
      container,
      style: {
        version: 8,
        sources: {
          osm: {
            type: "raster",
            tiles: [
              "cached://https://a.tile.openstreetmap.org/{z}/{x}/{y}.png",
              "cached://https://b.tile.openstreetmap.org/{z}/{x}/{y}.png",
              "cached://https://c.tile.openstreetmap.org/{z}/{x}/{y}.png",
            ],
            tileSize: 256,
            maxzoom: 19,
            attribution:
              '© <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors',
          },
        },
        layers: [{ id: "osm", type: "raster", source: "osm" }],
      },
      bounds: padBounds(j.bbox),
      fitBoundsOptions: { padding: 48 },
      attributionControl: { compact: true },
      maxPitch: 75,
    });
    map = m;
    m.on("load", () => {
      if (destroyed || map !== m) return;
      addRoute(m, j);
      addStops(lib, m, j);
      const el = document.createElement("div");
      el.className = "journey-here";
      markerImg = document.createElement("img");
      markerImg.alt = "";
      el.appendChild(markerImg);
      marker = new lib.Marker({ element: el, anchor: "bottom" });
      if (threeD) enableTerrain(m, true);
      goTo(0, true);
    });
    // Terrain tiles that can't be fetched (offline, blocked): flat map.
    let terrainErrors = 0;
    m.on("error", (e) => {
      const source = (e as { sourceId?: string }).sourceId;
      if (source === "terrain" && ++terrainErrors >= 4 && threeD) {
        threeD = false;
        enableTerrain(m, false);
        terrainNote = "3D needs the internet the first time a place is shown.";
      }
    });
  }

  function padBounds(b: [number, number, number, number]): [[number, number], [number, number]] {
    // A journey that stayed in one spot still needs some map around it.
    const padLon = Math.max(0.02, (b[2] - b[0]) * 0.05);
    const padLat = Math.max(0.02, (b[3] - b[1]) * 0.05);
    return [
      [Math.max(-180, b[0] - padLon), Math.max(-85, b[1] - padLat)],
      [Math.min(180, b[2] + padLon), Math.min(85, b[3] + padLat)],
    ];
  }

  function addRoute(m: MapInstance, j: Journey) {
    m.addSource("route", {
      type: "geojson",
      data: {
        type: "FeatureCollection",
        features: j.segments.map((s) => ({
          type: "Feature",
          properties: { mode: s.mode },
          geometry: { type: "LineString", coordinates: s.points.map((p) => [p[0], p[1]]) },
        })),
      },
    });
    m.addSource("done", { type: "geojson", data: { type: "FeatureCollection", features: [] } });
    const casing = { "line-color": "#fffaf0", "line-opacity": 0.85 };
    m.addLayer({
      id: "route-casing", type: "line", source: "route",
      filter: ["==", ["get", "mode"], "track"],
      layout: { "line-cap": "round", "line-join": "round" },
      paint: { ...casing, "line-width": 6 },
    });
    m.addLayer({
      id: "route", type: "line", source: "route",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": "#8a7f72",
        "line-width": ["match", ["get", "mode"], "track", 3, 2],
        "line-dasharray": ["match", ["get", "mode"], "flight", ["literal", [2, 2]], "unknown", ["literal", [1, 2]], ["literal", [1, 0]]],
        "line-opacity": 0.75,
      },
    });
    m.addLayer({
      id: "done", type: "line", source: "done",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": "#c2562f",
        "line-width": ["match", ["get", "mode"], "track", 4, 2.5],
        "line-dasharray": ["match", ["get", "mode"], "track", ["literal", [1, 0]], ["literal", [2, 2]]],
      },
    });
  }

  function addStops(lib: typeof import("maplibre-gl"), m: MapInstance, j: Journey) {
    stopMarkers.forEach((s) => s.remove());
    stopMarkers = [];
    const named = new Set<string>();
    j.stops.forEach((s) => {
      if (s.role === "passing") return;
      const el = document.createElement("button");
      el.type = "button";
      el.className = `journey-stop ${s.role}`;
      const plain = s.name?.replace(/^near /, "") ?? null;
      // One label per place: a trip that passes a town twice names it once.
      if (plain && !named.has(plain)) {
        named.add(plain);
        const label = document.createElement("span");
        label.textContent = s.role === "home" ? `${plain} (home)` : plain;
        el.appendChild(label);
      }
      el.title = s.name ?? (s.role === "home" ? "Home" : "A stop");
      if (s.first_photo != null) {
        const first = s.first_photo;
        el.addEventListener("click", () => { stopPlay(); goTo(first); scrollToPhoto(first); });
      } else {
        el.disabled = true;
      }
      stopMarkers.push(new lib.Marker({ element: el, anchor: "center" }).setLngLat([s.lon, s.lat]).addTo(m));
    });
  }

  function enableTerrain(m: MapInstance, on: boolean) {
    if (on) {
      if (!m.getSource("terrain")) {
        m.addSource("terrain", {
          type: "raster-dem",
          tiles: [TERRAIN_TILES],
          encoding: "terrarium",
          tileSize: 256,
          maxzoom: 14,
          attribution: 'Elevation: <a href="https://github.com/tilezen/joerd/blob/master/docs/attribution.md">Mapzen terrain tiles</a>',
        });
        m.addLayer(
          {
            id: "hills", type: "hillshade", source: "terrain",
            paint: { "hillshade-exaggeration": 0.35, "hillshade-shadow-color": "#3d3328" },
          },
          "route-casing",
        );
      }
      m.setTerrain({ source: "terrain", exaggeration: 1.25 });
      m.setSky({
        "sky-color": "#a9c4dc",
        "horizon-color": "#efe7da",
        "sky-horizon-blend": 0.6,
        "horizon-fog-blend": 0.6,
        "fog-color": "#efe7da",
        "fog-ground-blend": 0.2,
      });
      m.easeTo({ pitch: 62, duration: reduceMotion ? 0 : 1500 });
      watchFrameRate(m);
    } else {
      m.setTerrain(null);
      if (m.getLayer("hills")) m.setLayoutProperty("hills", "visibility", "none");
      m.easeTo({ pitch: 0, bearing: 0, duration: reduceMotion ? 0 : 800 });
    }
    if (on && m.getLayer("hills")) m.setLayoutProperty("hills", "visibility", "visible");
  }

  /// Too few frames while the 3D camera moves: the graphics chip can't
  /// keep up, so go flat rather than stutter.
  function watchFrameRate(m: MapInstance) {
    let frames = 0;
    const started = performance.now();
    const count = () => { frames++; };
    m.on("render", count);
    setTimeout(() => {
      m.off("render", count);
      const fps = frames / ((performance.now() - started) / 1000);
      if (!destroyed && map === m && threeD && frames > 5 && fps < 15) {
        threeD = false;
        enableTerrain(m, false);
        terrainNote = "3D was slow on this computer, so the map is flat.";
      }
    }, 1500);
  }

  function toggle3D() {
    if (!map) return;
    threeD = !threeD;
    terrainNote = null;
    enableTerrain(map, threeD);
  }

  // ---------- moving along ----------

  function goTo(index: number, jump = false) {
    if (!journey || !map) return;
    const p = journey.photos[index];
    if (!p) return;
    const prev = journey.photos[current];
    current = index;
    updateDone(index);
    const url = photoThumb(p);
    if (markerImg) {
      if (url) markerImg.src = url;
      markerImg.parentElement?.classList.toggle("approximate", p.approximate);
    }
    marker?.setLngLat([p.lon, p.lat]).addTo(map);
    const km = prev ? distanceKm(prev, p) : 0;
    const zoom = threeD ? 12.5 : 11;
    const camera = {
      center: [p.lon, p.lat] as [number, number],
      zoom: Math.max(map.getZoom() > 13 ? map.getZoom() : 0, km > 60 ? Math.min(zoom, 9) : zoom),
      pitch: threeD ? 62 : 0,
      bearing: threeD && km > 1.5 && prev ? bearingDeg(prev, p) : map.getBearing(),
    };
    if (jump || reduceMotion) {
      map.jumpTo(camera);
    } else if (km > 60) {
      map.flyTo({ ...camera, duration: Math.min(4500, 1500 + km * 1.5), essential: true });
    } else {
      map.easeTo({ ...camera, duration: 1100 });
    }
  }

  function updateDone(index: number) {
    if (!journey || !map) return;
    const src = map.getSource("done") as GeoJSONSource | undefined;
    if (!src) return;
    const origin = journey.stops[0]?.role === "home" ? journey.stops[0] : null;
    const points: [number, number][] = [];
    if (origin) points.push([origin.lon, origin.lat]);
    for (let k = 0; k <= index; k++) {
      const p = journey.photos[k];
      if (!p.approximate) points.push([p.lon, p.lat]);
    }
    src.setData({ type: "FeatureCollection", features: pathFeatures(points) });
  }

  function distanceKm(a: { lat: number; lon: number }, b: { lat: number; lon: number }) {
    const r = Math.PI / 180;
    const dLat = (b.lat - a.lat) * r;
    const dLon = (b.lon - a.lon) * r;
    const h = Math.sin(dLat / 2) ** 2 + Math.cos(a.lat * r) * Math.cos(b.lat * r) * Math.sin(dLon / 2) ** 2;
    return 12742 * Math.asin(Math.sqrt(h));
  }

  function bearingDeg(a: { lat: number; lon: number }, b: { lat: number; lon: number }) {
    const r = Math.PI / 180;
    const y = Math.sin((b.lon - a.lon) * r) * Math.cos(b.lat * r);
    const x = Math.cos(a.lat * r) * Math.sin(b.lat * r) - Math.sin(a.lat * r) * Math.cos(b.lat * r) * Math.cos((b.lon - a.lon) * r);
    return (Math.atan2(y, x) / r + 360) % 360;
  }

  // ---------- the photo column ----------

  function photoThumb(p: JourneyPhoto): string | null {
    return thumbUrl(libraryStore.driveRoot, thumbs[p.photo_id] ?? p.thumbnail_path);
  }

  function onColumnScroll() {
    if (scrollingByCode > 0 || !column || cells.length === 0) return;
    requestAnimationFrame(() => {
      if (!column) return;
      // The first photo whose row reaches past the top third of the column.
      const line = column.scrollTop + column.clientHeight * 0.3;
      let lo = 0;
      let hi = cells.length - 1;
      while (lo < hi) {
        const mid = (lo + hi + 1) >> 1;
        if ((cells[mid]?.offsetTop ?? 0) <= line) lo = mid;
        else hi = mid - 1;
      }
      if (lo !== current) goTo(lo);
    });
  }

  function scrollToPhoto(index: number) {
    const cell = cells[index];
    if (!cell || !column) return;
    scrollingByCode++;
    column.scrollTo({
      top: Math.max(0, cell.offsetTop - column.clientHeight * 0.25),
      behavior: reduceMotion ? "auto" : "smooth",
    });
    setTimeout(() => { scrollingByCode = Math.max(0, scrollingByCode - 1); }, 900);
  }

  function onCellClick(e: MouseEvent, index: number) {
    stopPlay();
    if (index !== current) {
      e.preventDefault();
      goTo(index);
      return;
    }
    browseContext.set(`journey:${id}`, photos.map((p) => p.photo_id));
  }

  // ---------- playing ----------

  function play() {
    if (!journey) return;
    if (current >= photos.length - 1) {
      goTo(0, true);
      scrollToPhoto(0);
    }
    playing = true;
    schedule();
  }

  function schedule() {
    if (!playing || !journey) return;
    const step = stepDuration(photos.length);
    const next = current + 1;
    const far = next < photos.length && distanceKm(photos[current], photos[next]) > 60;
    playTimer = setTimeout(() => {
      if (!playing) return;
      if (next >= photos.length) {
        stopPlay();
        scrollToSummary();
        return;
      }
      goTo(next);
      scrollToPhoto(next);
      schedule();
    }, far ? step + 1200 : step);
  }

  function stopPlay() {
    playing = false;
    if (playTimer) clearTimeout(playTimer);
    playTimer = null;
  }

  function scrollToSummary() {
    column?.querySelector(".summary")?.scrollIntoView({ behavior: reduceMotion ? "auto" : "smooth", block: "end" });
  }

  /// Any touch while playing hands control back.
  function onUserInput(e: Event) {
    if (!playing) return;
    if (e instanceof KeyboardEvent && e.key === " ") return;
    if ((e.target as HTMLElement | null)?.closest?.(".play-toggle")) return;
    stopPlay();
  }

  function onKey(e: KeyboardEvent) {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
    if (e.key === " ") {
      e.preventDefault();
      if (playing) stopPlay(); else play();
    } else if (e.key === "ArrowDown" || e.key === "ArrowRight") {
      e.preventDefault();
      stopPlay();
      const k = Math.min(photos.length - 1, current + 1);
      goTo(k); scrollToPhoto(k);
    } else if (e.key === "ArrowUp" || e.key === "ArrowLeft") {
      e.preventDefault();
      stopPlay();
      const k = Math.max(0, current - 1);
      goTo(k); scrollToPhoto(k);
    }
  }

  // ---------- the height strip ----------

  const STRIP_W = 1000;
  const STRIP_H = 64;
  const strip = $derived.by(() => {
    if (!hasHeights) return null;
    const known = heights.filter((h): h is number => h != null);
    const lo = Math.min(...known);
    const hi = Math.max(...known);
    const span = Math.max(1, hi - lo);
    const n = Math.max(1, heights.length - 1);
    let last = known[0];
    const pts = heights.map((h, k) => {
      if (h != null) last = h;
      const x = (k / n) * STRIP_W;
      const y = STRIP_H - 6 - ((last - lo) / span) * (STRIP_H - 16);
      return [x, y] as const;
    });
    const top = heights.findIndex((h) => h === hi);
    return {
      line: pts.map(([x, y], k) => `${k ? "L" : "M"}${x.toFixed(1)},${y.toFixed(1)}`).join(""),
      area: `M0,${STRIP_H}` + pts.map(([x, y]) => `L${x.toFixed(1)},${y.toFixed(1)}`).join("") + `L${STRIP_W},${STRIP_H}Z`,
      lo,
      hi,
      topX: (top / n) * STRIP_W,
      topY: pts[top]?.[1] ?? 0,
      n,
    };
  });

  function onStripClick(e: MouseEvent) {
    if (!strip) return;
    const rect = (e.currentTarget as SVGElement).getBoundingClientRect();
    const k = Math.round(((e.clientX - rect.left) / rect.width) * strip.n);
    stopPlay();
    goTo(k);
    scrollToPhoto(k);
  }

  function cellAction(node: HTMLElement, index: number) {
    cells[index] = node;
    return {
      update(next: number) { cells[next] = node; },
      destroy() { if (cells[index] === node) delete cells[index]; },
    };
  }
</script>

<svelte:window onkeydown={onKey} />

{#if journey}
  {@const j = journey}
  <DetailHeader backHref="#/journeys" backLabel="Journeys">
    {#snippet title()}
      <h1>{j.title}</h1>
    {/snippet}
    {#snippet subtitle()}
      <span>{journeyDates(j.start, j.end)}</span>
      <span class="mono">{countOf(j.stats.days, "day")}</span>
      <span class="mono">{distanceLabel(j.stats.km)}</span>
      {#if j.stats.highest_m != null && hasHeights}
        <span class="mono">up to {altitudeLabel(j.stats.highest_m)}</span>
      {/if}
    {/snippet}
    {#snippet actions()}
      <button class="ghost with-icon" class:on={threeD} onclick={toggle3D} title={threeD ? "Show a flat map" : "Show the land in 3D"} aria-pressed={threeD}>
        <Mountain size={15} strokeWidth={2} />
        3D
      </button>
      <button class="primary with-icon play-toggle" onclick={() => (playing ? stopPlay() : play())} disabled={photos.length === 0}>
        {#if playing}<Pause size={14} strokeWidth={2} /> Pause{:else}<Play size={14} strokeWidth={2} /> Relive{/if}
      </button>
    {/snippet}
  </DetailHeader>
{/if}

{#if error}<p class="error" style="padding: var(--s-3) var(--s-7)">{error}</p>{/if}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="journey" onwheel={onUserInput} onpointerdown={onUserInput} ontouchstart={onUserInput} onkeydown={onUserInput}>
  <div class="map-side">
    <div class="map" bind:this={container}></div>
    {#if here}
      <div class="where">
        <span class="when">{new Date(here.taken).toLocaleString(undefined, { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })}</span>
        {#if journey && journey.chapters[chapterOf[current]]?.label}
          <span class="place">{journey.chapters[chapterOf[current]].label}</span>
        {/if}
        {#if here.alt != null && hasHeights}<span class="alt">{altitudeLabel(here.alt)}</span>{/if}
        {#if here.approximate}<span class="approx" title="This photo has no location; it's placed between the ones around it">place estimated</span>{/if}
      </div>
    {/if}
    {#if terrainNote}<p class="note">{terrainNote}</p>{/if}
    {#if strip}
      <svg class="strip" viewBox="0 0 {STRIP_W} {STRIP_H}" preserveAspectRatio="none" role="slider" tabindex="-1"
        aria-label="Height along the journey" aria-valuemin={0} aria-valuemax={photos.length - 1} aria-valuenow={current}
        onclick={onStripClick} onkeydown={() => {}}>
        <path d={strip.area} class="area" />
        <path d={strip.line} class="line" vector-effect="non-scaling-stroke" />
        <line x1={(current / strip.n) * STRIP_W} x2={(current / strip.n) * STRIP_W} y1="0" y2={STRIP_H} class="now" vector-effect="non-scaling-stroke" />
      </svg>
      <div class="strip-labels">
        <span>{altitudeLabel(strip.lo)}</span>
        <span>highest {altitudeLabel(strip.hi)}</span>
      </div>
    {/if}
  </div>

  <div class="photos-side" bind:this={column} onscroll={onColumnScroll}>
    {#if journey}
      {#each journey.chapters as c (c.day)}
        <section class="day">
          <header>
            <h2>Day {c.day}{#if c.label} · {c.label}{/if}</h2>
            <span class="date">{new Date(c.date + "T12:00:00").toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" })}</span>
          </header>
          <div class="grid">
            {#each photos.slice(c.first_photo, c.first_photo + c.photo_count) as p, k (p.photo_id)}
              {@const index = c.first_photo + k}
              <a
                class="cell"
                class:current={index === current}
                class:approximate={p.approximate}
                href="#/photo?id={p.photo_id}"
                use:cellAction={index}
                use:thumbnailOnVisible={{
                  id: p.photo_id,
                  thumbnailPath: p.thumbnail_path,
                  mediaType: p.is_video ? "video" : "photo",
                  onReady: (path) => (thumbs = { ...thumbs, [p.photo_id]: path }),
                }}
                onclick={(e) => onCellClick(e, index)}
                aria-label="Photo {index + 1} of {photos.length}"
              >
                {#if photoThumb(p)}<img src={photoThumb(p)} alt="" loading="lazy" />{/if}
              </a>
            {/each}
          </div>
        </section>
      {/each}
      <section class="summary">
        <h2>{journey.title}</h2>
        <dl>
          <div><dt>Days</dt><dd>{journey.stats.days}</dd></div>
          <div><dt>Travelled</dt><dd>{distanceLabel(journey.stats.km)}</dd></div>
          {#if journey.stats.places > 0}<div><dt>Places</dt><dd>{journey.stats.places}</dd></div>{/if}
          {#if journey.stats.highest_m != null && hasHeights}<div><dt>Highest</dt><dd>{altitudeLabel(journey.stats.highest_m)}</dd></div>{/if}
          {#if journey.stats.climb_m != null && hasHeights && journey.stats.climb_m >= 300}<div><dt>Climbed</dt><dd>{altitudeLabel(journey.stats.climb_m)}</dd></div>{/if}
          {#if journey.stats.flights > 0}<div><dt><Plane size={12} strokeWidth={2} /> Flights</dt><dd>{journey.stats.flights}</dd></div>{/if}
          <div><dt>Photos</dt><dd>{photos.length}</dd></div>
        </dl>
        {#if journey.people_named.length > 0}
          <p class="with">
            With {#each journey.people_named.filter((p) => p.name) as person, k (person.id)}{k > 0 ? ", " : ""}<a href="#/person?id={person.id}">{person.name}</a>{/each}
          </p>
        {/if}
      </section>
    {/if}
  </div>
</div>

<style>
  .journey {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 3fr) minmax(300px, 2fr);
    gap: 0;
    border-top: 1px solid var(--line);
  }
  .map-side {
    position: relative;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .map { flex: 1; min-height: 280px; }
  .where {
    position: absolute;
    top: var(--s-4);
    left: var(--s-4);
    display: flex;
    flex-wrap: wrap;
    gap: 6px 10px;
    align-items: baseline;
    max-width: calc(100% - 2 * var(--s-4));
    padding: 8px 12px;
    background: color-mix(in srgb, var(--bg-paper) 92%, transparent);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.12);
    font-size: 0.85rem;
  }
  .where .when { color: var(--ink-2); }
  .where .place { font-weight: 600; }
  .where .alt { font-variant-numeric: tabular-nums; }
  .where .approx { color: var(--ink-3); font-style: italic; }
  .note {
    position: absolute;
    top: var(--s-4);
    right: var(--s-4);
    margin: 0;
    padding: 6px 10px;
    font-size: 0.78rem;
    background: var(--bg-paper);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
  }
  .strip {
    display: block;
    width: 100%;
    height: 64px;
    cursor: pointer;
    background: var(--bg-paper);
    border-top: 1px solid var(--line);
  }
  .strip .area { fill: color-mix(in srgb, var(--accent) 16%, transparent); }
  .strip .line { fill: none; stroke: var(--accent); stroke-width: 1.5; }
  .strip .now { stroke: var(--ink); stroke-width: 1.5; }
  .strip-labels {
    display: flex;
    justify-content: space-between;
    padding: 2px var(--s-3) 6px;
    font-size: 0.72rem;
    color: var(--ink-3);
    background: var(--bg-paper);
  }
  .photos-side {
    position: relative;
    overflow-y: auto;
    padding: var(--s-4) var(--s-5) var(--s-7);
    border-left: 1px solid var(--line);
  }
  .day + .day { margin-top: var(--s-5); }
  .day header { display: flex; flex-direction: column; gap: 2px; margin-bottom: var(--s-2); }
  .day h2 { margin: 0; font-size: 1rem; font-weight: 600; }
  .day .date { font-size: 0.78rem; color: var(--ink-3); }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(84px, 1fr));
    gap: 4px;
  }
  .cell {
    position: relative;
    aspect-ratio: 1;
    overflow: hidden;
    border-radius: 4px;
    background: var(--bg-sunk, #e9e4da);
    outline: 2px solid transparent;
    outline-offset: 1px;
    transition: outline-color 0.2s;
  }
  .cell img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .cell.current { outline-color: var(--accent); }
  .cell.approximate::after {
    content: "≈";
    position: absolute;
    right: 3px;
    bottom: 1px;
    font-size: 0.75rem;
    color: #fff;
    text-shadow: 0 0 3px rgba(0, 0, 0, 0.8);
  }
  .summary {
    margin-top: var(--s-6);
    padding: var(--s-4) var(--s-5);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    background: var(--bg-paper);
  }
  .summary h2 { margin: 0 0 var(--s-3); font-size: 1.05rem; }
  .summary dl {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(96px, 1fr));
    gap: var(--s-3);
    margin: 0;
  }
  .summary dt { font-size: 0.72rem; color: var(--ink-3); display: flex; align-items: center; gap: 4px; }
  .summary dd { margin: 0; font-size: 1.1rem; font-variant-numeric: tabular-nums; }
  .summary .with { margin: var(--s-4) 0 0; font-size: 0.9rem; }
  .with-icon { display: inline-flex; align-items: center; gap: 6px; }
  button.on { color: var(--accent); }
  .mono { font-variant-numeric: tabular-nums; }

  :global(.journey-here) {
    width: 58px;
    height: 58px;
    padding: 3px;
    background: #fff;
    border-radius: 6px;
    box-shadow: 0 3px 12px rgba(0, 0, 0, 0.35);
    transition: transform 0.2s;
  }
  :global(.journey-here::after) {
    content: "";
    position: absolute;
    left: 50%;
    bottom: -6px;
    margin-left: -6px;
    border: 6px solid transparent;
    border-bottom: 0;
    border-top-color: #fff;
  }
  :global(.journey-here.approximate) { opacity: 0.8; border: 1px dashed #8a7f72; }
  :global(.journey-here img) { width: 100%; height: 100%; object-fit: cover; border-radius: 4px; display: block; }
  :global(.journey-stop) {
    all: unset;
    position: relative;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: #fff;
    border: 2.5px solid #c2562f;
    cursor: pointer;
  }
  :global(.journey-stop.home) { border-color: #4a6b8a; width: 12px; height: 12px; }
  :global(.journey-stop span) {
    position: absolute;
    left: 16px;
    top: 50%;
    transform: translateY(-50%);
    white-space: nowrap;
    font: 600 12px/1.2 var(--font-ui, system-ui);
    color: #2b241d;
    text-shadow: 0 0 3px #fff, 0 0 3px #fff, 0 0 3px #fff;
    pointer-events: none;
  }
  @media (max-width: 900px) {
    .journey { grid-template-columns: 1fr; grid-template-rows: 55% 45%; }
    .photos-side { border-left: 0; border-top: 1px solid var(--line); }
  }
</style>
