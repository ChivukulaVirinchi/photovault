<script lang="ts">
  import { formatBytes } from "../lib/format";
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { commandErrorMessage } from "../lib/api";
  import { duplicates } from "../lib/api/all";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { jobs } from "../lib/stores/jobs.svelte";
  import { toasts } from "../lib/stores/toast.svelte";
  import { routeCache } from "../lib/stores/routeCache.svelte";
  import { thumbUrl } from "../lib/thumbnail";
  import { thumbnailOnVisible } from "../lib/thumbnailRequest";
  import PageHeader from "../lib/components/PageHeader.svelte";
  import { createVirtualScroll } from "../lib/virtualizer.svelte";

  let groups = $state<Awaited<ReturnType<typeof duplicates.list>>>([]);
  let wasted = $state(0);
  let error = $state<string | null>(null);
  let mounted = true;
  let loadSeq = 0;
  let reloadedCompleteJobIds = new Set<string>();
  const PAGE_SIZE = 200;
  let hasMore = $state(false);
  let loadingMore = $state(false);
  let pageEl = $state<HTMLDivElement | undefined>(undefined);
  let scrollRestored = false;
  const scrollStorageKey = $derived(`smriti:duplicates-scroll:${libraryStore.driveRoot ?? "closed"}`);
  let galleryColumns = $state(1);
  /// Measured height of a rendered gallery row, in px.
  ///
  /// Rows are absolutely positioned at a fixed pitch, so this has to match the
  /// real card height or successive rows overlap. It is measured from the DOM
  /// rather than assumed: the old code hard-coded 300px while the card's own
  /// content (a square cover plus the match badge) came to roughly one column
  /// width, so the pitch was wrong at every window size.
  let galleryRowHeight = $state(300);
  let galleryEl = $state<HTMLDivElement | undefined>(undefined);
  const galleryRows = $derived.by(() =>
    Array.from({ length: Math.ceil(groups.length / galleryColumns) }, () => ({
      height: galleryRowHeight,
    })),
  );
  const galleryVirtual = createVirtualScroll({ rows: () => galleryRows, scrollEl: () => pageEl, overscan: 3 });

  // Detection runs in tokio::spawn_blocking on the backend. Read state
  // from the global jobs store so it survives navigation.
  const dupJob = $derived(jobs.byKind("duplicates"));
  const running = $derived(jobs.isRunning("duplicates"));

  function sameLibrary(root: string | null): boolean {
    return libraryStore.isOpen && libraryStore.driveRoot === root;
  }

  async function load() {
    const seq = ++loadSeq;
    error = null;
    scrollRestored = false;
    loadingMore = false;
    try {
      // Cached per library session; invalidated when a duplicates job
      // completes or a group is resolved on this page.
      const [nextGroups, w] = await routeCache.get("duplicates:page", () =>
        Promise.all([duplicates.list(PAGE_SIZE, 0), duplicates.wastedSpace()]),
      );
      if (!mounted || seq !== loadSeq) return;
      groups = nextGroups;
      hasMore = nextGroups.length === PAGE_SIZE;
      wasted = w.bytes;
      void restoreSavedScroll();
    } catch (e) {
      if (mounted && seq === loadSeq) error = commandErrorMessage(e);
    }
  }

  function readSavedScroll() {
    const raw = (() => { try { return sessionStorage.getItem(scrollStorageKey); } catch { return null; } })();
    const y = raw ? Number(raw) : 0;
    return Number.isFinite(y) && y > 0 ? y : 0;
  }

  function saveScroll() {
    if (!pageEl) return;
    try { sessionStorage.setItem(scrollStorageKey, String(pageEl.scrollTop)); } catch {}
  }

  async function restoreSavedScroll() {
    if (scrollRestored || !pageEl) return;
    const target = readSavedScroll();
    scrollRestored = true;
    if (target <= 0) return;
    await tick();
    for (let i = 0; mounted && pageEl && pageEl.scrollHeight - pageEl.clientHeight < target && hasMore && i < 30; i++) {
      const before = groups.length;
      await loadMore();
      await tick();
      if (groups.length === before) break;
    }
    requestAnimationFrame(() => {
      if (mounted && pageEl) pageEl.scrollTop = target;
    });
  }

  async function loadMore() {
    if (loadingMore || !hasMore) return;
    const seq = loadSeq;
    loadingMore = true;
    try {
      const nextGroups = await duplicates.list(PAGE_SIZE, groups.length);
      if (!mounted || seq !== loadSeq) return;
      groups = [...groups, ...nextGroups];
      hasMore = nextGroups.length === PAGE_SIZE;
    } catch (e) {
      if (mounted && seq === loadSeq) error = commandErrorMessage(e);
    } finally {
      if (mounted && seq === loadSeq) loadingMore = false;
    }
  }

  async function run() {
    if (running) return;
    const root = libraryStore.driveRoot;
    const placeholderId = `pending-dups-${Date.now()}`;
    jobs.register(placeholderId, "duplicates");
    toasts.success("Detecting duplicates — feel free to navigate away.");
    try {
      const r = await duplicates.run(true);
      jobs.dismiss(placeholderId);
      if (!sameLibrary(root)) return;
      jobs.register(r.job_id, "duplicates");
    } catch (e) {
      jobs.dismiss(placeholderId);
      if (!sameLibrary(root)) return;
      const msg = commandErrorMessage(e);
      if (mounted) error = msg;
      toasts.error(`Couldn't start: ${msg}`);
    }
  }

  function patchThumbnail(groupId: number, thumbnailPath: string) {
    groups = groups.map((g) => (
      g.id === groupId ? { ...g, cover_thumbnail_path: thumbnailPath } : g
    ));
  }

  $effect(() => {
    if (!dupJob || dupJob.status !== "complete" || reloadedCompleteJobIds.has(dupJob.id)) return;
    reloadedCompleteJobIds.add(dupJob.id);
    load();
  });

  onMount(() => {
    mounted = true;
    // Derive the column count from the *grid's* own width, not the scroll
    // container's, and mirror the CSS track definition exactly
    // (`repeat(auto-fill, minmax(220px, 1fr))` with a `--s-3` = 12px gap).
    //
    // The previous version used `pageEl.clientWidth`: the scroll container is
    // wider than the grid by the page padding (48px each side), and it
    // subtracted a flat 8px and divided by 220 — so it computed one column
    // MORE than CSS laid out at many widths. The extra card then wrapped onto
    // a second grid line inside a row pinned to a single-row pitch, so rows
    // drew on top of each other.
    const GRID_MIN_COLUMN_PX = 220;
    const GRID_GAP_PX = 12;
    const updateColumns = () => {
      const root = galleryEl;
      if (!root) return;
      const width = root.clientWidth;
      if (width <= 0) return;
      galleryColumns = Math.max(
        1,
        Math.floor((width + GRID_GAP_PX) / (GRID_MIN_COLUMN_PX + GRID_GAP_PX)),
      );
      // Match the real row height so the virtual pitch cannot drift from the
      // rendered card. One row is enough — they are all identical.
      const firstRow = root.querySelector<HTMLElement>(".virtual-row");
      const measured = firstRow?.getBoundingClientRect().height ?? 0;
      if (measured > 1) galleryRowHeight = Math.ceil(measured);
    };
    updateColumns();
    const ro = pageEl ? new ResizeObserver(updateColumns) : null;
    if (pageEl && ro) ro.observe(pageEl);
    if (galleryEl && ro) ro.observe(galleryEl);
    const detachVirtual = galleryVirtual.attach();
    load();
    const unlisten = listen<{ stage?: string; message?: string | null }>("duplicates:progress", (e) => {
      if (!mounted) return;
      if (e.payload.stage === "persisted") load();
      if (e.payload.stage === "error") {
        const msg = e.payload.message ?? "Duplicate detection failed.";
        error = msg;
        toasts.error(msg);
      }
    });
    return () => {
      detachVirtual();
      ro?.disconnect();
      saveScroll();
      mounted = false;
      loadSeq += 1;
      void unlisten.then((u) => u());
    };
  });
