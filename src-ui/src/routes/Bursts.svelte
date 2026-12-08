<script lang="ts">
  import { countOf } from "../lib/format";
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { commandErrorMessage } from "../lib/api";
  import { bursts } from "../lib/api/all";
  import { jobs } from "../lib/stores/jobs.svelte";
  import { toasts } from "../lib/stores/toast.svelte";
  import { routeCache } from "../lib/stores/routeCache.svelte";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { browseContext } from "../lib/stores/browseContext.svelte";
  import { thumbUrl } from "../lib/thumbnail";
  import { thumbnailOnVisible } from "../lib/thumbnailRequest";
  import PageHeader from "../lib/components/PageHeader.svelte";
  import { createVirtualScroll } from "../lib/virtualizer.svelte";

  let groups = $state<Awaited<ReturnType<typeof bursts.list>>>([]);
  let error = $state<string | null>(null);
  let mounted = true;
  let loadSeq = 0;
  let reloadedCompleteJobIds = new Set<string>();
  const PAGE_SIZE = 200;
  let hasMore = $state(false);
  let loadingMore = $state(false);
  let pageEl = $state<HTMLDivElement | undefined>(undefined);
  let scrollRestored = false;
  const scrollStorageKey = $derived(`smriti:bursts-scroll:${libraryStore.driveRoot ?? "closed"}`);
  /// Height of one burst card row, in px.
  ///
  /// Cards are laid out as absolutely-positioned rows at a fixed pitch, so this
  /// must match the real card height or successive cards either overlap or
  /// leave a gap. It was hard-coded to 300px while the card's own CSS (a 48px
  /// header plus a 140px strip) comes to roughly 193px, so every card sat in a
  /// 300px slot and the list looked double-spaced. Measured from the DOM
  /// instead, the same way the Duplicates gallery does it.
  let galleryRowHeight = $state(300);
  let galleryEl = $state<HTMLDivElement | undefined>(undefined);
  const galleryRows = $derived.by(() =>
    groups.map(() => ({ height: galleryRowHeight })),
  );
  const galleryVirtual = createVirtualScroll({ rows: () => galleryRows, scrollEl: () => pageEl, overscan: 3 });

  // Detection runs in tokio::spawn on the backend. Local "running"
  // booleans were resetting on remount, so the UI lied about what
  // was happening. Reading from the global jobs store fixes that —
  // the user can navigate away and the button still says "Detecting".
  const burstsJob = $derived(jobs.byKind("bursts"));
  const running = $derived(jobs.isRunning("bursts"));

  function sameLibrary(root: string | null): boolean {
    return libraryStore.isOpen && libraryStore.driveRoot === root;
  }

  async function load() {
    const seq = ++loadSeq;
    error = null;
    scrollRestored = false;
    loadingMore = false;
    try {
      // Cached per library session; invalidated when a bursts job
      // completes or a stack is dismissed.
      const nextGroups = await routeCache.get("bursts:page", () =>
        bursts.list(PAGE_SIZE, 0),
      );
      if (!mounted || seq !== loadSeq) return;
      groups = nextGroups;
      hasMore = nextGroups.length === PAGE_SIZE;
      void restoreSavedScroll();
    }
    catch (e) { if (mounted && seq === loadSeq) error = commandErrorMessage(e); }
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
      const nextGroups = await bursts.list(PAGE_SIZE, groups.length);
      if (!mounted || seq !== loadSeq) return;
      groups = [...groups, ...nextGroups];
      hasMore = nextGroups.length === PAGE_SIZE;
    } catch (e) {
      if (mounted && seq === loadSeq) error = commandErrorMessage(e);
    } finally {
      if (mounted && seq === loadSeq) loadingMore = false;
    }
  }

  function coverSlots(g: Awaited<ReturnType<typeof bursts.list>>[number]) {
    const ids = g.member_photo_ids.length > 0 ? g.member_photo_ids : g.cover_photo_ids;
    return ids.slice(0, 6).map((id) => {
      const idx = g.cover_photo_ids.indexOf(id);
      return {
        id,
        thumbnailPath: idx >= 0 ? (g.cover_thumbnail_paths[idx] ?? null) : null,
      };
    });
  }

  function patchCoverThumbnail(groupId: number, photoId: number, thumbnailPath: string) {
    groups = groups.map((g) => {
      if (g.id !== groupId) return g;
      const idx = g.cover_photo_ids.indexOf(photoId);
      if (idx >= 0) {
        const paths = g.cover_thumbnail_paths.slice();
        paths[idx] = thumbnailPath;
        return { ...g, cover_thumbnail_paths: paths };
      }
      return {
        ...g,
        cover_photo_ids: [...g.cover_photo_ids, photoId],
        cover_thumbnail_paths: [...g.cover_thumbnail_paths, thumbnailPath],
      };
    });
  }

  async function run() {
    if (running) return;
    const root = libraryStore.driveRoot;
    const placeholderId = `pending-bursts-${Date.now()}`;
    jobs.register(placeholderId, "bursts");
    toasts.success("Detecting bursts — feel free to navigate away.");
    try {
      const r = await bursts.run();
      jobs.dismiss(placeholderId);
      if (!sameLibrary(root)) return;
      jobs.register(r.job_id, "bursts");
    } catch (e) {
      jobs.dismiss(placeholderId);
      if (!sameLibrary(root)) return;
      const msg = commandErrorMessage(e);
      if (mounted) error = msg;
      toasts.error(`Couldn't start: ${msg}`);
    }
  }

  // Reload list whenever a bursts job completes. (Could also tick on
  // each progress event, but groups don't appear until the writer has
  // committed everything — completion is the right moment.)
  $effect(() => {
    if (!burstsJob || burstsJob.status !== "complete" || reloadedCompleteJobIds.has(burstsJob.id)) return;
    reloadedCompleteJobIds.add(burstsJob.id);
    load();
  });

  onMount(() => {
    mounted = true;
    const detachVirtual = galleryVirtual.attach();
    load();
    // Keep the virtual row pitch in sync with the rendered card. One card is
    // enough — they are identical.
    const measureRow = () => {
      const card = galleryEl?.querySelector<HTMLElement>(".burst-card");
      const measured = card?.getBoundingClientRect().height ?? 0;
      if (measured > 1) galleryRowHeight = Math.ceil(measured);
    };
    const ro = new ResizeObserver(measureRow);
    if (galleryEl) ro.observe(galleryEl);
    requestAnimationFrame(measureRow);
    const unlisten = listen<{ stage?: string; message?: string | null }>("bursts:progress", (e) => {
      if (!mounted) return;
      if (e.payload.stage === "persisted") load();
      if (e.payload.stage === "error") {
        const msg = e.payload.message ?? "Burst detection failed.";
        error = msg;
        toasts.error(msg);
      }
    });
    return () => {
      ro.disconnect();
      detachVirtual();
      saveScroll();
      mounted = false;
      loadSeq += 1;
      void unlisten.then((u) => u());
    };
  });

  function fmtTime(iso: string): string {
    const d = new Date(iso);
    return d.toLocaleString("en", {
      day: "numeric", month: "short", year: "numeric",
      hour: "numeric", minute: "2-digit",
    });
  }
