<script lang="ts">
  // Today's memories as a row of covers above the timeline, the first thing
  // seen on opening Smriti. Each opens its story.
  import type { MemoryCard } from "../api/all";
  import { libraryStore } from "../stores/library.svelte";
  import { thumbUrl } from "../thumbnail";
  import { thumbnailOnVisible } from "../thumbnailRequest";

  let { cards = $bindable() }: { cards: MemoryCard[] } = $props();
</script>

<nav class="strip" aria-label="Memories" data-no-marquee>
  {#each cards as c (c.id)}
    <a
      class="card"
      href="#/memory?id={c.id}&play=1"
      use:thumbnailOnVisible={{
        id: c.hero_photo_id,
        thumbnailPath: c.hero_thumbnail_path,
        onReady: (path) => (c.hero_thumbnail_path = path),
      }}
    >
      {#if c.hero_thumbnail_path}
        <img
          src={thumbUrl(libraryStore.driveRoot, c.hero_thumbnail_path) ?? ""}
          alt=""
          style={c.hero_focus ? `object-position: ${c.hero_focus[0] * 100}% ${c.hero_focus[1] * 100}%` : undefined}
        />
      {/if}
      <span class="title">{c.title}</span>
    </a>
  {/each}
</nav>

<style>
  .strip {
    display: flex;
    gap: var(--s-3);
    overflow-x: auto;
    height: 224px;
    padding-bottom: 24px;
    box-sizing: border-box;
    scrollbar-width: none;
  }
  .card {
    position: relative;
    flex: none;
    width: 150px;
    height: 200px;
    border-radius: var(--r-md);
    overflow: hidden;
    background: var(--bg-card);
    color: #f4f1ea;
    text-decoration: none;
  }
  .card img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    transition: transform var(--t-slow) var(--ease);
  }
  .card:hover img { transform: scale(1.04); }
  .card::after {
    content: "";
    position: absolute;
    inset: 0;
    background: linear-gradient(to top, rgb(0 0 0 / 70%), transparent 55%);
  }
  .title {
    position: absolute;
    z-index: 1;
    left: var(--s-3);
    right: var(--s-3);
    bottom: var(--s-3);
    font-family: var(--font-story);
    font-size: var(--t-lg);
    font-weight: 600;
    line-height: 1.1;
    text-wrap: balance;
  }
</style>
