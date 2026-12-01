import { call } from "./index";
import type {
  DriveDto,
  ExcludedFolderDto,
  ExcludedFolderPreviewDto,
  JobIdDto,
  LibraryHandleDto,
  LibraryOpenResult,
  NetworkDriveDto,
  Page,
  PhotoSummaryDto,
} from "./types";

export const library = {
  listDrives: () => call<DriveDto[]>("library_list_drives"),
  current: () => call<LibraryHandleDto | null>("library_current"),
  open: (drivePath: string) =>
    call<LibraryOpenResult>("library_open", { drive_path: drivePath }),
  compatPhotos: (offset: number, limit = 100) =>
    call<Page<PhotoSummaryDto>>("library_compat_photos_list", { offset, limit }),
  close: () => call<null>("library_close"),
  /// Libraries on a NAS use a network-safe database mode. Detected
  /// automatically; `set` covers shares that look local. Takes effect when
  /// the library reopens.
  networkDrive: {
    get: () => call<NetworkDriveDto | null>("library_network_drive_get"),
    set: (forced: boolean) =>
      call<NetworkDriveDto>("library_network_drive_set", { forced }),
  },
  /// A small remembered UI choice for this library, such as a dismissed
  /// banner. Pass `value` to change it (`null` forgets it).
  uiState: (key: string, value?: string | null) =>
    call<string | null>("library_ui_state", value === undefined ? { key } : { key, value }),
  startScan: (scanHidden?: boolean) =>
    call<JobIdDto>("library_start_scan", { scan_hidden_folders: scanHidden }),
  /// Trash every indexed photo whose file is no longer on disk. Used to
  /// confirm removals a scan held back as a likely disconnected folder.
  trashMissing: () =>
    call<{ removals_applied: number }>("library_apply_changes", {
      added: false,
      removed: true,
      moved: false,
      modified: false,
    }),
  resolvePath: (photoId: number, forDisplay = false) =>
    call<{ absolute_path: string; library_session_id: number; file_hash: string }>("library_resolve_path", {
      photo_id: photoId,
      for_display: forDisplay,
    }),
  exclusions: {
    list: () => call<ExcludedFolderDto[]>("library_exclusions_list"),
    preview: (path: string) =>
      call<ExcludedFolderPreviewDto>("library_exclusions_preview", { path }),
    add: (path: string) =>
      call<ExcludedFolderDto>("library_exclusions_add", { path }),
    remove: (relativePath: string) =>
      call<null>("library_exclusions_remove", { relative_path: relativePath }),
  },

  // Streaming-scanner pipeline stages. After the initial walk inserts
  // stub rows, two background passes fill the rest in: EXIF/geocoding
  // and thumbnails. Both are pause/resume-able and persist progress
  // via DB stage flags (`metadata_extracted`, `thumbnailed`).
  startMetadataExtraction: () =>
    call<JobIdDto>("library_start_metadata_extraction"),
  refreshPhotoDates: () => call<JobIdDto>("library_refresh_photo_dates"),
  startThumbnailPass: () => call<JobIdDto>("library_start_thumbnail_pass"),

  // Counts that decide whether those passes resume on their own. Each returns
  // `{ pending_photos: <i64> }`.
  pendingMetadataCount: () =>
    call<{ pending_photos: number }>("library_pending_metadata_count"),
  pendingThumbnailCount: () =>
    call<{ pending_photos: number }>("library_pending_thumbnail_count"),

  /// Wipe every photo's thumbnail_path + thumbnailed flag, then run
  /// the thumbnail pass over the whole library. Used to upgrade
  /// legacy small thumbnails to the current size after the default
  /// changed. Long-running on big libraries — surfaces a thumbnail
  /// job in the global indicator.
  regenerateThumbnails: () =>
    call<JobIdDto>("library_regenerate_thumbnails"),
  /// Where this library's thumbnails and face crops are kept.
  cacheLocation: () => call<CacheLocationDto>("library_cache_location"),
  /// Move them to this computer (optionally into `folder`) or back into the
  /// library. Copies in the background, then switches.
  setCacheLocation: (onThisComputer: boolean, folder?: string) =>
    call<JobIdDto>("library_cache_location_set", {
      on_this_computer: onThisComputer,
      folder: folder ?? null,
    }),
  importGoogleTakeout: (archivePaths: string[]) =>
    call<JobIdDto>("takeout_start_import", { archive_paths: archivePaths }),
};

/// Where a library's thumbnails and face crops are kept.
export interface CacheLocationDto {
  on_this_computer: boolean;
  folder: string | null;
  default_folder: string | null;
  library_on_removable_drive: boolean;
}
