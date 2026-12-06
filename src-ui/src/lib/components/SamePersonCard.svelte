<script lang="ts">
  // "Same person?": one likely-split pair at a time, asked, never assumed.
  // Merging keeps the named (or larger) person and can be undone; "Never"
  // tells clustering they are different for good.
  import { onMount } from "svelte";
  import { people, type SamePersonDto } from "../api/all";
  import { commandErrorMessage } from "../api";
  import { toasts } from "../stores/toast.svelte";
  import { libraryStore } from "../stores/library.svelte";
  import { thumbUrl } from "../thumbnail";
  import type { PersonDto } from "../api/types";
  import { events } from "../api/events";

  interface Props {
    /// People changed (a merge or its undo).
    onchange: () => void;
  }
  let { onchange }: Props = $props();

  let pairs = $state<SamePersonDto[]>([]);
  let busy = $state(false);
  let mounted = true;

  const pair = $derived(pairs[0] ?? null);

  // Always asked fresh: a merge, an undo or a regroup can retire people in
  // pairs fetched earlier, and answering one of those would fail.
  async function load() {
    try {
      const next = await people.samePerson(1);
      if (mounted) pairs = next;
    } catch {
      // Optional prompt: on failure it simply doesn't appear.
    }
  }

  function nameOf(p: PersonDto): string {
    return p.name ?? "Unnamed";
  }

  async function next() {
    pairs = [];
    await load();
  }

  /// A pair that no longer exists is quietly replaced; a real failure is said.
  async function failed(p: SamePersonDto, e: unknown) {
    await load();
    const still = pair && pair.a.id === p.a.id && pair.b.id === p.b.id;
    if (still) toasts.error(commandErrorMessage(e));
  }

  async function same(p: SamePersonDto) {
    if (busy) return;
    busy = true;
    const keep = p.keep_id === p.a.id ? p.a : p.b;
    const other = keep === p.a ? p.b : p.a;
    try {
      const { undo } = await people.merge(other.id, keep.id);
      toasts.undoable(`Joined into ${nameOf(keep)}`, async () => {
        try {
          await people.unmerge(undo);
          onchange();
          await load();
        } catch (e) {
          toasts.error(commandErrorMessage(e));
        }
      });
      onchange();
      await next();
    } catch (e) {
      await failed(p, e);
    } finally {
      busy = false;
    }
  }

  async function answer(p: SamePersonDto, decision: "not_now" | "never") {
    if (busy) return;
    busy = true;
    try {
      await people.samePersonDecide(p.a.id, p.b.id, decision);
      await next();
    } catch (e) {
      await failed(p, e);
    } finally {
      busy = false;
    }
  }

  function src(path: string | null): string {
    return (path && thumbUrl(libraryStore.driveRoot, path)) || "";
  }

  onMount(() => {
    void load();
    const regrouped = events.onPeopleRegrouped(() => {
      if (mounted && !busy) void load();
    });
    return () => {
      mounted = false;
      void regrouped.then((off) => off());
    };
  });
</script>

{#if pair}
  {@const p = pair}
  {#key `${p.a.id}-${p.b.id}`}
    <section class="same" aria-label="Same person?">
      <div class="pair">
        {#each [{ person: p.a, faces: p.a_faces }, { person: p.b, faces: p.b_faces }] as side (side.person.id)}
          <a class="side" href="#/person?id={side.person.id}" title="Open {nameOf(side.person)}">
            <span class="faces">
              {#each side.faces.slice(0, 4) as f (f)}
                <img src={src(f)} alt="" />
              {/each}
            </span>
            <span class="who">
              <strong>{nameOf(side.person)}</strong>
              <small class="mono">{side.person.photo_count.toLocaleString()} photo{side.person.photo_count === 1 ? "" : "s"}</small>
            </span>
          </a>
        {/each}
      </div>
      <div class="ask">
        <h3>Same person?</h3>
        <p>
          These faces look alike ({Math.round(p.score * 100)}% close), and they're never in the same photo.
        </p>
        <div class="actions">
          <button class="primary" onclick={() => same(p)} disabled={busy}>Same person</button>
          <button class="ghost" onclick={() => answer(p, "not_now")} disabled={busy}>Not now</button>
          <button class="ghost quiet" onclick={() => answer(p, "never")} disabled={busy}>Different people</button>
        </div>
      </div>
    </section>
  {/key}
{/if}

<style>
  .same {
    display: flex;
    align-items: center;
    gap: var(--s-6);
    padding: var(--s-4) var(--s-5);
    margin-bottom: var(--s-5);
    background: var(--bg-card);
    border: 1px solid var(--line);
    border-radius: var(--r-lg, 12px);
    animation: settle 220ms var(--ease-out, ease-out);
  }
  @keyframes settle {
    from { opacity: 0; transform: translateY(4px); }
  }
  .pair {
    display: flex;
    align-items: center;
    gap: var(--s-3);
    flex-shrink: 0;
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: var(--s-2);
    text-decoration: none;
    color: inherit;
  }
  .faces {
    display: grid;
    grid-template-columns: repeat(2, 48px);
    grid-auto-rows: 48px;
    gap: 3px;
    border-radius: var(--r-md);
    overflow: hidden;
    transition: transform var(--t-fast) var(--ease);
  }
  .side:hover .faces { transform: scale(1.02); }
  .faces img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    background: var(--bg-elev);
  }
  .faces img:only-child {
    grid-column: span 2;
    grid-row: span 2;
  }
  .who {
    display: flex;
    flex-direction: column;
    gap: 1px;
    max-width: 99px;
  }
  .who strong {
    font-size: var(--t-sm);
    font-weight: 600;
    color: var(--ink);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .who small {
    font-size: var(--t-xs);
    color: var(--ink-muted);
  }
  .ask { min-width: 0; }
  .ask h3 {
    margin: 0;
    font-family: var(--font-display, inherit);
    font-size: var(--t-lg, 1.25rem);
    font-weight: 500;
    color: var(--ink);
  }
  .ask p {
    margin: 4px 0 var(--s-3);
    font-size: var(--t-sm);
    color: var(--ink-soft);
    line-height: 1.45;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s-2);
  }
  .actions .quiet { color: var(--ink-muted); }
  @media (max-width: 720px) {
    .same { flex-direction: column; align-items: flex-start; }
  }
</style>
