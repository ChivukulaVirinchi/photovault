<script lang="ts">
  import { countOf } from "../lib/format";
  import { photoLabel } from "../lib/a11y";
  import { ignoreShortcut } from "../lib/keys";
  import { onMount, tick, untrack } from "svelte";
  import { commandErrorMessage } from "../lib/api";
  import { people, trash, type FaceDetailDto, type PastMerge } from "../lib/api/all";
  import { toasts } from "../lib/stores/toast.svelte";
  import { offerFaceUndo } from "../lib/faceUndo";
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
  import MergePersonDialog from "../lib/components/MergePersonDialog.svelte";
  import ReassignFaceDialog from "../lib/components/ReassignFaceDialog.svelte";
  import KSimilarDialog from "../lib/components/KSimilarDialog.svelte";
  import FaceCell from "../lib/components/FaceCell.svelte";
  import { events } from "../lib/api/events";
  import Check from "lucide-svelte/icons/check";
  import Search from "lucide-svelte/icons/search";
  import type { PersonDto, PhotoSummaryDto } from "../lib/api/types";
  import { createVirtualScroll } from "../lib/virtualizer.svelte";

  interface Props { id: number }
  let { id }: Props = $props();

  let person = $state<PersonDto | null>(null);
  let photos = $state<PhotoSummaryDto[]>([]);
  let personPhotoIds = $state<number[]>([]);
  let moreOpen = $state(false);
  let editing = $state(false);
  let editName = $state("");
  let error = $state<string | null>(null);
  let showAddDialog = $state(false);
  let showMergeDialog = $state(false);
  let pastMerges = $state<PastMerge[]>([]);
  let hiddenFromMemories = $state(false);
  let showReassignDialog = $state<number | null>(null);
  let showKSimilarDialog = $state(false);
  let unconfirmedFaces = $state<FaceDetailDto[]>([]);
  let nextCursor = $state<string | null>(null);
  let hasMore = $state(false);
  let loadingMore = $state(false);
  let scrollEl = $state<HTMLDivElement | undefined>(undefined);
  let verifyBusy = $state(false);
  let refreshRequested = $state(false);
  let actionBusy = $state(false);
  let loadSeq = 0;
  let mounted = true;
  let scrollRestored = false;
  let galleryColumns = $state(1);
  const GALLERY_ROW_HEIGHT = 190;
  const scrollStorageKey = $derived(`smriti:person-scroll:${id}`);
  const selectedVisibleIds = $derived(selection.listIn(photos.map((p) => p.id)));
  const ALL_IDS_NAV_LIMIT = 5000;
  const galleryRows = $derived.by(() =>
    Array.from({ length: Math.ceil(photos.length / galleryColumns) }, () => ({ height: GALLERY_ROW_HEIGHT })),
  );
  const galleryVirtual = createVirtualScroll({
    rows: () => galleryRows,
    scrollEl: () => scrollEl,
    overscan: 3,
  });

  async function notAPerson() {
    if (!person || actionBusy) return;
    const seq = loadSeq;
    const personId = id;
    const label = person.name ?? "this face";
    if (!confirm(`Remove ${label} as a person?\n\nTheir photos stay. Smriti won't group these faces into a person again.`)) return;
    try {
      actionBusy = true;
      await people.delete(person.id);
      if (!mounted || seq !== loadSeq || personId !== id) return;
      window.location.hash = "/people";
    } catch (e) { if (mounted && seq === loadSeq && personId === id) error = commandErrorMessage(e); }
    finally { if (mounted) actionBusy = false; }
  }

  function onCellClick(e: MouseEvent, photoId: number) {
    const ids = personPhotoIds.length > 0 ? personPhotoIds : photos.map((p) => p.id);
    const handled = handleCellClick(e, photoId, ids);
    if (!handled) browseContext.set(`person:${id}`, ids);
  }
  function patchThumbnail(photoId: number, thumbnailPath: string) {
    photos = photos.map((p) => (
      p.id === photoId ? { ...p, thumbnail_path: thumbnailPath } : p
    ));
  }
  async function bulkTrash() {
    if (actionBusy) return;
    const ids = selection.listIn(photos.map((p) => p.id));
    if (ids.length === 0) return;
    const seq = loadSeq;
    const personId = id;
    const session = libraryStore.session;
    const dropSet = new Set(ids);
    const snapshot = photos
      .map((p, idx) => ({ idx, photo: p }))
      .filter((e) => dropSet.has(e.photo.id));
    const idSnapshot = personPhotoIds
      .map((photoId, idx) => ({ idx, photoId }))
      .filter((e) => dropSet.has(e.photoId));
    try {
      actionBusy = true;
      const result = await trash.trashPhotos(ids, session);
      if (!mounted || seq !== loadSeq || personId !== id) return;
      if (result.count === 0) {
        toasts.info("Those photos are already in Trash");
        return;
      }
      const dropSet = new Set(result.changed_ids);
      photos = photos.filter((p) => !dropSet.has(p.id));
      personPhotoIds = personPhotoIds.filter((photoId) => !dropSet.has(photoId));
      browseContext.remove(result.changed_ids);
      selection.clear();
      toasts.undoable(
        `${result.count} ${result.count === 1 ? "photo" : "photos"} moved to trash`,
        async () => {
          const restored = await trash.restore(result.changed_ids, session);
          if (!mounted || personId !== id) return;
          const next = photos.slice();
          for (const e of snapshot.filter((entry) => restored.changed_ids.includes(entry.photo.id))) {
            const at = Math.min(e.idx, next.length);
            next.splice(at, 0, e.photo);
          }
          photos = next;
          const nextIds = personPhotoIds.slice();
          for (const e of idSnapshot.filter((entry) => restored.changed_ids.includes(entry.photoId))) {
            if (!nextIds.includes(e.photoId)) {
              const at = Math.min(e.idx, nextIds.length);
              nextIds.splice(at, 0, e.photoId);
            }
          }
          personPhotoIds = nextIds;
          browseContext.set(`person:${personId}`, nextIds);
        },
      );
    } catch (e) {
      if (mounted && seq === loadSeq && personId === id) toasts.error(`Couldn't move to trash: ${commandErrorMessage(e)}`);
    } finally {
      if (mounted) actionBusy = false;
    }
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
    if (!raw) return { y: 0, anchor: null as number | null };
    try {
      const parsed = JSON.parse(raw) as { y?: number; anchor?: number };
      if (Number.isFinite(parsed.y) && (parsed.y ?? 0) > 0) return { y: parsed.y!, anchor: parsed.anchor ?? null };
    } catch {
      const y = Number(raw);
      if (Number.isFinite(y) && y > 0) return { y, anchor: null };
    }
    return { y: 0, anchor: null as number | null };
  }

  function saveScroll() {
    if (!scrollEl) return;
    // Anchor on the first cell the user can actually SEE, not the first one
    // the virtualizer rendered. The rendered window starts `overscan` rows
    // above the viewport, so anchoring the first rendered cell restored the
    // page a few rows too high every time.
    const anchor = firstVisiblePhotoId(scrollEl);
    try { sessionStorage.setItem(scrollStorageKey, JSON.stringify({ y: scrollEl.scrollTop, anchor })); } catch {}
  }

  /// Photo id of the first cell at or below the top edge of the scroller.
  function firstVisiblePhotoId(el: HTMLElement): number | null {
    const top = el.getBoundingClientRect().top;
    for (const cell of el.querySelectorAll<HTMLElement>("[data-photo-id]")) {
      if (cell.getBoundingClientRect().bottom > top) {
        const id = Number(cell.dataset.photoId);
        return Number.isFinite(id) ? id : null;
      }
    }
    return null;
  }

  /// Scroll offset of `node` relative to the scroller's content box.
  ///
  /// `offsetTop` is relative to the nearest positioned ancestor, which here is
  /// the absolutely-positioned `.virtual-row` — so it was ~0 for every cell and
  /// restoration always snapped to the top. A rect difference is correct
  /// regardless of how the rows are positioned.
  function offsetWithin(el: HTMLElement, node: HTMLElement): number {
    return node.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop;
  }

  async function restoreSavedScroll() {
    if (scrollRestored || !scrollEl) return;
    const saved = readSavedScroll();
    const target = saved.y;
    scrollRestored = true;
    if (target <= 0) return;
    await tick();
    if (saved.anchor != null) {
      const node = scrollEl.querySelector<HTMLElement>(`[data-photo-id="${saved.anchor}"]`);
      if (node) {
        scrollEl.scrollTop = Math.max(0, offsetWithin(scrollEl, node) - 32);
        return;
      }
    }
    for (let i = 0; mounted && scrollEl && scrollEl.scrollHeight - scrollEl.clientHeight < target && hasMore && nextCursor && i < 30; i++) {
      const before = photos.length;
      await loadMorePhotos();
      await tick();
      if (photos.length === before) break;
    }
    requestAnimationFrame(() => {
      if (mounted && scrollEl) scrollEl.scrollTop = target;
    });
  }

  onMount(() => {
    mounted = true;
    const updateColumns = () => {
      if (scrollEl) galleryColumns = Math.max(1, Math.floor((scrollEl.clientWidth - 8) / 180));
    };
    updateColumns();
    const resizeObserver = scrollEl ? new ResizeObserver(updateColumns) : null;
    if (scrollEl && resizeObserver) resizeObserver.observe(scrollEl);
    const detachVirtual = galleryVirtual.attach();
    window.addEventListener("keydown", onGlobalKey);
    const regrouped = events.onPeopleRegrouped(() => {
      if (mounted) refreshRequested = true;
    });
    return () => {
      void regrouped.then((off) => off());
      detachVirtual();
      resizeObserver?.disconnect();
      saveScroll();
      mounted = false;
      loadSeq += 1;
      window.removeEventListener("keydown", onGlobalKey);
    };
  });

  /// The person this page asked for now lives under another id (a merge or
  /// a regroup folded them in): open that one instead.
  function followed(found: PersonDto): boolean {
    if (found.id === id) return false;
    location.replace(`#/person?id=${found.id}`);
    return true;
  }

  async function load(background = false) {
    const seq = ++loadSeq;
    const personId = id;
    error = null;
    if (!background) scrollRestored = false;
    loadingMore = false;
    verifyBusy = false;
    actionBusy = false;
    if (!background) {
      person = null;
      photos = [];
      personPhotoIds = [];
      unconfirmedFaces = [];
      showAddDialog = false;
      showMergeDialog = false;
      showReassignDialog = null;
      showKSimilarDialog = false;
      nextCursor = null;
      hasMore = false;
      selection.clear();
    }
    try {
      const nextPerson = await people.get(personId);
      if (!mounted || seq !== loadSeq) return;
      // Merged or regrouped since this page's link was made: follow them.
      if (followed(nextPerson)) return;
      const [photoPage, facePage] = await Promise.all([
        people.photosByPerson(personId, null, 500),
        people.faceList(personId, "doubtful", null, 12),
      ]);
      if (!mounted || seq !== loadSeq) return;
      const firstIds = photoPage.items.map((p) => p.id);
      person = nextPerson;
      if (!editing) editName = nextPerson.name ?? "";
      photos = photoPage.items;
      personPhotoIds = firstIds;
      nextCursor = photoPage.next_cursor;
      hasMore = photoPage.has_more;
      unconfirmedFaces = facePage.items;
      browseContext.set(`person:${personId}`, firstIds);
      void people.merges(personId).then((m) => {
        if (mounted && seq === loadSeq) pastMerges = m;
      }).catch(() => {});
      void people.memoriesHidden(personId).then((hidden) => {
        if (mounted && seq === loadSeq) hiddenFromMemories = hidden;
      }).catch(() => {});
      if (nextPerson.photo_count <= ALL_IDS_NAV_LIMIT) {
        void people.photoIds(personId).then((allIds) => {
          if (!mounted || seq !== loadSeq || personId !== id) return;
          personPhotoIds = allIds;
          browseContext.set(`person:${personId}`, allIds);
        }).catch(() => {});
      }
      void restoreSavedScroll();
    } catch (e) {
      if (mounted && seq === loadSeq) error = commandErrorMessage(e);
    }
  }

  async function loadMorePhotos() {
    if (!mounted || loadingMore || !hasMore || !nextCursor) return;
    const seq = loadSeq;
    const personId = id;
    const cursor = nextCursor;
    loadingMore = true;
    try {
      const page = await people.photosByPerson(personId, cursor, 500);
      if (!mounted || seq !== loadSeq || personId !== id) return;
      photos = photos.concat(page.items);
      nextCursor = page.next_cursor;
      hasMore = page.has_more;
      browseContext.extend(page.items.map((p) => p.id));
    } catch (e) {
      if (mounted && seq === loadSeq && personId === id) {
        toasts.error(`Couldn't load more photos: ${commandErrorMessage(e)}`);
      }
    } finally {
      if (mounted && seq === loadSeq && personId === id) loadingMore = false;
    }
  }

  function onPhotoScroll() {
    saveScroll();
    if (!scrollEl || !hasMore || loadingMore) return;
    const remaining = scrollEl.scrollHeight - scrollEl.scrollTop - scrollEl.clientHeight;
    if (remaining < 900) void loadMorePhotos();
  }

  /// A decision on a face in "Verify these", with Undo that puts the face
  /// back where it was.
  async function decide(faceId: number, act: (id: number) => Promise<string>, message: string) {
    if (verifyBusy) return;
    const seq = loadSeq;
    const personId = id;
    const index = unconfirmedFaces.findIndex((f) => f.face_id === faceId);
    const face = unconfirmedFaces[index];
    verifyBusy = true;
    try {
      const token = await act(faceId);
      if (!mounted || seq !== loadSeq || personId !== id) return;
      unconfirmedFaces = unconfirmedFaces.filter((f) => f.face_id !== faceId);
      offerFaceUndo(token, message, () => {
        if (!mounted || seq !== loadSeq || personId !== id || !face) return;
        void refreshDoubts(seq, personId);
      });
    } catch (e) { if (mounted && seq === loadSeq && personId === id) error = commandErrorMessage(e); }
    finally { if (mounted && seq === loadSeq && personId === id) verifyBusy = false; }
  }

  async function refreshDoubts(seq: number, personId: number) {
    try {
      const page = await people.faceList(personId, "doubtful", null, 12);
      if (mounted && seq === loadSeq && personId === id) unconfirmedFaces = page.items;
    } catch { /* the strip keeps what it shows */ }
  }

  const personName = $derived(person?.name ?? "this person");
  const confirmFace = (faceId: number) => decide(faceId, people.faceConfirm, `That's ${personName}`);
  const rejectFace = (faceId: number) => decide(faceId, (f) => people.faceReject(f), `Not ${personName}`);
  const ignoreFace = (faceId: number) => decide(faceId, people.faceIgnore, "Not a face");

  async function toggleMemories() {
    if (!person || actionBusy) return;
    const personId = id;
    const hide = !hiddenFromMemories;
    actionBusy = true;
    try {
      const now = await people.memoriesHidden(personId, hide);
      if (!mounted || personId !== id) return;
      hiddenFromMemories = now;
      toasts.info(now ? "Got it. They won't appear in Memories" : "They'll appear in Memories again");
    } catch (e) { if (mounted && personId === id) error = commandErrorMessage(e); }
    finally { if (mounted) actionBusy = false; }
  }

  function mergeLabel(m: PastMerge): string {
    const when = new Date(m.created_at * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" });
    const who = m.source_name ?? `${m.faces} ${m.faces === 1 ? "face" : "faces"}`;
    return `Separate ${who} again (joined ${when})`;
  }

  /// Undo a merge made any time ago: the other person comes back.
  async function separate(m: PastMerge) {
    if (actionBusy) return;
    actionBusy = true;
    try {
      await people.separate(m.id);
      if (!mounted) return;
      pastMerges = pastMerges.filter((x) => x.id !== m.id);
      toasts.success(m.source_name ? `${m.source_name} is on their own again` : "Separated again");
      await load(true);
    } catch (e) { if (mounted) error = commandErrorMessage(e); }
    finally { if (mounted) actionBusy = false; }
  }

  async function toggleSetAside() {
    if (!person || actionBusy) return;
    const aside = !person.set_aside;
    actionBusy = true;
    try {
      await people.setAside(person.id, aside);
      if (!mounted) return;
      person = { ...person, set_aside: aside };
      toasts.info(aside ? "Set aside. Their photos stay where they are" : "Back with your people");
    } catch (e) { if (mounted) error = commandErrorMessage(e); }
    finally { if (mounted) actionBusy = false; }
  }

  async function thisIsMe() {
    if (!person || actionBusy) return;
    actionBusy = true;
    try {
      await people.setYou(person.id);
      if (!mounted) return;
      person = { ...person, is_you: true, set_aside: false };
      toasts.success("Got it. Smriti will call you \"you\"");
    } catch (e) { if (mounted) error = commandErrorMessage(e); }
    finally { if (mounted) actionBusy = false; }
  }

  async function reassignFace(faceId: number) {
    showReassignDialog = faceId;
  }

  async function save() {
    if (!person || actionBusy) return;
    const seq = loadSeq;
    const personId = id;
    try {
      actionBusy = true;
      const renamed = await people.rename(personId, editName.trim() || null);
      if (!mounted || seq !== loadSeq || personId !== id) return;
      person = renamed;
      editing = false;
    } catch (e) { if (mounted && seq === loadSeq && personId === id) error = commandErrorMessage(e); }
    finally { if (mounted) actionBusy = false; }
  }

  function onEditKey(e: KeyboardEvent) {
    if (e.key === "Enter") { e.preventDefault(); save(); }
    else if (e.key === "Escape") {
      e.preventDefault();
      editName = person?.name ?? "";
      editing = false;
    }
  }

  $effect(() => { void id; untrack(() => void load()); });

  $effect(() => {
    if (!refreshRequested || actionBusy || verifyBusy) return;
    refreshRequested = false;
    untrack(() => void load(true));
  });
</script>

<svelte:window
  onclick={(e) => { if (moreOpen && !(e.target as Element).closest(".more")) moreOpen = false; }}
  onkeydown={(e) => { if (moreOpen && e.key === "Escape") { moreOpen = false; e.stopPropagation(); } }}
/>

{#if person}
  {@const p = person}
  <div class="hero">
    <DetailHeader backHref="#/people" backLabel="People">
      {#snippet title()}
        <div class="name-row">
          <div class="portrait">
            {#if p.representative_thumbnail_path}
              <img src={thumbUrl(libraryStore.driveRoot, p.representative_thumbnail_path) ?? ""} alt="" />
            {/if}
          </div>
          <div class="name-block">
            {#if editing}
              <!-- svelte-ignore a11y_autofocus -->
              <input bind:value={editName} onkeydown={onEditKey} placeholder="Name them" autofocus />
            {:else}
              <h1>{p.name ?? "Unnamed"}</h1>
            {/if}
            <span class="photo-count mono">{countOf(p.photo_count, "photo")}</span>
          </div>
        </div>
      {/snippet}
      {#snippet actions()}
        {#if editing}
          <button class="primary" onclick={save} disabled={actionBusy}>Save</button>
          <button class="ghost" onclick={() => (editing = false)} disabled={actionBusy}>Cancel</button>
        {:else}
          <button class={p.name ? "ghost" : "primary"} onclick={() => (editing = true)} disabled={actionBusy}>
            {p.name ? "Rename" : "Name them"}
          </button>
          <button class="ghost" onclick={() => (showKSimilarDialog = true)} disabled={actionBusy}>
            <Search size={14} strokeWidth={1.75} />
            Find more like this
          </button>
          <!-- The rest, out of the way until wanted. -->
          <details class="more" bind:open={moreOpen}>
            <summary class="ghost" aria-label="More">More</summary>
            <div class="menu" role="menu" onclickcapture={() => (moreOpen = false)}>
              <button role="menuitem" onclick={() => (showMergeDialog = true)} disabled={actionBusy}>Merge with someone…</button>
              {#each pastMerges as m (m.id)}
                <button role="menuitem" onclick={() => separate(m)} disabled={actionBusy}>{mergeLabel(m)}</button>
              {/each}
              <button role="menuitem" onclick={toggleMemories} disabled={actionBusy}>
                {hiddenFromMemories ? "Show in memories" : "Hide from memories"}
              </button>
              {#if !p.is_you}
                <button role="menuitem" onclick={thisIsMe} disabled={actionBusy}>This is me</button>
                <button role="menuitem" onclick={toggleSetAside} disabled={actionBusy}
                  title="Not someone you keep up with: left out of People, titles and questions. Their photos stay.">
                  {p.set_aside ? "Bring back" : "Set aside"}
                </button>
              {/if}
              <button role="menuitem" class="danger-item" onclick={notAPerson} disabled={actionBusy}>Not a person</button>
            </div>
          </details>
        {/if}
      {/snippet}
    </DetailHeader>
  </div>
{/if}

{#if error}<p class="error" style="padding: var(--s-3) var(--s-7)">{error}</p>{/if}

{#if unconfirmedFaces.length > 0}
  <div class="verify-strip">
    <span class="verify-header">
      <span class="label">Verify these</span>
      <span class="hint">These faces might not belong to this person</span>
    </span>
    <div class="verify-scroll">
      {#each unconfirmedFaces as f (f.face_id)}
        <FaceCell
          face={{ face_id: f.face_id, user_confirmed: f.user_confirmed, thumbnail_path: f.thumbnail_path }}
          onConfirm={confirmFace}
          onReject={rejectFace}
          onReassign={reassignFace}
          onIgnore={ignoreFace}
          busy={verifyBusy}
        />
      {/each}
    </div>
  </div>
{/if}

<div class="page-scroll" bind:this={scrollEl} onscroll={onPhotoScroll} use:marqueeSelect={{ getAllIds: () => photos.map((p) => p.id) }}>
  <div class="virtual-gallery" style={`height: ${galleryVirtual.totalHeight}px`}>
    {#each Array.from({ length: Math.max(0, galleryVirtual.last - galleryVirtual.first) }, (_, i) => galleryVirtual.first + i) as row}
      <div class="pv-photo-grid virtual-row" style={`top: ${galleryVirtual.offsets[row]}px`}>
      {#each photos.slice(row * galleryColumns, (row + 1) * galleryColumns) as p (p.id)}
      <a
        class="pv-photo-cell"
        class:selected={selection.has(p.id)}
        data-photo-id={p.id}
        aria-label={photoLabel(p)}
        href="#/photo?id={p.id}"
        use:thumbnailOnVisible={{
          id: p.id,
          thumbnailPath: p.thumbnail_path,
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
    {/each}
  </div>
  {#if loadingMore}
    <p class="loading-more mono">Loading more…</p>
  {/if}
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

{#if showMergeDialog && person}
  <MergePersonDialog
    source={person}
    onclose={() => (showMergeDialog = false)}
    onsuccess={(merged) => {
      history.replaceState(null, "", `#/person?id=${merged.id}`);
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    }}
  />
{/if}

{#if showReassignDialog != null}
  <ReassignFaceDialog
    faceId={showReassignDialog}
    onclose={() => (showReassignDialog = null)}
    onsuccess={() => { showReassignDialog = null; load(); }}
  />
{/if}

{#if showKSimilarDialog}
  <KSimilarDialog
    clusterId={id}
    onclose={() => {
      showKSimilarDialog = false;
      load();
    }}
  />
{/if}

<style>
  .name-row {
    display: flex;
    align-items: center;
    gap: var(--s-4);
    min-width: 0;
  }
  .name-block {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .photo-count {
    font-size: var(--t-sm);
    color: var(--ink-muted);
  }
  .portrait {
    width: 56px;
    height: 56px;
    border-radius: 50%;
    overflow: hidden;
    background: var(--bg-card);
    border: 1px solid var(--line);
    flex-shrink: 0;
  }
  .hero :global(.actions button) {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .portrait img { width: 100%; height: 100%; object-fit: cover; }

  .page-scroll {
    flex: 1;
    overflow-y: auto;
    padding: var(--s-4) var(--s-7) var(--s-7);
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
  .virtual-gallery { position: relative; min-height: 1px; }
  .virtual-row { position: absolute; inset-inline: 0; height: 180px; }
  .loading-more {
    margin: var(--s-4) 0 0;
    text-align: center;
    color: var(--ink-muted);
    font-size: var(--t-xs);
  }

  .verify-strip {
    padding: var(--s-3) var(--s-7);
    border-bottom: 1px solid var(--line-soft);
    background: color-mix(in oklab, var(--bg-card) 50%, var(--bg));
    display: flex;
    flex-direction: column;
    gap: var(--s-2);
  }
  .verify-header {
    display: flex;
    align-items: baseline;
    gap: var(--s-3);
  }
  .verify-header .label {
    font-family: var(--font-mono);
    font-size: var(--t-xs);
    text-transform: uppercase;
    letter-spacing: 0.08em;
    color: var(--accent);
    font-weight: 600;
  }
  .verify-header .hint {
    color: var(--ink-muted);
    font-size: var(--t-xs);
  }
  .verify-scroll {
    display: flex;
    gap: var(--s-2);
    overflow-x: auto;
    padding-bottom: 4px;
  }

  @media (max-width: 720px) {
    .portrait { width: 44px; height: 44px; }
  }
  .more { position: relative; }
  .more summary {
    list-style: none;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    min-height: 34px;
    padding: 0 var(--s-4);
    border: 1px solid var(--line);
    border-radius: var(--r-sm);
  }
  .more summary::-webkit-details-marker { display: none; }
  .menu {
    position: absolute;
    right: 0;
    top: calc(100% + 6px);
    z-index: 20;
    min-width: 200px;
    display: flex;
    flex-direction: column;
    padding: 6px;
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    background: var(--bg-card);
    box-shadow: 0 12px 32px rgb(0 0 0 / 35%);
  }
  .menu button {
    text-align: left;
    background: none;
    border: 0;
    padding: 8px 10px;
    border-radius: var(--r-sm);
    color: var(--ink);
  }
  .menu button:hover { background: var(--bg-paper); }
  .menu .danger-item { color: var(--hot); }
</style>
