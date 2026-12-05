import { listen } from "@tauri-apps/api/event";
import { library } from "../api/library";
import { resetThumbnailRequests } from "../thumbnailRequest";
import { setLocalCacheRoot } from "../thumbnail";
import { settings } from "../api/all";
import { commandErrorMessage } from "../api";
import { toasts } from "./toast.svelte";
import { jobs } from "./jobs.svelte";
import { dataRevision } from "./dataRevision.svelte";
import { events, type ScanReconciled } from "../api/events";

const KEPT_MISSING_KEY = "missing.kept_count";
import type {
  CommandError,
  DriveDto,
  LibraryHandleDto,
  SchemaTooNewInfo,
} from "../api/types";

const MAX_REMEMBERED = 10;

class LibraryStore {
  session = $state(0);
  isOpen = $state(false);
  driveRoot = $state<string | null>(null);
  photoCount = $state(0);
  unsupportedSchema = $state<SchemaTooNewInfo | null>(null);
  drives = $state<DriveDto[]>([]);
  /// Recently-opened paths from settings.remembered_drives. Most-recent first.
  remembered = $state<string[]>([]);
  loading = $state(false);
  error = $state<string | null>(null);
  lastError = $state<CommandError | null>(null);
  /// Indexed photos whose files vanished in such numbers during the last
  /// scan that Smriti left them in place instead of trashing them (a
  /// disconnected folder is the likelier cause). The Timeline asks.
  missingHeldBack = $state(0);
  /// True from opening a library until its automatic scan has been
  /// registered (or skipped), so first-run UI doesn't flash up before it.
  scanPending = $state(false);
  private seq = 0;
  /// Resolves once the current refresh has loaded (or failed to load)
  /// the remembered drives — the boot fast-path waits on this to know
  /// which library to reopen.
  refreshDone: Promise<void> = Promise.resolve();

  private async syncCurrent(seq: number) {
    const cur: LibraryHandleDto | null = await library.current();
    if (seq !== this.seq) return;
    this.session = cur?.library_session_id ?? 0;
    if (cur) setLocalCacheRoot(cur.drive_root, cur.cache_root);
    this.isOpen = cur !== null && !cur.read_only;
    this.driveRoot = cur?.drive_root ?? null;
    this.photoCount = cur?.photo_count ?? 0;
    this.unsupportedSchema = cur?.schema_too_new ?? null;
  }

  refresh(): Promise<void> {
    this.refreshDone = this.runRefresh(++this.seq);
    return this.refreshDone;
  }

  private async runRefresh(seq: number) {
    this.loading = true;
    this.error = null;
    this.lastError = null;
    try {
      await this.syncCurrent(seq);
      if (seq !== this.seq) return;
      // Optional drive discovery must not disable manual folder selection.
      this.loading = false;
      // Drives and settings are independent — fetch them together so
      // the boot fast-path can start reopening the last library sooner.
      const [drives, remembered] = await Promise.all([
        library.listDrives(),
        settings
          .get()
          .then((s) => s.remembered_drives ?? [])
          .catch(() => []), // Settings is best-effort here; drive picker still works without.
      ]);
      if (seq !== this.seq) return;
      this.drives = drives;
      this.remembered = remembered;
    } catch (e) {
      if (seq === this.seq) {
        this.error = commandErrorMessage(e);
        this.lastError = isCommandError(e) ? e : null;
      }
    } finally {
      if (seq === this.seq) this.loading = false;
    }
  }

  /// Open a library. Unless `scan` is false, a scan then picks up new,
  /// moved, edited and deleted files: always for a library that has no
  /// photos yet, otherwise when the "check for changes on open" setting
  /// is on. The Google Takeout flow opts out because it starts its own
  /// import job, which can't run alongside a scan.
  async open(drivePath: string, { scan = true }: { scan?: boolean } = {}) {
    resetThumbnailRequests();
    const seq = ++this.seq;
    this.loading = true;
    this.error = null;
    this.lastError = null;
    try {
      const r = await library.open(drivePath);
      if (seq !== this.seq) return;
      resetThumbnailRequests();
      setLocalCacheRoot(r.drive_root, r.cache_root);
      this.session = r.library_session_id;
      this.isOpen = !r.read_only;
      this.driveRoot = r.drive_root;
      this.photoCount = r.photo_count;
      this.unsupportedSchema = r.schema_too_new;
      this.missingHeldBack = 0;
      jobs.cancelledKinds.clear();
      if (scan && !r.read_only) {
        // Deferred one task: App's library-change effect clears
        // library-scoped jobs, which would drop a scan registered now.
        this.scanPending = true;
        const empty = r.photo_count === 0;
        setTimeout(() => void this.scanOnOpen(seq, empty), 0);
      }
      // The catalog records which drive root it was created for; opening
      // it from somewhere else means face/album data may not match files.
      if (r.catalog_mismatch) {
        toasts.error(
          `This index was created for ${r.catalog_mismatch}, not for ${r.drive_root}. Photo data may not match.`,
        );
      }
      // Push into remembered_drives, dedup, cap at MAX_REMEMBERED.
      // Best-effort persistence — if settings.update fails, we still opened.
      try {
        const next = [
          r.drive_root,
          ...this.remembered.filter((p) => p !== r.drive_root),
        ].slice(0, MAX_REMEMBERED);
        const updated = await settings.update({ remembered_drives: next });
        if (seq !== this.seq) return;
        this.remembered = updated.remembered_drives ?? next;
      } catch {
        // Silent — opening succeeded; persistence is a polish layer.
      }
    } catch (e) {
      if (seq === this.seq) {
        this.error = commandErrorMessage(e);
        this.lastError = isCommandError(e) ? e : null;
        try {
          await this.syncCurrent(seq);
        } catch {
          if (seq === this.seq) {
            this.isOpen = false;
            this.driveRoot = null;
            this.photoCount = 0;
            this.unsupportedSchema = null;
          }
        }
      }
      throw e;
    } finally {
      if (seq === this.seq) this.loading = false;
    }
  }

