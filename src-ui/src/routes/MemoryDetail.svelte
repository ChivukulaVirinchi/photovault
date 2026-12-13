<script lang="ts">
  import { countOf } from "../lib/format";
  import { photoLabel } from "../lib/a11y";
  import { ignoreShortcut } from "../lib/keys";
  import { onMount, tick } from "svelte";
  import { commandErrorMessage } from "../lib/api";
  import { journeys, memories, trash } from "../lib/api/all";
  import RouteIcon from "lucide-svelte/icons/route";
  import { toasts } from "../lib/stores/toast.svelte";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { browseContext } from "../lib/stores/browseContext.svelte";
  import { photoVisibility } from "../lib/stores/photoVisibility.svelte";
  import { selection, handleCellClick } from "../lib/stores/selection.svelte";
  import { marqueeSelect } from "../lib/actions/marqueeSelect";
  import { thumbUrl } from "../lib/thumbnail";
  import { thumbnailOnVisible } from "../lib/thumbnailRequest";
  import DetailHeader from "../lib/components/DetailHeader.svelte";
  import SelectionBar from "../lib/components/SelectionBar.svelte";
  import AddToAlbumDialog from "../lib/components/AddToAlbumDialog.svelte";
  import Check from "lucide-svelte/icons/check";
  import LayoutDashboard from "lucide-svelte/icons/layout-dashboard";
  import EyeOff from "lucide-svelte/icons/eye-off";
  import Play from "lucide-svelte/icons/play";
  import { slideshow } from "../lib/stores/slideshow.svelte";
  import { collage } from "../lib/stores/collage.svelte";
  import type { PhotoSummaryDto } from "../lib/api/types";
  import type { MemoryCard } from "../lib/api/all";
  import { chapters } from "../lib/chapters";

  /// `play`: opened from a memory card, so it starts as a slideshow, and
  /// closing the slideshow goes back to Memories.
  interface Props { id: string; play?: boolean }
  let { id, play = false }: Props = $props();
  // The slideshow this page started on opening, until it closes.
  let playingFromCard = false;

  let card = $state<MemoryCard | null>(null);
  let photos = $state<PhotoSummaryDto[]>([]);
  let savedAlbumId = $state<number | null>(null);
  // The journey this memory is mostly from, to relive on the map.
  let journeyId = $state<string | null>(null);
  let journeyLookup = 0;
  $effect(() => {
    const ids = photos.map((p) => p.id);
    const seq = ++journeyLookup;
    if (ids.length < 5) { journeyId = null; return; }
    journeys.forPhotos(ids).then((j) => { if (seq === journeyLookup) journeyId = j; }).catch(() => {});
  });
  let error = $state<string | null>(null);
  let showAddDialog = $state(false);
  let scrollEl = $state<HTMLDivElement | undefined>(undefined);
  let actionBusy = $state(false);
  let loadSeq = 0;
  let mounted = true;
  let scrollRestored = false;
  const scrollStorageKey = $derived(`smriti:memory-scroll:${id}`);
  const selectedVisibleIds = $derived(selection.listIn(photos.map((p) => p.id)));

  function onCellClick(e: MouseEvent, photoId: number) {
    const ids = photos.map((p) => p.id);
    const handled = handleCellClick(e, photoId, ids);
    if (!handled) browseContext.set(`memory:${id}`, ids);
  }
  function patchThumbnail(photoId: number, thumbnailPath: string) {
    photos = photos.map((p) => (
      p.id === photoId ? { ...p, thumbnail_path: thumbnailPath } : p
    ));
  }
  async function hideMemory() {
    if (actionBusy) return;
    actionBusy = true;
    try {
      const key = await memories.hide(id);
      window.location.hash = "#/memories";
      toasts.undoable("Got it. You won't see this memory again", () => memories.unhide(key));
    } catch (e) {
      toasts.error(`Couldn't hide that memory: ${commandErrorMessage(e)}`);
    } finally {
      actionBusy = false;
    }
  }

  async function bulkTrash() {
    if (actionBusy) return;
    const ids = selection.listIn(photos.map((p) => p.id));
    if (ids.length === 0) return;
    const seq = loadSeq;
    const memoryId = id;
    const session = libraryStore.session;
    const dropSet = new Set(ids);
    const snapshot = photos
      .map((p, idx) => ({ idx, photo: p }))
      .filter((e) => dropSet.has(e.photo.id));
    try {
      actionBusy = true;
      const result = await trash.trashPhotos(ids, session);
      if (!mounted || seq !== loadSeq || memoryId !== id) return;
      if (result.count === 0) {
        toasts.info("Those photos are already in Trash");
        return;
      }
      const dropSet = new Set(result.changed_ids);
      photos = photos.filter((p) => !dropSet.has(p.id));
      browseContext.remove(result.changed_ids);
      selection.clear();
      toasts.undoable(
        `${result.count} ${result.count === 1 ? "photo" : "photos"} moved to trash`,
        async () => {
          const restored = await trash.restore(result.changed_ids, session);
          if (!mounted || memoryId !== id) return;
          const next = photos.slice();
          for (const e of snapshot.filter((entry) => restored.changed_ids.includes(entry.photo.id))) {
            const at = Math.min(e.idx, next.length);
            next.splice(at, 0, e.photo);
          }
          photos = next;
          browseContext.set(`memory:${id}`, photos.map((p) => p.id));
        },
      );
    } catch (e) {
      if (mounted && seq === loadSeq && memoryId === id) toasts.error(`Couldn't move to trash: ${commandErrorMessage(e)}`);
    } finally {
      if (mounted && seq === loadSeq && memoryId === id) actionBusy = false;
    }
  }

  function memoryKindLabel(kind: string): string {
    if (kind === "on_this_day") return "From this day";
    if (kind === "fallback_window") return "From your library";
    if (kind === "person_story") return "Over the years";
    if (kind === "together_story") return "Together";
    if (kind === "birthday") return "Birthday";
    if (kind === "year_in_review") return "Your year";
    if (kind === "place_story") return "A place in your story";
    if (kind === "seasonal_recap" || kind === "year_recap") return "A look back";
    return kind
      .replaceAll("_", " ")
      .replace(/\b\w/g, (m) => m.toUpperCase());
  }
  function onGlobalKey(e: KeyboardEvent) {
    if (ignoreShortcut(e)) return;
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "a") {
      const ids = photos.map((p) => p.id);
      if (ids.length > 0) { selection.replace(new Set(ids)); e.preventDefault(); }
      return;
    }
    if (selection.active()) {
      if (e.key === "Escape") { selection.clear(); e.preventDefault(); }
      else if (e.key === "Delete" || e.key === "Backspace") { bulkTrash(); e.preventDefault(); }
      else if ((e.key === "a" || e.key === "A") && !e.metaKey && !e.ctrlKey) {
        showAddDialog = true; e.preventDefault();
      }
    }
  }

  function readSavedScroll() {
    const raw = (() => { try { return sessionStorage.getItem(scrollStorageKey); } catch { return null; } })();
    const y = raw ? Number(raw) : 0;
    return Number.isFinite(y) && y > 0 ? y : 0;
  }

  function saveScroll() {
    if (!scrollEl) return;
    try { sessionStorage.setItem(scrollStorageKey, String(scrollEl.scrollTop)); } catch {}
  }

  async function restoreSavedScroll() {
    if (scrollRestored || !scrollEl) return;
    const target = readSavedScroll();
    scrollRestored = true;
    if (target <= 0) return;
    await tick();
    requestAnimationFrame(() => {
      if (mounted && scrollEl) scrollEl.scrollTop = target;
    });
  }

  onMount(() => {
    mounted = true;
    window.addEventListener("keydown", onGlobalKey);
    return () => {
      saveScroll();
      mounted = false;
      loadSeq += 1;
      window.removeEventListener("keydown", onGlobalKey);
    };
  });

  $effect(() => {
    const el = scrollEl;
    if (!el) return;
    const onScroll = () => saveScroll();
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  });

  async function load() {
    const seq = ++loadSeq;
    const memoryId = id;
    error = null;
    scrollRestored = false;
    card = null;
    photos = [];
    savedAlbumId = null;
    showAddDialog = false;
    actionBusy = false;
    selection.clear();
    try {
      const r = await memories.detail(memoryId);
      if (!mounted || seq !== loadSeq) return;
      card = r.card;
      // Told in order: chapters follow time.
      photos = [...r.photos].sort((a, b) =>
        (a.date_taken ?? "￿").localeCompare(b.date_taken ?? "￿"));
      browseContext.set(`memory:${memoryId}`, photos.map((p) => p.id));
      void restoreSavedScroll();
      if (play && photos.length > 0) {
        playingFromCard = true;
        startMemorySlideshow();
      }
    } catch (e) {
      if (mounted && seq === loadSeq) error = commandErrorMessage(e);
    }
  }

  function startMemorySlideshow() {
    if (!card || photos.length === 0) return;
    slideshow.start({
      kind: "memory",
      label: card.title,
      ids: photos.map((p) => p.id),
    });
  }

  // Opened to watch: closing the slideshow returns to where it was opened.
  $effect(() => {
    if (!slideshow.active && playingFromCard) {
      playingFromCard = false;
      history.back();
    }
  });

  async function saveAsAlbum() {
    if (!card || actionBusy) return;
    const seq = loadSeq;
    const memoryId = id;
    try {
      actionBusy = true;
      const a = await memories.saveAsAlbum(card.id);
      if (mounted && seq === loadSeq && memoryId === id) savedAlbumId = a.id;
    } catch (e) {
      if (mounted && seq === loadSeq && memoryId === id) error = commandErrorMessage(e);
    } finally {
      if (mounted && seq === loadSeq && memoryId === id) actionBusy = false;
    }
  }

  $effect(() => { void id; load(); });
