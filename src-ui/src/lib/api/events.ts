import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/// Already-indexed photos reconciled with the disk at the start of a scan.
export interface ScanReconciled {
  job_id: string;
  moved: number;
  removed: number;
  modified: number;
  held_back_removals: number;
  unreadable: number;
}

/// People changed here, in this window: a merge, rename, face decision.
/// Screens showing people refresh on it at once, not only when the
/// background regroup that follows a correction is done.
const local = new EventTarget();
export function peopleChanged(): void {
  local.dispatchEvent(new Event("people"));
}

export const events = {
  /// People changed: a correction made here, or the background regroup
  /// that follows one.
  onPeopleRegrouped: async (cb: () => void): Promise<UnlistenFn> => {
    const handler = () => cb();
    local.addEventListener("people", handler);
    const stop = await listen("people:regrouped", () => cb());
    return () => {
      local.removeEventListener("people", handler);
      stop();
    };
  },
  /// Titles the background writer finished: shown on the next look.
  onTitlesWritten: (cb: () => void) =>
    listen("titles:written", () => cb()) as Promise<UnlistenFn>,
  /// A country's place names arrived: journeys are named again.
  onPlacesInstalled: (cb: () => void) =>
    listen("places:installed", () => cb()) as Promise<UnlistenFn>,
  onScanReconciled: (cb: (p: ScanReconciled) => void) =>
    listen<ScanReconciled>("scan:reconciled", (e) => cb(e.payload)) as Promise<UnlistenFn>,
};
