import { dataRevision } from "./dataRevision.svelte";
import { libraryStore } from "./library.svelte";

class PhotoVisibilityStore {
  trashedIds = $state<Set<number>>(new Set());
  version = $state(0);

  apply(ids: number[], trashed: boolean, session: number, photoCount?: number) {
    if (session !== libraryStore.session || ids.length === 0) return;
    if (photoCount !== undefined) libraryStore.photoCount = photoCount;
    const next = new Set(this.trashedIds);
    for (const id of ids) {
      if (trashed) next.add(id);
      else next.delete(id);
    }
    this.trashedIds = next;
    this.version += 1;
    dataRevision.bump();
  }

  clear() {
    if (this.trashedIds.size === 0) return;
    this.trashedIds = new Set();
    this.version += 1;
  }
}

export const photoVisibility = new PhotoVisibilityStore();