</script>

<PageHeader title="Bursts">
  <span class="count mono">{groups.length.toLocaleString()}{" "}<span class="muted">{groups.length === 1 ? "burst" : "bursts"}</span></span>
  {#if running && burstsJob && burstsJob.total}
    <span class="run-status mono">
      {burstsJob.processed.toLocaleString()} / {burstsJob.total.toLocaleString()}
    </span>
  {/if}
  <button class="primary" onclick={run} disabled={running}>
    {running ? "Looking…" : "Find bursts"}
  </button>
</PageHeader>

{#if error}<p class="error" style="padding: var(--s-3) var(--s-7)">{error}</p>{/if}

<div class="page" bind:this={pageEl} onscroll={saveScroll}>
  {#if groups.length === 0}
    <div class="empty">
      <p>No bursts. When you take several near-identical shots in a row, they gather here so you can keep the best.</p>
      <button class="primary" onclick={run} disabled={running}>
        {running ? "Looking…" : "Find bursts"}
      </button>
    </div>
  {:else}
    <div class="virtual-gallery" bind:this={galleryEl} style={`height: ${galleryVirtual.totalHeight}px`}>
      <ul
        class="card-list virtual-row"
        style={`top: ${galleryVirtual.offsets[galleryVirtual.first] ?? 0}px; height: ${galleryRowHeight * Math.max(0, galleryVirtual.last - galleryVirtual.first)}px`}
      >
      {#each groups.slice(galleryVirtual.first, galleryVirtual.last) as g (g.id)}
        {@const memberIds = g.member_photo_ids.length > 0 ? g.member_photo_ids : g.cover_photo_ids}
        {@const slots = coverSlots(g)}
        <li class="burst-card">
          <header class="card-head">
            <a href="#/burst?id={g.id}" class="head-link">
              <span class="when">{fmtTime(g.start_time)}</span>
              <span class="badge mono">{countOf(g.photo_count, "shot")}</span>
            </a>
          </header>
          <!--
            Horizontal filmstrip — every thumb is its own link to
            PhotoDetail with `browseContext` scoped to this burst, so
            arrow navigation in the viewer stays inside the group.
            Click on the header opens the burst detail (the existing
            "compare and pick" surface).
          -->
          <div class="strip">
            {#each slots as slot (slot.id)}
              <a
                class="strip-cell"
                href="#/photo?id={slot.id}"
                onclick={() => browseContext.set(`burst:${g.id}`, memberIds)}
                aria-label="Open photo {slot.id}"
                use:thumbnailOnVisible={{
                  id: slot.id,
                  thumbnailPath: slot.thumbnailPath,
                  onReady: (path) => patchCoverThumbnail(g.id, slot.id, path),
                }}
              >
                {#if slot.thumbnailPath}
                  <img src={thumbUrl(libraryStore.driveRoot, slot.thumbnailPath) ?? ""} alt="" loading="lazy" />
                {/if}
              </a>
            {/each}
            {#if g.photo_count > slots.length}
              <a class="strip-more" href="#/burst?id={g.id}">
                +{g.photo_count - slots.length} more
              </a>
            {/if}
          </div>
        </li>
      {/each}
      </ul>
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
  .virtual-row { position: absolute; inset-inline: 0; margin: 0; }
  .count { font-size: var(--t-sm); color: var(--ink); }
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
  .run-status { font-size: var(--t-sm); color: var(--ink-soft); }

  .card-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: var(--s-3);
  }
  .more-row {
    display: flex;
    justify-content: center;
    padding: var(--s-5) 0 0;
  }
  .burst-card {
    background: var(--bg-card);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    overflow: hidden;
    content-visibility: auto;
    contain-intrinsic-size: 320px 260px;
    transition: border-color var(--t-fast) var(--ease);
  }
  .burst-card:hover { border-color: var(--accent); }
  .card-head {
    border-bottom: 1px solid var(--line-soft);
  }
  .head-link {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--s-3);
    padding: var(--s-3) var(--s-4);
    color: inherit;
    text-decoration: none;
  }
  .head-link:hover { background: var(--bg-paper); }
  .burst-card .when {
    font-size: var(--t-base);
    font-weight: 500;
    color: var(--ink);
  }
  .burst-card .badge {
    font-size: var(--t-xs);
    color: var(--ink-muted);
  }
  .strip {
    display: flex;
    gap: 4px;
    overflow-x: auto;
    padding: var(--s-3) var(--s-4);
    scrollbar-width: thin;
  }
  .strip-cell {
    flex: 0 0 auto;
    width: 140px;
    height: 140px;
    background: var(--bg-elev);
    overflow: hidden;
    border-radius: var(--r-sm);
    display: block;
    transition: filter var(--t-fast) var(--ease),
                box-shadow var(--t-fast) var(--ease);
  }
  .strip-cell:hover {
    filter: brightness(1.06);
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .strip-cell img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .strip-more {
    flex: 0 0 auto;
    align-self: center;
    padding: 0 var(--s-4);
    font-size: var(--t-sm);
    color: var(--ink-muted);
    text-decoration: none;
    white-space: nowrap;
  }
  .strip-more:hover { color: var(--accent); }
</style>
