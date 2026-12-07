<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWebview, type DragDropEvent } from "@tauri-apps/api/webview";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { library } from "../lib/api/library";
  import { commandErrorMessage } from "../lib/api";
  import type { PhotoSummaryDto } from "../lib/api/types";
  import { jobs } from "../lib/stores/jobs.svelte";
  import { thumbUrl } from "../lib/thumbnail";

  let dragOver = $state(false);
  let pickError = $state<string | null>(null);
  let compatPhotos = $state<PhotoSummaryDto[]>([]);
  let compatTotal = $state<number | null>(null);
  let compatLoading = $state(false);
  let compatError = $state<string | null>(null);
  let compatLoaded = $state(false);
  let compatSeq = 0;
  let mounted = true;
  const importingTakeout = $derived(jobs.isRunning("takeout"));

  function shortRoot(p: string): string {
    const parts = p.split(/[\\/]/).filter(Boolean);
    return parts[parts.length - 1] ?? p;
  }

  /// The folder name, plus where it lives when another library in the
  /// list has the same name: "Original Phone Pics · D:" and
  /// "Original Phone Pics · photoprism".
  function libraryTitle(p: string, all: string[]): string {
    const name = shortRoot(p);
    if (all.filter((q) => shortRoot(q) === name).length < 2) return name;
    const parts = p.split(/[\\/]/).filter(Boolean);
    return parts.length >= 2 ? `${name} · ${parts[parts.length - 2]}` : name;
  }

  async function browseForFolder() {
    pickError = null;
    try {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: "Choose a folder to open as a library",
      });
      const path = Array.isArray(selected) ? selected[0] : selected;
      if (!path) return;
      if (!mounted) return;
      try {
        await libraryStore.open(path);
      } catch {}
    } catch {
      if (!mounted) return;
      pickError =
        "Couldn't open the folder picker. Please use the Smriti app, not a web browser.";
    }
  }

  async function startTakeoutImport(paths?: string[]) {
    pickError = null;
    try {
      let archives = paths;
      if (!archives) {
        const selected = await openDialog({
          directory: false,
          multiple: true,
          title: "Choose all Google Takeout ZIP files",
          filters: [{ name: "Google Takeout ZIP", extensions: ["zip"] }],
        });
        archives = Array.isArray(selected) ? selected : selected ? [selected] : [];
      }
      if (archives.length === 0) return;
      const selectedDestination = await openDialog({
        directory: true,
        multiple: false,
        title: "Choose where Smriti should keep the imported photos",
      });
      const destination = Array.isArray(selectedDestination)
        ? selectedDestination[0]
        : selectedDestination;
      if (!destination) return;
      await libraryStore.open(destination, { scan: false });
      const placeholderId = `pending-takeout-${Date.now()}`;
      jobs.register(placeholderId, "takeout");
      try {
        const result = await library.importGoogleTakeout(archives);
        jobs.dismiss(placeholderId);
        jobs.register(result.job_id, "takeout");
      } catch (error) {
        jobs.dismiss(placeholderId);
        throw error;
      }
    } catch (error) {
      if (mounted) pickError = commandErrorMessage(error);
    }
  }

  async function handleDrop(paths: string[]) {
    if (paths.length === 0) return;
    if (paths.every((path) => path.toLowerCase().endsWith(".zip"))) {
      await startTakeoutImport(paths);
      return;
    }
    const first = paths[0];
    if (!mounted) return;
    try { await libraryStore.open(first); } catch {}
  }

  const extraRemembered = $derived(
    libraryStore.remembered.filter(
      (p) => !libraryStore.drives.some((d) => d.path === p),
    ),
  );
  /// On a drive that is plugged in now (unknown until drives are listed).
  const connected = (p: string) =>
    libraryStore.drives.length === 0 ||
    libraryStore.drives.some((d) => p.toLowerCase().startsWith(d.path.toLowerCase()));
  const schemaTooNew = $derived(
    libraryStore.unsupportedSchema ??
      (libraryStore.lastError?.kind === "schema_too_new" ? libraryStore.lastError : null),
  );
  const canLoadMoreCompat = $derived(
    !compatError && (compatTotal == null || compatPhotos.length < compatTotal),
  );

  async function loadCompatPhotos(reset = false) {
    const seq = ++compatSeq;
    compatLoading = true;
    compatError = null;
    if (reset) {
      compatPhotos = [];
      compatTotal = null;
      compatLoaded = false;
    }
    try {
      const page = await library.compatPhotos(reset ? 0 : compatPhotos.length, 100);
      if (!mounted || seq !== compatSeq) return;
      compatPhotos = reset ? page.items : [...compatPhotos, ...page.items];
      compatTotal = page.total;
      compatLoaded = true;
    } catch (e) {
      if (!mounted || seq !== compatSeq) return;
      compatError = commandErrorMessage(e);
      compatLoaded = true;
    } finally {
      if (mounted && seq === compatSeq) compatLoading = false;
    }
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    mounted = true;
    getCurrentWebview()
      .onDragDropEvent((event) => {
        if (!mounted) return;
        const payload = event.payload as DragDropEvent;
        if (payload.type === "enter" || payload.type === "over") dragOver = true;
        else if (payload.type === "leave") dragOver = false;
        else if (payload.type === "drop") {
          dragOver = false;
          handleDrop(payload.paths);
        }
      })
      .then((u) => {
        if (cancelled) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      mounted = false;
      unlisten?.();
    };
  });

  $effect(() => {
    if (libraryStore.unsupportedSchema && !compatLoaded && !compatLoading) {
      void loadCompatPhotos(true);
    }
    if (!libraryStore.unsupportedSchema && (compatLoaded || compatPhotos.length > 0 || compatTotal != null || compatError)) {
      compatSeq += 1;
      compatPhotos = [];
      compatTotal = null;
      compatError = null;
      compatLoaded = false;
    }
  });
