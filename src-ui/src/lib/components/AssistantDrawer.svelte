<script lang="ts">
  import { photoLabel } from "../a11y";
  import { trapFocus } from "../actions/trapFocus";
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import Sparkles from "lucide-svelte/icons/sparkles";
  import X from "lucide-svelte/icons/x";
  import Send from "lucide-svelte/icons/send";
  import StopCircle from "lucide-svelte/icons/stop-circle";
  import Check from "lucide-svelte/icons/check";
  import Ban from "lucide-svelte/icons/ban";
  import Undo2 from "lucide-svelte/icons/undo-2";
  import CornerDownRight from "lucide-svelte/icons/corner-down-right";
  import { trash } from "../api/all";
  import { dataRevision } from "../stores/dataRevision.svelte";
  import { assistantStore, type AssistantActivityEvent } from "../stores/assistant.svelte";
  import { libraryStore } from "../stores/library.svelte";
  import { thumbUrl } from "../thumbnail";

  let input = $state("");
  let inputEl = $state<HTMLInputElement | null>(null);

  const run = $derived(assistantStore.run);
  const preview = $derived(run?.preview ?? null);
  const busy = $derived(assistantStore.busy);
  const activity = $derived(assistantStore.activity);
  /// The steps it took, without the "Understood:" line, which shows as chips.
  const steps = $derived(activity.filter((a) => !a.label.startsWith("Understood:")));
  const understood = $derived(run?.understood ?? []);
  /// A search's results are named for what was asked, not as an album.
  const previewTitle = $derived(
    run?.status === "results_ready"
      ? understood.filter((u) => !/^(New album|Add to|Clean up|Find clutter)/.test(u)).join(" · ") || "Photos"
      : preview?.album_name ?? "",
  );

  /// Forget what this conversation was about; the next request starts over.
  async function startFresh() {
    await assistantStore.clear();
    inputEl?.focus();
  }
  let focusTimer: ReturnType<typeof setTimeout> | null = null;
  let undoing = $state(false);

  /** Put back what the last cleanup moved to Trash. */
  async function undoTrash() {
    const ids = run?.trashed_photo_ids ?? [];
    if (ids.length === 0 || undoing) return;
    undoing = true;
    try {
      await trash.restore(ids, libraryStore.session);
      dataRevision.bump();
      assistantStore.clear();
    } finally {
      undoing = false;
    }
  }

  function responseHtml(text: string): string {
    const escaped = text
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;");
    return escaped
      .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
      .split(/\n{2,}/)
      .map((block) => {
        const lines = block.split("\n");
        if (lines.every((line) => line.trim().startsWith("- "))) {
          return `<ul>${lines
            .map((line) => `<li>${line.trim().slice(2)}</li>`)
            .join("")}</ul>`;
        }
        return `<p>${lines.join("<br />")}</p>`;
      })
      .join("");
  }

  async function submit() {
    const message = input.trim();
    if (!message || busy) return;
    input = "";
    await assistantStore.start(message);
  }

  function onInputKey(e: KeyboardEvent) {
    if (e.key === "Enter") {
      e.preventDefault();
      submit();
    } else if (e.key === "Escape") {
      assistantStore.hide();
    }
  }

  function onDialogKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      assistantStore.hide();
    }
  }

  onMount(() => {
    const focus = () => inputEl?.focus();
    document.addEventListener("smriti:assistant-focus", focus);
    const unlistenPromise = listen<AssistantActivityEvent>("assistant:activity", (event) => {
      assistantStore.appendActivity(event.payload);
    });
    focusTimer = setTimeout(focus, 0);
    return () => {
      document.removeEventListener("smriti:assistant-focus", focus);
      if (focusTimer != null) clearTimeout(focusTimer);
      unlistenPromise.then((unlisten) => unlisten()).catch(() => {});
    };
  });
</script>

