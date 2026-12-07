/// browseContext — the ordered list of photo IDs that PhotoDetail uses
/// for prev/next navigation.
///
/// When a "source" view (Timeline, Album, Person, Memory, Search,
/// Trash, etc.) loads its photos, it `set()`s the ordered
/// IDs here. PhotoDetail then reads `prev(id)` / `next(id)` to know
/// which photo comes before/after the one currently open.
///
/// A source that pages (the Timeline) also gives `paging`: how to fetch
/// the rest, so the photo view can keep going past what was loaded (the
/// Timeline itself isn't on screen to do it), and the full count.

type Fetch = (cursor: string | null) => Promise<{ ids: number[]; next: string | null; hasMore: boolean }>;

class BrowseContext {
  ids = $state<number[]>([]);
  /// Identifier for which view set this context, so a stale source-view's
  /// data doesn't accidentally drive nav after the user has moved on.
  source = $state<string | null>(null);
  /// All the photos the source has, loaded or not; null when unknown.
  total = $state<number | null>(null);
  private paging: { cursor: string | null; hasMore: boolean; fetch: Fetch } | null = null;
  private fetching: Promise<void> | null = null;

  set(source: string, ids: number[]) {
    this.source = source;
    this.ids = ids;
    this.total = null;
    this.paging = null;
  }

  /// How to fetch past the loaded edge (call after `set`/`extend`).
  page(total: number | null, cursor: string | null, hasMore: boolean, fetch: Fetch) {
    this.total = total;
    this.paging = { cursor, hasMore, fetch };
  }

  /// Fetch the next page when `id` is near the loaded edge.
  ensureAfter(id: number, margin = 20): Promise<void> {
    const paging = this.paging;
    if (!paging?.hasMore || this.fetching) return this.fetching ?? Promise.resolve();
    const i = this.indexOf(id);
    if (i < 0 || i < this.ids.length - margin) return Promise.resolve();
    const source = this.source;
    this.fetching = paging
      .fetch(paging.cursor)
      .then((page) => {
        if (this.source !== source || this.paging !== paging) return;
        this.extend(page.ids);
        this.paging = { ...paging, cursor: page.next, hasMore: page.hasMore };
      })
      .catch((e) => console.warn("browse paging failed", e))
      .finally(() => { this.fetching = null; });
    return this.fetching;
  }

  extend(ids: number[]) {
    // Append, deduping IDs we already have (safety against re-fetched pages).
    const seen = new Set(this.ids);
    const fresh = ids.filter((id) => !seen.has(id));
    if (fresh.length > 0) this.ids = [...this.ids, ...fresh];
  }

  remove(ids: number[]) {
    if (ids.length === 0) return;
    const drop = new Set(ids);
    this.ids = this.ids.filter((id) => !drop.has(id));
  }

  clear() {
    this.ids = [];
    this.source = null;
    this.total = null;
    this.paging = null;
  }

  indexOf(id: number): number {
    return this.ids.indexOf(id);
  }

  prev(id: number): number | null {
    const i = this.indexOf(id);
    if (i <= 0) return null;
    return this.ids[i - 1];
  }

  next(id: number): number | null {
    const i = this.indexOf(id);
    if (i < 0 || i >= this.ids.length - 1) return null;
    return this.ids[i + 1];
  }

  position(id: number): { index: number; total: number } | null {
    const i = this.indexOf(id);
    if (i < 0) return null;
    return { index: i + 1, total: Math.max(this.total ?? 0, this.ids.length) };
  }
}

export const browseContext = new BrowseContext();
