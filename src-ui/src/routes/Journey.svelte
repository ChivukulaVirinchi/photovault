<script lang="ts">
  /**
   * Relive a journey. It opens on the whole route over satellite imagery,
   * in 3D where the land rises. Relive flies the camera along the route:
   * it pulls back for long stretches, comes down at the moments worth
   * stopping for, and shows each one's photo where it was taken. The strip
   * along the bottom is the journey in time, with the height of the land
   * along it; drag it to go anywhere. Any touch on the map hands control
   * back, and Relive carries on from there.
   *
   * Imagery and elevation come from public tile services the first time an
   * area is shown and are kept in the map cache after. Offline, or on
   * graphics that can't keep up, it falls back to the plain map, flat.
   */
  import { onDestroy, tick } from "svelte";
  import type { Map as MapInstance, GeoJSONSource, StyleSpecification } from "maplibre-gl";
  import "maplibre-gl/dist/maplibre-gl.css";
  import { commandErrorMessage } from "../lib/api";
  import { albums, journeys } from "../lib/api/all";
  import { library } from "../lib/api/library";
  import type { Journey, JourneyPhoto } from "../lib/api/all";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { browseContext } from "../lib/stores/browseContext.svelte";
  import { toasts } from "../lib/stores/toast.svelte";
  import { thumbUrl } from "../lib/thumbnail";
  import { thumbnailOnVisible } from "../lib/thumbnailRequest";
  import { ensureTileCache, loadMapLibre } from "../lib/tile-cache";
  import { countOf } from "../lib/format";
  import {
    altitudeLabel,
    buildPlan,
    distanceLabel,
    frameAt,
    isHilly,
    journeyDates,
    routeSoFar,
    type Plan,
  } from "../lib/journey";
  import ChevronLeft from "lucide-svelte/icons/chevron-left";
  import Play from "lucide-svelte/icons/play";
  import Pause from "lucide-svelte/icons/pause";
  import RotateCcw from "lucide-svelte/icons/rotate-ccw";
  import Mountain from "lucide-svelte/icons/mountain";
  import Images from "lucide-svelte/icons/images";
  import X from "lucide-svelte/icons/x";
  import Plane from "lucide-svelte/icons/plane";

  interface Props { id: string }
  let { id }: Props = $props();

  type Phase = "intro" | "playing" | "paused" | "end";

  let journey = $state<Journey | null>(null);
  let plan = $state<Plan | null>(null);
  let error = $state<string | null>(null);
  let phase = $state<Phase>("intro");
  let t = $state(0);
  let base = $state<"satellite" | "map">(
    (typeof localStorage !== "undefined" && localStorage.getItem("smriti:journey-base") === "map") ? "map" : "satellite",
  );
  let threeD = $state(false);
  let note = $state<string | null>(null);
  let drawer = $state(false);
  let container = $state<HTMLDivElement | undefined>(undefined);
  let thumbs = $state<Record<number, string>>({});
  let full = $state<Record<number, string>>({});
  let savedAlbum = $state<number | null>(null);
  let saving = $state(false);

  let map: MapInstance | null = null;
  let lib: Awaited<ReturnType<typeof loadMapLibre>> | null = null;
  // The moment on screen: a marker, so a ridge between camera and spot
  // can't hide it the way it hides map symbols.
  let nowPin: import("maplibre-gl").Marker | null = null;
  let nowPinImg: HTMLImageElement | null = null;
  let raf = 0;
  let lastNow = 0;
  let lastRouteDraw = 0;
  let slowFrames = 0;
  let frameSamples = 0;
  let destroyed = false;
  let loadSeq = 0;

  const reduceMotion =
    typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

  const SAT = "cached://https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}";
  const SAT_LABELS = "cached://https://server.arcgisonline.com/ArcGIS/rest/services/Reference/World_Boundaries_and_Places/MapServer/tile/{z}/{y}/{x}";
  const TERRAIN = "cached://https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png";

  const photos = $derived(journey?.photos ?? []);
  const frame = $derived(plan ? frameAt(plan, t) : null);
  const hold = $derived(plan && frame && frame.moment >= 0 ? plan.holds[frame.moment] : null);
  const shown = $derived<JourneyPhoto | null>(hold ? photos[hold.photo] ?? null : null);
  const chapter = $derived.by(() => {
    if (!journey || !plan) return null;
    let k = 0;
    plan.days.forEach((d, i) => { if (d.t <= t + 1e-6) k = i; });
    return journey.chapters[k] ?? null;
  });
  const hasHeights = $derived.by(() => {
    const known = photos.map((p) => p.alt).filter((a): a is number => a != null);
    return known.length >= 5 && Math.max(...known) - Math.min(...known) >= 60;
  });
  const stopName = $derived(shown?.stop != null ? journey?.stops[shown.stop]?.name ?? null : null);

  async function load() {
    const seq = ++loadSeq;
    error = null;
    stop();
    try {
      const j = await journeys.get(id);
      if (destroyed || seq !== loadSeq) return;
      journey = j;
      threeD = isHilly(j) && !reduceMotion;
      plan = buildPlan(j, { zoom: threeD ? 12.6 : 13.6 });
      phase = "intro";
      t = 0;
      savedAlbum = null;
      await tick();
      await buildMap(j);
      preloadFull(0);
    } catch (e) {
      if (!destroyed && seq === loadSeq) error = commandErrorMessage(e);
    }
  }

  $effect(() => { void id; load(); });

  onDestroy(() => {
    destroyed = true;
    stop();
    map?.remove();
    map = null;
  });

  // ---------- the map ----------

  function style(): StyleSpecification {
    return {
      version: 8,
      sources: {
        sat: {
          type: "raster",
          tiles: [SAT],
          tileSize: 256,
          maxzoom: 18,
          attribution: "Imagery © Esri, Maxar, Earthstar Geographics, and the GIS User Community",
        },
        labels: { type: "raster", tiles: [SAT_LABELS], tileSize: 256, maxzoom: 18 },
        osm: {
          type: "raster",
          tiles: [
            "cached://https://a.tile.openstreetmap.org/{z}/{x}/{y}.png",
            "cached://https://b.tile.openstreetmap.org/{z}/{x}/{y}.png",
            "cached://https://c.tile.openstreetmap.org/{z}/{x}/{y}.png",
          ],
          tileSize: 256,
          maxzoom: 19,
          attribution: '© <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors',
        },
      },
      layers: [
        { id: "sat", type: "raster", source: "sat", layout: { visibility: base === "satellite" ? "visible" : "none" }, paint: { "raster-saturation": 0.08, "raster-contrast": 0.06 } },
        { id: "labels", type: "raster", source: "labels", layout: { visibility: base === "satellite" ? "visible" : "none" }, paint: { "raster-opacity": 0.85 } },
        { id: "osm", type: "raster", source: "osm", layout: { visibility: base === "map" ? "visible" : "none" } },
      ],
    };
  }

  async function buildMap(j: Journey) {
    if (!container) return;
    const [maplibre] = await Promise.all([loadMapLibre(), ensureTileCache()]);
    if (destroyed || !container) return;
    lib = maplibre;
    nowPin?.remove();
    nowPin = null;
    map?.remove();
    const m = new maplibre.Map({
      container,
      style: style(),
      bounds: padBounds(j.bbox),
      fitBoundsOptions: { padding: overviewPadding() },
      attributionControl: { compact: true },
      maxPitch: 78,
      fadeDuration: 150,
    });
    map = m;
    m.on("load", () => {
      if (destroyed || map !== m) return;
      addRoute(m);
      void addMoments(m, j);
      if (threeD) setTerrain(m, true);
      overview(true);
    });
    // Tiles that can't be fetched: offline, or blocked.
    let satErrors = 0;
    let demErrors = 0;
    m.on("error", (e) => {
      const source = (e as { sourceId?: string }).sourceId;
      if (source === "sat" && ++satErrors === 6 && base === "satellite") {
        setBase("map");
        note = "Satellite imagery needs the internet the first time a place is shown.";
      }
      if (source === "terrain" && ++demErrors === 4 && threeD) {
        threeD = false;
        setTerrain(m, false);
        note = "3D needs the internet the first time a place is shown.";
      }
    });
    // Exploring the map pauses Relive.
    m.on("dragstart", () => { if (phase === "playing") pause(); });
    m.on("wheel", () => { if (phase === "playing") pause(); });
  }

  function overviewPadding() {
    const w = container?.clientWidth ?? 1200;
    const h = container?.clientHeight ?? 800;
    return { top: Math.round(h * 0.12), bottom: Math.round(h * 0.12) + 110, left: Math.round(Math.min(520, w * 0.4)), right: Math.round(w * 0.07) };
  }

  function padBounds(b: [number, number, number, number]): [[number, number], [number, number]] {
    const padLon = Math.max(0.02, (b[2] - b[0]) * 0.04);
    const padLat = Math.max(0.02, (b[3] - b[1]) * 0.04);
    return [
      [Math.max(-180, b[0] - padLon), Math.max(-85, b[1] - padLat)],
      [Math.min(180, b[2] + padLon), Math.min(85, b[3] + padLat)],
    ];
  }

  /// The whole journey in view, tilted where there's land to see.
  function overview(jump = false) {
    if (!map || !journey) return;
    const cam = map.cameraForBounds(padBounds(journey.bbox), { padding: overviewPadding() });
    if (!cam) return;
    // Tilting shows more land: come in a little to keep the route large.
    const target = {
      ...cam,
      zoom: (cam.zoom ?? 5) + (threeD ? 0.25 : 0.1),
      pitch: threeD ? 42 : 28,
      bearing: -6,
      padding: { top: 0, bottom: 0, left: 0, right: 0 },
    };
    if (jump || reduceMotion) map.jumpTo(target);
    else map.flyTo({ ...target, duration: 2600, essential: true });
  }

  function addRoute(m: MapInstance) {
    m.addSource("route", { type: "geojson", data: plan ? { type: "FeatureCollection", features: routeSoFar(plan, Infinity) } : { type: "FeatureCollection", features: [] } });
    m.addSource("done", { type: "geojson", data: { type: "FeatureCollection", features: [] } });
    m.addLayer({
      id: "route-casing", type: "line", source: "route",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: { "line-color": "#1b1410", "line-opacity": 0.45, "line-width": ["interpolate", ["linear"], ["zoom"], 4, 3.5, 12, 6] },
    });
    m.addLayer({
      id: "route", type: "line", source: "route",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": "#ffe2bd",
        "line-opacity": 0.8,
        "line-width": ["interpolate", ["linear"], ["zoom"], 4, 1.6, 12, 3],
        "line-dasharray": ["match", ["get", "mode"], "track", ["literal", [1, 0]], ["literal", [2, 1.6]]],
      },
    });
    m.addLayer({
      id: "done-glow", type: "line", source: "done",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: { "line-color": "#ff9d3b", "line-opacity": 0.45, "line-width": ["interpolate", ["linear"], ["zoom"], 4, 7, 12, 14], "line-blur": 6 },
    });
    m.addLayer({
      id: "done", type: "line", source: "done",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": "#ffb55c",
        "line-width": ["interpolate", ["linear"], ["zoom"], 4, 2.6, 12, 5],
        "line-dasharray": ["match", ["get", "mode"], "track", ["literal", [1, 0]], ["literal", [1.5, 2]]],
      },
    });
  }

  /// The moments as round photos on the land. Drawn by the map itself
  /// (not as page elements), so they sit right on the terrain in 3D and
  /// hide behind the horizon.
  async function addMoments(m: MapInstance, j: Journey) {
    if (!plan) return;
    const holds = plan.holds;
    const dark = new Set<number>();
    const size = 64;
    const ratio = 2;
    await Promise.all(holds.map(async (h, k) => {
      const p = j.photos[h.photo];
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = size * ratio;
      const ctx = canvas.getContext("2d");
      if (!ctx || !p) return;
      const c = (size * ratio) / 2;
      ctx.fillStyle = "#ffffff";
      ctx.beginPath(); ctx.arc(c, c, c, 0, Math.PI * 2); ctx.fill();
      ctx.save();
      ctx.beginPath(); ctx.arc(c, c, c - 5 * ratio, 0, Math.PI * 2); ctx.clip();
      ctx.fillStyle = "#c9b8a0";
      ctx.fillRect(0, 0, size * ratio, size * ratio);
      const url = thumbUrl(libraryStore.driveRoot, p.thumbnail_path);
      if (url) {
        try {
          const img = new Image();
          img.crossOrigin = "anonymous";
          img.src = url;
          await img.decode();
          const scale = Math.max(canvas.width / img.naturalWidth, canvas.height / img.naturalHeight);
          const w = img.naturalWidth * scale;
          const hh = img.naturalHeight * scale;
          ctx.drawImage(img, (canvas.width - w) / 2, (canvas.height - hh) / 2, w, hh);
          if (isDark(ctx, canvas.width)) dark.add(k);
        } catch {}
      }
      ctx.restore();
      try {
        const data = ctx.getImageData(0, 0, canvas.width, canvas.height);
        if (!destroyed && map === m && !m.hasImage(`pin-${p.photo_id}`)) m.addImage(`pin-${p.photo_id}`, data, { pixelRatio: ratio });
      } catch {
        // A photo the map can't read back: a plain dot instead.
        const dot = document.createElement("canvas").getContext("2d");
        if (dot && !m.hasImage(`pin-${p.photo_id}`)) {
          dot.canvas.width = dot.canvas.height = 32;
          dot.fillStyle = "#fff"; dot.beginPath(); dot.arc(16, 16, 15, 0, Math.PI * 2); dot.fill();
          dot.fillStyle = "#b4532a"; dot.beginPath(); dot.arc(16, 16, 10, 0, Math.PI * 2); dot.fill();
          m.addImage(`pin-${p.photo_id}`, dot.getImageData(0, 0, 32, 32), { pixelRatio: 2 });
        }
      }
    }));
    if (destroyed || map !== m) return;
    // Near-black shots (a road at night, a pocket) aren't moments: leave
    // them out while the journey hasn't started.
    if (dark.size > 0 && dark.size < holds.length && phase === "intro" && journey) {
      const keep = new Set(holds.filter((_, k) => !dark.has(k)).map((h) => h.photo));
      plan = buildPlan({ ...journey, moments: journey.moments.filter((m) => keep.has(m)) }, { zoom: threeD ? 12.6 : 13.6 });
      return addMoments(m, j);
    }
    m.addSource("pins", {
      type: "geojson",
      data: {
        type: "FeatureCollection",
        features: holds.map((h, k) => ({
          type: "Feature",
          properties: { k, icon: `pin-${j.photos[h.photo].photo_id}` },
          geometry: { type: "Point", coordinates: [j.photos[h.photo].lon, j.photos[h.photo].lat] },
        })),
      },
    });
    const layout = {
      "icon-image": ["get", "icon"] as ["get", string],
      "icon-allow-overlap": true,
      "icon-ignore-placement": true,
      "icon-pitch-alignment": "viewport" as const,
      "icon-rotation-alignment": "viewport" as const,
    };
    m.addLayer({
      id: "pins", type: "symbol", source: "pins",
      layout: { ...layout, "icon-size": ["interpolate", ["linear"], ["zoom"], 4, 0.32, 8, 0.45, 12, 0.6] },
    });
    m.on("click", "pins", (e) => {
      const k = Number(e.features?.[0]?.properties?.k);
      const h = plan?.holds[k];
      if (h) { pause(); seek(h.t0 + 0.01); }
    });
    m.on("mouseenter", "pins", () => { m.getCanvas().style.cursor = "pointer"; });
    m.on("mouseleave", "pins", () => { m.getCanvas().style.cursor = ""; });
  }

  /// Mostly black: the mean brightness of the drawn photo is very low.
  function isDark(ctx: CanvasRenderingContext2D, side: number): boolean {
    try {
      const inset = Math.round(side * 0.2);
      const d = ctx.getImageData(inset, inset, side - 2 * inset, side - 2 * inset).data;
      let sum = 0;
      for (let i = 0; i < d.length; i += 16) sum += 0.2126 * d[i] + 0.7152 * d[i + 1] + 0.0722 * d[i + 2];
      return sum / (d.length / 16) < 28;
    } catch {
      return false;
    }
  }

  function setTerrain(m: MapInstance, on: boolean) {
    if (on) {
      if (!m.getSource("terrain")) {
        m.addSource("terrain", {
          type: "raster-dem",
          tiles: [TERRAIN],
          encoding: "terrarium",
          tileSize: 256,
          maxzoom: 14,
          attribution: 'Elevation: <a href="https://github.com/tilezen/joerd/blob/master/docs/attribution.md">Mapzen terrain tiles</a>',
        });
      }
      m.setTerrain({ source: "terrain", exaggeration: 1.45 });
      m.setSky({
        "sky-color": "#7fa7d4",
        "horizon-color": "#e9e4dc",
        "sky-horizon-blend": 0.5,
        "horizon-fog-blend": 0.35,
        "fog-color": "#e3e6e8",
        "fog-ground-blend": 0.88,
        "atmosphere-blend": ["interpolate", ["linear"], ["zoom"], 0, 1, 9, 0.6, 12, 0.15],
      });
    } else {
      m.setTerrain(null);
    }
  }

  function setBase(next: "satellite" | "map") {
    base = next;
    try { localStorage.setItem("smriti:journey-base", next); } catch {}
    if (!map) return;
    map.setLayoutProperty("sat", "visibility", next === "satellite" ? "visible" : "none");
    map.setLayoutProperty("labels", "visibility", next === "satellite" ? "visible" : "none");
    map.setLayoutProperty("osm", "visibility", next === "map" ? "visible" : "none");
  }

  function toggle3D() {
    if (!map || !journey) return;
    threeD = !threeD;
    note = null;
    slowFrames = 0;
    frameSamples = 0;
    setTerrain(map, threeD);
    const keep = t;
    plan = buildPlan(journey, { zoom: threeD ? 12.6 : 13.6 });
    t = Math.min(keep, plan.duration);
    if (phase === "intro" || phase === "end") overview();
    else render(true);
  }

  // ---------- playing ----------

  function pitch() {
    return threeD ? 58 : 45;
  }

  function cameraPadding() {
    // Leave room on the right for the photo while a moment is up.
    const w = container?.clientWidth ?? 1200;
    return { top: 0, bottom: 90, left: 0, right: Math.round(Math.min(560, w * 0.42)) };
  }

  /// Put the camera where the plan has it at time `t`.
  function render(force = false) {
    if (!map || !plan) return;
    const f = frameAt(plan, t);
    map.jumpTo({ center: [f.lon, f.lat], zoom: f.zoom, bearing: f.bearing, pitch: pitch(), padding: cameraPadding() });
    const now = performance.now();
    if (force || now - lastRouteDraw > 90) {
      lastRouteDraw = now;
      (map.getSource("done") as GeoJSONSource | undefined)?.setData({ type: "FeatureCollection", features: routeSoFar(plan, f.s) });
    }
  }

  function loop(now: number) {
    if (phase !== "playing" || !plan) return;
    const dt = lastNow ? Math.min(0.1, (now - lastNow) / 1000) : 0;
    lastNow = now;
    // Graphics that can't keep up with 3D: go flat rather than stutter.
    if (threeD && dt > 0 && !document.hidden) {
      frameSamples++;
      if (dt > 0.12) slowFrames++;
      if (frameSamples >= 150) {
        if (slowFrames / frameSamples > 0.6 && map) {
          threeD = false;
          setTerrain(map, false);
          note = "3D was too slow on this computer, so the map is flat. The 3D button turns it back on.";
        }
        frameSamples = 0;
        slowFrames = 0;
      }
    }
    t = Math.min(plan.duration, t + dt);
    render();
    if (t >= plan.duration) {
      finish();
      return;
    }
    raf = requestAnimationFrame(loop);
  }

  function play() {
    if (!plan || !map) return;
    if (phase === "end" || t >= plan.duration) t = 0;
    const startFrom = phase === "intro" || phase === "end";
    phase = "playing";
    drawer = false;
    lastNow = 0;
    if (reduceMotion) { render(true); raf = requestAnimationFrame(loop); return; }
    // Glide to where the flyover is, then let it run.
    const f = frameAt(plan, t);
    map.flyTo({
      center: [f.lon, f.lat], zoom: f.zoom, bearing: f.bearing, pitch: pitch(), padding: cameraPadding(),
      duration: startFrom ? 2800 : 1200, essential: true,
    });
    map.once("moveend", () => {
      if (phase !== "playing") return;
      lastNow = 0;
      raf = requestAnimationFrame(loop);
    });
  }

  function pause() {
    if (phase !== "playing") return;
    phase = "paused";
    stop();
  }

  function stop() {
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
  }

  function finish() {
    stop();
    phase = "end";
    if (plan && map) (map.getSource("done") as GeoJSONSource | undefined)?.setData({ type: "FeatureCollection", features: routeSoFar(plan, Infinity) });
    overview();
  }

  function seek(to: number) {
    if (!plan) return;
    t = Math.max(0, Math.min(plan.duration, to));
    if (phase === "intro" || phase === "end") phase = "paused";
    map?.stop();
    render(true);
  }

  function nextMoment(dir: 1 | -1) {
    if (!plan) return;
    const holds = plan.holds;
    const k = dir > 0 ? holds.findIndex((h) => h.t0 > t + 0.05) : holds.findLastIndex((h) => h.t0 < t - 0.3);
    if (k < 0) return;
    pause();
    seek(holds[k].t0 + 0.01);
  }

  function onKey(e: KeyboardEvent) {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
    if (e.key === " ") {
      e.preventDefault();
      if (phase === "playing") pause(); else play();
    } else if (e.key === "ArrowRight") { e.preventDefault(); nextMoment(1); }
    else if (e.key === "ArrowLeft") { e.preventDefault(); nextMoment(-1); }
    else if (e.key === "Escape" && drawer) drawer = false;
  }

  // ---------- photos ----------

  /// The photo at full size where the webview can show it; until then
  /// (or for formats it can't), its thumbnail.
  async function loadFull(index: number) {
    const p = photos[index];
    if (!p || full[p.photo_id] || p.is_video) return;
    try {
      const r = await library.resolvePath(p.photo_id, true);
      const url = convertFileSrc(r.absolute_path);
      await new Promise<void>((resolve) => {
        const img = new Image();
        img.onload = () => resolve();
        img.onerror = () => resolve();
        img.src = url;
        img.decode?.().then(resolve, resolve);
      });
      if (!destroyed) full = { ...full, [p.photo_id]: url };
    } catch {}
  }

  function preloadFull(fromT: number) {
    if (!plan) return;
    const next = plan.holds.filter((h) => h.t1 >= fromT).slice(0, 3);
    next.forEach((h) => void loadFull(h.photo));
  }

  $effect(() => {
    // Keep the next photos ready as the flyover goes.
    if (hold) preloadFull(hold.t0);
  });

  function photoSrc(p: JourneyPhoto): string | null {
    return full[p.photo_id] ?? thumbUrl(libraryStore.driveRoot, thumbs[p.photo_id] ?? p.thumbnail_path);
  }

  $effect(() => {
    // The pin of the moment on screen stands out.
    const k = frame?.moment ?? -1;
    const hold = k >= 0 ? plan?.holds[k] : undefined;
    const p = hold && journey ? journey.photos[hold.photo] : undefined;
    if (!map || !lib || !p) {
      nowPin?.remove();
      nowPin = null;
      return;
    }
    const src = thumbUrl(libraryStore.driveRoot, thumbs[p.photo_id] ?? p.thumbnail_path);
    if (!nowPin) {
      const el = document.createElement("div");
      el.className = "now-pin";
      nowPinImg = document.createElement("img");
      nowPinImg.alt = "";
      el.appendChild(nowPinImg);
      nowPin = new lib.Marker({ element: el, opacityWhenCovered: "1", pitchAlignment: "viewport", rotationAlignment: "viewport" });
    }
    if (nowPinImg && src && nowPinImg.src !== src) nowPinImg.src = src;
    nowPin.setLngLat([p.lon, p.lat]);
    if (!nowPin.getElement().isConnected) nowPin.addTo(map);
  });

  $effect(() => {
    // Place names only in the overview: tilted, they stretch.
    const overviewing = phase === "intro" || phase === "end";
    if (map?.getLayer("labels")) map.setLayoutProperty("labels", "visibility", base === "satellite" && overviewing ? "visible" : "none");
  });

  function openPhoto(p: JourneyPhoto) {
    pause();
    browseContext.set(`journey:${id}`, photos.map((x) => x.photo_id));
    location.hash = `#/photo?id=${p.photo_id}`;
  }

  async function saveAsAlbum() {
    if (!journey || saving) return;
    saving = true;
    try {
      const a = await albums.create(journey.title, photos.map((p) => p.photo_id));
      savedAlbum = a.id;
      toasts.success(`Saved as the album "${journey.title}"`);
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    } finally {
      saving = false;
    }
  }

  // ---------- the strip ----------

  const STRIP_W = 1000;
  const STRIP_H = 56;
  const strip = $derived.by(() => {
    if (!plan) return null;
    const step = Math.max(1, Math.floor(plan.frames.length / 400));
    const samples = plan.frames.filter((_, k) => k % step === 0);
    const known = samples.map((f) => f.alt).filter((a): a is number => a != null);
    const lo = known.length ? Math.min(...known) : 0;
    const hi = known.length ? Math.max(...known) : 1;
    const span = Math.max(1, hi - lo);
    let last = known[0] ?? lo;
    const pts = samples.map((f, k) => {
      if (f.alt != null) last = f.alt;
      const x = (k / Math.max(1, samples.length - 1)) * STRIP_W;
      const y = hasHeights ? STRIP_H - 4 - ((last - lo) / span) * (STRIP_H - 14) : STRIP_H - 10;
      return [x, y] as const;
    });
    let top = 0;
    samples.forEach((f, k) => { if (f.alt != null && f.alt >= (samples[top].alt ?? -Infinity)) top = k; });
    return {
      area: `M0,${STRIP_H}` + pts.map(([x, y]) => `L${x.toFixed(1)},${y.toFixed(1)}`).join("") + `L${STRIP_W},${STRIP_H}Z`,
      line: pts.map(([x, y], k) => `${k ? "L" : "M"}${x.toFixed(1)},${y.toFixed(1)}`).join(""),
      hi,
      topX: (top / Math.max(1, samples.length - 1)) * STRIP_W,
      topY: pts[top]?.[1] ?? 0,
    };
  });

  let scrubbing = false;
  function stripSeek(e: PointerEvent) {
    if (!plan) return;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const f = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
    pause();
    seek(f * plan.duration);
  }
  function stripDown(e: PointerEvent) {
    scrubbing = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    stripSeek(e);
  }
  function stripMove(e: PointerEvent) { if (scrubbing) stripSeek(e); }
  function stripUp() { scrubbing = false; }

  function clock(s: number) {
    const m = Math.floor(s / 60);
    return `${m}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
  }

  const endLine = $derived.by(() => {
    if (!journey) return "";
    switch (journey.kind) {
      case "move": return "And a new home.";
      case "between_homes": return "From one home to another.";
      case "open": return "And the journey went on from here.";
      default: return "And home again.";
    }
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="stage" class:satellite={base === "satellite"}>
  <div class="map" bind:this={container}></div>

  <a class="back" href="#/journeys"><ChevronLeft size={16} strokeWidth={2.2} /> Journeys</a>

  <div class="tools">
    <div class="seg" role="group" aria-label="Map style">
      <button class:on={base === "satellite"} onclick={() => setBase("satellite")}>Satellite</button>
      <button class:on={base === "map"} onclick={() => setBase("map")}>Map</button>
    </div>
    <button class="tool" class:on={threeD} onclick={toggle3D} aria-pressed={threeD} title={threeD ? "Flat map" : "Show the land in 3D"}>
      <Mountain size={15} strokeWidth={2} /> 3D
    </button>
    <button class="tool" onclick={() => { pause(); drawer = !drawer; }} title="Every photo of the journey, day by day">
      <Images size={15} strokeWidth={2} /> Photos
    </button>
  </div>

  {#if error}<p class="error-card">{error}</p>{/if}
  {#if note}<p class="note">{note}</p>{/if}

  {#if journey && (phase === "intro" || phase === "end")}
    {@const j = journey}
    <section class="card hero" class:end={phase === "end"}>
      <p class="eyebrow">{journeyDates(j.start, j.end)}</p>
      <h1>{j.title}</h1>
      {#if phase === "end"}<p class="end-line">{endLine}</p>{/if}
      <dl class="facts">
        <div><dt>Days</dt><dd>{j.stats.days}</dd></div>
        <div><dt>Travelled</dt><dd>{distanceLabel(j.stats.km)}</dd></div>
        {#if j.stats.places > 1}<div><dt>Places</dt><dd>{j.stats.places}</dd></div>{/if}
        {#if j.stats.highest_m != null && hasHeights && j.stats.highest_m >= 300}
          <div><dt>Highest</dt><dd>{Math.round(j.stats.highest_m).toLocaleString()} m</dd></div>
        {/if}
        {#if j.stats.flights > 0}<div><dt><Plane size={11} strokeWidth={2.2} /> Flights</dt><dd>{j.stats.flights}</dd></div>{/if}
      </dl>
      {#if j.people_named.some((p) => p.name)}
        <p class="with">With {j.people_named.filter((p) => p.name).map((p) => p.name).join(", ")}</p>
      {/if}
      <div class="actions">
        <button class="relive" onclick={play} disabled={!plan}>
          {#if phase === "end"}<RotateCcw size={16} strokeWidth={2.2} /> Watch again{:else}<Play size={16} strokeWidth={2.4} /> Relive{/if}
        </button>
        {#if phase === "end"}
          {#if savedAlbum}
            <a class="secondary" href="#/album?id={savedAlbum}">Open the album</a>
          {:else}
            <button class="secondary" onclick={saveAsAlbum} disabled={saving}>Save as album</button>
          {/if}
        {:else}
          <span class="hint">{countOf(plan?.holds.length ?? 0, "moment")} · {clock(plan?.duration ?? 0)}</span>
        {/if}
      </div>
    </section>
  {/if}

  {#if shown && (phase === "playing" || phase === "paused")}
    {#key shown.photo_id}
      <figure class="postcard" class:tilt-left={(hold?.moment ?? 0) % 2 === 0}>
        <button class="photo" onclick={() => openPhoto(shown)} title="Open this photo">
          {#if photoSrc(shown)}<img src={photoSrc(shown)} alt="" />{/if}
        </button>
        <figcaption>
          {#if stopName}<strong>{stopName}</strong>{/if}
          <span>{new Date(shown.taken).toLocaleString(undefined, { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })}</span>
          {#if shown.alt != null && hasHeights}<span class="alt">{altitudeLabel(shown.alt)}</span>{/if}
          {#if shown.approximate}<span class="approx">place estimated</span>{/if}
        </figcaption>
      </figure>
    {/key}
  {/if}

  {#if plan && journey}
    <div class="bar" class:quiet={phase === "intro"}>
      <button class="pp" onclick={() => (phase === "playing" ? pause() : play())} aria-label={phase === "playing" ? "Pause" : "Relive"}>
        {#if phase === "playing"}<Pause size={18} strokeWidth={2.4} />{:else}<Play size={18} strokeWidth={2.4} />{/if}
      </button>
      <div class="where">
        <span class="b-day">{chapter ? `Day ${chapter.day}` : ""}</span>
        <span class="b-label">{chapter?.label ?? ""}</span>
      </div>
      <div class="strip" role="slider" tabindex="0" aria-label="Along the journey" aria-valuemin={0} aria-valuemax={Math.round(plan.duration)} aria-valuenow={Math.round(t)}
        onpointerdown={stripDown} onpointermove={stripMove} onpointerup={stripUp} onpointercancel={stripUp}>
        {#if strip}
          <svg viewBox="0 0 {STRIP_W} {STRIP_H}" preserveAspectRatio="none" aria-hidden="true">
            <path d={strip.area} class="area" />
            <path d={strip.line} class="line" vector-effect="non-scaling-stroke" />
            <rect x="0" y="0" width={(t / Math.max(0.001, plan.duration)) * STRIP_W} height={STRIP_H} class="done" />
          </svg>
          {#if hasHeights && strip.hi >= 500}
            <span class="peak" style="left: {(strip.topX / STRIP_W) * 100}%">▲ {Math.round(strip.hi).toLocaleString()} m</span>
          {/if}
        {/if}
        {#each plan.days as d (d.day)}
          <span class="tick" style="left: {(d.t / plan.duration) * 100}%"><span>{d.day}</span></span>
        {/each}
        {#each plan.holds as h (h.t0)}
          <span class="dot" class:on={hold === h} style="left: {(h.t0 / plan.duration) * 100}%"></span>
        {/each}
        <span class="head" style="left: {(t / plan.duration) * 100}%"></span>
      </div>
      <span class="clock">{clock(t)} / {clock(plan.duration)}</span>
    </div>
  {/if}

  {#if drawer && journey}
    <aside class="drawer">
      <header>
        <h2>{countOf(photos.length, "photo")}</h2>
        <button class="icon" onclick={() => (drawer = false)} aria-label="Close"><X size={16} strokeWidth={2} /></button>
      </header>
      <div class="days">
        {#each journey.chapters as c (c.day)}
          <section>
            <h3>Day {c.day}{#if c.label} · {c.label}{/if}</h3>
            <div class="grid">
              {#each photos.slice(c.first_photo, c.first_photo + c.photo_count) as p (p.photo_id)}
                <a class="cell" class:approximate={p.approximate} href="#/photo?id={p.photo_id}"
                  onclick={() => browseContext.set(`journey:${id}`, photos.map((x) => x.photo_id))}
                  use:thumbnailOnVisible={{ id: p.photo_id, thumbnailPath: p.thumbnail_path, mediaType: p.is_video ? "video" : "photo", onReady: (path) => (thumbs = { ...thumbs, [p.photo_id]: path }) }}>
                  {#if thumbs[p.photo_id] ?? p.thumbnail_path}<img src={thumbUrl(libraryStore.driveRoot, thumbs[p.photo_id] ?? p.thumbnail_path) ?? ""} alt="" loading="lazy" />{/if}
                </a>
              {/each}
            </div>
          </section>
        {/each}
      </div>
    </aside>
  {/if}
</div>

<style>
  .stage {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    background: #1d2126;
  }
  .map { position: absolute; inset: 0; }

  .back, .tools, .card, .bar, .note, .error-card, .drawer {
    position: absolute;
    z-index: 2;
  }
  .back {
    top: 16px;
    left: 16px;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 6px 12px 6px 8px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.9);
    color: #2b241d;
    font-size: 0.85rem;
    text-decoration: none;
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.25);
  }
  .tools {
    top: 16px;
    right: 16px;
    display: flex;
    gap: 8px;
  }
  .seg {
    display: flex;
    padding: 3px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.9);
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.25);
  }
  .seg button, .tool {
    all: unset;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 5px 12px;
    border-radius: 999px;
    font-size: 0.82rem;
    color: #2b241d;
  }
  .seg button.on { background: #2b241d; color: #fff; }
  .tool {
    background: rgba(255, 255, 255, 0.9);
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.25);
  }
  .tool.on { color: #b4532a; }
  .tool:focus-visible, .seg button:focus-visible { outline: 2px solid #ffcf8a; }

  .note, .error-card {
    top: 60px;
    right: 16px;
    max-width: 360px;
    margin: 0;
    padding: 8px 12px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.94);
    color: #2b241d;
    font-size: 0.8rem;
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.25);
  }

  .card {
    left: 28px;
    top: 50%;
    transform: translateY(-55%);
    width: min(400px, 36%);
    padding: 26px 28px 24px;
    border-radius: 18px;
    background: rgba(250, 247, 242, 0.93);
    backdrop-filter: blur(14px);
    color: #2b241d;
    box-shadow: 0 18px 50px rgba(0, 0, 0, 0.35);
    animation: rise 0.7s cubic-bezier(0.2, 0.8, 0.2, 1) both;
  }
  @keyframes rise { from { opacity: 0; transform: translateY(-50%); } }
  .eyebrow { margin: 0 0 6px; font-size: 0.78rem; letter-spacing: 0.06em; text-transform: uppercase; color: #8a7f72; }
  .card h1 { margin: 0; font-size: 1.75rem; line-height: 1.15; font-weight: 650; }
  .end-line { margin: 8px 0 0; font-size: 1.05rem; color: #5a5048; font-style: italic; }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 14px 24px;
    margin: 20px 0 0;
  }
  .facts dt { font-size: 0.7rem; text-transform: uppercase; letter-spacing: 0.06em; color: #8a7f72; display: flex; gap: 4px; align-items: center; }
  .facts dd { margin: 2px 0 0; font-size: 1.3rem; font-weight: 600; font-variant-numeric: tabular-nums; }
  .with { margin: 16px 0 0; font-size: 0.9rem; color: #5a5048; }
  .actions { display: flex; align-items: center; gap: 14px; margin-top: 22px; }
  .relive {
    all: unset;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 11px 22px;
    border-radius: 999px;
    background: #b4532a;
    color: #fff;
    font-weight: 600;
    font-size: 0.98rem;
    box-shadow: 0 6px 18px rgba(180, 83, 42, 0.4);
    transition: transform 0.15s;
  }
  .relive:hover { transform: translateY(-1px); }
  .relive:focus-visible { outline: 2px solid #2b241d; outline-offset: 2px; }
  .relive:disabled { opacity: 0.5; cursor: default; }
  .secondary {
    all: unset;
    cursor: pointer;
    padding: 9px 16px;
    border-radius: 999px;
    border: 1px solid rgba(43, 36, 29, 0.25);
    font-size: 0.9rem;
    color: #2b241d;
  }
  .hint { font-size: 0.82rem; color: #8a7f72; }

  .postcard {
    position: absolute;
    z-index: 2;
    right: 4%;
    top: 46%;
    width: min(520px, 38%);
    margin: 0;
    padding: 10px 10px 12px;
    background: #fbf9f5;
    border-radius: 6px;
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.45), 0 4px 12px rgba(0, 0, 0, 0.25);
    transform: translateY(-50%) rotate(1.2deg);
    animation: card-in 0.6s cubic-bezier(0.2, 0.8, 0.2, 1) both;
  }
  .postcard.tilt-left { transform: translateY(-50%) rotate(-1.2deg); }
  @keyframes card-in {
    from { opacity: 0; translate: 40px 12px; scale: 0.94; }
  }
  .postcard .photo { all: unset; display: block; cursor: zoom-in; width: 100%; }
  .postcard img {
    display: block;
    width: 100%;
    max-height: 56vh;
    object-fit: cover;
    border-radius: 3px;
    background: #ddd6cc;
  }
  figcaption {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 12px;
    padding: 10px 4px 0;
    font-size: 0.84rem;
    color: #5a5048;
  }
  figcaption strong { font-size: 1rem; color: #2b241d; }
  figcaption .alt { font-variant-numeric: tabular-nums; }
  figcaption .approx { font-style: italic; color: #8a7f72; }

  .bar {
    left: 16px;
    right: 16px;
    bottom: 16px;
    display: grid;
    grid-template-columns: auto minmax(120px, 220px) 1fr auto;
    align-items: center;
    gap: 14px;
    padding: 10px 16px 10px 10px;
    border-radius: 16px;
    background: rgba(250, 247, 242, 0.92);
    backdrop-filter: blur(14px);
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.3);
    transition: opacity 0.3s;
  }
  .bar.quiet { opacity: 0.85; }
  .pp {
    all: unset;
    cursor: pointer;
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: #2b241d;
    color: #fff;
  }
  .pp:focus-visible { outline: 2px solid #b4532a; outline-offset: 2px; }
  .where { display: flex; flex-direction: column; min-width: 0; }
  .where .b-day { font-size: 0.72rem; text-transform: uppercase; letter-spacing: 0.06em; color: #8a7f72; }
  .where .b-label { font-size: 0.9rem; font-weight: 600; color: #2b241d; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .strip {
    position: relative;
    height: 56px;
    cursor: pointer;
    touch-action: none;
  }
  .strip:focus-visible { outline: 2px solid #b4532a; outline-offset: 3px; border-radius: 4px; }
  .strip svg { position: absolute; inset: 0; width: 100%; height: 100%; }
  .strip .area { fill: rgba(43, 36, 29, 0.1); }
  .strip .line { fill: none; stroke: rgba(43, 36, 29, 0.45); stroke-width: 1.2; }
  .strip .done { fill: rgba(180, 83, 42, 0.16); }
  .strip .peak {
    position: absolute;
    top: -2px;
    transform: translateX(-50%);
    font-size: 0.68rem;
    font-weight: 600;
    color: #2b241d;
    white-space: nowrap;
    pointer-events: none;
  }
  .strip .tick {
    position: absolute;
    bottom: 0;
    height: 100%;
    border-left: 1px dashed rgba(43, 36, 29, 0.25);
    pointer-events: none;
  }
  .strip .tick span {
    position: absolute;
    bottom: -1px;
    left: 3px;
    font-size: 0.62rem;
    color: #8a7f72;
  }
  .strip .dot {
    position: absolute;
    bottom: 3px;
    width: 5px;
    height: 5px;
    margin-left: -2.5px;
    border-radius: 50%;
    background: #b4532a;
    opacity: 0.55;
    pointer-events: none;
  }
  .strip .dot.on { opacity: 1; transform: scale(1.6); }
  .strip .head {
    position: absolute;
    top: -4px;
    bottom: -4px;
    width: 2px;
    margin-left: -1px;
    background: #b4532a;
    border-radius: 2px;
    pointer-events: none;
  }
  .clock { font-size: 0.78rem; color: #8a7f72; font-variant-numeric: tabular-nums; }

  .drawer {
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 3;
    width: min(440px, 92%);
    display: flex;
    flex-direction: column;
    background: var(--bg-paper, #faf7f2);
    box-shadow: -10px 0 30px rgba(0, 0, 0, 0.3);
    animation: slide 0.3s ease-out both;
  }
  @keyframes slide { from { transform: translateX(30px); opacity: 0; } }
  .drawer header { display: flex; align-items: center; justify-content: space-between; padding: 14px 16px; border-bottom: 1px solid var(--line, #e5ded3); }
  .drawer h2 { margin: 0; font-size: 1rem; }
  .drawer .icon { all: unset; cursor: pointer; padding: 4px; }
  .days { overflow-y: auto; padding: 12px 16px 24px; }
  .days section + section { margin-top: 18px; }
  .days h3 { margin: 0 0 8px; font-size: 0.88rem; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(76px, 1fr)); gap: 3px; }
  .cell { position: relative; aspect-ratio: 1; overflow: hidden; border-radius: 3px; background: #e9e4da; }
  .cell img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .cell.approximate::after { content: "≈"; position: absolute; right: 3px; bottom: 1px; font-size: 0.7rem; color: #fff; text-shadow: 0 0 3px #000; }

  :global(.journey-pin) {
    all: unset;
    cursor: pointer;
    display: block;
    width: 30px;
    height: 30px;
    padding: 2px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.45);
    transition: transform 0.25s;
  }
  :global(.journey-pin img) { width: 100%; height: 100%; border-radius: 50%; object-fit: cover; display: block; }
  :global(.journey-pin.on) { transform: scale(1.5); box-shadow: 0 0 0 3px #ffcf8a, 0 4px 14px rgba(0, 0, 0, 0.5); }
  :global(.stage .maplibregl-ctrl-attrib) { font: 10px/1.4 var(--font-ui, system-ui) !important; background: rgba(255, 255, 255, 0.7) !important; }
  :global(.stage .maplibregl-ctrl-attrib a) { color: inherit !important; }
  :global(.stage .maplibregl-ctrl-bottom-right) { bottom: 92px; }
  :global(.now-pin) {
    width: 58px;
    height: 58px;
    border-radius: 50%;
    border: 3px solid #fff;
    box-shadow: 0 0 0 2px #e8833a, 0 6px 18px rgba(0, 0, 0, 0.45);
    overflow: hidden;
    background: #e8833a;
    pointer-events: none;
  }
  :global(.now-pin img) { width: 100%; height: 100%; object-fit: cover; display: block; }

  @media (max-width: 900px) {
    .card { left: 12px; right: 12px; width: auto; top: auto; bottom: 100px; transform: none; }
    .postcard { width: 60%; right: 12px; }
    .bar { grid-template-columns: auto 1fr auto; }
    .bar .where { display: none; }
  }
</style>