</script>

<PageHeader title="Duplicates">
  {#if wasted > 0}
    <span class="waste mono">
      {formatBytes(wasted)}{" "}<span class="muted">could be freed</span>
    </span>
  {/if}
  {#if running && dupJob && dupJob.total}
    <span class="run-status mono">
      {dupJob.processed.toLocaleString()} / {dupJob.total.toLocaleString()}
    </span>
  {/if}
  {#if groups.length > 0}
    <button class="primary" onclick={run} disabled={running}>
      {running ? "Scanning…" : "Scan"}
    </button>
  {/if}
</PageHeader>

{#if error}<p class="error" style="padding: var(--s-3) var(--s-7)">{error}</p>{/if}

<div class="page" bind:this={pageEl} onscroll={saveScroll}>
  {#if groups.length === 0}
    <div class="empty">
      <p>No duplicates found yet. Checking a big library takes a few minutes.</p>
      <button class="primary" onclick={run} disabled={running}>
        {running ? "Scanning…" : "Scan"}
      </button>
    </div>
  {:else}
    <div class="virtual-gallery" bind:this={galleryEl} style={`height: ${galleryVirtual.totalHeight}px`}>
    {#each Array.from({ length: Math.max(0, galleryVirtual.last - galleryVirtual.first) }, (_, i) => galleryVirtual.first + i) as row}
    <ul
      class="grid virtual-row"
      style={`top: ${galleryVirtual.offsets[row]}px; height: ${galleryRowHeight}px`}
    >
      {#each groups.slice(row * galleryColumns, (row + 1) * galleryColumns) as g (g.id)}
        <li>
          <!--
            Single click target — straight to the side-by-side compare
            view, where DuplicateDetail's filmstrip lets the user flip
            through every member at full size before deciding which to
            keep. Splitting this into two paths last round was an
            over-correction; the single landing point is what dup
            review actually needs.
          -->
          <a
            class="card-link"
            href="#/duplicate?id={g.id}"
            aria-label="Compare {g.member_count} duplicates"
            use:thumbnailOnVisible={{
              id: g.cover_photo_id ?? 0,
              thumbnailPath: g.cover_thumbnail_path,
              onReady: (path) => patchThumbnail(g.id, path),
            }}
          >
            <span class="thumb">
              {#if g.cover_thumbnail_path}
                <img
                  src={thumbUrl(libraryStore.driveRoot, g.cover_thumbnail_path) ?? ""}
                  alt=""
                  loading="lazy"
                  decoding="async"
                  onerror={(e) => ((e.target as HTMLImageElement).style.display = "none")}
                />
              {/if}
              <span class="badge mono">{g.member_count}×</span>
            </span>
          </a>
        </li>
      {/each}
    </ul>
    {/each}
    </div>
    {#if hasMore}
      <div class="more-row">
        <button class="ghost" onclick={loadMore} disabled={loadingMore}>
          {loadingMore ? "Loading..." : "Load more groups"}
        </button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .page { padding: var(--s-5) var(--s-7) var(--s-7); flex: 1; overflow-y: auto; }
  .virtual-gallery { position: relative; min-height: 1px; }
  .virtual-row { position: absolute; inset-inline: 0; }
  .waste {
    font-size: var(--t-sm);
    color: var(--ink);
  }
  .run-status {
    font-size: var(--t-sm);
    color: var(--ink-soft);
  }
  .empty {
    padding: var(--s-8) var(--s-5);
    text-align: center;
    display: flex;
    flex-direction: column;
    gap: var(--s-4);
    align-items: center;
    max-width: 42ch;
    margin: 0 auto;
  }
  .empty p { color: var(--ink-soft); line-height: 1.55; }
  .grid {
    list-style: none;
    padding: 0;
    margin: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: var(--s-3);
  }
  /* Rows are measured from the DOM (see galleryRowHeight), so no
     contain-intrinsic-size hint here — it is the row's own height that sets
     the virtual pitch, and a wrong hint would only skew scrollbar estimates. */
  .grid li { display: block; }
  .card-link {
    position: relative;
    display: block;
    background: var(--bg-card);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    overflow: hidden;
    text-decoration: none;
    color: inherit;
    transition: border-color var(--t-fast) var(--ease),
                box-shadow var(--t-fast) var(--ease);
  }
  .card-link:hover {
    border-color: var(--accent);
    box-shadow: 0 6px 22px color-mix(in oklab, var(--accent) 18%, transparent);
  }
  .thumb {
    position: relative;
    aspect-ratio: 1;
    display: block;
  }
  .grid img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .grid .badge {
    position: absolute;
    top: var(--s-2);
    right: var(--s-2);
    background: rgba(0, 0, 0, 0.66);
    color: #fff;
    padding: 4px 10px;
    border-radius: 999px;
    font-size: var(--t-sm);
    font-weight: 600;
    letter-spacing: 0.02em;
    z-index: 1;
  }
  .more-row {
    display: flex;
    justify-content: center;
    padding: var(--s-5) 0 0;
  }
</style>
