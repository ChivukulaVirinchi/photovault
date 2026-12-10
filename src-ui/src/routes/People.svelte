<script lang="ts">
  import { countOf } from "../lib/format";
  import { onMount } from "svelte";
  import { commandErrorMessage } from "../lib/api";
  import { routeCache } from "../lib/stores/routeCache.svelte";
  import { people, settings, type FaceDetailDto } from "../lib/api/all";
  import { libraryStore } from "../lib/stores/library.svelte";
  import { library } from "../lib/api/library";
  import { jobs } from "../lib/stores/jobs.svelte";
  import { events } from "../lib/api/events";
  import { toasts } from "../lib/stores/toast.svelte";
  import { thumbUrl } from "../lib/thumbnail";
  import PageHeader from "../lib/components/PageHeader.svelte";
  import AssetSetup from "../lib/components/AssetSetup.svelte";
  import SamePersonCard from "../lib/components/SamePersonCard.svelte";
  import PeopleQuestionCard from "../lib/components/PeopleQuestionCard.svelte";
  import { assetSetup } from "../lib/stores/assetSetup.svelte";
  import type { PersonDto } from "../lib/api/types";

  let clusters = $state<PersonDto[]>([]);
  let liveFaces = $state<FaceDetailDto[]>([]);
  // Main grid holds clusters with 2+ photos — the people Smriti has
  // actually grouped. Singletons (clusters with exactly one photo) are
  // shown in a secondary section below; they're faces detected but not
  // yet recognised across multiple photos. Without this split, small
  // libraries where every face is unique end up with an empty People
  // view even after detection ran successfully.
  function isNamed(c: PersonDto): boolean {
    return !!c.name?.trim();
  }

  // Your people first (named, you, or front and centre on several days);
  // people only ever in the background are folded away, and people set
  // aside are kept apart where they can be brought back.
  const yours = $derived(
    clusters
      .filter((c) => c.close !== false && !c.set_aside && (c.photo_count >= 2 || isNamed(c) || c.is_you))
      .sort((a, b) => Number(!!b.is_you) - Number(!!a.is_you)),
  );
  const others = $derived(clusters.filter((c) => !c.set_aside && !yours.includes(c)));
  // Someone in a few photos (a relative at one wedding) isn't "seen once".
  const othersFew = $derived(
    others.filter((c) => c.photo_count >= 2).sort((a, b) => b.photo_count - a.photo_count),
  );
  const othersOnce = $derived(others.filter((c) => c.photo_count < 2));

  /// "Not a person": a statue, a face on a T-shirt or a poster. Faces that
  /// look like it then stay out of People too.
  async function notAPerson(c: PersonDto, e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    if (!confirm("Not a person? (a statue, a print, a poster)\n\nThe photo stays. This face, and faces that look like it, are left out of People.")) return;
    try {
      await people.delete(c.id);
    } catch (err) {
      toasts.error(commandErrorMessage(err));
    }
  }
  const setAside = $derived(clusters.filter((c) => c.set_aside));
  let showOthers = $state(false);
  let showSetAside = $state(false);

  async function bringBack(c: PersonDto) {
    try {
      await people.setAside(c.id, false);
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    }
  }
  let error = $state<string | null>(null);
  let loading = $state(true);
  let pendingPhotos = $state(0);
  let unconfirmedTotal = $state(0);
  /// How many faces needed checking when the user last said "Not now".
  let asking = $state(false);
  let verifyDismissedAt = $state<number | null>(null);
  /// The banner returns only once clearly more faces need checking.
  const showVerify = $derived(
    unconfirmedTotal > 0 &&
      (verifyDismissedAt == null ||
        (unconfirmedTotal >= verifyDismissedAt * 1.25 && unconfirmedTotal - verifyDismissedAt >= 20)),
  );
  let clustersWithUnconfirmed = $state(0);
  let showModelUpgradeBanner = $state(false);
  let faceActionBusy = $state(false);
  let pageEl = $state<HTMLDivElement | undefined>(undefined);
  let mounted = true;
  let loadSeq = 0;
  let liveSeq = 0;
  let pendingSeq = 0;
  let chunkRefreshRaf = 0;
  const scrollStorageKey = $derived(`smriti:people-scroll:${libraryStore.driveRoot ?? "closed"}`);

  function saveScroll() {
    if (!pageEl) return;
    try { sessionStorage.setItem(scrollStorageKey, String(pageEl.scrollTop)); } catch {}
  }

  function restoreScroll() {
    const raw = (() => { try { return sessionStorage.getItem(scrollStorageKey); } catch { return null; } })();
    const y = raw ? Number(raw) : 0;
    if (!Number.isFinite(y) || y <= 0) return;
    requestAnimationFrame(() => {
      if (mounted && pageEl) pageEl.scrollTop = y;
    });
  }
  async function checkModelUpgrade() {
    try {
      const s = await settings.get();
      if (!mounted) return;
      if (s.face_embedder_model === "adaface_ir101_webface12m.onnx" &&
          !localStorage.getItem("smriti_model_upgrade_dismissed")) {
        showModelUpgradeBanner = true;
      }
    } catch {}
  }
  async function reRunFacesFromScratch() {
    if (faceActionBusy || running) return;
    if (
      !confirm(
        "Look for faces again with the improved recognition?\n\nPeople and the names you gave them will be cleared and found again.",
      )
    )
      return;
    faceActionBusy = true;
    try {
      await people.resetAll();
    } catch (e) {
      if (mounted) {
        const msg = commandErrorMessage(e);
        error = msg;
        toasts.error(`Couldn't reset faces: ${msg}`);
      }
      return;
    } finally {
      if (mounted) faceActionBusy = false;
    }
    if (!mounted) return;
    localStorage.setItem("smriti_model_upgrade_dismissed", "1");
    showModelUpgradeBanner = false;
    startFaceProcessing();
  }
  function dismissVerify() {
    verifyDismissedAt = unconfirmedTotal;
    void library.uiState("people.verify_dismissed_at", String(unconfirmedTotal)).catch(() => {});
  }

  function dismissModelUpgrade() {
    localStorage.setItem("smriti_model_upgrade_dismissed", "1");
    showModelUpgradeBanner = false;
  }
  // Engine emits a `chunks_flushed` counter that bumps every time the
  // writer thread commits a batch to disk. We track the last value the
  // page reloaded against and refetch whenever it advances — that's how
  // newly-found faces stream into the grid mid-run.
  let lastSeenChunks = $state(0);
  let lastSeenJob = $state<string | null>(null);
  let refreshInFlight = false;
  let refreshDirty = false;

  // Live state from the global jobs store. The job runs in tokio::spawn
  // and is independent of this component's lifecycle, so reading from
  // the store is the only way to know what's actually happening.
  const facesJob = $derived(jobs.byKind("faces"));
  const running = $derived(jobs.isRunning("faces"));
  const progressPct = $derived.by(() => {
    const j = facesJob;
    if (!j || !j.total || j.total <= 0) return null;
    return Math.min(100, Math.round((j.processed / j.total) * 100));
  });

  async function load(background = false) {
    const seq = ++loadSeq;
    error = null;
    // Stale-while-revalidate: paint the cached grid instantly on a repeat
    // visit, then always refetch — clusters change while a face job runs
    // (the chunks_flushed watcher above reloads), so the cache is an
    // accelerator, never a source of truth. The faces-job completion
    // hook invalidates it outright.
    const cached = routeCache.peek<typeof clusters>("people:clusters");
    if (cached) {
      clusters = cached;
      restoreScroll();
    } else if (!background) {
      loading = true;
    }
    try {
      const next = await people.list({});
      if (!mounted || seq !== loadSeq) return;
      clusters = next;
      routeCache.put("people:clusters", next);
      restoreScroll();
    } catch (e) {
      if (!mounted || seq !== loadSeq) return;
      error = commandErrorMessage(e);
    } finally {
      if (mounted && seq === loadSeq) loading = false;
    }
  }

  async function loadLiveFaces() {
    const seq = ++liveSeq;
    const job = facesJob?.id;
    try {
      const page = await people.unclusteredFaces(null, 24, true);
      if (!mounted || seq !== liveSeq || facesJob?.id !== job || !running) return;
      liveFaces = page.items;
    } catch {
      // Non-critical: the canonical People grid still loads normally.
    }
  }

  async function loadPending() {
    const seq = ++pendingSeq;
    try {
      const [r, review, dismissed] = await Promise.all([
        people.pendingFaceCount(),
        people.reviewFaceCount(),
        library.uiState("people.verify_dismissed_at").catch(() => null),
      ]);
      if (!mounted || seq !== pendingSeq) return;
      pendingPhotos = r.pending_photos;
      verifyDismissedAt = dismissed == null ? null : Number(dismissed);
      unconfirmedTotal = review.unconfirmed_total;
      clustersWithUnconfirmed = review.clusters_with_unconfirmed;
    } catch {
      // silent — banner just hides
    }
  }

  async function startFaceProcessing() {
    if (running || faceActionBusy) return;
    if (!assetSetup.ready?.faces) return;
    const root = libraryStore.driveRoot;
    faceActionBusy = true;
    // Optimistic placeholder so the user sees the click registered
    // even on a cold-started ONNX worker (which can take 2-3 s before
    // the first real progress event lands). Replaced with the real
    // job-id as soon as the IPC returns.
    const placeholderId = `pending-faces-${Date.now()}`;
    jobs.register(placeholderId, "faces");
    try {
      const r = await people.startProcessing();
      toasts.success("Looking for faces — feel free to navigate away.");
      jobs.dismiss(placeholderId);
      if (libraryStore.driveRoot !== root) return;
      jobs.register(r.job_id, "faces");
    } catch (e) {
      jobs.dismiss(placeholderId);
      if (!mounted || libraryStore.driveRoot !== root) return;
      const msg = commandErrorMessage(e);
      error = msg;
      toasts.error(`Couldn't start face detection: ${msg}`);
    } finally {
      if (mounted) faceActionBusy = false;
    }
  }

  async function refreshLive() {
    if (refreshInFlight) { refreshDirty = true; return; }
    refreshInFlight = true;
    try {
      do {
        refreshDirty = false;
        await Promise.all([load(true), loadLiveFaces()]);
      } while (refreshDirty && mounted && running);
    } finally { refreshInFlight = false; }
  }

  $effect(() => {
    const job = facesJob?.id ?? null;
    if (job !== lastSeenJob) {
      lastSeenJob = job;
      lastSeenChunks = 0;
      liveSeq++;
      liveFaces = [];
      if (chunkRefreshRaf !== 0) cancelAnimationFrame(chunkRefreshRaf);
      chunkRefreshRaf = 0;
    }
    const c = facesJob?.chunks_flushed ?? 0;
    if (c > lastSeenChunks) {
      lastSeenChunks = c;
      // Coalesce writer notifications to a paint; refreshLive serializes
      // any additional work that arrives while the request is running.
      if (chunkRefreshRaf === 0) {
        chunkRefreshRaf = requestAnimationFrame(() => {
          chunkRefreshRaf = 0;
          if (!mounted) return;
          void refreshLive();
        });
      }
    }
  });

  // When a faces job finishes, refetch to pick up the final cluster
  // set, AND surface the engine's result message as a toast so a fast
  // run (e.g., "0 photos to process" or "model not found") isn't
  // visually silent. We track ids we've already toasted so we don't
  // re-toast on every reactivity tick after completion.
  let toastedJobIds = new Set<string>();
  $effect(() => {
    if (!facesJob) return;
    if (facesJob.status === "complete" && !toastedJobIds.has(facesJob.id)) {
      toastedJobIds.add(facesJob.id);
      load();
      liveFaces = [];
      const msg = facesJob.message || "Face detection finished.";
      if (facesJob.message?.toLowerCase().startsWith("face detection failed")) {
        toasts.error(msg);
      } else {
        toasts.success(msg);
      }
    }
  });

  // New faces show live in the header while a run is going; a toast per
  // batch only buried other messages.

  onMount(() => {
    mounted = true;
    load();
    loadLiveFaces();
    loadPending();
    checkModelUpgrade();
    // A correction elsewhere regrouped people: show the new groups quietly.
    const regrouped = events.onPeopleRegrouped(() => {
      if (!mounted) return;
      void load(true);
      void loadPending();
    });
    return () => {
      void regrouped.then((stop) => stop());
      saveScroll();
      mounted = false;
      loadSeq += 1;
      liveSeq += 1;
      pendingSeq += 1;
      if (chunkRefreshRaf !== 0) {
        cancelAnimationFrame(chunkRefreshRaf);
        chunkRefreshRaf = 0;
      }
    };
  });

  // Refresh pending count when a face job completes (so the banner
  // reflects what's actually left after the run).
  $effect(() => {
    if (facesJob?.status === "complete") {
      loadPending();
    }
  });
