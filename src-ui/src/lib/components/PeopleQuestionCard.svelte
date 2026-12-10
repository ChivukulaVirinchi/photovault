<script lang="ts">
  // One question about the user's people at a time, only when the photos
  // make a strong case, and never asked twice: who the user is, a birthday,
  // whether someone often front and centre is one of theirs, or whether
  // people given the same name are one person. Every
  // answer, including "Not sure", settles it.
  import { onMount } from "svelte";
  import { people, type MergeUndo, type PeopleQuestionDto } from "../api/all";
  import { commandErrorMessage } from "../api";
  import { events } from "../api/events";
  import { toasts } from "../stores/toast.svelte";
  import { libraryStore } from "../stores/library.svelte";
  import { thumbUrl } from "../thumbnail";

  /// Whether a question is showing, so other prompts can wait their turn;
  /// `onchange` after anything that changes who is in People, so the page
  /// shows it at once.
  let { asking = $bindable(false), onchange = () => {} }: { asking?: boolean; onchange?: () => void } = $props();
  let question = $state<PeopleQuestionDto | null>(null);
  $effect(() => { asking = question != null; });
  let busy = $state(false);
  let naming = $state(false);
  let name = $state("");
  let mounted = true;

  async function load() {
    try {
      const next = await people.question();
      if (mounted) {
        question = next;
        naming = false;
        name = "";
      }
    } catch {
      // Optional prompt: on failure it simply doesn't appear.
    }
  }

  function who(q: PeopleQuestionDto): string {
    return q.person.name?.trim() || "them";
  }

  function day(monthDay: string): string {
    const [m, d] = monthDay.split("-").map(Number);
    return new Date(2000, m - 1, d).toLocaleDateString(undefined, { day: "numeric", month: "long" });
  }

  async function answer(q: PeopleQuestionDto, value: string) {
    if (busy) return;
    busy = true;
    try {
      await people.answer(q.kind, q.person.id, value, q.kind === "birthday" ? q.month_day : undefined);
      if (q.kind === "you" && value === "yes") toasts.success("Got it. Smriti will call you \"you\".");
      if (q.kind === "know" && value === "aside") {
        toasts.undoable("Set aside. Their photos stay where they are.", async () => {
          try {
            await people.setAside(q.person.id, false);
            onchange();
            await load();
          } catch (e) {
            toasts.error(commandErrorMessage(e));
          }
        });
      }
      onchange();
      await load();
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    } finally {
      busy = false;
    }
  }

  async function saveName(q: PeopleQuestionDto) {
    const n = name.trim();
    if (!n || busy) return;
    busy = true;
    try {
      await people.rename(q.person.id, n);
      await people.answer("know", q.person.id, "keep");
      onchange();
      await load();
    } catch (e) {
      toasts.error(commandErrorMessage(e));
    } finally {
      busy = false;
    }
  }

  /// Everyone named alike becomes the one with the most photos; one undo
  /// splits them all again.
  async function merge(q: Extract<PeopleQuestionDto, { kind: "same_name" }>) {
    if (busy) return;
    busy = true;
    const undos: MergeUndo[] = [];
    const undoAll = async () => {
      try {
        for (const undo of [...undos].reverse()) await people.unmerge(undo);
      } catch (e) {
        toasts.error(commandErrorMessage(e));
      }
      onchange();
      await load();
    };
    try {
      for (const other of q.others) {
        const result = await people.merge(other.id, q.person.id);
        undos.push(result.undo);
      }
      toasts.undoable(`${q.others.length + 1} became one: ${q.person.name}.`, undoAll);
    } catch (e) {
      // Some were joined before one failed: say so, and they can be split
      // again like a full merge.
      if (undos.length > 0) toasts.undoable(`Joined ${undos.length + 1}; one couldn't be.`, undoAll);
      else toasts.error(commandErrorMessage(e));
    } finally {
      onchange();
      await load();
      busy = false;
    }
  }

  function src(path: string): string {
    return thumbUrl(libraryStore.driveRoot, path) ?? "";
  }

  onMount(() => {
    void load();
    const changed = events.onPeopleRegrouped(() => {
      if (mounted && !busy) void load();
    });
    return () => {
      mounted = false;
      void changed.then((off) => off());
    };
  });