{#if assistantStore.open}
  <div class="scrim" onclick={() => assistantStore.hide()} aria-hidden="true"></div>
  <div class="assistant" role="dialog" use:trapFocus aria-modal="true" aria-label="Assistant" tabindex="-1" onkeydown={onDialogKey}>
    <header>
      <div class="title">
        <Sparkles size={16} strokeWidth={1.75} />
        <span>Assistant</span>
      </div>
      <button class="icon" onclick={() => assistantStore.hide()} aria-label="Close" title="Close (Esc)">
        <X size={16} strokeWidth={1.75} />
      </button>
    </header>

    <section class="prompt">
      <input
        bind:this={inputEl}
        bind:value={input}
        onkeydown={onInputKey}
        placeholder={run ? "Ask a follow-up, or something new…" : "Find photos…"}
        disabled={busy}
        aria-label="Assistant request"
      />
      <button class="send" onclick={submit} disabled={busy || !input.trim()} aria-label="Send" title="Send">
        <Send size={15} strokeWidth={1.75} />
      </button>
    </section>

    {#if assistantStore.error}
      <p class="error">{assistantStore.error}</p>
    {/if}

    {#if run || activity.length > 0}
      <section class="thread">
        {#each assistantStore.turns as turn, i (i)}
          <div class="past">
            <p class="past-request">{turn.message}</p>
            {#if turn.summary}<p class="past-summary">{turn.summary}</p>{/if}
          </div>
        {/each}
        {#if run}<div class="request">{run.message}</div>{/if}
        {#if run?.follows_up}
          <div class="context">
            <CornerDownRight size={13} strokeWidth={1.75} />
            <span>Building on “{run.follows_up}”</span>
            <button class="link-button" onclick={startFresh} disabled={busy}>Start fresh</button>
          </div>
        {/if}
        {#if steps.length > 0}
          <ol class="steps" aria-label="What the Assistant did">
            {#each steps as step, i (i)}
              <li class:current={busy && i === steps.length - 1}>
                <span class="mark" aria-hidden="true"></span>{step.label}
              </li>
            {/each}
          </ol>
        {/if}
        {#if understood.length > 0}
          <div class="understood" aria-label="What the Assistant understood">
            <span class="understood-label">Understood</span>
            {#each understood as item, i (i)}<span class="tag">{item}</span>{/each}
          </div>
        {/if}
        {#if run?.response}<div class="response">{@html responseHtml(run.response)}</div>{/if}
        {#if run?.clarification_options?.length}
          <div class="choices" aria-label="Clarification options">
            {#each run.clarification_options as option}
              <button class="choice" onclick={() => assistantStore.choose(option)} disabled={busy}>
                {option}
              </button>
            {/each}
          </div>
        {/if}
      </section>

      {#if run && preview}
        <section class="preview">
          <div class="preview-head">
            <div>
              <h3>{previewTitle}</h3>
              <p>{preview.photo_count.toLocaleString()} {preview.photo_count === 1 ? "photo" : "photos"}</p>
            </div>
            {#if run.status === "waiting_for_approval"}
              <span class="state">Approval needed</span>
            {:else if run.status === "results_ready"}
              <span class="state">Results</span>
            {/if}
          </div>

          {#if understood.length === 0}
          <div class="filters">
            {#each preview.people as person}
              <span>{person.name}</span>
            {/each}
            {#each preview.places as place}
              <span>{place.label}</span>
            {/each}
            {#if preview.date}<span>{preview.date.label}</span>{/if}
            {#if preview.media_type}<span>{preview.media_type}</span>{/if}
            {#if preview.people_only}<span>only these people</span>{/if}
            {#if preview.semantic_text}<span>{preview.semantic_text}</span>{/if}
          </div>
          {/if}

          <div class="samples">
            {#each preview.sample as photo}
              <a href="#/photo?id={photo.id}" class="sample" aria-label={photoLabel(photo)}>
                {#if photo.thumbnail_path}
                  <img src={thumbUrl(libraryStore.driveRoot, photo.thumbnail_path) ?? ""} alt="" />
                {/if}
              </a>
            {/each}
          </div>

          {#if run.status === "waiting_for_approval"}
            <div class="actions">
              <button class={preview.intent === "trash" ? "danger" : "primary"} onclick={() => assistantStore.approve()} disabled={busy || preview.photo_count === 0}>
                <Check size={15} strokeWidth={1.75} />
                {preview.intent === "trash" ? "Move to Trash" : "Create album"}
              </button>
              <button class="ghost" onclick={() => assistantStore.reject()} disabled={busy}>
                <Ban size={15} strokeWidth={1.75} />
                Cancel
              </button>
            </div>
          {/if}
          {#if run.status === "completed" && run.trashed_photo_ids.length > 0}
            <div class="actions">
              <button class="ghost" onclick={undoTrash} disabled={busy || undoing}>
                <Undo2 size={15} strokeWidth={1.75} />
                Undo
              </button>
            </div>
          {/if}
        </section>
      {/if}

      <footer>
        {#if busy}
          <button class="ghost danger-soft" onclick={() => assistantStore.stop()}>
            <StopCircle size={15} strokeWidth={1.75} />
            Stop
          </button>
        {/if}
        <button class="ghost" onclick={startFresh} disabled={busy}>New conversation</button>
      </footer>
    {:else}
      <div class="empty">
        <p>Ask to find photos, make an album, or clean up screenshots and other clutter.</p>
      </div>
    {/if}
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.28);
    z-index: 80;
  }
  .assistant {
    position: fixed;
    right: 0;
    top: 0;
    bottom: 0;
    width: min(440px, 100vw);
    background: var(--bg-paper);
    border-left: 1px solid var(--line);
    box-shadow: 0 16px 50px rgba(0, 0, 0, 0.28);
    z-index: 81;
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow-y: auto;
  }

  header {
    height: 52px;
    padding: 0 var(--s-4);
    border-bottom: 1px solid var(--line-soft);
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-shrink: 0;
  }
  .title {
    display: flex;
    align-items: center;
    gap: var(--s-2);
    font-weight: 650;
  }
  .icon, .send {
    width: 32px;
    height: 32px;
    padding: 0;
    display: grid;
    place-items: center;
  }
  .prompt {
    display: grid;
    grid-template-columns: 1fr 34px;
    gap: var(--s-2);
    padding: var(--s-4);
    border-bottom: 1px solid var(--line-soft);
    flex-shrink: 0;
  }
  input {
    min-width: 0;
    padding: 8px var(--s-3);
    border-radius: var(--r-sm);
    border: 1px solid var(--line);
    background: var(--bg);
    color: var(--ink);
  }
  .error {
    margin: var(--s-3) var(--s-4) 0;
    color: var(--danger, #d96363);
    font-size: var(--t-sm);
  }
  .thread, .preview, .empty {
    margin: var(--s-4);
  }
  .thread {
    border-bottom: 1px solid var(--line-soft);
    padding-bottom: var(--s-4);
  }
  .request {
    color: var(--ink);
    font-size: var(--t-sm);
    margin-bottom: var(--s-3);
  }
  .response {
    color: var(--ink);
    font-size: var(--t-sm);
    line-height: 1.45;
    margin-bottom: var(--s-3);
  }
  .response :global(p) {
    margin: 0 0 var(--s-2);
  }
  .response :global(p:last-child) {
    margin-bottom: 0;
  }
  .response :global(ul) {
    margin: var(--s-2) 0 0;
    padding-left: 18px;
  }
  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s-2);
    margin: 0 0 var(--s-3);
  }
  .choice {
    border: 1px solid var(--line);
    background: var(--bg);
    color: var(--ink);
    border-radius: var(--r-sm);
    padding: 6px 9px;
    font-size: var(--t-sm);
  }
  .past {
    margin-bottom: var(--s-3);
    padding-left: var(--s-3);
    border-left: 2px solid var(--line-soft);
    opacity: 0.75;
  }
  .past p {
    margin: 0;
    font-size: var(--t-xs);
  }
  .past-request {
    color: var(--ink-soft);
  }
  .past-summary {
    color: var(--ink-muted);
    margin-top: 2px;
  }
  .context {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: calc(var(--s-2) * -1) 0 var(--s-3);
    font-size: var(--t-xs);
    color: var(--ink-muted);
  }
  .context span {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .link-button {
    padding: 0;
    background: none;
    border: none;
    font-size: var(--t-xs);
    color: var(--ink-muted);
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }
  .link-button:hover:not(:disabled) {
    color: var(--accent);
  }
  .steps {
    list-style: none;
    margin: 0 0 var(--s-3);
    padding: 0;
    display: grid;
    gap: 5px;
    font-size: var(--t-xs);
    color: var(--ink-muted);
  }
  .steps li {
    display: flex;
    align-items: center;
    gap: var(--s-2);
    animation: step-in 200ms var(--ease-out, ease-out);
  }
  @keyframes step-in {
    from { opacity: 0; transform: translateY(2px); }
  }
  .mark {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--ink-faint);
    flex-shrink: 0;
  }
  .steps li.current {
    color: var(--ink);
  }
  .steps li.current .mark {
    background: var(--accent);
    animation: step-pulse 1.1s var(--ease, ease) infinite;
  }
  @keyframes step-pulse {
    50% { transform: scale(1.6); opacity: 0.55; }
  }
  .understood {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 5px;
    margin: 0 0 var(--s-3);
  }
  .understood-label {
    font-size: var(--t-xs);
    color: var(--ink-muted);
    margin-right: 2px;
  }
  .tag {
    padding: 2px 8px;
    font-size: var(--t-xs);
    color: var(--ink);
    background: var(--accent-ghost);
    border-radius: 999px;
  }
  .preview {
    overflow-y: auto;
  }
  .preview-head {
    display: flex;
    justify-content: space-between;
    gap: var(--s-3);
    align-items: flex-start;
    margin-bottom: var(--s-3);
  }
  h3 {
    margin: 0 0 3px;
    font-size: var(--t-lg);
  }
  .preview-head p {
    margin: 0;
    color: var(--ink-muted);
    font-size: var(--t-sm);
  }
  .state {
    font-size: var(--t-xs);
    color: var(--accent);
    white-space: nowrap;
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-bottom: var(--s-3);
  }
  .filters span {
    border: 1px solid var(--line);
    border-radius: var(--r-sm);
    padding: 3px 7px;
    color: var(--ink-soft);
    font-size: var(--t-xs);
  }
  .samples {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 6px;
  }
  .sample {
    aspect-ratio: 1;
    background: var(--bg-card);
    border: 1px solid var(--line-soft);
    border-radius: var(--r-sm);
    overflow: hidden;
  }
  .sample img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .actions, footer {
    display: flex;
    gap: var(--s-2);
    margin-top: var(--s-4);
  }
  .actions button, footer button {
    display: inline-flex;
    align-items: center;
    gap: var(--s-2);
  }
  footer {
    margin: auto var(--s-4) var(--s-4);
    padding-top: var(--s-3);
    border-top: 1px solid var(--line-soft);
  }
  .empty {
    color: var(--ink-muted);
    font-size: var(--t-sm);
  }
</style>