</script>

<PageHeader title="People">
  {#if !loading}<span class="count mono">{yours.length.toLocaleString()}{" "}<span class="muted">{yours.length === 1 ? "person" : "people"}</span></span>{/if}
  {#if running && facesJob}
    <span class="run-status mono">
      {#if facesJob.total}
        {facesJob.processed.toLocaleString()} / {facesJob.total.toLocaleString()}
        <span class="muted">·</span>
        {(facesJob.faces_found ?? 0).toLocaleString()} face{(facesJob.faces_found ?? 0) === 1 ? "" : "s"} found
      {:else}
        <span class="muted">Getting ready…</span>
      {/if}
    </span>
    <button class="ghost" disabled>Finding…</button>
  {:else}
    <a class="ghost review-link" href="#/review-faces">Review faces</a>
    <button class="primary" onclick={startFaceProcessing} disabled={running || faceActionBusy || !assetSetup.ready?.faces}>Find faces</button>
  {/if}
</PageHeader>
<AssetSetup feature="faces" />

{#if running && facesJob && progressPct != null}
  <div class="progress" aria-label="Face detection progress">
    <div class="bar"><div class="fill" style="width: {progressPct}%"></div></div>
  </div>
{/if}

{#if !running && showModelUpgradeBanner}
  <div class="resume-banner" style="border-color: var(--accent); background: color-mix(in oklab, var(--bg-card) 80%, var(--accent) 15%)">
    <div class="resume-text">
      <strong>Model upgraded</strong>
      Smriti now recognises faces better.
      Re-run face detection to apply the improved embeddings.
    </div>
    <button class="primary" onclick={reRunFacesFromScratch} disabled={running || faceActionBusy || !assetSetup.ready?.faces}>Re-run detection</button>
    <button class="ghost" onclick={dismissModelUpgrade} disabled={faceActionBusy}>Dismiss</button>
  </div>
{/if}

{#if !running && pendingPhotos > 0}
  <div class="resume-banner">
    <div class="resume-text">
      <strong>{pendingPhotos.toLocaleString()}</strong>
      photo{pendingPhotos === 1 ? "" : "s"} still need face detection.
      <span class="hint">
        Pick up where you left off — works even if you moved the drive from another machine.
      </span>
    </div>
    <button class="primary" onclick={startFaceProcessing} disabled={running || faceActionBusy || !assetSetup.ready?.faces}>Resume detection</button>
  </div>
{/if}

{#if !running && showVerify}
  <div class="resume-banner verify-banner">
    <div class="resume-text">
      <strong>{unconfirmedTotal.toLocaleString()}</strong>
      face{unconfirmedTotal === 1 ? "" : "s"} to check across {clustersWithUnconfirmed} {clustersWithUnconfirmed === 1 ? "person" : "people"}.
      <span class="hint">
        Some might not be who Smriti thinks they are.
      </span>
    </div>
    <a class="primary" href="#/review-faces" style="text-decoration:none;display:inline-flex;align-items:center;padding:7px 14px;border-radius:var(--r-md);font-weight:600">Check now</a>
    <button class="ghost" onclick={dismissVerify}>Not now</button>
  </div>
{/if}

{#if error}<p class="error" style="padding: var(--s-3) var(--s-7)">{error}</p>{/if}

<div class="page" bind:this={pageEl} onscroll={saveScroll}>
    {#if running && liveFaces.length > 0}
      <section class="live-faces">
        <header class="live-head">
          <h3 class="live-title">
            Faces just detected
            <span class="singletons-count mono">{(facesJob?.faces_found ?? 0).toLocaleString()}</span>
          </h3>
        </header>
        <div class="singletons-grid">
          {#each liveFaces as f (f.face_id)}
            <a class="singleton-card" href="#/photo?id={f.photo_id}" aria-label="Photo">
              <div class="singleton-frame">
                {#if f.thumbnail_path}
                  <img src={thumbUrl(libraryStore.driveRoot, f.thumbnail_path) ?? ""} alt="" />
                {:else}
                  <span class="placeholder small">·</span>
                {/if}
              </div>
            </a>
          {/each}
        </div>
      </section>
    {/if}


  {#if loading}
    <!-- The shape of the page while it loads, not a blank one. -->
    <div class="grid skeleton" aria-busy="true" aria-label="Loading people">
      {#each Array(12) as _, i (i)}
        <div class="card"><div class="frame"></div><div class="caption"><span class="bar"></span></div></div>
      {/each}
    </div>
  {:else if clusters.length === 0 && !running}
    <div class="empty">
      <p>No people yet. Let Smriti look for faces to find the people in your photos.</p>
      <button class="primary" onclick={startFaceProcessing} disabled={running || faceActionBusy || !assetSetup.ready?.faces}>Find faces</button>
    </div>
  {:else if clusters.length === 0 && running}
    <div class="empty">
      <p class="working">Looking through your photos. Faces will appear here as they're found — feel free to navigate away.</p>
    </div>
  {:else}
    {#if !running}
      <!-- One prompt at a time: a question first, then a pair to compare. -->
      <PeopleQuestionCard bind:asking onchange={() => load(true)} />
      {#if !asking}
        <SamePersonCard onchange={() => load(true)} />
      {/if}
    {/if}
    {#if yours.length > 0}
      <div class="grid">
        {#each yours as c (c.id)}
          <a class="card" href="#/person?id={c.id}">
            <div class="frame">
              {#if c.representative_thumbnail_path}
                <img src={thumbUrl(libraryStore.driveRoot, c.representative_thumbnail_path) ?? ""} alt="" />
              {:else}
                <span class="placeholder small">no face</span>
              {/if}
            </div>
            <div class="caption">
              <strong class="name">{c.name ?? (c.is_you ? "You" : "Unnamed")}</strong>
              <span class="count mono">{c.is_you && c.name ? "You · " : ""}{countOf(c.photo_count, "photo")}</span>
            </div>
          </a>
        {/each}
      </div>
    {/if}

    {#if others.length > 0}
      <section class="singletons" class:alone={yours.length === 0}>
        <header class="singletons-head">
          <button class="fold" onclick={() => (showOthers = !showOthers)} aria-expanded={showOthers || yours.length === 0}>
            <h3 class="singletons-title">
              Others in your photos
              <span class="singletons-count mono">{others.length.toLocaleString()}</span>
            </h3>
          </button>
          <p class="singletons-hint">
            People in only a few photos, or only in the background. Open one to name them{yours.length > 0 ? " or join them to someone above" : ""}; × removes a face that isn't a person.
          </p>
        </header>
        {#if showOthers || yours.length === 0}
          {#each [{ label: "Seen a few times", list: othersFew }, { label: "Seen once", list: othersOnce }] as part (part.label)}
            {#if part.list.length > 0}
              <h4 class="singletons-sub">{part.label} <span class="mono">{part.list.length.toLocaleString()}</span></h4>
              <div class="singletons-grid">
                {#each part.list as c (c.id)}
                  <div class="singleton-wrap">
                    <a class="singleton-card" href="#/person?id={c.id}">
                      <div class="singleton-frame">
                        {#if c.representative_thumbnail_path}
                          <img src={thumbUrl(libraryStore.driveRoot, c.representative_thumbnail_path) ?? ""} alt="" />
                        {:else}
                          <span class="placeholder small">·</span>
                        {/if}
                      </div>
                      {#if c.name}
                        <span class="singleton-name">{c.name}</span>
                      {:else if c.photo_count >= 2}
                        <span class="singleton-name mono">{c.photo_count} photos</span>
                      {/if}
                    </a>
                    <button class="not-person" title="Not a person: a statue, a print, a poster" aria-label="Not a person" onclick={(e) => notAPerson(c, e)}>×</button>
                  </div>
                {/each}
              </div>
            {/if}
          {/each}
        {/if}
      </section>
    {/if}

    {#if setAside.length > 0}
      <section class="singletons">
        <header class="singletons-head">
          <button class="fold" onclick={() => (showSetAside = !showSetAside)} aria-expanded={showSetAside}>
            <h3 class="singletons-title">
              Set aside
              <span class="singletons-count mono">{setAside.length.toLocaleString()}</span>
            </h3>
          </button>
          <p class="singletons-hint">
            Left out of People, titles and questions. Their photos are all still here.
          </p>
        </header>
        {#if showSetAside}
          <div class="singletons-grid">
            {#each setAside as c (c.id)}
              <div class="singleton-card">
                <a class="singleton-frame" href="#/person?id={c.id}">
                  {#if c.representative_thumbnail_path}
                    <img src={thumbUrl(libraryStore.driveRoot, c.representative_thumbnail_path) ?? ""} alt="" />
                  {:else}
                    <span class="placeholder small">·</span>
                  {/if}
                </a>
                <button class="link-button" onclick={() => bringBack(c)}>Bring back</button>
              </div>
            {/each}
          </div>
        {/if}
      </section>
    {/if}
  {/if}
</div>

<style>
  .page {
    padding: var(--s-5) var(--s-7) var(--s-7);
    flex: 1;
    overflow-y: auto;
  }
  .count {
    font-size: var(--t-sm);
    color: var(--ink);
  }
  .run-status {
    font-size: var(--t-sm);
    color: var(--ink-soft);
  }
  .review-link {
    text-decoration: none;
    font-size: var(--t-sm);
    padding: 6px 14px;
  }
  .progress {
    padding: 0 var(--s-7);
  }
  .bar {
    height: 3px;
    background: var(--bg-card);
    border-radius: 2px;
    overflow: hidden;
  }
  .bar .fill {
    height: 100%;
    background: var(--accent);
    transition: width 280ms cubic-bezier(0.22, 0.61, 0.36, 1);
  }
  .resume-banner {
    margin: var(--s-3) var(--s-7) var(--s-2);
    padding: var(--s-3) var(--s-4);
    border: 1px solid color-mix(in oklab, var(--line) 60%, var(--accent) 40%);
    background: color-mix(in oklab, var(--bg-card) 80%, var(--accent) 20%);
    border-radius: 8px;
    display: flex;
    align-items: center;
    gap: var(--s-4);
  }
  .resume-banner .resume-text {
    flex: 1;
    color: var(--ink);
    font-size: var(--t-sm);
  }
  .resume-banner .resume-text strong {
    color: var(--ink);
    font-weight: 600;
  }
  .resume-banner .resume-text .hint {
    display: block;
    margin-top: 2px;
    color: var(--ink-muted);
    font-size: var(--t-xs);
    line-height: 1.4;
  }

  .empty {
    padding: var(--s-9) var(--s-5);
    text-align: center;
    display: flex;
    flex-direction: column;
    gap: var(--s-4);
    align-items: center;
    max-width: 42ch;
    margin: 0 auto;
  }
  .empty p {
    color: var(--ink-soft);
    line-height: 1.55;
  }
  .empty p.working { color: var(--ink); }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(124px, 1fr));
    gap: var(--s-5) var(--s-3);
  }
  .card {
    color: inherit;
    display: flex;
    flex-direction: column;
    gap: var(--s-2);
    text-align: center;
    text-decoration: none;
    content-visibility: auto;
    contain-intrinsic-size: 180px 220px;
  }
  .frame {
    aspect-ratio: 1;
    min-width: 0;
    background: var(--bg-card);
    border-radius: 50%;
    overflow: hidden;
    position: relative;
    border: 1px solid var(--line);
    display: flex;
    align-items: center;
    justify-content: center;
    transition: border-color var(--t-fast) var(--ease),
                box-shadow var(--t-fast) var(--ease);
  }
  .card:hover .frame {
    border-color: var(--accent);
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .frame img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    transition: transform var(--t-slow) var(--ease);
  }
  .card:hover .frame img { transform: scale(1.05); }
  .placeholder {
    color: var(--ink-faint);
  }
  .caption {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 0 var(--s-1);
  }
  .name {
    font-family: var(--font-display);
    font-size: var(--t-base);
    font-weight: 500;
    font-variation-settings: "opsz" 18;
    color: var(--ink);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .caption .count {
    font-size: var(--t-xs);
    color: var(--ink-muted);
  }
  .small { font-size: var(--t-xs); }

  .live-faces {
    margin-bottom: var(--s-7);
    padding-bottom: var(--s-5);
    border-bottom: 1px solid var(--line-soft);
  }
  .live-head {
    margin-bottom: var(--s-3);
  }
  .live-title {
    font-family: var(--font-display);
    font-size: var(--t-base);
    font-weight: 500;
    color: var(--ink-soft);
    margin: 0;
    display: inline-flex;
    align-items: baseline;
    gap: var(--s-2);
  }

  /* Singletons section — faces detected in a single photo each.
     De-emphasized vs the main grid so a long tail of one-shot faces
     doesn't drown the primary content. */
  .singletons {
    margin-top: var(--s-8);
    padding-top: var(--s-5);
    border-top: 1px solid var(--line-soft);
  }
  .singletons.alone {
    margin-top: 0;
    padding-top: 0;
    border-top: 0;
  }
  .singletons-head {
    margin-bottom: var(--s-4);
    max-width: 64ch;
  }
  .fold {
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
    color: inherit;
    text-align: left;
  }
  .fold:hover .singletons-title { color: var(--ink); }
  .fold .singletons-title::after {
    content: "›";
    display: inline-block;
    margin-left: var(--s-2);
    color: var(--ink-muted);
    transition: transform var(--t-fast) var(--ease);
  }
  .fold[aria-expanded="true"] .singletons-title::after { transform: rotate(90deg); }
  .link-button {
    background: none;
    border: 0;
    padding: 0;
    font-size: var(--t-xs);
    color: var(--accent);
    cursor: pointer;
  }
  .singletons-title {
    font-family: var(--font-display);
    font-size: var(--t-lg);
    font-weight: 500;
    font-variation-settings: "opsz" 24;
    color: var(--ink-soft);
    margin: 0 0 var(--s-2);
    letter-spacing: -0.012em;
    display: inline-flex;
    align-items: baseline;
    gap: var(--s-2);
  }
  .singletons-count {
    font-size: var(--t-xs);
    color: var(--ink-faint);
    font-weight: 400;
    letter-spacing: 0.04em;
  }
  .singletons-hint {
    color: var(--ink-muted);
    font-size: var(--t-sm);
    line-height: 1.55;
    margin: 0;
  }
  .singletons-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(92px, 1fr));
    gap: var(--s-3) var(--s-2);
  }
  .singleton-card {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: center;
    text-decoration: none;
    content-visibility: auto;
    contain-intrinsic-size: 92px 120px;
    color: inherit;
    opacity: 0.78;
    transition: opacity var(--t-fast) var(--ease);
  }
  .singleton-card:hover { opacity: 1; }
  .singletons-sub {
    font-size: var(--t-xs);
    font-weight: 500;
    color: var(--ink-muted);
    margin: var(--s-4) 0 var(--s-2);
  }
  .singletons-sub .mono { color: var(--ink-faint, var(--ink-muted)); margin-left: 4px; }
  .singleton-wrap { position: relative; }
  .not-person {
    position: absolute;
    top: -4px;
    right: 6px;
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 1px solid var(--line);
    background: var(--bg-paper);
    color: var(--ink-muted);
    font-size: 14px;
    line-height: 1;
    padding: 0;
    cursor: pointer;
    opacity: 0;
    transition: opacity var(--t-fast) var(--ease);
  }
  .singleton-wrap:hover .not-person,
  .not-person:focus-visible { opacity: 1; }
  .not-person:hover { color: var(--danger, #b3261e); border-color: currentColor; }
  .singleton-frame {
    aspect-ratio: 1;
    min-width: 0;
    background: var(--bg-card);
    border-radius: 50%;
    overflow: hidden;
    border: 1px solid var(--line);
    display: flex;
    align-items: center;
    justify-content: center;
    transition: border-color var(--t-fast) var(--ease),
                box-shadow var(--t-fast) var(--ease);
  }
  .singleton-frame img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .singleton-card:hover .singleton-frame {
    border-color: var(--accent);
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .singleton-name {
    font-size: var(--t-2xs);
    color: var(--ink-muted);
    font-family: var(--font-body);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 0 var(--s-1);
  }
  .skeleton .frame {
    background: var(--bg-card);
    animation: breathe 1.6s ease-in-out infinite;
  }
  .skeleton .bar {
    display: block;
    width: 50%;
    height: 0.8em;
    margin: 0 auto;
    border-radius: 4px;
    background: var(--bg-card);
  }
  @keyframes breathe {
    50% { opacity: 0.55; }
  }
  @media (prefers-reduced-motion: reduce) {
    .skeleton .frame { animation: none; }
  }
</style>