</script>

{#if question}
  {@const q = question}
  {#key `${q.kind}-${q.person.id}`}
    <section class="ask" aria-label="A question about your people">
      <a class="faces" href="#/person?id={q.person.id}" title="See their photos">
        {#each q.faces.slice(0, 4) as f (f)}
          <img src={src(f)} alt="" />
        {/each}
      </a>
      <div class="body">
        {#if q.kind === "you"}
          <h3>Is this you?</h3>
          <p>This face is front and centre more than anyone's. Knowing which is you lets Smriti say "you" in your memories.</p>
          <div class="actions">
            <button class="primary" onclick={() => answer(q, "yes")} disabled={busy}>Yes, that's me</button>
            <button class="ghost" onclick={() => answer(q, "no")} disabled={busy}>No</button>
          </div>
        {:else if q.kind === "same_name"}
          {@const you = who(q).toLowerCase() === "you"}
          <h3>Are these all {you ? "you" : who(q)}?</h3>
          <p>{you ? "You're" : `${who(q)} is`} in {q.others.length + 1} groups of faces: {q.person.photo_count}{#each q.others as o (o.id)}, {o.photo_count}{/each} photos. If they're one person, Smriti keeps them together.</p>
          <div class="actions">
            <button class="primary" onclick={() => merge(q)} disabled={busy}>Yes, one person</button>
            <button class="ghost" onclick={() => answer(q, "no")} disabled={busy}>No, different people</button>
          </div>
        {:else if q.kind === "birthday"}
          <h3>Is {day(q.month_day)} {who(q)}'s birthday?</h3>
          <p>{who(q)} is at the centre of birthday photos on that day in {q.years} different years.</p>
          <div class="actions">
            <button class="primary" onclick={() => answer(q, "yes")} disabled={busy}>Yes</button>
            <button class="ghost" onclick={() => answer(q, "no")} disabled={busy}>No</button>
          </div>
        {:else}
          <h3>Do you know them?</h3>
          <p>
            {#if q.days >= 3}
              They're front and centre in your photos on {q.days} different days.
            {:else}
              They're front and centre in {q.photos} of your photos.
            {/if}
          </p>
          {#if naming}
            <form class="actions" onsubmit={(e) => { e.preventDefault(); void saveName(q); }}>
              <!-- svelte-ignore a11y_autofocus -->
              <input bind:value={name} placeholder="Their name" autofocus aria-label="Their name" />
              <button class="primary" type="submit" disabled={busy || !name.trim()}>Save</button>
              <button class="ghost" type="button" onclick={() => (naming = false)} disabled={busy}>Cancel</button>
            </form>
          {:else}
            <div class="actions">
              <button class="primary" onclick={() => (naming = true)} disabled={busy}>Name them</button>
              <button class="ghost" onclick={() => answer(q, "keep")} disabled={busy}>Keep, unnamed</button>
              <button class="ghost quiet" onclick={() => answer(q, "aside")} disabled={busy}>Not someone I keep up with</button>
            </div>
          {/if}
        {/if}
      </div>
    </section>
  {/key}
{/if}

<style>
  .ask {
    display: flex;
    align-items: center;
    gap: var(--s-5);
    padding: var(--s-4) var(--s-5);
    margin-bottom: var(--s-5);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    background: var(--bg-card);
  }
  .faces {
    display: grid;
    grid-template-columns: repeat(2, 44px);
    gap: 4px;
    flex: none;
  }
  .faces img {
    width: 44px;
    height: 44px;
    border-radius: 50%;
    object-fit: cover;
    background: var(--bg);
  }
  .body { min-width: 0; }
  h3 {
    margin: 0 0 4px;
    font-family: var(--font-story);
    font-size: var(--t-xl);
    font-weight: 600;
    color: var(--ink);
  }
  p {
    margin: 0 0 var(--s-3);
    color: var(--ink-muted);
    font-size: var(--t-sm);
    line-height: 1.5;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s-2);
    align-items: center;
  }
  .quiet { color: var(--ink-muted); }
  input {
    min-width: 12rem;
  }
</style>
