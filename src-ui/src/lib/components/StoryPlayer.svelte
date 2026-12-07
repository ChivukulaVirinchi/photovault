<script lang="ts">
  // A memory, played as a short story: an opening title, chapter cards as
  // the days and places change, each photo held as long as it deserves and
  // drifting slowly toward the faces in it, then a quiet ending.
  import { onMount, tick } from "svelte";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { library } from "../api/library";
  import { memories, type MemoryStory } from "../api/all";
  import { commandErrorMessage } from "../api";
  import { trapFocus } from "../actions/trapFocus";
  import X from "lucide-svelte/icons/x";
  import RotateCcw from "lucide-svelte/icons/rotate-ccw";
  import Volume2 from "lucide-svelte/icons/volume-2";
  import VolumeX from "lucide-svelte/icons/volume-x";
  import { Ambient, soundOn, setSoundOn } from "../ambient";

  interface Props {
    memoryId: string;
    onclose: () => void;
  }
  let { memoryId, onclose }: Props = $props();

  type Beat =
    | { kind: "title"; ms: number }
    | { kind: "chapter"; label: string; ms: number; chapter: number }
    | { kind: "shot"; photoId: number; ms: number; focus: [number, number]; chapter: number; n: number }
    | { kind: "end" };

  const TITLE_MS = 3600;
  const CHAPTER_MS = 2200;
  const FADE_MS = 1100;

  let story = $state<MemoryStory | null>(null);
  let beats = $state<Beat[]>([]);
  let at = $state(0);
  let paused = $state(false);
  let error = $state<string | null>(null);
  let chrome = $state(true);
  let urls = new Map<number, string>();
  let shown = $state<{ a: Beat | null; b: Beat | null; front: "a" | "b" }>({ a: null, b: null, front: "a" });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let beatStarted = 0;
  let remaining = 0;
  let chromeTimer: ReturnType<typeof setTimeout> | undefined;
  let mounted = true;
  // Soft music under the story; the user's on/off choice is remembered.
  const music = new Ambient();
  let sound = $state(soundOn());
  const reduceMotion =
    typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

  const beat = $derived(beats[at] ?? null);
  const chapters = $derived(story?.chapters.length ?? 0);
  const currentChapter = $derived(
    beat && (beat.kind === "shot" || beat.kind === "chapter") ? beat.chapter : beat?.kind === "end" ? chapters : -1,
  );

  function build(s: MemoryStory): Beat[] {
    const out: Beat[] = [{ kind: "title", ms: TITLE_MS }];
    let n = 0;
    s.chapters.forEach((c, chapter) => {
      if (c.label) out.push({ kind: "chapter", label: c.label, ms: CHAPTER_MS, chapter });
      for (const shot of c.shots) {
        out.push({ kind: "shot", photoId: shot.photo_id, ms: shot.hold_ms, focus: shot.focus, chapter, n: n++ });
      }
    });
    out.push({ kind: "end" });
    return out;
  }

  async function url(photoId: number): Promise<string> {
    const cached = urls.get(photoId);
    if (cached) return cached;
    const { absolute_path } = await library.resolvePath(photoId, true);
    const u = convertFileSrc(absolute_path);
    urls.set(photoId, u);
    return u;
  }

  /// Fetch and decode a shot's photo, so it never pops in half-drawn.
  async function ready(b: Beat | undefined): Promise<void> {
    if (!b || b.kind !== "shot") return;
    try {
      const img = new Image();
      img.src = await url(b.photoId);
      await img.decode();
    } catch {
      // Shown as it comes; a missing file just leaves the backdrop.
    }
  }

  async function show(index: number) {
    clearTimeout(timer);
    at = Math.max(0, Math.min(index, beats.length - 1));
    const b = beats[at];
    await ready(b);
    if (!mounted || beats[at] !== b) return;
    // Text cards and photos share two layers that cross-fade.
    shown = shown.front === "a" ? { ...shown, b, front: "b" } : { ...shown, a: b, front: "a" };
    void ready(beats[at + 1]);
    void ready(beats[at + 2]);
    if (b.kind === "end") {
      music.pause();
      return;
    }
    if (sound && !paused) music.start();
    remaining = b.ms;
    if (!paused) run();
  }

  function run() {
    clearTimeout(timer);
    beatStarted = performance.now();
    timer = setTimeout(() => void show(at + 1), remaining);
  }

  function togglePause() {
    if (beat?.kind === "end") return;
    paused = !paused;
    if (paused) {
      clearTimeout(timer);
      remaining = Math.max(0, remaining - (performance.now() - beatStarted));
      music.pause();
    } else {
      run();
      if (sound) music.start();
    }
    poke();
  }

  function toggleSound() {
    sound = !sound;
    setSoundOn(sound);
    if (sound && !paused && beat?.kind !== "end") music.start();
    else music.pause();
    poke();
  }

  function replay() {
    paused = false;
    void show(0);
  }

  function poke() {
    chrome = true;
    clearTimeout(chromeTimer);
    chromeTimer = setTimeout(() => {
      if (!paused) chrome = false;
    }, 1800);
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") onclose();
    else if (e.key === " ") togglePause();
    else if (e.key === "ArrowRight") void show(at + 1);
    else if (e.key === "ArrowLeft") void show(at - 1);
    else if (e.key === "m" || e.key === "M") toggleSound();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  function shotStyle(b: Beat): string {
    if (b.kind !== "shot") return "";
    const [fx, fy] = b.focus;
    const zoomIn = b.n % 2 === 0;
    return [
      `--fx:${(fx * 100).toFixed(1)}%`,
      `--fy:${(fy * 100).toFixed(1)}%`,
      `--from:${zoomIn ? 1 : 1.075}`,
      `--to:${zoomIn ? 1.075 : 1}`,
      `--life:${b.ms + FADE_MS}ms`,
    ].join(";");
  }

  function chapterWidth(i: number): number {
    if (!story) return 0;
    const all = story.chapters.reduce((sum, c) => sum + c.shots.length, 0) || 1;
    return (story.chapters[i].shots.length / all) * 100;
  }

  onMount(() => {
    (async () => {
      try {
        const s = await memories.story(memoryId);
        if (!mounted) return;
        story = s;
        beats = build(s);
        void ready(beats[1]);
        await tick();
        void show(0);
      } catch (e) {
        error = commandErrorMessage(e);
      }
    })();
    poke();
    return () => {
      mounted = false;
      clearTimeout(timer);
      clearTimeout(chromeTimer);
      music.stop();
    };
  });
</script>

<svelte:window onkeydown={onKey} />

<!-- svelte-ignore a11y_click_events_have_key_events -->
<div
  class="player"
  class:chrome
  class:still={reduceMotion}
  role="dialog"
  aria-modal="true"
  aria-label={story ? `Story: ${story.title}` : "Story"}
  tabindex="-1"
  use:trapFocus
  onmousemove={poke}
  onclick={(e) => { if ((e.target as Element).closest("button")) return; togglePause(); }}
>
  {#each ["a", "b"] as const as layer (layer)}
    {@const b = shown[layer]}
    <div class="layer" class:front={shown.front === layer} aria-hidden={shown.front !== layer}>
      {#if b?.kind === "shot"}
        {#key b}
          {@const src = urls.get(b.photoId) ?? ""}
          <img class="backdrop" {src} alt="" />
          <img class="photo" class:paused style={shotStyle(b)} {src} alt="" />
        {/key}
      {:else if b?.kind === "title" && story}
        <div class="card title-card">
          <h1>{story.title}</h1>
          {#if story.subtitle}<p>{story.subtitle}</p>{/if}
        </div>
      {:else if b?.kind === "chapter"}
        <div class="card chapter-card"><p>{b.label}</p></div>
      {:else if b?.kind === "end" && story}
        <div class="card end-card">
          <h2>{story.title}</h2>
          <div class="end-actions">
            <button class="end-btn" onclick={replay}><RotateCcw size={15} strokeWidth={1.8} />Play again</button>
            <button class="end-btn quiet" onclick={onclose}>Close</button>
          </div>
        </div>
      {/if}
    </div>
  {/each}

  {#if error}
    <div class="card"><p class="err">{error}</p></div>
  {/if}

  {#if story && chapters > 0}
    <div class="progress" aria-hidden="true">
      {#each story.chapters as _, i (i)}
        <span class="seg" style="width:{chapterWidth(i)}%" class:done={i < currentChapter} class:now={i === currentChapter}></span>
      {/each}
    </div>
  {/if}

  <button class="sound" onclick={toggleSound} aria-label={sound ? "Turn music off" : "Turn music on"}
    title={sound ? "Music on (M)" : "Music off (M)"}>
    {#if sound}<Volume2 size={17} strokeWidth={1.8} />{:else}<VolumeX size={17} strokeWidth={1.8} />{/if}
  </button>
  <button class="close" onclick={onclose} aria-label="Close story" title="Close (Esc)">
    <X size={18} strokeWidth={1.8} />
  </button>
  {#if paused}<span class="paused-note">Paused · Space to play</span>{/if}
</div>

<style>
  .player {
    position: fixed;
    inset: 0;
    z-index: 120;
    background: #070707;
    color: #f4f1ea;
    overflow: hidden;
    cursor: none;
    outline: none;
    animation: open 600ms var(--ease-out, ease-out);
  }
  .player.chrome { cursor: default; }
  @keyframes open {
    from { opacity: 0; }
  }
  .layer {
    position: absolute;
    inset: 0;
    opacity: 0;
    transition: opacity 1100ms var(--ease, ease);
  }
  .layer.front { opacity: 1; }
  .backdrop {
    position: absolute;
    inset: -6%;
    width: 112%;
    height: 112%;
    object-fit: cover;
    filter: blur(48px) saturate(1.15) brightness(0.42);
  }
  .photo {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: contain;
    transform-origin: var(--fx) var(--fy);
    animation: drift var(--life) linear both;
  }
  .photo.paused { animation-play-state: paused; }
  @keyframes drift {
    from { transform: scale(var(--from)); }
    to { transform: scale(var(--to)); }
  }
  .still .photo { animation: none; }
  .card {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 14px;
    padding: 0 10vw;
    text-align: center;
  }
  /* The player is always dark: its words stay light in either app theme. */
  .title-card h1,
  .end-card h2 {
    margin: 0;
    color: #f4f1ea;
    font-family: var(--font-display);
    font-weight: 400;
    font-size: clamp(2rem, 4.6vw, 4.2rem);
    letter-spacing: -0.02em;
    line-height: 1.08;
    animation: rise 1400ms var(--ease-out, ease-out) both;
  }
  .title-card p {
    margin: 0;
    font-size: clamp(0.8rem, 1.1vw, 1rem);
    letter-spacing: 0.22em;
    text-transform: uppercase;
    color: rgba(244, 241, 234, 0.62);
    animation: rise 1400ms 350ms var(--ease-out, ease-out) both;
  }
  .chapter-card p {
    margin: 0;
    color: rgba(244, 241, 234, 0.88);
    font-family: var(--font-display);
    font-size: clamp(1.2rem, 2.2vw, 1.9rem);
    animation: rise 1200ms var(--ease-out, ease-out) both;
  }
  @keyframes rise {
    from { opacity: 0; transform: translateY(10px); letter-spacing: 0.01em; }
  }
  .end-actions {
    display: flex;
    gap: 10px;
    animation: rise 1200ms 500ms var(--ease-out, ease-out) both;
  }
  .end-btn {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 9px 18px;
    font-size: 0.9rem;
    color: #f4f1ea;
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.16);
    border-radius: 999px;
    cursor: pointer;
    transition: background 160ms var(--ease, ease);
  }
  .end-btn:hover { background: rgba(255, 255, 255, 0.16); }
  .end-btn.quiet { background: transparent; color: rgba(244, 241, 234, 0.7); }
  .progress {
    position: absolute;
    top: 14px;
    left: 18px;
    right: 64px;
    display: flex;
    gap: 4px;
    opacity: 0.35;
    transition: opacity 300ms var(--ease, ease);
  }
  .chrome .progress { opacity: 0.8; }
  .seg {
    height: 2px;
    border-radius: 2px;
    background: rgba(255, 255, 255, 0.22);
    transition: background 600ms var(--ease, ease);
  }
  .seg.done { background: rgba(255, 255, 255, 0.85); }
  .seg.now { background: rgba(255, 255, 255, 0.55); }
  .close, .sound {
    position: absolute;
    top: 8px;
    right: 12px;
    width: 36px;
    height: 36px;
    display: grid;
    place-items: center;
    color: #f4f1ea;
    background: rgba(0, 0, 0, 0.3);
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 50%;
    cursor: pointer;
    opacity: 0;
    transition: opacity 250ms var(--ease, ease);
  }
  .sound { right: 56px; }
  .chrome .close, .chrome .sound { opacity: 1; }
  .paused-note {
    position: absolute;
    bottom: 22px;
    left: 50%;
    transform: translateX(-50%);
    font-size: 0.78rem;
    letter-spacing: 0.14em;
    text-transform: uppercase;
    color: rgba(244, 241, 234, 0.6);
  }
  .err { color: rgba(244, 241, 234, 0.75); }
</style>
