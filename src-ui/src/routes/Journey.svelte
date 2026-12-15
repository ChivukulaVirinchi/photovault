<script lang="ts">
  /**
   * Relive a journey. It opens on the whole route over satellite imagery,
   * in 3D where the land rises. Relive is a film of it, and the viewer is
   * in it. It is shot to suit the journey: from the whole of it in view
   * the camera goes down, in one move, to where it began (a long fall
   * through cloud from where the Earth curves, for a journey across a
   * country; a short lean in, for a day out). Then it flies the route,
   * low and fast where the places are close, rising once over a long
   * stretch, wind going past, leaning into the turns. Where the journey
   * stayed it lands and turns slowly about the place while the photos
   * taken there develop beside it; where it only passed, it slows, shows
   * the photo, and is already moving on. The light is the light of the
   * hour each place was seen in. At the end it goes back up the way it
   * came, to see the whole way travelled.
   *
   * The controls step aside while it plays; any touch brings them back,
   * and dragging the map pauses to look around.
   *
   * Imagery and elevation come from public tile services the first time an
   * area is shown (fetched a few seconds ahead of the camera) and are kept
   * in the map cache after. Offline, it falls back to the plain map, flat.
   *
   * Nothing that changes every frame goes through the page: the camera,
   * the air (see `journey-fx`) and the line are driven straight from one
   * animation loop, so the film stays smooth.
   */
  import { onDestroy, tick } from "svelte";
  import { fade } from "svelte/transition";
  import type { Map as MapInstance, GeoJSONSource, StyleSpecification } from "maplibre-gl";
  import "maplibre-gl/dist/maplibre-gl.css";
  import { commandErrorMessage } from "../lib/api";
  import { albums, journeys, people } from "../lib/api/all";
  import { library } from "../lib/api/library";
  import type { Journey, JourneyPhoto, JourneyRoad } from "../lib/api/all";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { browseContext } from "../lib/stores/browseContext.svelte";
  import { toasts } from "../lib/stores/toast.svelte";
  import { thumbUrl } from "../lib/thumbnail";
  import { thumbnailOnVisible } from "../lib/thumbnailRequest";
  import { ensureTileCache, loadMapLibre, loadTile } from "../lib/tile-cache";
  import { countOf } from "../lib/format";
  import { JourneySound } from "../lib/journey-sound";
  import { JourneyFx, type Deck } from "../lib/journey-fx";
  import { Trail } from "../lib/journey-trail";
  import { FlightLines } from "../lib/journey-flights";
  import {
    approachPose,
    approachSeconds,
    buildPlan,
    clockMs,
    distanceLabel,
    frameAt,
    isHilly,
    journeyDates,
    kmBetween,
    lightAt,
    metresPerPixel,
    pathFeatures,
    peakLabel,
    routeBetween,
    sizeOf,
    smooth,
    tilesAround,
    turn,
    type Frame,
    type Plan,
    type Pose,
  } from "../lib/journey";
  import ChevronLeft from "lucide-svelte/icons/chevron-left";
  import Play from "lucide-svelte/icons/play";
  import Pause from "lucide-svelte/icons/pause";
  import RotateCcw from "lucide-svelte/icons/rotate-ccw";
  import Mountain from "lucide-svelte/icons/mountain";
  import Images from "lucide-svelte/icons/images";
  import X from "lucide-svelte/icons/x";
  import Plane from "lucide-svelte/icons/plane";
  import RouteIcon from "lucide-svelte/icons/route";
  import Volume2 from "lucide-svelte/icons/volume-2";
  import VolumeX from "lucide-svelte/icons/volume-x";
  import Maximize2 from "lucide-svelte/icons/maximize-2";
  import Minimize2 from "lucide-svelte/icons/minimize-2";

  interface Props { id: string }
  let { id }: Props = $props();

  type Phase = "intro" | "playing" | "paused" | "end";
  /** What the camera is doing: nothing, going down to where the journey
   *  starts, flying the route, or rising at the end to look back. */
  type Mode = "rest" | "opening" | "film" | "outro";
  interface Cam { lon: number; lat: number; zoom: number; bearing: number; pitch: number; roll: number }
  interface Print { key: number; photo: number; tilt: number; dx: number; dy: number; hold: number; pass: boolean; place: string | null; hour: string | null }

  const stored = (key: string) => {
    try { return localStorage.getItem(key); } catch { return null; }
  };
  const store = (key: string, value: string) => {
    try { localStorage.setItem(key, value); } catch {}
  };

  // The journey and its plan are large and never change in place: kept
  // as they are, not wrapped for fine-grained updates.
  let journey = $state.raw<Journey | null>(null);
  let plan = $state.raw<Plan | null>(null);
  let error = $state<string | null>(null);
  let phase = $state<Phase>("intro");
  let base = $state<"satellite" | "map">(stored("smriti:journey-base") === "map" ? "map" : "satellite");
  let threeD = $state(false);
  let soundOn = $state(stored("smriti:journey-sound") !== "off");
  let roadsOn = $state(stored("smriti:journey-roads") === "on");
  let roadBusy = $state(false);
  let note = $state<string | null>(null);
  let drawer = $state(false);
  let immersed = $state(false);
  let fullscreen = $state(false);
  let container = $state<HTMLDivElement | undefined>(undefined);
  let stars = $state<HTMLCanvasElement | undefined>(undefined);
  let thumbs = $state<Record<number, string>>({});
  let full = $state.raw<Record<number, { bitmap: ImageBitmap; ratio: number }>>({});
  let faces = $state<{ name: string; url: string }[]>([]);
  let savedAlbum = $state<number | null>(null);
  let saving = $state(false);

  // The film's place, as the controls show it: a slow copy of the real
  // clock (`t`, below), and the few things that change now and then.
  let shownT = $state(0);
  let holdIdx = $state(-1);
  let chapterIdx = $state(0);
  let flying = $state(false);
  let inSpace = $state(false);
  let pile = $state<Print[]>([]);

  // Titles that come and go over the film.
  let finale = $state(false);
  let dayCard = $state.raw<{ day: number; date: string; label: string | null } | null>(null);
  let placeTitle = $state<{ key: number; lead: string | null; place: string; meta: string } | null>(null);

  let map: MapInstance | null = null;
  let fx: JourneyFx | null = null;
  let trail: Trail | null = null;
  let flightLines: FlightLines | null = null;
  // The moment on screen: its photo, ringed, on the spot. Placed by this
  // view (not as a map marker: with terrain those read the depth of the
  // scene back from the graphics card on every move, which stalls it).
  let pinEl = $state<HTMLDivElement | undefined>(undefined);
  let pinSrc = $state<string | null>(null);
  let pinAtLngLat: [number, number] | null = null;
  let sound: JourneySound | null = null;
  let roads: JourneyRoad[] | null = null;
  /** Moments left after near-black shots are taken out. */
  let momentsKept: number[] | null = null;
  let destroyed = false;
  let loadSeq = 0;
  let idleTimer = 0;
  const timers = new Set<number>();

  // ---- the film's own state: plain values, read and written every frame ----
  let mode: Mode = "rest";
  let t = 0;
  // The way in (from the whole journey in view, `top`, down to where it
  // starts, `low`), and at the end the same move run back out.
  let descent: { top: Cam; low: Cam; t: number; dur: number } | null = null;
  /** Easing from where the camera was to where the film has it. */
  let blend: { from: Cam; k: number; dur: number; far: boolean } | null = null;
  // The map has been moved by hand since the film last placed the camera.
  let theirs = false;
  let raf = 0;
  let lastNow = 0;
  let clock = 0;
  let viewW = 1200;
  let viewH = 800;
  let padK = 0;
  let liftK = 0;
  let prev: Cam | null = null;
  let speedKm = 0;
  let fallRate = 0;
  let yawRate = 0;
  let alongK = 1;
  let acrossK = 0;
  let night = 0;
  let golden = 0;
  let glow = 0;
  let curLeg = 0;
  let pileScene = -1;
  let printSeq = 0;
  let lastPlace: string | null = null;
  let lastTrail = 0;
  let lastSound = 0;
  let lastUi = 0;
  let lastPrefetch = 0;
  /** Cloud for each leg of travel: the height it is seen from (as a
   *  zoom over a latitude), and how much (0: clear). */
  let legAir: { zoom: number; lat: number; cover: number }[] = [];

  const reduceMotion =
    typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

  const SAT_URL = "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}";
  const SAT_LABELS = "cached://https://server.arcgisonline.com/ArcGIS/rest/services/Reference/World_Boundaries_and_Places/MapServer/tile/{z}/{y}/{x}";
  const DEM_URL = "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png";
  /** As fine as the survey the elevation comes from (about 30 m): finer
   *  tiles are the same land in four times the downloads. */
  const DEM_MAX = 13;
  /** The finest tiles the route and the pins are cut into. */
  const LINE_ZOOM = 11;
  /** Shown where imagery hasn't arrived yet: the colour of land, not a hole. */
  const LAND = "#465039";
  const RAD = Math.PI / 180;

  const photos = $derived(journey?.photos ?? []);
  const chapter = $derived(journey?.chapters[chapterIdx] ?? null);
  const hasHeights = $derived.by(() => {
    const known = photos.map((p) => p.alt).filter((a): a is number => a != null);
    return known.length >= 5 && Math.max(...known) - Math.min(...known) >= 60;
  });
  const playingish = $derived(phase === "playing" || phase === "paused");
  /// How far it has come: the part of the way, of the distance the journey says it was.
  const travelled = $derived(plan && journey ? (journey.stats.km * frameAt(plan, shownT).s) / Math.max(1e-9, plan.cum.at(-1) ?? 0) : 0);
  const highest = $derived(peakLabel(journey?.stats.highest_m));
  const named = $derived(journey?.people.map((p) => p.name) ?? []);
  /// The whole journey in view, before the film or (once back up) after it.
  const overviewing = $derived(phase === "intro" || (phase === "end" && !finale));

  function makePlan(): Plan | null {
    if (!journey) return null;
    const j = momentsKept ? { ...journey, moments: momentsKept } : journey;
    const p = buildPlan(j, { roads: roadsOn ? roads : null, tilt: threeD });
    cloudsFor(p);
    return p;
  }

  async function load() {
    const seq = ++loadSeq;
    error = null;
    stopLoop();
    try {
      const j = await journeys.get(id);
      if (destroyed || seq !== loadSeq) return;
      momentsKept = null;
      roads = null;
      journey = j;
      threeD = isHilly(j) && !reduceMotion;
      plan = makePlan();
      phase = "intro";
      mode = "rest";
      t = 0;
      shownT = 0;
      holdIdx = -1;
      chapterIdx = 0;
      pile = [];
      faces = [];
      savedAlbum = null;
      await tick();
      await buildMap(j);
      preloadFull(0);
      void loadRoad(seq);
      void loadFaces(j, seq);
    } catch (e) {
      if (!destroyed && seq === loadSeq) error = commandErrorMessage(e);
    }
  }

  $effect(() => { void id; load(); });

  onDestroy(() => {
    destroyed = true;
    stopLoop();
    prefetchAbort.abort();
    for (const h of timers) clearTimeout(h);
    clearTimeout(idleTimer);
    sound?.close();
    landGiveUp();
    map?.remove();
    map = null;
    fx = null;
    trail = null;
    if (document.fullscreenElement) void document.exitFullscreen().catch(() => {});
  });


  function later(ms: number, fn: () => void) {
    const h = window.setTimeout(() => { timers.delete(h); if (!destroyed) fn(); }, ms);
    timers.add(h);
  }

  /// The faces of the people named on this journey, for its title.
  async function loadFaces(j: Journey, seq: number) {
    const out: { name: string; url: string }[] = [];
    for (const p of j.people.slice(0, 5)) {
      try {
        const person = await people.get(p.id);
        const url = thumbUrl(libraryStore.driveRoot, person.representative_thumbnail_path);
        if (url) out.push({ name: p.name, url });
      } catch {}
    }
    if (!destroyed && seq === loadSeq) faces = out;
  }

  // ---------- the roads ----------

  /// The roads taken: kept from before, or asked for when the user has
  /// turned road tracing on.
  async function loadRoad(seq: number) {
    try {
      let r = await journeys.road(id, false);
      if (!r && roadsOn) {
        roadBusy = true;
        r = await journeys.road(id, true);
      }
      if (destroyed || seq !== loadSeq) return;
      if (r) {
        roads = r;
        if (roadsOn) replan();
      } else if (roadsOn) {
        note = "The route service couldn't trace the roads for this journey, so the line follows the photos.";
      }
    } catch {
      if (roadsOn && !destroyed) note = "The route service couldn't be reached. The line follows the photos for now.";
    } finally {
      roadBusy = false;
    }
  }

  function toggleRoads() {
    roadsOn = !roadsOn;
    store("smriti:journey-roads", roadsOn ? "on" : "off");
    if (roadsOn) {
      note = "Following the roads: where photos are far apart, Smriti asks the OpenStreetMap route service the road between them, each end rounded to about a kilometre. Once per journey; kept on this computer after.";
      later(9000, () => { if (note?.startsWith("Following")) note = null; });
      if (roads) replan(); else void loadRoad(loadSeq);
    } else {
      note = null;
      replan();
    }
  }

  /// Plan again (roads, 3D or moments changed), keeping the place in the film.
  function replan() {
    if (!journey || !plan) return;
    const f = plan.duration > 0 ? t / plan.duration : 0;
    const next = makePlan();
    if (!next) return;
    plan = next;
    t = phase === "intro" ? 0 : Math.min(next.duration, f * next.duration);
    shownT = t;
    (map?.getSource("route") as GeoJSONSource | undefined)?.setData({ type: "FeatureCollection", features: pathFeatures(next) });
    (map?.getSource("pins") as GeoJSONSource | undefined)?.setData(pinFeatures(journey));
    const done = map?.getSource("done") as GeoJSONSource | undefined;
    trail = done ? new Trail(done, next, flightLines) : null;
    if (phase === "end") trail?.to(Infinity);
    else if (phase !== "intro" && mode !== "opening") {
      mode = "film";
      blend = null;
      if (phase === "paused" && !theirs) still();
    }
  }

  // ---------- the map ----------

  /// The sky stays as it is; the light of the hour is laid over land and
  /// sky together (see `journey-fx`), which costs the map nothing.
  const SKY = {
    "sky-color": "#6f9bd3",
    "horizon-color": "#dde6ef",
    "fog-color": "#d3dce6",
    "sky-horizon-blend": 0.6,
    "horizon-fog-blend": 0.55,
    "fog-ground-blend": 0.7,
    "atmosphere-blend": ["interpolate", ["linear"], ["zoom"], 0, 1, 4.5, 1, 7, 0],
  };

  function style(): StyleSpecification {
    return {
      version: 8,
      // The Earth as a globe from far out; flat (with haze toward the
      // horizon, and far quicker to draw) from where the film flies.
      projection: { type: ["interpolate", ["linear"], ["zoom"], 4.8, "vertical-perspective", 6.2, "mercator"] } as StyleSpecification["projection"],
      sky: SKY as StyleSpecification["sky"],
      sources: {
        sat: {
          type: "raster",
          tiles: [`cached://${SAT_URL}`],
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
        { id: "land", type: "background", paint: { "background-color": base === "map" ? "#e9e7e2" : LAND } },
        { id: "sat", type: "raster", source: "sat", layout: { visibility: base === "satellite" ? "visible" : "none" }, paint: { "raster-saturation": 0.04, "raster-contrast": 0.08, "raster-fade-duration": 280 } },
        { id: "labels", type: "raster", source: "labels", layout: { visibility: base === "satellite" ? "visible" : "none" }, paint: { "raster-opacity": 0.85 } },
        { id: "osm", type: "raster", source: "osm", layout: { visibility: base === "map" ? "visible" : "none" }, paint: { "raster-fade-duration": 280 } },
      ],
    };
  }

  /// Sharp enough, and no more: the film moves, and every pixel is drawn
  /// sixty times a second.
  const RATIOS = (() => {
    const top = Math.min(typeof devicePixelRatio === "number" ? devicePixelRatio : 1, 1.5);
    return [top, Math.max(0.8, top * 0.8), Math.max(0.7, top * 0.64)];
  })();
  let ratioStep = 0;
  let ratioDue = false;
  let redrawn = 0;

  // Elevation tiles are looked through for needles on a thread of their
  // own (unpacking one here would cost the film frames). If that thread
  // can't be had, the tiles are used as they come.
  let landWorker: Worker | null = null;
  let landBroken = false;
  let landSeq = 0;
  const landWaiting = new Map<number, { png: ArrayBuffer; done: (tile: ArrayBuffer | ImageBitmap) => void }>();
  function landGiveUp() {
    landBroken = true;
    landWorker?.terminate();
    landWorker = null;
    for (const w of landWaiting.values()) w.done(w.png);
    landWaiting.clear();
  }
  function smoothLand(png: ArrayBuffer, z: number, y: number): Promise<ArrayBuffer | ImageBitmap> {
    if (landBroken || destroyed || typeof Worker === "undefined") return Promise.resolve(png);
    try {
      if (!landWorker) {
        landWorker = new Worker(new URL("../lib/journey-land.worker.ts", import.meta.url), { type: "module" });
        landWorker.onmessage = (e: MessageEvent<{ id: number; out: ArrayBuffer | ImageBitmap }>) => {
          const w = landWaiting.get(e.data.id);
          landWaiting.delete(e.data.id);
          w?.done(e.data.out);
        };
        landWorker.onerror = landGiveUp;
      }
      const worker = landWorker;
      return new Promise((done) => {
        const id = ++landSeq;
        landWaiting.set(id, { png, done });
        // (A copy goes over: this one is still here if the thread fails.)
        worker.postMessage({ id, png, z, y });
      });
    } catch {
      landGiveUp();
      return Promise.resolve(png);
    }
  }

  async function buildMap(j: Journey) {
    if (!container) return;
    const [maplibre] = await Promise.all([loadMapLibre(), ensureTileCache()]);
    if (destroyed || !container) return;
    // The elevation, from the same cache as the rest, with the needles
    // the survey left in lakes and along coasts taken out (see `journey-land`).
    maplibre.addProtocol("land", async (params, controller) => {
      const url = params.url.replace(/^land:\/\//, "");
      const png = await loadTile(url, controller.signal);
      const at = /\/(\d+)\/\d+\/(\d+)\.png$/.exec(url);
      return { data: at ? await smoothLand(png, +at[1], +at[2]) : png };
    });
    dropPin();
    map?.remove();
    fx = null;
    trail = null;
    ratioStep = 0;
    ratioDue = false;
    const m = new maplibre.Map({
      container,
      style: style(),
      bounds: padBounds(j.bbox),
      fitBoundsOptions: { padding: overviewPadding() },
      attributionControl: { compact: true },
      // (The keys are the film's: space, the arrows.)
      keyboard: false,
      maxPitch: 80,
      fadeDuration: 200,
      // Coming down fast, keep loading the coarser imagery passed on the
      // way: it stands in until the sharp imagery arrives.
      cancelPendingTileRequestsWhileZooming: false,
      pixelRatio: RATIOS[0],
      // Keep more of what's been seen, so flying back over it is instant.
      maxTileCacheSize: 600,
    });
    map = m;
    measure();
    m.on("resize", measure);
    // The map's credits stay behind their "i" until asked for.
    const fold = () => {
      const credits = container?.querySelector(".maplibregl-ctrl-attrib.maplibregl-compact");
      if (!credits) return;
      credits.classList.remove("maplibregl-compact-show");
      credits.removeAttribute("open");
      m.off("styledata", fold);
      m.off("sourcedata", fold);
    };
    m.on("styledata", fold);
    m.on("sourcedata", fold);
    m.on("load", () => {
      if (destroyed || map !== m) return;
      addRoute(m);
      fx = new JourneyFx();
      m.addLayer(fx);
      calm();
      void addMoments(m, j);
      void addNames(m, j);
      if (threeD) setTerrain(m, true);
      detail(m);
      // Built again part-way through (see below): back to where it was.
      if (phase === "paused" && mode === "film") still();
      else overview(true);
      if (phase === "end") trail?.to(Infinity);
      later(700, warmStart);
    });
    // The graphics driver restarted, or the computer slept, and took the
    // picture with it. Stop, and draw the map again where the film was.
    m.on("webglcontextlost", () => {
      if (destroyed || map !== m) return;
      const midFilm = mode === "film" && (phase === "playing" || phase === "paused");
      if (phase === "playing") pause();
      stopLoop();
      if (!midFilm) {
        mode = "rest";
        if (phase === "paused") phase = "intro";
      }
      const again = ++redrawn <= 3;
      later(1200, () => {
        if (destroyed || map !== m) return;
        if (!again) { note = "The map can't be drawn just now. Closing this journey and opening it again may help."; return; }
        buildMap(j).then(
          () => { if (midFilm) note = "The graphics restarted, so Relive paused. Play carries on from here."; },
          () => { note = "The map can't be drawn just now. Closing this journey and opening it again may help."; },
        );
      });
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
        replan();
        note = "3D needs the internet the first time a place is shown.";
      }
    });
    // A hand on the map stops Relive there, and the map is theirs: to
    // drag, turn, tilt and zoom. (At the touch, not once a drag is under
    // way: the film placing the camera every frame would undo the drag
    // before it began.) Play takes the camera back from wherever it is left.
    const hands = () => {
      theirs = true;
      if (phase === "playing") pause();
      else if (mode === "outro") { stopLoop(); mode = "rest"; calm(); }
    };
    m.on("mousedown", hands);
    m.on("touchstart", hands);
    m.on("wheel", hands);
    m.on("dragstart", hands);
    m.on("movestart", (e) => { if ((e as { originalEvent?: unknown }).originalEvent) theirs = true; });
    m.on("move", () => {
      if (theirs) clearOfLand(m);
      placePin();
      // Far enough out that the Earth is a globe with space round it.
      const z = m.getZoom();
      const sp = z < 5.6;
      if (sp !== inSpace) inSpace = sp;
      // Space stays black; from the height the film flies at, whatever
      // the map leaves undrawn toward the horizon is haze.
      if (fx) fx.air.sky = smooth((z - 5.4) / 0.8);
    });
  }

  /// Turned or tilted by hand low among hills, the camera would swing
  /// into the side of one, or behind it (the map lets it). It looks down
  /// more steeply instead, which lifts it clear: until it sees the middle
  /// of the view over everything between.
  let clearing = false;
  function clearOfLand(m: MapInstance) {
    if (clearing || !m.getTerrain()) return;
    clearing = true;
    try {
      for (let k = 0; k < 20 && m.getPitch() > 5 && !inSight(m); k++) m.jumpTo({ pitch: m.getPitch() - 3 });
    } finally {
      clearing = false;
    }
  }

  function inSight(m: MapInstance): boolean {
    const c = m.getCenter();
    const away = 1.5 * viewH * metresPerPixel(m.getZoom(), c.lat);
    const back = (away * Math.sin(m.getPitch() * RAD)) / 1000;
    const b = m.getBearing() * RAD;
    const dLat = (back / 110.57) * Math.cos(b);
    const dLon = (back / (111.32 * Math.cos(c.lat * RAD))) * Math.sin(b);
    const low = m.getCenterElevation();
    const high = low + away * Math.cos(m.getPitch() * RAD);
    // From the camera (f = 1) toward the middle of the view (f = 0).
    for (const f of [1, 0.8, 0.6, 0.45, 0.3, 0.15]) {
      const ground = m.queryTerrainElevation([c.lng - dLon * f, c.lat - dLat * f]);
      if (ground != null && low + (high - low) * f - ground < 120) return false;
    }
    return true;
  }

  /// Looking toward the horizon, the far land is drawn from coarser
  /// imagery sooner than the map would by itself (it is small on screen,
  /// and in haze): well under half the tiles to fetch and draw, the near
  /// land as sharp as before. Not the elevation: mixed that finely, its
  /// tiles no longer meet at their edges, and the land grows spikes.
  function detail(m: MapInstance) {
    // (The line and the pins more coarsely still: far off they are a
    // hair's breadth.)
    for (const id of ["sat", "labels", "osm", "route", "done", "pins", "names"]) {
      try { if (m.getSource(id)) m.setSourceTileLodParams(id === "sat" || id === "labels" || id === "osm" ? 10 : 12, 2, id); } catch {}
    }
  }

  function measure() {
    viewW = container?.clientWidth || 1200;
    viewH = container?.clientHeight || 800;
    drawStars();
  }

  /// Stars, behind the map: seen only out in space, where the map draws
  /// nothing round the Earth.
  function drawStars() {
    const c = stars;
    if (!c) return;
    const w = Math.max(1, Math.round(viewW));
    const h = Math.max(1, Math.round(viewH));
    if (c.width === w && c.height === h) return;
    c.width = w;
    c.height = h;
    const ctx = c.getContext("2d");
    if (!ctx) return;
    let seed = 0x51f15e;
    const rand = () => {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      return seed / 4294967296;
    };
    ctx.fillStyle = "#04050a";
    ctx.fillRect(0, 0, w, h);
    const count = Math.round((w * h) / 2600);
    for (let k = 0; k < count; k++) {
      const big = rand() < 0.06;
      const r = big ? 0.9 + rand() * 0.7 : 0.35 + rand() * 0.5;
      const a = big ? 0.75 + rand() * 0.25 : 0.25 + rand() * 0.5;
      ctx.fillStyle = rand() < 0.2 ? `rgba(158, 179, 212, ${a})` : `rgba(231, 234, 240, ${a})`;
      ctx.beginPath();
      ctx.arc(rand() * w, rand() * h, r, 0, Math.PI * 2);
      ctx.fill();
    }
  }

  function overviewPadding() {
    return { top: Math.round(viewH * 0.12), bottom: Math.round(viewH * 0.12) + 110, left: Math.round(Math.min(560, viewW * 0.42)), right: Math.round(viewW * 0.12) };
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
  function overviewCam(): Cam | null {
    if (!map || !journey) return null;
    const cam = map.cameraForBounds(padBounds(journey.bbox), { padding: overviewPadding() });
    if (!cam?.center) return null;
    const c = cam.center as { lng: number; lat: number };
    return { lon: c.lng, lat: c.lat, zoom: (cam.zoom ?? 5) + (threeD ? 0.25 : 0.1), pitch: threeD ? 42 : 28, bearing: -6, roll: 0 };
  }

  function overview(jump = false) {
    const cam = overviewCam();
    if (!map || !cam) return;
    const target = { center: [cam.lon, cam.lat] as [number, number], zoom: cam.zoom, pitch: cam.pitch, bearing: cam.bearing, roll: 0, padding: { top: 0, bottom: 0, left: 0, right: 0 } };
    if (jump || reduceMotion) map.jumpTo(target);
    else map.flyTo({ ...target, duration: 3200, essential: true });
  }

  function addRoute(m: MapInstance) {
    // Cut into few, large tiles (and finely enough to stay true when
    // drawn larger): every tile of every source is matched to the terrain
    // on every frame.
    m.addSource("route", { type: "geojson", maxzoom: LINE_ZOOM, tolerance: 0.15, data: { type: "FeatureCollection", features: plan ? pathFeatures(plan) : [] } });
    m.addSource("done", { type: "geojson", maxzoom: LINE_ZOOM, tolerance: 0.15, data: { type: "FeatureCollection", features: [] } });
    m.addLayer({
      id: "route-shadow", type: "line", source: "route",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: { "line-color": "#05070c", "line-opacity": 0.35, "line-width": ["interpolate", ["linear"], ["zoom"], 2, 2, 4, 3, 12, 5], "line-blur": 2 },
    });
    m.addLayer({
      id: "route", type: "line", source: "route",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": "#e7eaf0",
        "line-opacity": groundOpacity(),
        "line-width": ["interpolate", ["linear"], ["zoom"], 2, 1.5, 5, 1.8, 12, 2.2],
        // The way taken is a line; a way not known is dotted; a flight, dashed.
        "line-dasharray": ["match", ["get", "mode"], "track", ["literal", [1, 0]], "flight", ["literal", [5, 3]], ["literal", [1, 2.5]]] as unknown as number[],
      },
    });
    m.addLayer({
      id: "done-glow", type: "line", source: "done",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: { "line-color": "#9eb3d4", "line-opacity": 0.5, "line-width": ["interpolate", ["linear"], ["zoom"], 4, 6, 12, 11], "line-blur": 6 },
    });
    m.addLayer({
      id: "done", type: "line", source: "done",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: { "line-color": "#f4f7fb", "line-opacity": 0.95, "line-width": ["interpolate", ["linear"], ["zoom"], 4, 1.8, 12, 2.8] },
    });
    // Flights go through the air, over the faint straight way under them.
    flightLines = new FlightLines();
    flightLines.ahead = routeOpacity();
    m.addLayer(flightLines);
    if (plan) trail = new Trail(m.getSource("done") as GeoJSONSource, plan, flightLines);
  }

  /// How plainly the way shows: plain in the overview; in the film, faint ahead.
  function routeOpacity() {
    return overviewing ? 0.9 : 0.5;
  }

  /// On the ground: under a flight, only faintly.
  function groundOpacity() {
    return ["match", ["get", "mode"], "flight", 0.35 * routeOpacity(), routeOpacity()] as unknown as number;
  }

  /// The moments as round photos on the land. Drawn by the map itself
  /// (not as page elements), so they sit right on the terrain in 3D and
  /// hide behind the horizon.
  /// The places of the journey, named on the land: so that flying, with
  /// the horizon in view, there is somewhere to be going. Drawn here, in
  /// the app's own lettering, and stood upright on the ground (the map
  /// service's own names lie flat on it, and read upside down flying south).
  async function addNames(m: MapInstance, j: Journey) {
    const face = getComputedStyle(document.documentElement).getPropertyValue("--font-story").trim() || "serif";
    const font = `italic 600 17px ${face}`;
    try { await document.fonts.load(font); } catch {}
    if (destroyed || map !== m || m.getSource("names")) return;
    const ratio = 2;
    const seen = new Set<string>();
    const features: { type: "Feature"; properties: { icon: string; rank: number }; geometry: { type: "Point"; coordinates: [number, number] } }[] = [];
    // Where it stayed first, then where it passed: when two would touch,
    // the first is the one shown.
    const order = j.stops.map((stop, k) => ({ stop, k })).sort((a, b) => Number(a.stop.role === "passing") - Number(b.stop.role === "passing") || b.stop.photo_count - a.stop.photo_count);
    for (const { stop, k } of order) {
      if (!stop.name) continue;
      // ("12 km from" a town isn't the town: no name to put there.)
      const parts = placeParts(stop.name);
      if (parts.lead && parts.lead !== "near") continue;
      if (seen.has(parts.place)) continue;
      seen.add(parts.place);
      const ctx = document.createElement("canvas").getContext("2d");
      if (!ctx) return;
      ctx.font = font;
      const w = Math.ceil(ctx.measureText(parts.place).width) + 16;
      const h = 52;
      ctx.canvas.width = w * ratio;
      ctx.canvas.height = h * ratio;
      ctx.scale(ratio, ratio);
      // A dot on the spot, the name under it (clear of a photo pinned there).
      ctx.fillStyle = "rgba(10, 12, 18, 0.7)";
      ctx.beginPath(); ctx.arc(w / 2, 4, 3.6, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = "#f4f7fb";
      ctx.beginPath(); ctx.arc(w / 2, 4, 2.2, 0, Math.PI * 2); ctx.fill();
      ctx.font = font;
      ctx.textAlign = "center";
      ctx.textBaseline = "alphabetic";
      ctx.lineJoin = "round";
      ctx.shadowColor = "rgba(0, 0, 0, 0.8)";
      ctx.shadowBlur = 5;
      ctx.strokeStyle = "rgba(10, 12, 18, 0.72)";
      ctx.lineWidth = 3.2;
      ctx.strokeText(parts.place, w / 2, 44);
      ctx.shadowBlur = 0;
      ctx.fillStyle = "#f4f7fb";
      ctx.fillText(parts.place, w / 2, 44);
      const id = `name-${k}`;
      if (!m.hasImage(id)) m.addImage(id, ctx.getImageData(0, 0, w * ratio, h * ratio), { pixelRatio: ratio });
      features.push({ type: "Feature", properties: { icon: id, rank: features.length }, geometry: { type: "Point", coordinates: [stop.lon, stop.lat] } });
    }
    if (features.length === 0) return;
    m.addSource("names", { type: "geojson", maxzoom: LINE_ZOOM, data: { type: "FeatureCollection", features } });
    m.addLayer({
      id: "names", type: "symbol", source: "names",
      layout: {
        "icon-image": ["get", "icon"],
        "icon-anchor": "top",
        "icon-offset": [0, -4],
        "icon-padding": 6,
        "icon-pitch-alignment": "viewport",
        "icon-rotation-alignment": "viewport",
        "symbol-sort-key": ["get", "rank"],
        visibility: namesShown() ? "visible" : "none",
      },
      // Not from space, where they'd be a heap on the Earth.
      paint: { "icon-opacity": ["interpolate", ["linear"], ["zoom"], 5.4, 0, 6.4, 1] },
    }, m.getLayer("pins") ? "pins" : fx ? fx.id : undefined);
    detail(m);
  }

  /// Over the photograph of the land, once the map service's own names
  /// are put away (they are for the whole journey seen from above).
  function namesShown(): boolean {
    return base === "satellite" && !overviewing;
  }

  async function addMoments(m: MapInstance, j: Journey) {
    if (!plan) return;
    const size = 64;
    const ratio = 2;
    const dark = new Set<number>();
    await Promise.all(j.moments.map(async (photoIndex) => {
      const p = j.photos[photoIndex];
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = size * ratio;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      if (!ctx || !p) return;
      const c = (size * ratio) / 2;
      ctx.fillStyle = "#f4f7fb";
      ctx.beginPath(); ctx.arc(c, c, c, 0, Math.PI * 2); ctx.fill();
      ctx.save();
      ctx.beginPath(); ctx.arc(c, c, c - 5 * ratio, 0, Math.PI * 2); ctx.clip();
      ctx.fillStyle = "#262932";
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
          if (isDark(ctx, canvas.width)) dark.add(photoIndex);
        } catch {}
      }
      ctx.restore();
      if (destroyed || map !== m || m.hasImage(`pin-${p.photo_id}`)) return;
      try {
        m.addImage(`pin-${p.photo_id}`, ctx.getImageData(0, 0, canvas.width, canvas.height), { pixelRatio: ratio });
      } catch {
        // A photo the map can't read back: a plain dot instead.
        const dot = document.createElement("canvas").getContext("2d");
        if (dot) {
          dot.canvas.width = dot.canvas.height = 32;
          dot.fillStyle = "#f4f7fb"; dot.beginPath(); dot.arc(16, 16, 15, 0, Math.PI * 2); dot.fill();
          dot.fillStyle = "#9eb3d4"; dot.beginPath(); dot.arc(16, 16, 10, 0, Math.PI * 2); dot.fill();
          m.addImage(`pin-${p.photo_id}`, dot.getImageData(0, 0, 32, 32), { pixelRatio: 2 });
        }
      }
    }));
    if (destroyed || map !== m) return;
    // Near-black shots (a road at night, a pocket) aren't moments.
    if (dark.size > 0 && dark.size < j.moments.length && phase === "intro") {
      momentsKept = j.moments.filter((k) => !dark.has(k));
      replan();
    }
    if (!plan) return;
    m.addSource("pins", {
      type: "geojson",
      maxzoom: LINE_ZOOM,
      data: pinFeatures(j),
    });
    m.addLayer({
      id: "pins", type: "symbol", source: "pins",
      layout: {
        "icon-image": ["get", "icon"],
        "icon-allow-overlap": true,
        "icon-ignore-placement": true,
        "icon-pitch-alignment": "viewport",
        "icon-rotation-alignment": "viewport",
        "icon-size": ["interpolate", ["linear"], ["zoom"], 4, 0.3, 8, 0.42, 12, 0.56],
      },
      // From space they'd be a heap on the Earth: they come in on the way down.
      paint: { "icon-opacity": ["interpolate", ["linear"], ["zoom"], 2.6, 0, 3.8, 1] },
    }, fx ? fx.id : undefined);
    detail(m);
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
          tiles: [`land://${DEM_URL}`],
          encoding: "terrarium",
          tileSize: 256,
          maxzoom: DEM_MAX,
          attribution: 'Elevation: <a href="https://github.com/tilezen/joerd/blob/master/docs/attribution.md">Mapzen terrain tiles</a>',
        });
      }
      m.setTerrain({ source: "terrain", exaggeration: 1.45 });
      detail(m);
      quicken(m);
    } else {
      m.setTerrain(null);
    }
  }

  /// Two things the map library does at more cost than this film needs
  /// (both reach into its workings, which is why each checks they are as
  /// expected first; its version is pinned; without them the film is
  /// only slower).
  ///
  /// On every frame the map matches every tile of every layer against
  /// every tile of the land, building a matrix for each pair before it
  /// looks whether the two even touch: from high up, a fifth of the time
  /// it takes to draw a frame. This hands it only the pairs that touch;
  /// its answer is the same.
  function quicken(m: MapInstance) {
    interface TileKey { z: number; x: number; y: number }
    interface LandTiles {
      _renderableTilesKeys?: string[];
      _tiles?: Record<string, { tileID: { canonical: TileKey } }>;
      _getTerrainCoordsForRegularTile?: (id: { canonical: TileKey }) => Record<string, unknown>;
      quickened?: boolean;
    }
    // The land's picture is kept in textures twice as fine as the imagery
    // that goes into them: four times the pixels to draw again each time
    // a tile of imagery arrives, and to hold. As fine as the imagery is
    // as sharp (on a screen where the line wouldn't show the difference).
    const drape = (m as unknown as { painter?: { renderToTexture?: { rttSize?: unknown } } }).painter?.renderToTexture;
    if (drape && drape.rttSize === 1024 && RATIOS[0] <= 1.3) drape.rttSize = 512;
    const land = (m as unknown as { terrain?: { tileManager?: LandTiles } }).terrain?.tileManager;
    const slow = land?._getTerrainCoordsForRegularTile;
    if (!land || land.quickened || typeof slow !== "function" || !Array.isArray(land._renderableTilesKeys) || !land._tiles) return;
    land.quickened = true;
    land._getTerrainCoordsForRegularTile = function (this: LandTiles, id) {
      const all = this._renderableTilesKeys ?? [];
      const tiles = this._tiles ?? {};
      const c = id.canonical;
      const touching: string[] = [];
      for (const key of all) {
        const t = tiles[key]?.tileID.canonical;
        if (!t) return slow.call(this, id);
        // The same square, or one inside the other.
        const dz = t.z - c.z;
        const hit = dz === 0 ? t.x === c.x && t.y === c.y
          : dz > 0 ? t.x >> dz === c.x && t.y >> dz === c.y
          : c.x >> -dz === t.x && c.y >> -dz === t.y;
        if (hit) touching.push(key);
      }
      if (touching.length === 0) return {};
      this._renderableTilesKeys = touching;
      try { return slow.call(this, id); } finally { this._renderableTilesKeys = all; }
    };
  }

  function setBase(next: "satellite" | "map") {
    base = next;
    store("smriti:journey-base", next);
    if (!map) return;
    map.setLayoutProperty("sat", "visibility", next === "satellite" ? "visible" : "none");
    map.setLayoutProperty("osm", "visibility", next === "map" ? "visible" : "none");
    map.setPaintProperty("land", "background-color", next === "map" ? "#e9e7e2" : LAND);
  }

  function toggle3D() {
    if (!map || !journey) return;
    threeD = !threeD;
    note = null;
    watched = 0;
    late = 0;
    worst = 0;
    strikes = 0;
    setTerrain(map, threeD);
    replan();
    if (phase === "intro" || phase === "end") {
      stopLoop();
      mode = "rest";
      overview();
    }
  }

  // A note says its piece and goes; it doesn't sit over the film (one
  // raised while the controls are away waits for them to come back).
  $effect(() => {
    if (!note || immersed) return;
    const h = window.setTimeout(() => { note = null; }, 10000);
    return () => clearTimeout(h);
  });

  $effect(() => {
    // Place names only in the overview (once the camera is back up in
    // it): tilted they stretch, and facing south they read upside down.
    // (Read first, so the map changing or not, this follows them.)
    const labels = base === "satellite" && overviewing ? "visible" : "none";
    const names = namesShown() ? "visible" : "none";
    if (map?.getLayer("route")) map.setPaintProperty("route", "line-opacity", groundOpacity());
    if (flightLines) flightLines.ahead = routeOpacity();
    if (map?.getLayer("labels")) map.setLayoutProperty("labels", "visibility", labels);
    if (map?.getLayer("names")) map.setLayoutProperty("names", "visibility", names);
  });

  // ---------- tiles ahead of the camera ----------

  const prefetchAbort = new AbortController();
  const prefetched = new Set<string>();
  const queue: string[] = [];
  let inflight = 0;

  function tileUrl(template: string, z: number, x: number, y: number) {
    return template.replace("{z}", String(z)).replace("{x}", String(x)).replace("{y}", String(y));
  }

  function wantRound(template: string, lon: number, lat: number, z: number, r: number) {
    for (const tl of tilesAround(lon, lat, z, r)) want(tileUrl(template, tl.z, tl.x, tl.y));
  }

  /// Fetch the imagery the camera will want in the next few seconds, so
  /// it's there (from the cache) when the map asks. Only the services this
  /// view already draws from; never the OpenStreetMap tiles, whose policy
  /// asks for no fetching ahead.
  function prefetchAhead() {
    if (!plan || base !== "satellite" || (mode !== "film" && mode !== "opening")) return;
    // (On the way in: the start of the film, before it gets there.)
    const from = mode === "film" ? t : 0;
    for (const dt of [1.5, 3, 4.5, 6, 8]) {
      const f = frameAt(plan, from + dt);
      const z = Math.max(1, Math.min(18, Math.floor(f.zoom + 1)));
      wantRound(SAT_URL, f.lon, f.lat, z, 1);
      // And the land it will be looking out over, further on, less finely.
      const reach = (0.9 * viewH * metresPerPixel(f.zoom, f.lat)) / 1000;
      const lat = f.lat + (reach * Math.cos(f.bearing * RAD)) / 110.57;
      const lon = f.lon + (reach * Math.sin(f.bearing * RAD)) / (111.32 * Math.max(0.2, Math.cos(f.lat * RAD)));
      wantRound(SAT_URL, lon, lat, Math.max(1, z - 1), 1);
      wantRound(SAT_URL, f.lon, f.lat, Math.max(1, z - 2), 1);
      if (threeD) {
        const zd = Math.max(1, Math.min(DEM_MAX, Math.floor(f.zoom)));
        wantRound(DEM_URL, f.lon, f.lat, zd, 1);
        wantRound(DEM_URL, lon, lat, Math.max(1, zd - 1), 1);
      }
    }
    pump();
  }

  /// Before the film starts: everything the way down to the first place
  /// will pass through, and the first stretch.
  function warmStart() {
    if (!plan || base !== "satellite" || phase !== "intro") return;
    const f = plan.frames[0];
    const top = Math.min(18, Math.floor(f.zoom + 1));
    // Coarsest first: something to show everywhere before anything sharp.
    for (let z = 2; z <= top; z++) wantRound(SAT_URL, f.lon, f.lat, z, z >= top - 3 ? 2 : 1);
    if (threeD) for (let z = 6; z <= Math.min(DEM_MAX, top); z++) wantRound(DEM_URL, f.lon, f.lat, z, 1);
    pump();
  }

  function want(url: string) {
    if (prefetched.has(url)) return;
    prefetched.add(url);
    queue.push(url);
    if (queue.length > 400) queue.splice(0, queue.length - 400);
  }

  function pump() {
    while (inflight < 6 && queue.length > 0) {
      const url = queue.shift()!;
      inflight++;
      loadTile(url, prefetchAbort.signal)
        .catch(() => { prefetched.delete(url); })
        .finally(() => { inflight--; if (!destroyed) pump(); });
    }
  }

  // ---------- the camera ----------

  function camNow(): Cam {
    const c = map!.getCenter();
    return { lon: c.lng, lat: c.lat, zoom: map!.getZoom(), bearing: map!.getBearing(), pitch: map!.getPitch(), roll: map!.getRoll() };
  }

  function filmCam(f: Frame): Cam {
    return { lon: f.lon, lat: f.lat, zoom: f.zoom, bearing: f.bearing, pitch: f.pitch, roll: threeD && !reduceMotion ? f.roll : 0 };
  }

  function mixCam(a: Cam, b: Cam, f: number): Cam {
    return {
      lon: a.lon + (b.lon - a.lon) * f,
      lat: a.lat + (b.lat - a.lat) * f,
      zoom: a.zoom + (b.zoom - a.zoom) * f,
      bearing: (a.bearing + turn(a.bearing, b.bearing) * f + 360) % 360,
      pitch: a.pitch + (b.pitch - a.pitch) * f,
      roll: a.roll + (b.roll - a.roll) * f,
    };
  }

  /// The camera's height over the land, km.
  function heightKm(zoom: number, lat: number, pitch: number): number {
    return ((1.5 * viewH * metresPerPixel(zoom, lat)) / 1000) * Math.cos(pitch * RAD);
  }

  /// A slow unevenness, -1..1: nothing that flies holds perfectly still.
  function drift(x: number): number {
    return 0.6 * Math.sin(x * 6.283) + 0.4 * Math.sin(x * 15.71 + 1.3);
  }

  /// Which legs of the film have cloud: the long ones, where the camera
  /// climbs high enough to be above it. It rises through the layer,
  /// travels over it, and comes down through it to land.
  function cloudsFor(p: Plan) {
    legAir = p.legs.map((leg, k) => {
      const climb = p.zoom - leg.low;
      const chance = (Math.sin(k * 12.9898 + p.legs.length * 4.1) * 43758.5453) % 1;
      const luck = Math.abs(chance);
      if (climb < 1.9 || (!leg.flying && luck < 0.22)) return { zoom: 0, lat: 0, cover: 0 };
      return {
        zoom: leg.low + 1.2,
        lat: frameAt(p, (leg.t0 + leg.t1) / 2).lat,
        cover: Math.min(0.62, 0.3 + 0.26 * luck + (leg.flying ? 0.1 : 0)),
      };
    });
  }

  /// Put the camera at `cam`, and the air round it to match.
  function draw(cam: Cam, frame: Frame | null, depth: number, dt: number, cut: boolean) {
    if (!map || !plan) return;
    const moving = phase === "playing" && !cut;
    const m = frame ? frame.moment : -1;

    // Room for the photo while a moment is up (and a little before it
    // lands); the horizon higher on the screen while flying.
    // (Only for a place it lands at: passing, it keeps its line.)
    const next = frame && m < 0 && mode === "film" ? plan.frames[Math.min(plan.frames.length - 1, Math.floor((t + 0.7) * plan.fps))].moment : m;
    const wantPad = viewW >= 900 && next >= 0 && plan.holds[next]?.kind === "stay" ? 1 : 0;
    const wantLift = mode === "film" ? 1 : mode === "rest" ? 0 : smooth((depth - 0.55) / 0.45);
    if (cut || dt <= 0) { padK = wantPad; liftK = wantLift; } else {
      padK += (wantPad - padK) * (1 - Math.exp(-dt * 2.4));
      liftK += (wantLift - liftK) * (1 - Math.exp(-dt * 3));
    }
    const padRight = Math.min(540, viewW * 0.4) * padK;
    const padTop = viewH * 0.17 * liftK;

    // How it is moving, from where it was a frame ago.
    const size = sizeOf(cam);
    if (cut || dt <= 0 || !prev) {
      speedKm = 0;
      fallRate = 0;
      yawRate = 0;
      alongK = 1;
      acrossK = 0;
    } else {
      const k = 1 - Math.exp(-dt * 9);
      speedKm += (kmBetween([prev.lon, prev.lat], [cam.lon, cam.lat]) / dt - speedKm) * k;
      fallRate += ((size - sizeOf(prev)) / dt - fallRate) * k;
      yawRate += (turn(prev.bearing, cam.bearing) / dt - yawRate) * k;
      // Which way it is going, against which way it faces: it need not
      // face the bend it is in, and the air goes by the way it travels.
      const east = (cam.lon - prev.lon) * Math.cos(cam.lat * RAD);
      const north = cam.lat - prev.lat;
      if (Math.abs(east) + Math.abs(north) > 1e-9) {
        const off = turn(cam.bearing, Math.atan2(east, north) / RAD) * RAD;
        alongK += (Math.cos(off) - alongK) * k;
        acrossK += (Math.sin(off) - acrossK) * k;
      }
    }
    prev = cam;
    const mpp = metresPerPixel(cam.zoom, cam.lat);
    const flow = (speedKm * 1000) / mpp / viewH;
    const space = 1 - smooth((cam.zoom - 4.2) / 2);
    const height = heightKm(cam.zoom, cam.lat, cam.pitch);

    // Cloud.
    let decks: Deck[] = [];
    let inCloud = 0;
    if (!reduceMotion && moving) {
      if (mode === "opening" && descent) {
        // Cloud to fall through, when it comes down from high enough to be above it.
        const land = heightKm(descent.low.zoom, descent.low.lat, descent.low.pitch);
        const top = heightKm(descent.top.zoom, descent.top.lat, descent.top.pitch);
        const seen = smooth(descent.t / 1.4);
        if (top > land * 11) decks.push({ height: land * 5.2, cover: 0.56 * seen });
        if (top > land * 57) decks.push({ height: land * 26, cover: 0.42 * seen });
      } else if (mode === "film") {
        while (curLeg + 1 < plan.legs.length && plan.legs[curLeg + 1].t0 <= t) curLeg++;
        while (curLeg > 0 && plan.legs[curLeg].t0 > t) curLeg--;
        const leg = plan.legs[curLeg];
        const air = legAir[curLeg];
        if (leg && air && air.cover > 0 && t >= leg.t0 && t <= leg.t1) {
          const edge = Math.max(0.4, (leg.t1 - leg.t0) * 0.14);
          const env = smooth((t - leg.t0) / edge) * smooth((leg.t1 - t) / edge);
          decks = [{ height: heightKm(air.zoom, air.lat, 66), cover: air.cover * env }];
        }
      }
      for (const d of decks) inCloud = Math.max(inCloud, d.cover * Math.exp(-Math.abs(height - d.height) / (0.16 * d.height)));
    }

    // The light of the hour: over the land in the film, plain day elsewhere.
    let wantNight = 0;
    let wantGold = 0;
    let morning = true;
    if (mode === "film" || mode === "opening") {
      const f = frame ?? plan.frames[0];
      const l = lightAt(f.lat, f.ms);
      const near = mode === "opening" ? smooth((depth - 0.5) / 0.5) : 1;
      wantNight = l.night * near;
      wantGold = l.golden * near;
      morning = l.morning;
    }
    if (cut || dt <= 0) { night = wantNight; golden = wantGold; } else {
      const k = 1 - Math.exp(-dt * 1.6);
      night += (wantNight - night) * k;
      golden += (wantGold - golden) * k;
    }
    // (In the air, the light is the dot on the flight's line.)
    const wantGlow = mode === "film" && m < 0 && moving && !frame?.flying ? 1 : 0;
    glow = cut || dt <= 0 ? wantGlow : glow + (wantGlow - glow) * (1 - Math.exp(-dt * 3.5));

    // A little life in the hand holding the camera; rougher in cloud.
    let { bearing, pitch, roll } = cam;
    if (!reduceMotion && moving && mode !== "outro") {
      const pace = Math.min(1, flow / 0.4);
      const sway = (0.3 + 0.7 * pace) * (1 - space);
      const rough = (0.25 * pace * pace + 1.1 * inCloud) * (1 - space);
      bearing += 0.3 * sway * drift(clock * 0.11);
      pitch += 0.28 * sway * drift(clock * 0.09 + 0.4) + 0.22 * rough * drift(clock * 1.3 + 0.2);
      roll += 0.5 * sway * drift(clock * 0.07 + 0.7) + 0.7 * rough * drift(clock * 0.95);
    }
    theirs = false;
    map.jumpTo({
      center: [cam.lon, cam.lat],
      zoom: cam.zoom,
      bearing,
      pitch: Math.max(0, Math.min(79, pitch)),
      roll,
      padding: { top: padTop, bottom: 0, left: 0, right: padRight },
    });

    if (fx) {
      const a = fx.air;
      a.pitch = pitch;
      a.roll = roll;
      a.bearing = bearing;
      a.cx = -padRight / viewW;
      a.cy = -padTop / viewH;
      a.height = height;
      a.speed = moving ? speedKm : 0;
      a.flow = moving ? flow * alongK : 0;
      a.side = moving ? flow * acrossK : 0;
      a.fall = moving ? fallRate : 0;
      a.yaw = moving ? yawRate : 0;
      a.wind = reduceMotion || !moving ? 0 : 1 - space;
      a.night = night;
      a.golden = golden;
      a.morning = morning;
      a.decks = decks;
      a.vignette = mode === "rest" ? 0.4 : 0.62 - 0.3 * space;
      a.grain = reduceMotion ? 0 : 0.55 * (1 - space);
      a.glow = glow * 0.9;
    }

    // The few things the page shows, only when they change.
    if (mode === "film" && frame) {
      if (m !== holdIdx) onMoment(m, holdIdx);
      let d = chapterIdx;
      while (d + 1 < plan.days.length && plan.days[d + 1].t <= t + 1e-6) d++;
      while (d > 0 && plan.days[d].t > t + 1e-6) d--;
      if (d !== chapterIdx) {
        chapterIdx = d;
        if (moving) showDay(d);
      }
      if (frame.flying !== flying) flying = frame.flying;
    }

    const now = performance.now();
    if (mode === "film" && frame && (cut || now - lastTrail > 66)) {
      lastTrail = now;
      trail?.to(frame.s);
    }
    if (moving && now - lastSound > 110) {
      lastSound = now;
      sound?.update({
        flow, fall: fallRate, space, cloud: inCloud, height: frame?.alt ?? null, night,
        flying: frame?.flying ?? false, holding: m >= 0, lean: -roll / 12,
      });
    }
    if (moving && now - lastPrefetch > 600) {
      lastPrefetch = now;
      prefetchAhead();
    }
    if (cut || (!immersed && now - lastUi > 200)) {
      lastUi = now;
      shownT = t;
    }
  }

  /// The film where it is, without moving: after a seek, or a change of plan.
  function still() {
    if (!map || !plan) return;
    const f = frameAt(plan, t);
    draw(filmCam(f), f, 1, 0, true);
    map.triggerRepaint();
  }

  /// The air at rest: no wind, no cloud; the light stays.
  function calm() {
    if (!fx) return;
    const a = fx.air;
    a.wind = 0;
    a.flow = 0;
    a.side = 0;
    a.fall = 0;
    a.yaw = 0;
    a.speed = 0;
    a.decks = [];
    a.glow = 0;
    if (mode === "rest") { a.night = 0; a.golden = 0; a.vignette = 0.4; a.grain = 0; a.cx = 0; a.cy = 0; }
    map?.triggerRepaint();
  }

  // Graphics that can't keep up: fewer pixels first, then a flat map,
  // rather than a stutter. Judged by how many frames run late, not by
  // the odd long one (imagery arriving, a photo being read).
  let watched = 0;
  let late = 0;
  let worst = 0;
  let strikes = 0;
  function govern(dt: number) {
    if (dt <= 0 || document.hidden || !map) return;
    watched++;
    if (dt > 0.021) late++;
    worst += dt;
    if (watched < 150) return;
    const share = late / watched;
    const each = (worst / watched) * 1000;
    watched = 0;
    late = 0;
    worst = 0;
    if (share < 0.4) { strikes = 0; return; }
    if (++strikes < 2) return;
    strikes = 0;
    if (!ratioDue && ratioStep < RATIOS.length - 1) {
      // Not here and now: every surface the map draws to is made again
      // for it, and mid-flight, already behind, is the worst time to ask
      // that of the graphics. At the next place it stops, or on pause.
      ratioStep++;
      ratioDue = true;
    } else if (each > 110 && threeD) {
      threeD = false;
      setTerrain(map, false);
      replan();
      note = "3D was too slow on this computer, so the map is flat. The 3D button turns it back on.";
    }
  }

  function step(now: number) {
    raf = 0;
    if (destroyed || !map || !plan) return;
    const dt = lastNow ? Math.min(0.1, (now - lastNow) / 1000) : 0;
    lastNow = now;
    govern(dt);
    clock += dt;

    let target: Cam;
    let frame: Frame | null = null;
    let depth = 1;
    const easing = blend != null;
    if (mode === "opening" && descent) {
      descent.t += dt;
      const p = approachPose(descent.top, descent.low, descent.t / descent.dur);
      depth = p.depth;
      target = { lon: p.lon, lat: p.lat, zoom: p.zoom, bearing: p.bearing, pitch: p.pitch, roll: 0 };
      if (!originShown && descent.t > descent.dur - 1.7) showOrigin();
    } else if (mode === "outro" && descent) {
      // Back up the way it came down; then, the whole way in view, a
      // slow turn to look back over it.
      descent.t += dt;
      const p = approachPose(descent.top, descent.low, 1 - descent.t / descent.dur);
      depth = p.depth;
      const after = Math.max(0, descent.t - descent.dur);
      const turned = 0.9 * (after - 3 * (1 - Math.exp(-after / 3)));
      target = { lon: p.lon, lat: p.lat, zoom: p.zoom, bearing: (p.bearing + turned + 360) % 360, pitch: p.pitch, roll: 0 };
    } else {
      if (!easing) t = Math.min(plan.duration, t + dt);
      frame = frameAt(plan, t);
      target = filmCam(frame);
      if (ratioDue && frame.moment >= 0 && plan.holds[frame.moment]?.kind === "stay") fewerPixels();
    }
    let cam = target;
    if (blend) {
      blend.k = Math.min(1, blend.k + dt / blend.dur);
      if (blend.far) {
        // From well above or below: the same one move as the way in.
        const p = approachPose(blend.from, target, blend.k);
        cam = { lon: p.lon, lat: p.lat, zoom: p.zoom, bearing: p.bearing, pitch: p.pitch, roll: blend.from.roll + (target.roll - blend.from.roll) * smooth(blend.k) };
      } else cam = mixCam(blend.from, target, smooth(blend.k));
      if (blend.k >= 1) blend = null;
    }
    draw(cam, frame, depth, dt, false);

    if (mode === "opening" && descent && descent.t >= descent.dur) {
      mode = "film";
      t = 0;
    } else if (mode === "film" && t >= plan.duration && phase === "playing") {
      finish();
    } else if (mode === "outro" && descent && descent.t > descent.dur + 32) {
      mode = "rest";
      calm();
      return;
    }
    if (phase === "playing" || mode === "outro") raf = requestAnimationFrame(step);
  }

  function startLoop() {
    lastNow = 0;
    if (!raf) raf = requestAnimationFrame(step);
  }

  function stopLoop() {
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
  }

  // ---------- playing ----------

  function play() {
    if (!plan || !map) return;
    map.stop();
    const fromStart = phase === "intro" || phase === "end" || t >= plan.duration;
    phase = "playing";
    drawer = false;
    finale = false;
    if (note?.startsWith("The graphics")) note = null;
    if (soundOn) { sound ??= new JourneySound(); sound.start(); }
    if (fromStart) {
      t = 0;
      shownT = 0;
      curLeg = 0;
      holdIdx = -1;
      chapterIdx = 0;
      pile = [];
      pileScene = -1;
      lastPlace = null;
      originShown = false;
      placeTitle = null;
      dayCard = null;
      dropPin();
      trail?.to(0);
      prev = null;
    }
    if (fromStart && !reduceMotion) {
      // One move, from where the view is (the whole journey) down to
      // where it starts: as long as that is far.
      mode = "opening";
      const top = { ...camNow(), roll: 0 };
      const low = filmCam(plan.frames[0]);
      descent = { top, low, t: 0, dur: approachSeconds(top, low) };
      blend = null;
      immersed = true;
      clearTimeout(idleTimer);
      later(300, () => sound?.opening());
    } else if (reduceMotion) {
      mode = "film";
      blend = null;
      still();
      wake();
    } else {
      if (mode !== "opening") mode = "film";
      blend = wayBack(camNow(), mode === "opening" && descent ? approachPose(descent.top, descent.low, descent.t / descent.dur) : filmCam(frameAt(plan, t)));
      wake();
    }
    startLoop();
  }

  /// From wherever the map was left, back to where the film is: one
  /// move, as long as that is far (a nudge is a moment; from across the
  /// country, a flight down like the opening's).
  function wayBack(from: Cam, to: Pose): NonNullable<typeof blend> {
    const deep = Math.abs(sizeOf(to) - sizeOf(from));
    const wide = Math.min(from.zoom, to.zoom);
    const screens = (kmBetween([from.lon, from.lat], [to.lon, to.lat]) * 1000) / metresPerPixel(wide, to.lat) / Math.max(400, viewH);
    const swing = Math.abs(turn(from.bearing, to.bearing)) / 90;
    const dur = Math.min(8, Math.max(1.1, 0.6 + 0.75 * deep + 0.9 * Math.min(3, screens) + 1.5 * swing));
    return { from, k: 0, dur, far: deep > 0.7 };
  }

  function fewerPixels() {
    if (!ratioDue || !map) return;
    ratioDue = false;
    map.setPixelRatio(RATIOS[ratioStep]);
  }

  function pause() {
    if (phase !== "playing") return;
    fewerPixels();
    phase = "paused";
    immersed = false;
    sound?.pause();
    stopLoop();
    blend = null;
    shownT = t;
    calm();
  }

  function finish() {
    if (!plan || !map) return;
    phase = "end";
    immersed = false;
    clearTimeout(idleTimer);
    trail?.to(Infinity);
    pile = [];
    holdIdx = -1;
    dropPin();
    shownT = plan.duration;
    sound?.ending();
    later(5200, () => { if (phase === "end") sound?.pause(); });
    const cam = overviewCam();
    if (reduceMotion || !cam) {
      stopLoop();
      mode = "rest";
      calm();
      overview(true);
      return;
    }
    // Up, to look back over all of it.
    mode = "outro";
    const low = { ...camNow(), roll: 0 };
    descent = { top: cam, low, t: 0, dur: approachSeconds(cam, low) };
    blend = null;
    finale = true;
    later(Math.max(3600, descent.dur * 1000 - 600), () => { finale = false; });
    calm();
  }

  function seek(to: number) {
    if (!plan) return;
    t = Math.max(0, Math.min(plan.duration, to));
    if (phase === "intro" || phase === "end") { phase = "paused"; finale = false; }
    mode = "film";
    blend = null;
    map?.stop();
    if (phase !== "playing") stopLoop();
    still();
    calm();
  }

  function nextMoment(dir: 1 | -1) {
    if (!plan) return;
    const holds = plan.holds;
    const at = mode === "opening" ? -1 : t;
    const k = dir > 0 ? holds.findIndex((h) => h.t0 > at + 0.05) : holds.findLastIndex((h) => h.t0 < at - 0.3);
    if (k < 0) return;
    pause();
    seek(holds[k].t0 + 0.01);
  }

  function toggleSound() {
    soundOn = !soundOn;
    store("smriti:journey-sound", soundOn ? "on" : "off");
    if (soundOn && phase === "playing") { sound ??= new JourneySound(); sound.start(); }
    if (!soundOn) sound?.pause();
  }

  async function toggleFullscreen() {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await document.documentElement.requestFullscreen();
    } catch {}
  }

  /// The controls step aside while the film plays, and come back on any
  /// movement of the mouse.
  function wake() {
    if (immersed) { immersed = false; shownT = t; }
    clearTimeout(idleTimer);
    if (phase === "playing") idleTimer = window.setTimeout(() => { if (phase === "playing" && !drawer) immersed = true; }, 2800);
  }

  function onKey(e: KeyboardEvent) {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
    if (e.key === " ") {
      e.preventDefault();
      if (phase === "playing") pause(); else play();
    } else if (e.key === "ArrowRight") { e.preventDefault(); nextMoment(1); }
    else if (e.key === "ArrowLeft") { e.preventDefault(); nextMoment(-1); }
    else if (e.key === "f" || e.key === "F") { void toggleFullscreen(); }
    else if (e.key === "m" || e.key === "M") { toggleSound(); }
    else if (e.key === "Escape" && drawer) drawer = false;
    if (e.key !== "Escape") wake();
  }

  // ---------- titles and photos over the film ----------

  let originShown = false;

  /// "55 km from Ukhimath" → lead "55 km from", place "Ukhimath".
  function placeParts(name: string): { lead: string | null; place: string } {
    const m = name.match(/^(near|beyond|\d[\d,.]* km from) (.+)$/);
    return m ? { lead: m[1], place: m[2] } : { lead: null, place: name };
  }

  function timeOfDay(taken: string): string {
    return new Date(clockMs(taken)).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  }

  function title(lead: string | null, place: string, meta: string, ms = 4600) {
    const key = ++printSeq;
    placeTitle = { key, lead, place, meta };
    later(ms, () => { if (placeTitle?.key === key) placeTitle = null; });
  }

  /// Where it all starts from, as the ground comes up.
  function showOrigin() {
    originShown = true;
    if (!journey) return;
    const home = journey.stops[0]?.role === "home";
    const name = journey.origin_name ?? (home ? journey.stops[0]?.name : null) ?? null;
    if (!name) return;
    const parts = placeParts(name);
    const date = new Date(journey.start.slice(0, 10) + "T12:00:00").toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long", year: "numeric" });
    lastPlace = parts.place;
    title(home ? "setting out from" : parts.lead, parts.place, date, 4200);
  }

  function showDay(d: number) {
    const c = journey?.chapters[d];
    if (!c || d === 0) return;
    const date = new Date(c.date + "T12:00:00").toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" });
    const card = { day: c.day, date, label: c.label };
    dayCard = card;
    later(3400, () => { if (dayCard === card) dayCard = null; });
  }

  /// The film has come to a moment (`k`), or left one (`k` -1).
  function onMoment(k: number, was: number) {
    if (!plan || !journey) return;
    holdIdx = k;
    if (k < 0) {
      dropPin();
      // Leaving the spot: the photos go with it (unless the next is here too).
      const here = plan.holds[was];
      const next = plan.holds[was + 1];
      if (!here || !next || next.scene !== here.scene || phase !== "playing") pile = [];
      return;
    }
    const h = plan.holds[k];
    const p = journey.photos[h.photo];
    if (!h || !p) return;
    if (phase === "playing") sound?.moment(k);
    // Photos taken in one spot land one on another, like prints on a table.
    const same = pile.length > 0 && pileScene === h.scene;
    const pass = h.kind === "pass";
    const print: Print = {
      key: ++printSeq,
      photo: h.photo,
      tilt: (k % 2 === 0 ? -1 : 1) * (0.8 + ((k * 7) % 5) * 0.3) * (pass ? 1.6 : 1),
      dx: same ? (((k * 13) % 5) - 2) * 10 : 0,
      // A photo taken in passing is smaller, and up out of the way ahead.
      dy: pass ? -Math.round(viewH * 0.13) : same ? (((k * 7) % 5) - 2) * 8 : 0,
      hold: h.t1 - h.t0,
      pass,
      place: null,
      hour: null,
    };
    const name = p.stop != null ? journey.stops[p.stop]?.name ?? null : null;
    // The hour, only where it says something: the day's first photo, and
    // the ones taken as the light came or went, or after dark. (The day
    // and the date are the day card's to say.)
    const before = k > 0 ? journey.photos[plan.holds[k - 1].photo] : null;
    const light = lightAt(p.lat, clockMs(p.taken));
    const sky = light.night > 0.6 ? "after dark" : light.golden > 0.55 ? (light.morning ? "first light" : "last light") : null;
    const hour = [sky, !before || before.day !== p.day ? timeOfDay(p.taken) : null].filter(Boolean).join("  ·  ") || null;
    print.place = name;
    print.hour = hour ?? (name ? null : timeOfDay(p.taken));
    pile = same ? [...pile.slice(-2), print] : [print];
    pileScene = h.scene;
    pinAt(h.photo);
    preloadFull(h.t0);
    if (!name) return;
    const parts = placeParts(name);
    if (parts.place === lastPlace) return;
    lastPlace = parts.place;
    const meta = [p.alt != null && hasHeights ? `${Math.round(p.alt).toLocaleString()} m` : null, hour].filter(Boolean).join("  ·  ");
    title(parts.lead, parts.place, meta);
  }

  /// The moment on screen: its photo, ringed, on the spot.
  function pinAt(index: number) {
    const p = photos[index];
    if (!p || !plan) return;
    pinSrc = photoSrc(p);
    pinAtLngLat = onRoute(index);
    placePin();
  }

  /// Where a photo is on the line: the camera follows the line, and the
  /// photo shows there (a phone's fix can be off it by a field or two).
  function onRoute(index: number): [number, number] {
    const s = plan?.photoS[index];
    return plan && s != null ? routeBetween(plan, s, s)[0] : [photos[index].lon, photos[index].lat];
  }

  function pinFeatures(j: Journey) {
    return {
      type: "FeatureCollection" as const,
      features: (plan?.holds ?? []).map((h, k) => ({
        type: "Feature" as const,
        properties: { k, icon: `pin-${j.photos[h.photo].photo_id}` },
        geometry: { type: "Point" as const, coordinates: onRoute(h.photo) },
      })),
    };
  }

  function dropPin() {
    pinAtLngLat = null;
    if (pinEl) pinEl.style.visibility = "hidden";
  }

  /// Keep it over its place as the camera moves.
  function placePin() {
    const el = pinEl;
    if (!el || !map || !pinAtLngLat) return;
    const at = map.project(pinAtLngLat);
    el.style.transform = `translate3d(${(at.x - 29).toFixed(1)}px, ${(at.y - 29).toFixed(1)}px, 0)`;
    el.style.visibility = "visible";
  }

  /// The photo itself, in place of its thumbnail. It is read and scaled
  /// to the size it will be shown at away from the page's own thread, a
  /// couple of moments ahead: a camera's full picture (tens of millions of
  /// pixels) handed straight to the page stalls the film for a third of a
  /// second while it is unpacked.
  const fullLoading = new Set<number>();
  async function loadFull(index: number) {
    const p = photos[index];
    if (!p || p.is_video || full[p.photo_id] || fullLoading.has(p.photo_id)) return;
    fullLoading.add(p.photo_id);
    try {
      const r = await library.resolvePath(p.photo_id, true);
      const res = await fetch(convertFileSrc(r.absolute_path));
      if (!res.ok) return;
      const bitmap = await createImageBitmap(await res.blob(), { resizeWidth: 1100, resizeQuality: "medium" });
      if (destroyed) { bitmap.close(); return; }
      const next = { ...full, [p.photo_id]: { bitmap, ratio: bitmap.width / Math.max(1, bitmap.height) } };
      // Keep the last few; let the rest go.
      const showing = new Set(pile.map((x) => photos[x.photo]?.photo_id));
      const keys = Object.keys(next).map(Number);
      for (const key of keys.slice(0, Math.max(0, keys.length - 8))) {
        if (showing.has(key) || key === p.photo_id) continue;
        next[key].bitmap.close();
        delete next[key];
      }
      full = next;
    } catch {
      // A format the webview can't read: the thumbnail stays.
    } finally {
      fullLoading.delete(p.photo_id);
    }
  }

  /// Draw a scaled photo into its place in the print.
  function developed(canvas: HTMLCanvasElement, bitmap: ImageBitmap) {
    const paint = (b: ImageBitmap) => {
      try {
        canvas.width = b.width;
        canvas.height = b.height;
        canvas.getContext("2d")?.drawImage(b, 0, 0);
      } catch {}
    };
    paint(bitmap);
    return { update: paint };
  }

  function preloadFull(fromT: number) {
    if (!plan) return;
    const next = plan.holds.filter((h) => h.t1 >= fromT).slice(0, 3);
    next.forEach((h) => void loadFull(h.photo));
  }

  function photoSrc(p: JourneyPhoto): string | null {
    return thumbUrl(libraryStore.driveRoot, thumbs[p.photo_id] ?? p.thumbnail_path);
  }

  function photoRatio(p: JourneyPhoto): number {
    const r = full[p.photo_id]?.ratio ?? (p.width && p.height ? p.width / p.height : 1.5);
    return Math.min(2.4, Math.max(0.5, r));
  }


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
  const STRIP_H = 52;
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
      topX: (top / Math.max(1, samples.length - 1)) * STRIP_W,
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

  function clockLabel(s: number) {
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
<svelte:document onfullscreenchange={() => (fullscreen = !!document.fullscreenElement)} />

<div
  class="stage"
  class:immersed
  class:space={inSpace}
  class:film={phase === "playing"}
  role="presentation"
  onpointermove={wake}
>
  <canvas class="stars" bind:this={stars} aria-hidden="true"></canvas>
  <div class="map" bind:this={container}></div>

  <div class="now-pin" bind:this={pinEl} aria-hidden="true">{#if pinSrc}<img src={pinSrc} alt="" />{/if}</div>

  <div class="letterbox top"></div>
  <div class="letterbox bottom"></div>

  <a class="back chrome" href="#/journeys"><ChevronLeft size={15} strokeWidth={2.2} /> Journeys</a>

  <div class="tools chrome">
    <div class="seg" role="group" aria-label="Map style">
      <button class:on={base === "satellite"} onclick={() => setBase("satellite")}>Satellite</button>
      <button class:on={base === "map"} onclick={() => setBase("map")}>Map</button>
    </div>
    <button class="tool" class:on={threeD} onclick={toggle3D} aria-pressed={threeD} title={threeD ? "Flat map" : "Show the land in 3D"}>
      <Mountain size={15} strokeWidth={2} /> 3D
    </button>
    <button class="tool" class:on={roadsOn} class:busy={roadBusy} onclick={toggleRoads} aria-pressed={roadsOn}
      title="Follow the roads: asks the OpenStreetMap route service the way between the towns passed">
      <RouteIcon size={15} strokeWidth={2} /> Roads
    </button>
    <button class="tool icon" onclick={toggleSound} aria-pressed={soundOn} aria-label={soundOn ? "Sound off" : "Sound on"} title={soundOn ? "Sound off (M)" : "Sound on (M)"}>
      {#if soundOn}<Volume2 size={15} strokeWidth={2} />{:else}<VolumeX size={15} strokeWidth={2} />{/if}
    </button>
    <button class="tool icon" onclick={toggleFullscreen} aria-label={fullscreen ? "Leave full screen" : "Full screen"} title={fullscreen ? "Leave full screen (F)" : "Full screen (F)"}>
      {#if fullscreen}<Minimize2 size={15} strokeWidth={2} />{:else}<Maximize2 size={15} strokeWidth={2} />{/if}
    </button>
    <button class="tool" onclick={() => { pause(); drawer = !drawer; }} title="Every photo of the journey, day by day">
      <Images size={15} strokeWidth={2} /> Photos
    </button>
  </div>

  {#if error}<p class="error-card">{error}</p>{/if}
  {#if note}<p class="note chrome" role="status">{note}</p>{/if}

  {#if finale}
    <div class="opening finale" aria-hidden="true" out:fade={{ duration: 900 }}><h2>{endLine}</h2></div>
  {/if}

  {#if dayCard}
    {#key dayCard.day}
      <div class="daycard" aria-live="polite">
        <span class="d-num">Day {dayCard.day}</span>
        <span class="d-rule"></span>
        <span class="d-date">{dayCard.date}</span>
        {#if dayCard.label}<span class="d-label">{dayCard.label}</span>{/if}
      </div>
    {/key}
  {/if}

  {#if flying && phase === "playing" && !dayCard}
    <div class="aloft" transition:fade={{ duration: 600 }}><Plane size={12} strokeWidth={2.2} /> In the air</div>
  {/if}

  {#if placeTitle && playingish}
    {#key placeTitle.key}
      <div class="place-title">
        {#if placeTitle.lead}<span class="p-lead">{placeTitle.lead}</span>{/if}
        <span class="p-name">{placeTitle.place}</span>
        {#if placeTitle.meta}<span class="p-meta">{placeTitle.meta}</span>{/if}
      </div>
    {/key}
  {/if}

  {#if journey && overviewing}
    {@const j = journey}
    <section class="cover" class:end={phase === "end"} out:fade={{ duration: 800 }}>
      <div class="cover-in">
        <p class="eyebrow">{journeyDates(j.start, j.end)}</p>
        <h1>{j.title}</h1>
        {#if phase === "end"}<p class="end-line">{endLine}</p>{/if}
        <dl class="facts">
          <div><dt>Days</dt><dd>{j.stats.days}</dd></div>
          <div><dt>Travelled</dt><dd>{distanceLabel(j.stats.km)}</dd></div>
          {#if j.stats.places > 1}<div><dt>Places</dt><dd>{j.stats.places}</dd></div>{/if}
          {#if highest}<div><dt>Highest</dt><dd>{highest}</dd></div>{/if}
          {#if j.stats.flights > 0}<div><dt><Plane size={11} strokeWidth={2.2} /> Flights</dt><dd>{j.stats.flights}</dd></div>{/if}
        </dl>
        {#if named.length > 0}
          <p class="with">
            {#if faces.length > 0}
              <span class="faces">{#each faces as f (f.url)}<img src={f.url} alt="" />{/each}</span>
            {/if}
            <span>With {named.join(", ")}</span>
          </p>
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
            <span class="hint">{countOf(plan?.holds.length ?? 0, "moment")} · {clockLabel(plan?.duration ?? 0)}{#if soundOn}{" "}· with sound{/if}</span>
          {/if}
        </div>
      </div>
    </section>
  {/if}

  {#if playingish && journey}
    <div class="prints">
      {#each pile as pr (pr.key)}
        {@const p = journey.photos[pr.photo]}
        {#if p}
          <figure class="print" class:pass={pr.pass} style="--tilt: {pr.tilt}deg; --dx: {pr.dx}px; --dy: {pr.dy}px; --hold: {pr.hold}s; --ar: {photoRatio(p)}" out:fade={{ duration: 520 }}>
            <button class="photo" onclick={() => openPhoto(p)} title="Open this photo">
              {#if full[p.photo_id]}
                <canvas use:developed={full[p.photo_id].bitmap}></canvas>
              {:else if photoSrc(p)}
                <img src={photoSrc(p)} alt="" />
              {/if}
            </button>
            <figcaption>
              {#if pr.place}<span class="where-taken">{pr.place}</span>{/if}
              {#if pr.hour}<span class="hour">{pr.hour}</span>{/if}
              {#if p.approximate}<span class="approx">place estimated</span>{/if}
            </figcaption>
          </figure>
        {/if}
      {/each}
    </div>
  {/if}

  {#if plan && journey}
    <div class="bar chrome" class:quiet={phase === "intro"}>
      <button class="pp" onclick={() => (phase === "playing" ? pause() : play())} aria-label={phase === "playing" ? "Pause" : "Relive"}>
        {#if phase === "playing"}<Pause size={17} strokeWidth={2.4} />{:else}<Play size={17} strokeWidth={2.4} />{/if}
      </button>
      <div class="where">
        <span class="b-day">{#if flying && playingish}<Plane size={11} strokeWidth={2.2} /> In the air{:else}{chapter ? `Day ${chapter.day}` : ""}{/if}</span>
        <span class="b-label">{chapter?.label ?? journey.title}</span>
      </div>
      <div class="strip" role="slider" tabindex="0" aria-label="Along the journey" aria-valuemin={0} aria-valuemax={Math.round(plan.duration)} aria-valuenow={Math.round(shownT)}
        onpointerdown={stripDown} onpointermove={stripMove} onpointerup={stripUp} onpointercancel={stripUp}>
        {#if strip}
          <svg viewBox="0 0 {STRIP_W} {STRIP_H}" preserveAspectRatio="none" aria-hidden="true">
            <defs>
              <linearGradient id="strip-fill" x1="0" x2="0" y1="0" y2="1">
                <stop offset="0" stop-color="#9eb3d4" stop-opacity="0.35" />
                <stop offset="1" stop-color="#9eb3d4" stop-opacity="0.02" />
              </linearGradient>
            </defs>
            <path d={strip.area} class="area" />
            <path d={strip.line} class="line" vector-effect="non-scaling-stroke" />
          </svg>
          <svg class="done" viewBox="0 0 {STRIP_W} {STRIP_H}" preserveAspectRatio="none" aria-hidden="true"
            style="clip-path: inset(0 {100 - (shownT / Math.max(0.001, plan.duration)) * 100}% 0 0)">
            <path d={strip.area} class="area-done" />
            <path d={strip.line} class="line-done" vector-effect="non-scaling-stroke" />
          </svg>
          {#if highest}<span class="peak" style="left: {(strip.topX / STRIP_W) * 100}%">▲ {highest}</span>{/if}
        {/if}
        {#each plan.days as d (d.day)}
          <span class="tick" style="left: {(d.t / plan.duration) * 100}%"><span>{d.day}</span></span>
        {/each}
        {#each plan.holds as h (h.moment)}
          <span class="dot" class:on={holdIdx === h.moment} style="left: {(h.t0 / plan.duration) * 100}%"></span>
        {/each}
        <span class="head" style="left: {(shownT / plan.duration) * 100}%"></span>
      </div>
      <span class="odo">
        <span class="km">{distanceLabel(travelled)}</span>
        <span class="clock">{clockLabel(shownT)} / {clockLabel(plan.duration)}</span>
      </span>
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
            <h3><span>Day {c.day}</span>{#if c.label} {c.label}{/if}</h3>
            <div class="grid">
              {#each photos.slice(c.first_photo, c.first_photo + c.photo_count) as p (p.photo_id)}
                {@const src = photoSrc(p)}
                <a class="cell" class:approximate={p.approximate} href="#/photo?id={p.photo_id}"
                  onclick={() => browseContext.set(`journey:${id}`, photos.map((x) => x.photo_id))}
                  use:thumbnailOnVisible={{ id: p.photo_id, thumbnailPath: p.thumbnail_path, mediaType: p.is_video ? "video" : "photo", onReady: (path) => (thumbs[p.photo_id] = path) }}>
                  {#if src}<img {src} alt="" loading="lazy" />{/if}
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
  /* The journey is a film: always in Smriti's night palette, whatever the
     app's theme, so the land carries the colour. Nothing here blurs or
     blends what is behind it: over a moving map that is redone every
     frame. The light, the dark edge and the grain are drawn by the map. */
  .stage {
    --j-ink: #e7eaf0;
    --j-soft: #aeb3bf;
    --j-muted: #80858f;
    --j-accent: #9eb3d4;
    --j-glass: rgba(13, 14, 19, 0.8);
    --j-line: rgba(231, 234, 240, 0.1);
    --j-ease: cubic-bezier(0.16, 1, 0.3, 1);
    --j-bars: 5.5vh;
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    background: #04050a;
    color: var(--j-ink);
    font-family: var(--font-body);
  }
  .map { position: absolute; inset: 0; }
  .stars { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; transition: opacity 1.2s ease; }
  .stage.space .stars { opacity: 1; }

  .letterbox, .opening, .daycard, .place-title, .aloft { position: absolute; pointer-events: none; }
  .letterbox {
    left: 0;
    right: 0;
    z-index: 3;
    height: var(--j-bars);
    background: #04050a;
    transition: transform 1.4s var(--j-ease);
  }
  .letterbox.top { top: 0; transform: translateY(-101%); }
  .letterbox.bottom { bottom: 0; transform: translateY(101%); }
  .stage.immersed .letterbox { transform: none; }

  .chrome { transition: opacity 0.7s var(--j-ease), transform 0.7s var(--j-ease), visibility 0s linear 0s; }
  .stage.immersed .chrome { opacity: 0; visibility: hidden; pointer-events: none; transition: opacity 0.7s var(--j-ease), transform 0.7s var(--j-ease), visibility 0s linear 0.7s; }
  .stage.immersed .tools, .stage.immersed .back { transform: translateY(-10px); }
  .stage.immersed .bar { transform: translateY(14px); }
  .stage.immersed { cursor: none; }

  .back, .tools, .cover, .bar, .note, .error-card, .drawer, .prints { position: absolute; z-index: 4; }
  .back, .seg, .tool, .note, .error-card, .bar {
    background: var(--j-glass);
    border: 1px solid var(--j-line);
    box-shadow: 0 10px 34px rgba(0, 0, 0, 0.35);
  }
  .back {
    top: 16px;
    left: 16px;
    z-index: 5;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 6px 13px 6px 9px;
    border-radius: 999px;
    color: var(--j-ink);
    font-size: 0.82rem;
    text-decoration: none;
  }
  .back:hover { color: #fff; }
  .tools { top: 16px; right: 16px; z-index: 5; display: flex; gap: 8px; }
  .seg { display: flex; padding: 3px; border-radius: 999px; }
  .seg button, .tool {
    all: unset;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 5px 12px;
    border-radius: 999px;
    font-size: 0.8rem;
    color: var(--j-soft);
    transition: color 0.2s, background 0.2s;
  }
  .tool { background: var(--j-glass); border: 1px solid var(--j-line); }
  .seg button:hover, .tool:hover { color: var(--j-ink); }
  .seg button.on { background: #ebecf0; color: #0f1015; }
  .tool.icon { padding: 5px 9px; }
  .tool.on { color: var(--j-accent); }
  .tool.busy { animation: busy 1.2s ease-in-out infinite; }
  @keyframes busy { 50% { opacity: 0.45; } }
  .tool:focus-visible, .seg button:focus-visible, .back:focus-visible { outline: 2px solid var(--j-accent); outline-offset: 2px; }

  .note, .error-card {
    top: 62px;
    right: 16px;
    max-width: 380px;
    margin: 0;
    padding: 9px 13px;
    border-radius: 10px;
    color: var(--j-soft);
    font-size: 0.78rem;
    line-height: 1.45;
  }

  /* ---- the cover: a poster, the land behind it ---- */
  .cover {
    inset: 0;
    display: flex;
    align-items: center;
    pointer-events: none;
    background:
      linear-gradient(90deg, rgba(6, 7, 11, 0.88) 0%, rgba(6, 7, 11, 0.8) 34%, rgba(6, 7, 11, 0) 64%),
      linear-gradient(0deg, rgba(6, 7, 11, 0.55) 0%, rgba(6, 7, 11, 0) 26%);
    animation: cover-in 1.3s ease both;
  }
  @keyframes cover-in { from { opacity: 0; } }
  .cover-in {
    pointer-events: auto;
    width: min(500px, 44%);
    margin-left: clamp(28px, 5.5vw, 84px);
    padding-bottom: 70px;
    animation: rise 1.3s var(--j-ease) both;
  }
  @keyframes rise { from { opacity: 0; transform: translateY(16px); } }
  .eyebrow, .facts dt, .b-day, .d-num, .p-lead, .p-meta, .odo, .hint, .aloft, .strip .peak, .strip .tick span {
    font-family: var(--font-mono);
    letter-spacing: 0.08em;
  }
  .eyebrow { margin: 0 0 14px; font-size: 0.7rem; text-transform: uppercase; color: var(--j-accent); }
  .cover h1 {
    margin: 0;
    font-family: var(--font-story);
    font-weight: 600;
    font-size: clamp(2.6rem, 4.6vw, 4rem);
    line-height: 1.02;
    letter-spacing: -0.005em;
    color: #f6f7fa;
    text-wrap: balance;
  }
  .end-line { margin: 12px 0 0; font-family: var(--font-story); font-style: italic; font-weight: 500; font-size: 1.45rem; color: var(--j-soft); }
  .facts { display: flex; flex-wrap: wrap; gap: 14px 30px; margin: 28px 0 0; padding-top: 20px; border-top: 1px solid rgba(231, 234, 240, 0.16); }
  .facts dt { font-size: 0.62rem; text-transform: uppercase; color: var(--j-muted); display: flex; gap: 4px; align-items: center; }
  .facts dd { margin: 3px 0 0; font-family: var(--font-display); font-size: 1.36rem; font-weight: 600; font-variant-numeric: tabular-nums; color: var(--j-ink); }
  .with { display: flex; align-items: center; gap: 12px; margin: 20px 0 0; font-size: 0.9rem; color: var(--j-soft); }
  .faces { display: inline-flex; }
  .faces img {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    object-fit: cover;
    border: 1.5px solid rgba(231, 234, 240, 0.85);
    background: #262932;
  }
  .faces img + img { margin-left: -8px; }
  .actions { display: flex; align-items: center; gap: 16px; margin-top: 28px; }
  .relive {
    all: unset;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 9px;
    padding: 12px 26px;
    border-radius: 999px;
    background: #ebecf0;
    color: #0f1015;
    font-weight: 600;
    font-size: 0.97rem;
    box-shadow: 0 0 0 0 rgba(158, 179, 212, 0.5);
    animation: breathe 3.2s ease-in-out infinite;
    transition: transform 0.2s;
  }
  @keyframes breathe { 50% { box-shadow: 0 0 0 9px rgba(158, 179, 212, 0); } }
  .relive:hover { transform: translateY(-1px); background: #fff; }
  .relive:focus-visible { outline: 2px solid var(--j-accent); outline-offset: 3px; }
  .relive:disabled { opacity: 0.5; cursor: default; animation: none; }
  .secondary {
    all: unset;
    cursor: pointer;
    padding: 10px 17px;
    border-radius: 999px;
    border: 1px solid rgba(231, 234, 240, 0.28);
    font-size: 0.86rem;
    color: var(--j-ink);
  }
  .secondary:hover { border-color: rgba(231, 234, 240, 0.55); }
  .secondary:focus-visible { outline: 2px solid var(--j-accent); outline-offset: 3px; }
  .hint { font-size: 0.68rem; color: var(--j-soft); }

  /* ---- titles over the film ---- */
  .opening {
    inset: 0;
    z-index: 5;
    display: grid;
    place-content: center;
    justify-items: center;
    text-align: center;
    padding: 0 8%;
    background: radial-gradient(ellipse 60% 46% at center, rgba(4, 5, 10, 0.62) 0%, rgba(4, 5, 10, 0) 100%);
    animation: title-in 1.5s ease 0.5s both;
  }
  .opening h2 {
    margin: 0;
    font-family: var(--font-story);
    font-weight: 600;
    font-size: clamp(2.6rem, 5.4vw, 4.8rem);
    line-height: 1.04;
    color: #f8f9fb;
    text-shadow: 0 4px 34px rgba(0, 0, 0, 0.6);
    text-wrap: balance;
    animation: title-drift 6s ease-out 0.5s both;
  }
  .finale { animation-delay: 0.9s; }
  .finale h2 { font-style: italic; font-weight: 500; animation-delay: 0.9s; }
  @keyframes title-in { from { opacity: 0; } }
  @keyframes title-drift { from { letter-spacing: 0.035em; transform: scale(0.975); } to { letter-spacing: 0; transform: scale(1); } }

  .daycard {
    left: 0;
    right: 0;
    top: calc(var(--j-bars) + 7%);
    z-index: 5;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 7px;
    text-shadow: 0 2px 18px rgba(0, 0, 0, 0.6);
    animation: title-in-out 3.4s ease both;
  }
  .d-num { font-size: 0.72rem; text-transform: uppercase; color: rgba(231, 234, 240, 0.85); }
  .d-rule { width: 34px; height: 1px; background: rgba(231, 234, 240, 0.6); animation: rule 1.2s var(--j-ease) both; }
  @keyframes rule { from { width: 0; } }
  .d-date { font-family: var(--font-story); font-weight: 600; font-size: clamp(1.9rem, 3.5vw, 2.9rem); line-height: 1.05; color: #f8f9fb; }
  .d-label { font-family: var(--font-story); font-style: italic; font-weight: 500; font-size: 1.15rem; color: rgba(231, 234, 240, 0.9); }
  @keyframes title-in-out { 0% { opacity: 0; } 18% { opacity: 1; } 76% { opacity: 1; } 100% { opacity: 0; } }

  .aloft {
    left: 50%;
    top: calc(var(--j-bars) + 22px);
    z-index: 5;
    transform: translateX(-50%);
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 0.68rem;
    text-transform: uppercase;
    color: rgba(231, 234, 240, 0.9);
    text-shadow: 0 1px 12px rgba(0, 0, 0, 0.7);
  }

  .place-title {
    left: clamp(28px, 4.5vw, 64px);
    bottom: 128px;
    z-index: 5;
    display: flex;
    flex-direction: column;
    max-width: 46%;
    text-shadow: 0 2px 22px rgba(0, 0, 0, 0.7), 0 0 2px rgba(0, 0, 0, 0.4);
    animation: place-in-out 4.6s var(--j-ease) both;
  }
  .stage.immersed .place-title { bottom: calc(var(--j-bars) + 34px); }
  .p-lead { font-size: 0.7rem; text-transform: uppercase; color: var(--j-accent); margin-bottom: 4px; }
  .p-name { font-family: var(--font-story); font-weight: 600; font-size: clamp(2.3rem, 4.6vw, 4rem); line-height: 1; color: #fbfcfd; }
  .p-meta { margin-top: 12px; font-size: 0.72rem; color: rgba(231, 234, 240, 0.85); }
  @keyframes place-in-out {
    0% { opacity: 0; transform: translateY(14px); }
    16% { opacity: 1; transform: none; }
    80% { opacity: 1; }
    100% { opacity: 0; }
  }

  /* ---- the photos: prints, landing by the spot they were taken ---- */
  .prints {
    right: 4.5%;
    top: 47%;
    width: 0;
    height: 0;
    pointer-events: none;
  }
  .print {
    position: absolute;
    right: 0;
    top: 0;
    width: min(540px, 39vw, calc(60vh * var(--ar)));
    margin: 0;
    padding: 10px 10px 13px;
    background: #f3f4f1;
    border-radius: 3px;
    box-shadow: 0 30px 70px rgba(0, 0, 0, 0.55), 0 6px 16px rgba(0, 0, 0, 0.3);
    pointer-events: auto;
    transform: translate(var(--dx), calc(-50% + var(--dy))) rotate(var(--tilt));
    animation: print-in 1s var(--j-ease) both;
  }
  .print.pass { width: min(350px, 26vw, calc(40vh * var(--ar))); padding: 7px 7px 9px; }
  .print.pass figcaption { padding-top: 7px; }
  .print.pass figcaption .where-taken { font-size: 0.92rem; }
  @keyframes print-in {
    from { opacity: 0; transform: translate(calc(var(--dx) - 90px), calc(-42% + var(--dy))) rotate(calc(var(--tilt) * -2.5)) scale(0.82); }
  }
  .print .photo { all: unset; position: relative; display: block; cursor: zoom-in; width: 100%; overflow: hidden; border-radius: 1px; background: #262932; }
  .print .photo:focus-visible { outline: 2px solid var(--j-accent); outline-offset: 2px; }
  /* It develops: the paper's white clears off the picture. */
  .print .photo::after {
    content: "";
    position: absolute;
    inset: 0;
    background: #f3f1ea;
    opacity: 0;
    pointer-events: none;
    animation: develop 1.5s ease-out both;
  }
  @keyframes develop { 0% { opacity: 1; } 25% { opacity: 0.92; } 100% { opacity: 0; } }
  .print img, .print canvas {
    display: block;
    width: 100%;
    aspect-ratio: var(--ar);
    object-fit: cover;
    transform-origin: 60% 40%;
    animation: drift calc(var(--hold) + 1.5s) linear both;
  }
  @keyframes drift { from { transform: scale(1); } to { transform: scale(1.07); } }
  figcaption {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: 4px 12px;
    padding: 11px 4px 0;
  }
  figcaption .where-taken { font-family: var(--font-story); font-style: italic; font-weight: 500; font-size: 1.08rem; color: #2a2d34; }
  figcaption .hour, figcaption .approx { font-family: var(--font-mono); font-size: 0.62rem; letter-spacing: 0.06em; text-transform: uppercase; color: #8a8e96; }

  /* ---- the bar ---- */
  .bar {
    left: 16px;
    right: 16px;
    bottom: 16px;
    display: grid;
    grid-template-columns: auto minmax(120px, 230px) 1fr auto;
    align-items: center;
    gap: 16px;
    padding: 9px 18px 9px 9px;
    border-radius: 16px;
  }
  .bar.quiet { opacity: 0.92; }
  .pp {
    all: unset;
    cursor: pointer;
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: #ebecf0;
    color: #0f1015;
  }
  .pp:focus-visible { outline: 2px solid var(--j-accent); outline-offset: 2px; }
  .where { display: flex; flex-direction: column; min-width: 0; gap: 2px; }
  .where .b-day { display: inline-flex; align-items: center; gap: 5px; font-size: 0.62rem; text-transform: uppercase; color: var(--j-muted); }
  .where .b-label { font-family: var(--font-story); font-weight: 600; font-size: 1.08rem; color: var(--j-ink); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .strip { position: relative; height: 52px; cursor: pointer; touch-action: none; }
  .strip:focus-visible { outline: 2px solid var(--j-accent); outline-offset: 3px; border-radius: 4px; }
  .strip svg { position: absolute; inset: 0; width: 100%; height: 100%; }
  .strip .area { fill: rgba(231, 234, 240, 0.06); }
  .strip .line { fill: none; stroke: rgba(231, 234, 240, 0.28); stroke-width: 1.2; }
  .strip .area-done { fill: url(#strip-fill); }
  .strip .line-done { fill: none; stroke: var(--j-accent); stroke-width: 1.6; }
  .strip .peak { position: absolute; top: -4px; transform: translateX(-50%); font-size: 0.6rem; color: var(--j-soft); white-space: nowrap; pointer-events: none; }
  .strip .tick { position: absolute; bottom: 0; height: 100%; border-left: 1px dashed rgba(231, 234, 240, 0.16); pointer-events: none; }
  .strip .tick span { position: absolute; bottom: -2px; left: 3px; font-size: 0.56rem; color: var(--j-muted); }
  .strip .dot { position: absolute; bottom: 3px; width: 4px; height: 4px; margin-left: -2px; border-radius: 50%; background: var(--j-ink); opacity: 0.35; pointer-events: none; transition: transform 0.3s, opacity 0.3s; }
  .strip .dot.on { opacity: 1; transform: scale(1.8); background: #fff; box-shadow: 0 0 8px var(--j-accent); }
  .strip .head { position: absolute; top: -5px; bottom: -5px; width: 2px; margin-left: -1px; background: #fff; border-radius: 2px; box-shadow: 0 0 10px var(--j-accent); pointer-events: none; }
  .odo { display: flex; flex-direction: column; align-items: flex-end; gap: 2px; font-variant-numeric: tabular-nums; }
  .odo .km { font-size: 0.82rem; color: var(--j-ink); }
  .odo .clock { font-size: 0.62rem; color: var(--j-muted); }

  /* ---- every photo ---- */
  .drawer {
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 6;
    width: min(440px, 92%);
    display: flex;
    flex-direction: column;
    background: rgba(13, 14, 19, 0.96);
    border-left: 1px solid var(--j-line);
    animation: slide 0.35s var(--j-ease) both;
  }
  @keyframes slide { from { transform: translateX(30px); opacity: 0; } }
  .drawer header { display: flex; align-items: center; justify-content: space-between; padding: 16px 18px; border-bottom: 1px solid var(--j-line); }
  .drawer h2 { margin: 0; font-family: var(--font-story); font-weight: 600; font-size: 1.3rem; color: var(--j-ink); }
  .drawer .icon { all: unset; cursor: pointer; padding: 4px; color: var(--j-soft); }
  .drawer .icon:focus-visible { outline: 2px solid var(--j-accent); outline-offset: 2px; }
  .days { overflow-y: auto; padding: 12px 18px 24px; }
  .days section + section { margin-top: 20px; }
  .days h3 { margin: 0 0 8px; font-family: var(--font-story); font-weight: 600; font-size: 1.02rem; color: var(--j-ink); }
  .days h3 span { font-family: var(--font-mono); font-size: 0.62rem; letter-spacing: 0.08em; text-transform: uppercase; color: var(--j-muted); margin-right: 6px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(76px, 1fr)); gap: 3px; }
  .cell { position: relative; aspect-ratio: 1; overflow: hidden; border-radius: 2px; background: #1d1f29; }
  .cell img { width: 100%; height: 100%; object-fit: cover; display: block; transition: transform 0.3s; }
  .cell:hover img { transform: scale(1.05); }
  .cell.approximate::after { content: "≈"; position: absolute; right: 3px; bottom: 1px; font-size: 0.7rem; color: #fff; text-shadow: 0 0 3px #000; }

  :global(.stage .maplibregl-ctrl-attrib) {
    font: 10px/1.4 var(--font-body) !important;
    background: rgba(13, 14, 19, 0.55) !important;
    color: rgba(231, 234, 240, 0.7) !important;
  }
  :global(.stage .maplibregl-ctrl-attrib a) { color: inherit !important; }
  :global(.stage .maplibregl-ctrl-attrib-button) { filter: invert(1); }
  :global(.stage .maplibregl-ctrl-bottom-right) { bottom: 88px; z-index: 4; }
  :global(.stage.immersed .maplibregl-ctrl-bottom-right) { bottom: calc(var(--j-bars) + 4px); }
  .now-pin {
    position: absolute;
    left: 0;
    top: 0;
    z-index: 2;
    visibility: hidden;
    box-sizing: border-box;
    width: 58px;
    height: 58px;
    border-radius: 50%;
    border: 3px solid #f4f7fb;
    box-shadow: 0 0 0 1px rgba(158, 179, 212, 0.9), 0 8px 22px rgba(0, 0, 0, 0.5);
    background: #262932;
    pointer-events: none;
    will-change: transform;
  }
  .now-pin img { width: 100%; height: 100%; object-fit: cover; display: block; border-radius: 50%; }
  .now-pin::after {
    content: "";
    position: absolute;
    inset: -3px;
    border-radius: 50%;
    border: 2px solid rgba(158, 179, 212, 0.8);
    animation: now-ring 2.4s ease-out infinite;
  }
  @keyframes now-ring {
    from { transform: scale(1); opacity: 0.9; }
    to { transform: scale(1.9); opacity: 0; }
  }

  @media (prefers-reduced-motion: reduce) {
    .relive, .now-pin::after, .print, .print img, .print canvas, .print .photo::after, .opening h2, .cover, .cover-in, .d-rule { animation: none; }
    .letterbox { transition: none; }
  }
  @media (max-width: 900px) {
    .cover { align-items: flex-end; background: linear-gradient(0deg, rgba(6, 7, 11, 0.9) 0%, rgba(6, 7, 11, 0.5) 45%, rgba(6, 7, 11, 0) 75%); }
    .cover-in { width: auto; margin: 0 20px; padding-bottom: 110px; }
    .print { width: min(60vw, calc(46vh * var(--ar))); }
    .bar { grid-template-columns: auto 1fr auto; }
    .bar .where { display: none; }
    .place-title { left: 20px; max-width: 80%; }
  }
</style>
