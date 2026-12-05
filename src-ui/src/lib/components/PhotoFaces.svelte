<script lang="ts">
  // Who is in this photo, editable in place: every face gets a quiet frame
  // with its name; clicking one offers the same decisions as Review faces,
  // and dragging across a face the detector missed adds it.
  import { onMount } from "svelte";
  import { people, type PhotoFaceDto } from "../api/all";
  import { commandErrorMessage } from "../api";
  import { offerFaceUndo } from "../faceUndo";
  import { toasts } from "../stores/toast.svelte";
  import { libraryStore } from "../stores/library.svelte";
  import { thumbUrl } from "../thumbnail";
  import ReassignFaceDialog from "./ReassignFaceDialog.svelte";
  import Check from "lucide-svelte/icons/check";
  import UserRound from "lucide-svelte/icons/user-round";
  import UserX from "lucide-svelte/icons/user-x";
  import ScanFace from "lucide-svelte/icons/scan-face";

  interface Props {
    photoId: number;
    src: string;
    /// Faces changed: the photo's People list should refresh.
    onchange: () => void;
    ondone: () => void;
  }
  let { photoId, src, onchange, ondone }: Props = $props();

  type Box = [number, number, number, number];

  let faces = $state<PhotoFaceDto[]>([]);
  let selected = $state<number | null>(null);
  let picking = $state<{ faceId: number; added: boolean } | null>(null);
  let finding = $state<Box | null>(null);
  let drag = $state<{ x: number; y: number; box: Box } | null>(null);
  let natural = $state<{ w: number; h: number } | null>(null);
  let stageW = $state(0);
  let stageH = $state(0);
  let frameEl: HTMLDivElement | undefined = $state();
  let mounted = true;

  // The photo fitted inside the stage, as the viewer shows it.
  const frame = $derived.by(() => {
    if (!natural || stageW === 0 || stageH === 0) return null;
    const scale = Math.min(stageW / natural.w, stageH / natural.h);
    return { w: natural.w * scale, h: natural.h * scale };
  });

  const current = $derived(faces.find((f) => f.face_id === selected) ?? null);

  async function load() {
    try {
      const next = await people.photoFaces(photoId);
      if (mounted) faces = next;
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    }
  }

  function changed() {
    void load();
    onchange();
  }

  function label(f: PhotoFaceDto): string {
    return f.name ?? (f.person_id ? "Unnamed" : "Who is this?");
  }

  function at(e: PointerEvent): [number, number] {
    const r = frameEl!.getBoundingClientRect();
    return [
      Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)),
      Math.min(1, Math.max(0, (e.clientY - r.top) / r.height)),
    ];
  }

  function onDown(e: PointerEvent) {
    if (e.button !== 0 || finding || e.target !== frameEl) return;
    selected = null;
    const [x, y] = at(e);
    drag = { x, y, box: [x, y, 0, 0] };
    frameEl!.setPointerCapture(e.pointerId);
  }

  function onMove(e: PointerEvent) {
    if (!drag) return;
    const [x, y] = at(e);
    drag.box = [
      Math.min(drag.x, x),
      Math.min(drag.y, y),
      Math.abs(x - drag.x),
      Math.abs(y - drag.y),
    ];
  }

  async function onUp() {
    if (!drag) return;
    const box = drag.box;
    drag = null;
    // A click, not a drag: just clears the selection.
    if (box[2] < 0.015 || box[3] < 0.015) return;
    finding = box;
    try {
      const face = await people.faceAdd(photoId, box, null);
      if (!mounted) return;
      faces = [...faces, face];
      selected = face.face_id;
      picking = { faceId: face.face_id, added: true };
      onchange();
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    } finally {
      finding = null;
    }
  }

  async function decide(run: () => Promise<string>, message: string) {
    try {
      const token = await run();
      offerFaceUndo(token, message, changed);
      changed();
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    }
  }

  function confirm(f: PhotoFaceDto) {
    void decide(() => people.faceConfirm(f.face_id), `Confirmed ${f.name ?? "this face"}`);
  }

  function notThem(f: PhotoFaceDto) {
    selected = null;
    void decide(() => people.faceReject(f.face_id), `Not ${f.name ?? "this person"}`);
  }

  function notAFace(f: PhotoFaceDto) {
    selected = null;
    void decide(() => people.faceIgnore(f.face_id), "Marked as not a face");
  }

  async function pickPerson(personId: number) {
    if (!picking) return;
    const { faceId, added } = picking;
    const face = faces.find((f) => f.face_id === faceId);
    const token =
      face?.person_id != null
        ? await people.faceReassign(faceId, personId)
        : await people.faceConfirmToCluster(faceId, personId);
    if (added) {
      // Undo takes the whole addition back, not just the name.
      toasts.undoable("Face added", () => removeAdded(faceId));
    } else {
      offerFaceUndo(token, "Moved to someone else", changed);
    }
    // Decided: the dialog closes without the "left unnamed" path.
    picking = null;
    changed();
  }

  function closePicker() {
    if (picking?.added) {
      // Left unnamed: the face stays and clustering will place it.
      const faceId = picking.faceId;
      if (faces.find((f) => f.face_id === faceId)?.person_id == null) {
        toasts.undoable("Face added", () => removeAdded(faceId));
      }
    }
    picking = null;
  }

  async function removeAdded(faceId: number) {
    try {
      await people.faceRemoveAdded(faceId);
      if (selected === faceId) selected = null;
      changed();
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    }
  }

  function onKey(e: KeyboardEvent) {
    if (picking) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (selected !== null) selected = null;
      else ondone();
    }
  }

  function boxStyle([x, y, w, h]: Box): string {
    return `left:${x * 100}%;top:${y * 100}%;width:${w * 100}%;height:${h * 100}%`;
  }

  onMount(() => {
    void load();
    return () => {
      mounted = false;
    };
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="stage" bind:clientWidth={stageW} bind:clientHeight={stageH} data-no-marquee="true">
  <img
    class="probe"
    {src}
    alt=""
    aria-hidden="true"
    onload={(e) => {
      const img = e.currentTarget as HTMLImageElement;
      natural = { w: img.naturalWidth, h: img.naturalHeight };
    }}
  />
  {#if frame}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="frame"
      class:drawing={drag !== null}
      bind:this={frameEl}
      style="width:{frame.w}px;height:{frame.h}px"
      onpointerdown={onDown}
      onpointermove={onMove}
      onpointerup={onUp}
      onpointercancel={() => (drag = null)}
    >
      <img class="photo" {src} alt="" draggable="false" />
      {#each faces as f (f.face_id)}
        <button
          class="face"
          class:unknown={f.person_id === null}
          class:selected={selected === f.face_id}
          class:dim={selected !== null && selected !== f.face_id}
          class:low={f.bbox[1] + f.bbox[3] > 0.9}
          style={boxStyle(f.bbox)}
          onclick={() => (selected = selected === f.face_id ? null : f.face_id)}
          aria-label={label(f)}
          aria-pressed={selected === f.face_id}
        >
          <span class="name">
            {#if f.confirmed}<Check size={10} strokeWidth={2.5} />{/if}
            {label(f)}
          </span>
        </button>
      {/each}
      {#if drag}
        <div class="face draft" style={boxStyle(drag.box)}></div>
      {/if}
      {#if finding}
        <div class="face finding" style={boxStyle(finding)}>
          <span class="name">Looking…</span>
        </div>
      {/if}
      {#if current}
        {@const f = current}
        {@const below = f.bbox[1] + f.bbox[3] < 0.72}
        <div
          class="card"
          class:above={!below}
          style="left:{(f.bbox[0] + f.bbox[2] / 2) * 100}%;{below
            ? `top:${(f.bbox[1] + f.bbox[3]) * 100}%`
            : `bottom:${(1 - f.bbox[1]) * 100}%`}"
        >
          <div class="who">
            <img src={thumbUrl(libraryStore.driveRoot, f.crop_path) ?? ""} alt="" />
            <span>
              <strong>{label(f)}</strong>
              <small>{f.confirmed ? "Confirmed by you" : f.person_id ? "Suggested by Smriti" : "Not yet known"}</small>
            </span>
          </div>
          <div class="actions">
            {#if f.person_id !== null && !f.confirmed}
              <button onclick={() => confirm(f)}><Check size={13} strokeWidth={2} />Yes, it's {f.name ?? "them"}</button>
            {/if}
            <button onclick={() => (picking = { faceId: f.face_id, added: false })}>
              <UserRound size={13} strokeWidth={1.75} />{f.person_id === null ? "Who is this…" : "Someone else…"}
            </button>
            {#if f.person_id !== null}
              <button onclick={() => notThem(f)}><UserX size={13} strokeWidth={1.75} />Not {f.name ?? "this person"}</button>
            {/if}
            <button class="quiet" onclick={() => notAFace(f)}><ScanFace size={13} strokeWidth={1.75} />Not a face</button>
          </div>
        </div>
      {/if}
    </div>
  {/if}

  <div class="bar">
    <span>{faces.length === 0 ? "No faces found yet." : "Click a face to change who it is."} Drag across a face to add one.</span>
    <button onclick={ondone}>Done</button>
  </div>
</div>

{#if picking}
  <ReassignFaceDialog
    faceId={picking.faceId}
    title={picking.added ? "Who is this?" : "Who is this, then?"}
    hint={picking.added
      ? "Smriti found the face. Pick who it is, or leave it and Smriti will group it with similar faces."
      : "Pick who this face belongs to."}
    skipLabel={picking.added ? "Leave unnamed" : undefined}
    onpick={pickPerson}
    onclose={closePicker}
  />
{/if}

<style>
  .stage {
    position: absolute;
    inset: 0;
    z-index: 6;
    display: flex;
    align-items: center;
    justify-content: center;
    background: color-mix(in oklab, var(--bg) 93%, var(--photo-tint, transparent));
    animation: fade-in 160ms var(--ease);
  }
  @keyframes fade-in {
    from { opacity: 0; }
  }
  .probe {
    position: absolute;
    width: 1px;
    height: 1px;
    opacity: 0;
    pointer-events: none;
  }
  .frame {
    position: relative;
    cursor: crosshair;
    touch-action: none;
    user-select: none;
  }
  .frame.drawing { cursor: crosshair; }
  .photo {
    width: 100%;
    height: 100%;
    display: block;
    pointer-events: none;
  }
  .face {
    position: absolute;
    padding: 0;
    background: transparent;
    border: 1.5px solid rgba(255, 255, 255, 0.82);
    border-radius: 6px;
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.25), 0 2px 12px rgba(0, 0, 0, 0.25);
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease),
                opacity var(--t-fast) var(--ease),
                box-shadow var(--t-fast) var(--ease);
  }
  .face.unknown { border-style: dashed; }
  .face:hover,
  .face.selected {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.3), 0 0 0 4px var(--accent-ghost);
  }
  .face.dim { opacity: 0.45; }
  .face.draft {
    pointer-events: none;
    border-style: dashed;
    border-color: var(--accent);
    background: color-mix(in oklab, var(--accent) 10%, transparent);
  }
  .face.finding {
    pointer-events: none;
    border-color: var(--accent);
    animation: breathe 1.1s var(--ease) infinite alternate;
  }
  @keyframes breathe {
    to { box-shadow: 0 0 0 6px var(--accent-ghost); }
  }
  .name {
    position: absolute;
    top: calc(100% + 6px);
    left: 50%;
    transform: translateX(-50%);
    display: inline-flex;
    align-items: center;
    gap: 3px;
    white-space: nowrap;
    padding: 2px 8px;
    font-size: var(--t-xs);
    color: var(--ink);
    background: color-mix(in oklab, var(--bg-paper) 80%, transparent);
    backdrop-filter: blur(10px);
    border: 1px solid var(--line);
    border-radius: 999px;
    pointer-events: none;
  }
  .face.selected .name { display: none; }
  /* No room under a face at the photo's bottom edge: the name goes inside. */
  .face.low .name { top: auto; bottom: 6px; }
  .card {
    position: absolute;
    transform: translate(-50%, 10px);
    z-index: 2;
    width: max-content;
    max-width: 260px;
    padding: var(--s-2);
    background: color-mix(in oklab, var(--bg-paper) 90%, transparent);
    backdrop-filter: blur(14px);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.45);
    cursor: default;
    animation: rise 160ms var(--ease-out, ease-out);
  }
  .card.above { transform: translate(-50%, -10px); }
  @keyframes rise {
    from { opacity: 0; margin-top: 4px; }
  }
  .who {
    display: flex;
    align-items: center;
    gap: var(--s-2);
    padding: 2px 4px var(--s-2);
    border-bottom: 1px solid var(--line-soft);
    margin-bottom: 4px;
  }
  .who img {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    object-fit: cover;
    background: var(--bg-card);
  }
  .who span {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }
  .who strong {
    font-size: var(--t-sm);
    font-weight: 600;
    color: var(--ink);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .who small {
    font-size: var(--t-xs);
    color: var(--ink-muted);
  }
  .actions {
    display: flex;
    flex-direction: column;
  }
  .actions button {
    display: flex;
    align-items: center;
    gap: var(--s-2);
    padding: 6px var(--s-2);
    background: transparent;
    border: none;
    border-radius: var(--r-sm);
    font-size: var(--t-sm);
    color: var(--ink);
    text-align: left;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease);
  }
  .actions button:hover { background: var(--bg-card); }
  .actions button :global(svg) { color: var(--ink-muted); flex-shrink: 0; }
  .actions .quiet { color: var(--ink-muted); }
  .bar {
    position: absolute;
    left: 50%;
    /* Top, so it never sits under the Undo toasts at the bottom. */
    top: var(--s-4);
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: var(--s-3);
    padding: 6px 6px 6px var(--s-3);
    font-size: var(--t-xs);
    color: var(--ink-soft);
    white-space: nowrap;
    background: color-mix(in oklab, var(--bg-paper) 78%, transparent);
    backdrop-filter: blur(10px);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
  }
  .bar button {
    padding: 5px 12px;
    font-size: var(--t-xs);
    font-weight: 600;
    color: var(--ink);
    background: var(--bg-card);
    border: 1px solid var(--line);
    border-radius: var(--r-sm);
    cursor: pointer;
  }
  .bar button:hover { border-color: var(--ink-faint); }
</style>