</script>

<main class="welcome" class:dropping={dragOver}>
  <div class="canvas">
    <header class="hero">
      <h1 class="hero-title display">Photographs.</h1>
      <p class="hero-sub">Everything you've kept.</p>
    </header>

    {#if schemaTooNew}
      <div class="schema-error">
        <p class="error">
          This library was made with a newer version of Smriti. Update Smriti to open it.
        </p>
        {#if libraryStore.driveRoot}
          <p class="schema-note mono">{libraryStore.driveRoot}</p>
        {/if}
      </div>
      {#if libraryStore.unsupportedSchema}
        <section class="compat-preview">
          <div class="compat-head">
            <h3 class="section-title">Read-only preview</h3>
            {#if compatTotal != null}
              <span class="compat-count">{compatPhotos.length} / {compatTotal}</span>
            {/if}
          </div>
          {#if compatError}
            <p class="error">{compatError}</p>
          {/if}
          {#if compatPhotos.length > 0}
            <div class="compat-grid">
              {#each compatPhotos as photo (photo.id)}
                <div class="compat-thumb">
                  {#if photo.thumbnail_path}
                    <img src={thumbUrl(libraryStore.driveRoot, photo.thumbnail_path) ?? ""} alt="" loading="lazy" />
                  {/if}
                </div>
              {/each}
            </div>
          {/if}
          {#if canLoadMoreCompat}
            <button class="ghost load-more" onclick={() => loadCompatPhotos(false)} disabled={compatLoading}>
              {compatLoading ? "Loading" : "Load more"}
            </button>
          {/if}
        </section>
      {/if}
    {:else if libraryStore.error}<p class="error">{libraryStore.error}</p>{/if}
    {#if pickError}<p class="error">{pickError}</p>{/if}

    {#if extraRemembered.length > 0}
      <section>
        <h3 class="section-title">Open again</h3>
        <ul class="drives">
          {#each extraRemembered as p (p)}
            <li>
              <button
                class="drive"
                disabled={libraryStore.loading}
                onclick={() => libraryStore.open(p).catch(() => {})}
              >
                <span class="drive-body">
                  <strong>{libraryTitle(p, extraRemembered)}</strong>
                  <span class="drive-path mono">{p}</span>
                </span>
                {#if !connected(p)}<span class="badge away">Not connected</span>{/if}
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if libraryStore.drives.length > 0}
      <section>
        <h3 class="section-title">Detected drives</h3>
        <ul class="drives">
          {#each libraryStore.drives as d (d.path)}
            <li>
              <button
                class="drive"
                disabled={libraryStore.loading}
                onclick={() => libraryStore.open(d.path).catch(() => {})}
              >
                <span class="drive-body">
                  <strong>{shortRoot(d.path)}</strong>
                  <span class="drive-path mono">{d.path}</span>
                </span>
                {#if d.has_photovault_db}
                  <span class="badge">Indexed</span>
                {:else}
                  <span class="badge fresh">New</span>
                {/if}
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    <div class="open-actions">
      <button class="primary cta" onclick={browseForFolder} disabled={libraryStore.loading}>
        Choose a folder
      </button>
      <p class="hint takeout-note">
        Or drop a folder here.
        <button
          class="takeout-link"
          onclick={() => startTakeoutImport()}
          disabled={libraryStore.loading || importingTakeout}
        >
          {importingTakeout ? "Importing Google Photos…" : "Import a Google Photos export"}
        </button>
      </p>
    </div>
  </div>

  <!-- Drag-drop overlay covers the whole window. -->
  <div class="drop-overlay" aria-hidden={!dragOver}>
    <div class="drop-stamp">
      <strong class="drop-title display">Open or import</strong>
      <span class="drop-sub">Drop a folder or all Takeout ZIPs</span>
    </div>
  </div>

</main>

<style>
  .welcome {
    height: 100vh;
    overflow-y: auto;
    background: var(--bg);
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding: var(--s-9) var(--s-5) var(--s-7);
    position: relative;
  }
  .canvas {
    width: 100%;
    max-width: 680px;
    display: flex;
    flex-direction: column;
    gap: var(--s-6);
  }

  .hero {
    display: flex;
    flex-direction: column;
    gap: var(--s-2);
    padding-bottom: var(--s-3);
  }
  .hero-title {
    font-size: var(--t-display);
    font-weight: 700;
    font-variation-settings: "opsz" 96, "wdth" 92;
    line-height: 0.95;
    letter-spacing: -0.04em;
    color: var(--ink);
    margin: 0;
  }
  .hero-sub {
    font-size: var(--t-lg);
    color: var(--ink-soft);
    line-height: 1.4;
    margin: 0;
  }

  .open-actions {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--s-2);
  }
  .cta {
    font-size: var(--t-base);
    padding: 11px 22px;
  }
  .primary.cta { font-weight: 600; }
  .takeout-note { margin: 0; }
  button.takeout-link {
    border: 0;
    border-radius: 0;
    padding: 0;
    color: var(--ink-soft);
    font-size: inherit;
    font-weight: 500;
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  button.takeout-link:hover { background: transparent; color: var(--ink); }
  .hint {
    font-size: var(--t-sm);
    color: var(--ink-muted);
  }
  .schema-error {
    display: flex;
    align-items: center;
    gap: var(--s-3);
    flex-wrap: wrap;
  }
  .schema-error .error {
    margin: 0;
  }
  .schema-note {
    width: 100%;
    margin: 0;
    color: var(--ink-muted);
    font-size: var(--t-xs);
    overflow-wrap: anywhere;
  }
  .compat-preview {
    display: flex;
    flex-direction: column;
    gap: var(--s-3);
  }
  .compat-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--s-3);
  }
  .compat-count {
    color: var(--ink-muted);
    font-size: var(--t-xs);
  }
  .compat-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(74px, 1fr));
    gap: 2px;
  }
  .compat-thumb {
    aspect-ratio: 1;
    background: var(--bg-card);
    overflow: hidden;
  }
  .compat-thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .load-more {
    align-self: flex-start;
    font-size: var(--t-sm);
    padding: 8px 12px;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: var(--s-3);
  }
  .section-title {
    font-size: var(--t-sm);
    font-weight: 600;
    color: var(--ink-muted);
    text-transform: uppercase;
    letter-spacing: 0.08em;
  }

  .drives {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .drive {
    width: 100%;
    display: grid;
    grid-template-columns: 1fr auto;
    align-items: center;
    gap: var(--s-4);
    padding: var(--s-4) var(--s-5);
    background: var(--bg-paper);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    text-align: left;
    color: var(--ink);
    transition: background var(--t-fast) var(--ease),
                border-color var(--t-fast) var(--ease);
  }
  .drive:hover {
    background: var(--bg-card);
    border-color: var(--accent);
  }
  .drive-body {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .drive-body strong {
    font-size: var(--t-lg);
    font-weight: 600;
    color: var(--ink);
  }
  .drive-path {
    font-size: var(--t-xs);
    color: var(--ink-faint);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge {
    font-size: var(--t-xs);
    padding: 3px 10px;
    border-radius: 999px;
    background: var(--accent-ghost);
    color: var(--accent);
    font-weight: 500;
    border: 1px solid transparent;
    flex-shrink: 0;
  }
  .badge.fresh, .badge.away {
    background: transparent;
    color: var(--ink-muted);
    border-color: var(--line);
  }

  /* ===== Drag-drop overlay ===== */
  .drop-overlay {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
    opacity: 0;
    transition: opacity var(--t-base-d) var(--ease);
    z-index: 50;
    background: rgba(0, 0, 0, 0);
  }
  .welcome.dropping .drop-overlay {
    opacity: 1;
    background: color-mix(in oklab, var(--accent) 12%, transparent);
    backdrop-filter: blur(2px);
  }
  .drop-stamp {
    display: flex;
    flex-direction: column;
    gap: var(--s-2);
    align-items: center;
    padding: var(--s-7) var(--s-8);
    border: 2px solid var(--accent);
    border-radius: var(--r-md);
    background: var(--bg-paper);
    transform: scale(0.96);
    transition: transform var(--t-slow) var(--ease-out);
  }
  .welcome.dropping .drop-stamp { transform: scale(1); }
  .drop-title {
    font-size: var(--t-3xl);
    font-weight: 700;
    font-variation-settings: "opsz" 60, "wdth" 92;
    letter-spacing: -0.02em;
    line-height: 1.05;
    color: var(--ink);
  }
  .drop-sub {
    font-size: var(--t-sm);
    color: var(--ink-soft);
  }

  @media (max-width: 560px) {
    .welcome { padding: var(--s-7) var(--s-4); }
    .hero-title { font-size: var(--t-3xl); }
  }
</style>