  private async scanOnOpen(seq: number, empty: boolean) {
    try {
      if (seq !== this.seq) return;
      if (!empty) {
        const enabled = await settings
          .get()
          .then((s) => s.scan_on_open ?? true)
          .catch(() => true);
        if (!enabled || seq !== this.seq) return;
      }
      await this.startScan({ quiet: true });
    } finally {
      if (seq === this.seq) this.scanPending = false;
    }
  }

  /// Start a scan of the open library and register it with the jobs
  /// indicator. `quiet` is the automatic check on open: no toasts at all,
  /// failures are only logged. Returns false when the scan couldn't start.
  async startScan({ quiet = false }: { quiet?: boolean } = {}): Promise<boolean> {
    if (jobs.isRunning("scan") || jobs.isRunning("takeout")) return false;
    const seq = this.seq;
    const placeholderId = `pending-scan-${Date.now()}`;
    jobs.register(placeholderId, "scan");
    if (!quiet) toasts.success("Scanning library — feel free to navigate away.");
    try {
      const r = await library.startScan();
      jobs.dismiss(placeholderId);
      if (seq !== this.seq) return false;
      jobs.register(r.job_id, "scan");
      return true;
    } catch (e) {
      jobs.dismiss(placeholderId);
      // Another scan or import got there first: nothing to report.
      if (seq !== this.seq || (isCommandError(e) && e.kind === "conflict")) return false;
      if (quiet) {
        console.warn("automatic library check skipped", e);
        return false;
      }
      toasts.error(`Couldn't start scan: ${commandErrorMessage(e)}`);
      return false;
    }
  }

  /// The open library's drive was unplugged or went to sleep. Smriti waits
  /// for it, then reopens the library and carries on.
  disconnected = $state(false);

  /// Subscribe to the drive going away and coming back, for the app's life.
  async listenForDrive(): Promise<() => void> {
    const same = (a: string | null, b: string) =>
      !!a && a.replace(/\\/g, "/").toLowerCase() === b.replace(/\\/g, "/").toLowerCase();
    const stops = await Promise.all([
      listen<{ drive_root: string }>("library:disconnected", ({ payload }) => {
        if (same(this.driveRoot, payload.drive_root)) this.disconnected = true;
      }),
      listen<{ drive_root: string }>("library:reconnected", async ({ payload }) => {
        const root = this.driveRoot;
        if (!this.disconnected || !root || !same(root, payload.drive_root)) return;
        this.disconnected = false;
        // Fresh database handles and a quiet check for changes.
        await this.open(root);
      }),
    ]);
    return () => stops.forEach((stop) => stop());
  }

  /// Subscribe to `scan:reconciled` for the lifetime of the app.
  listenForReconcile() {
    return events.onScanReconciled((r) => this.applyReconcile(r));
  }

  /// Changes from disk are applied silently; screens just refresh. Only a
  /// mass disappearance (held back for safety) surfaces, as a banner.
  private applyReconcile(r: ScanReconciled) {
    if (r.removed || r.moved || r.modified) dataRevision.bump();
    const held = r.held_back_removals;
    if (held === 0) {
      this.missingHeldBack = 0;
      return;
    }
    // Once the user chose to keep them, the same missing photos don't ask
    // again; a different number of them does.
    const seq = this.seq;
    void library.uiState(KEPT_MISSING_KEY).catch(() => null).then((kept) => {
      if (seq === this.seq) this.missingHeldBack = kept === String(held) ? 0 : held;
    });
  }

  /// "Keep for now": remembered for this library until more go missing.
  keepMissing() {
    const held = this.missingHeldBack;
    this.missingHeldBack = 0;
    void library.uiState(KEPT_MISSING_KEY, String(held)).catch(() => {});
  }

  /// Confirm the removals a scan held back.
  async trashMissing() {
    try {
      const r = await library.trashMissing();
      this.missingHeldBack = 0;
      dataRevision.bump();
      toasts.success(`${r.removals_applied.toLocaleString()} missing photos moved to Trash.`);
    } catch (e) {
      toasts.error(`Couldn't update the library: ${commandErrorMessage(e)}`);
    }
  }

  async close() {
    this.disconnected = false;
    resetThumbnailRequests();
    const seq = ++this.seq;
    await library.close();
    if (seq !== this.seq) return;
    this.isOpen = false;
    this.session += 1;
    this.driveRoot = null;
    this.photoCount = 0;
    this.unsupportedSchema = null;
    this.missingHeldBack = 0;
    this.scanPending = false;
    this.error = null;
    this.lastError = null;
  }
}

function isCommandError(error: unknown): error is CommandError {
  return Boolean(error && typeof error === "object" && "kind" in error);
}

export const libraryStore = new LibraryStore();