</script>

{#if card}
  {@const c = card}
  <DetailHeader backHref="#/memories" backLabel="Memories">
    {#snippet title()}
      <h1>{c.title}</h1>
    {/snippet}
    {#snippet subtitle()}
      <span class="mono">{countOf(c.photo_count, "photo")}</span>
      <span class="kind">{memoryKindLabel(c.kind)}</span>
    {/snippet}
    {#snippet actions()}
      <button class="ghost icon-action" onclick={hideMemory} disabled={actionBusy} title="Hide this memory" aria-label="Hide this memory">
        <EyeOff size={15} strokeWidth={2} />
      </button>
      {#if journeyId}
        <a class="relive" href="#/journey?id={encodeURIComponent(journeyId)}" title="Relive this trip on the map">
          <RouteIcon size={14} strokeWidth={2} />
          Relive
        </a>
      {/if}
      <button class="ghost with-icon" onclick={startMemorySlideshow} disabled={photos.length === 0} title="Play as a slideshow">
        <Play size={14} strokeWidth={2} />
        Play
      </button>
      <button class="ghost with-icon" onclick={() => collage.showBest({ photoIds: photos.map((p) => p.id) })}
        disabled={photos.length < 2 || collage.picking} title="Make a collage">
        <LayoutDashboard size={14} strokeWidth={1.9} />
        Collage
      </button>
      {#if savedAlbumId}
        <a class="saved-link" href="#/album?id={savedAlbumId}">Saved as album →</a>
      {:else}
        <button class="primary" onclick={saveAsAlbum} disabled={actionBusy}>Save as album</button>
      {/if}
    {/snippet}
  </DetailHeader>
{/if}

{#if error}<p class="error" style="padding: var(--s-3) var(--s-7)">{error}</p>{/if}

<div class="page-scroll" bind:this={scrollEl} use:marqueeSelect={{ getAllIds: () => photos.map((p) => p.id) }}>
  {#each chapters(photos) as ch, ci (ch.photos[0]?.id ?? ci)}
    <section class="chapter">
      {#if ch.heading}
        <header class="chapter-head">
          <h2>{ch.heading}</h2>
          {#if ch.detail}<span class="chapter-detail">{ch.detail}</span>{/if}
        </header>
      {/if}
      <div class="story-grid">
        {#each ch.photos as p (p.id)}
          <a
            class="pv-photo-cell"
            class:feature={ch.featured.has(p.id)}
            class:selected={selection.has(p.id)}
            data-photo-id={p.id}
            aria-label={photoLabel(p)}
            data-no-marquee
            href="#/photo?id={p.id}"
            use:thumbnailOnVisible={{
              id: p.id,
              thumbnailPath: p.thumbnail_path,
              mediaType: p.media_type,
              onReady: (path) => patchThumbnail(p.id, path),
            }}
            onclick={(e) => onCellClick(e, p.id)}
          >
            {#if p.thumbnail_path}
              <img src={thumbUrl(libraryStore.driveRoot, p.thumbnail_path) ?? ""} alt="" loading="lazy" />
            {/if}
            {#if selection.has(p.id)}
              <span class="check" aria-hidden="true">
                <Check size={14} strokeWidth={2.5} />
              </span>
            {/if}
          </a>
        {/each}
      </div>
    </section>
  {/each}
</div>

{#if selectedVisibleIds.length > 0}
  <SelectionBar
    count={selectedVisibleIds.length}
    onAddToAlbum={() => (showAddDialog = true)}
    onTrash={bulkTrash}
    onCancel={() => selection.clear()}
  />
{/if}

{#if showAddDialog}
  <AddToAlbumDialog
    photoIds={selectedVisibleIds}
    onclose={() => (showAddDialog = false)}
    onsuccess={() => selection.clear()}
  />
{/if}

<style>
  .kind {
    text-transform: lowercase;
    color: var(--ink-faint);
  }
  .saved-link {
    font-size: var(--t-sm);
    color: var(--accent);
    text-decoration: none;
    border-bottom: 1px solid var(--accent-soft);
    padding-bottom: 2px;
  }
  .saved-link:hover { border-bottom-color: var(--accent); }
  .with-icon { display: inline-flex; align-items: center; gap: 6px; }
  .icon-action {
    width: 32px;
    height: 32px;
    padding: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .page-scroll {
    flex: 1;
    overflow-y: auto;
    padding: var(--s-5) var(--s-7) var(--s-8);
  }
  /* Chapters: where time moves on, a quiet heading, then the photos, the
     first larger, so a memory reads like pages rather than a contact sheet. */
  .chapter + .chapter { margin-top: var(--s-7); }
  .chapter-head {
    display: flex;
    align-items: baseline;
    gap: var(--s-3);
    margin: 0 0 var(--s-3);
  }
  .chapter-head h2 {
    margin: 0;
    font-family: var(--font-story);
    font-size: var(--t-2xl);
    font-weight: 600;
    color: var(--ink);
  }
  .chapter-detail {
    font-size: var(--t-sm);
    color: var(--ink-muted);
  }
  .story-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(170px, 1fr));
    grid-auto-flow: dense;
    gap: 4px;
  }
  .story-grid .feature {
    grid-column: span 2;
    grid-row: span 2;
  }
  .pv-photo-cell .check {
    position: absolute;
    top: 6px;
    left: 6px;
    width: 22px;
    height: 22px;
    border-radius: 50%;
    background: var(--accent);
    color: var(--bg);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    box-shadow: 0 2px 6px rgba(0,0,0,0.4);
    pointer-events: none;
  }
  .relive {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 5px 12px;
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    color: var(--ink);
    text-decoration: none;
    font-size: 0.88rem;
  }
  .relive:hover { border-color: var(--accent); color: var(--accent); }
</style>
