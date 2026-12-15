# Smriti — Tauri Command Surface

## Responsiveness follow-up (September 2026)

- `people_unclustered_faces` accepts optional `recent: boolean` (default false).
  Normal mode preserves ascending unclustered-face pagination. Recent mode
  ignores the cursor and returns a bounded newest-first snapshot of visible,
  non-rejected faces, including already-assigned faces; it has no further page.
  The People live preview uses recent mode. Face crops retain their existing paths.
- Face progress is sampled every 250 ms. `chunks_flushed` advances after each
  photo's database commit and crop-write attempt, before streaming assignment.
  Reset the counter observer on every job ID. Detected faces are not unique people.
- Map uses `map_pins` on a background worker, with adaptive aggregation rather
  than truncation when the requested marker budget is exceeded.

> **Status:** active contract. The Tauri shell (`src-tauri/`) and the
> Svelte frontend (`src-ui/`) both implement against this document.
> The original iced UI was removed in 2026-05; this is now the only
> way the frontend talks to the engine.

---

## Context

Smriti's engine (`src/`) is a pure Rust library — services, DB, ML,
search. The Tauri 2 shell (`src-tauri/`) wraps it in
`#[tauri::command]` handlers, and the Svelte 5 frontend (`src-ui/`)
calls those handlers via Tauri IPC.

The command surface is the *only* thing the frontend sees. Refactoring
it means touching both sides simultaneously and breaking any external
library consumers (we want the engine to grow into a small ecosystem).
So we keep it deliberate, as if it were a public API — because
functionally it is.

This document is the contract: what commands exist, what they accept,
what they return, what they emit, and what errors they raise. Both
the Rust handler authors and the Svelte client authors implement
against this.

---

## Where this work lands

```
smriti/
├── docs/
│   └── COMMAND_SURFACE.md        ← this doc
├── src-tauri/                    ← thin Tauri handler crate
│   ├── Cargo.toml                ← depends on `smriti` as a path dep
│   ├── tauri.conf.json
│   └── src/
│       ├── main.rs               ← #[tauri::command] handlers (one file per domain)
│       ├── state.rs              ← AppState: db, services, channels
│       ├── error.rs              ← CommandError + From<AppError>
│       ├── dto.rs                ← serde-only DTOs (PhotoDto, PersonDto, ...)
│       ├── pagination.rs         ← Cursor encode/decode
│       ├── events.rs             ← Event channel constants + payloads
│       └── commands/
│           ├── library.rs
│           ├── photos.rs
│           ├── people.rs
│           ├── albums.rs
│           ├── search.rs
│           ├── memories.rs
│           ├── duplicates.rs
│           ├── bursts.rs
│           ├── stacks.rs
│           ├── trash.rs
│           ├── map.rs
│           ├── insights.rs
│           ├── health.rs
│           ├── geocoding.rs
│           ├── settings.rs
│           └── system.rs
└── src/                          ← unchanged Rust core (the "library")
```

The migration is complete: `src/` is library-only (no `main.rs`, no UI), and the Tauri shell in `src-tauri/` is the single bin. The earlier iced UI (`src/views/`, `src/components/`, `src/app/`, `src/theme/`) was removed in 2026-05.

---

## Design principles

1. **Domains, not types.** Group commands by what the user does (`photos.list`, `people.merge`), not by struct (`PhotoRepo::*`). The command surface is a UX-level API.
2. **Narrow boundary.** A view does ≤3 commands per render. If a view needs 8 commands, it's the wrong granularity — collapse them server-side.
3. **Stable shapes.** DTOs are serde-only structs in `src-tauri/src/dto.rs`. They are *never* the same as DB rows or service-internal types — those are free to change without breaking the wire.
4. **Cursor pagination for unbounded lists** (timeline, search results, trash). Offset/limit only for inherently small lists (albums, clusters when count < 1k), except `photos.list_at`, which is a timeline-only random-access window for deep scroll jumps. The cursor is an opaque base64-encoded `(date_taken, id)` tuple.
5. **Long-running ops use Tauri events, not blocking commands.** `library.start_scan` returns a `job_id` immediately; `scan:progress` events stream until completion. The frontend never awaits a multi-minute promise.
6. **Errors are a tagged enum.** Every command returns `Result<T, CommandError>`. The enum is exhaustive — `Internal` exists but is reserved for genuine bugs. UI code matches on the tag.
7. **No raw blobs over IPC.** Embeddings (2048-byte BLOBs) never cross the boundary. Thumbnails are file paths the frontend reads via Tauri's `convertFileSrc` (custom protocol). File hashes go as hex strings.
8. **Versioned in name, not URL.** Today: command names without a version prefix. If we ever break: introduce `photos.list_v2` and migrate. We will not paint ourselves into a corner with `v1.photos.list`.
9. **Snake-case in Rust, dot-case as logical name.** `#[tauri::command]` defines `photos_list`; the TS client wraps it as `photos.list(...)`. Logical grouping is a frontend convenience.
10. **Idempotency where it matters.** `albums.add_photos` accepts duplicates silently. `trash.trash_photos` on already-trashed ids is a no-op. State-changing commands return the post-state, not just `Ok(())`.

---

## Conventions

### Command naming

| Frontend call | Rust handler | Convention |
|---|---|---|
| `photos.list(args)` | `#[tauri::command] photos_list(...)` | dot-case logical, snake-case physical |
| `people.merge(args)` | `people_merge(...)` | verbs are imperative |
| `memories.today()` | `memories_today(...)` | nouns for queries when natural |

### Argument shape

Every command takes **one** struct argument (named `args` on the wire):

```rust
#[tauri::command]
async fn photos_list(args: PhotosListArgs) -> CommandResult<Page<PhotoDto>> { ... }
```

Rationale: positional args break when fields are added; named-struct args evolve cleanly.

### Pagination

```rust
struct Page<T> {
    items: Vec<T>,
    next_cursor: Option<String>,  // opaque, base64
    has_more: bool,
    total: Option<u64>,            // None when expensive to compute
}
```

Cursor format: `base64(date_taken_iso || '|' || id)`. Tiebreak by id DESC. Default `limit = 200`, max `500`. Server clamps; never errors on out-of-range limit.

### IDs

- All IDs are `i64` (matching `rusqlite`).
- Serialized as JSON numbers (Tauri uses serde_json which preserves i64 up to 2^53; we'll never hit that).
- Frontend treats them as opaque — never increments, never assumes consecutive.

### Dates

ISO-8601 strings (`"2024-03-15T14:23:00Z"`). The frontend parses with `new Date()` or Luxon. Internal Rust uses `chrono::DateTime<Utc>`.

### Thumbnails & file paths

- `thumbnail_path: Option<String>` — relative to drive root and forward-slash normalized, e.g. `.photovault/thumbnails/medium/v2/ab/abc123.jpg`. Frontend joins it to the current library root and rejects absolute or traversal paths before calling `convertFileSrc`.
- `file_path: String` — relative to drive root, forward-slash normalized. Resolves to absolute via `library.resolve_path` if the frontend ever needs it (rare; thumbnails are usually enough).

---

## Error model

```rust
// src-tauri/src/error.rs
#[derive(Serialize, Debug, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommandError {
    #[error("not found: {entity} #{id}")]
    NotFound { entity: String, id: String },

    #[error("validation: {field}: {reason}")]
    Validation { field: String, reason: String },

    #[error("library not opened")]
    LibraryClosed,

    #[error("drive not mounted: {path}")]
    DriveNotMounted { path: String },

    #[error("ml unavailable: {reason}")]
    MlUnavailable { reason: String },

    #[error("conflict: {reason}")]
    Conflict { reason: String },               // e.g. cluster_a == cluster_b in merge

    #[error("operation cancelled")]
    Cancelled,

    #[error("database error")]
    Database { message: String },

    #[error("io error")]
    Io { message: String },

    #[error("network error")]
    Network { message: String },

    #[error("internal error: {message}")]
    Internal { message: String },              // last resort; logged with backtrace
}
```

Every internal `AppError` (`src/error.rs`) maps to one of these in `From<AppError> for CommandError`. The mapping is the *only* place where internal error chains get flattened — handlers stay one-liners.

Frontend type:

```ts
type CommandError =
  | { kind: 'not_found'; entity: string; id: string }
  | { kind: 'validation'; field: string; reason: string }
  | { kind: 'library_closed' }
  | { kind: 'drive_not_mounted'; path: string }
  | { kind: 'ml_unavailable'; reason: string }
  | { kind: 'conflict'; reason: string }
  | { kind: 'cancelled' }
  | { kind: 'database'; message: string }
  | { kind: 'io'; message: string }
  | { kind: 'network'; message: string }
  | { kind: 'internal'; message: string };
```

---

## Event model

Long-running ops emit events on a typed channel. Channel name is the event topic; payload is a single typed struct.

| Channel | Direction | Payload | When |
|---|---|---|---|
| `takeout:progress` | server → client | `TakeoutEvent` | archive inspection, extraction, indexing and metadata restoration |
| `takeout:complete` | server → client | `TakeoutEvent` | import completed, completed with warnings, failed or was cancelled |
| `album_export:progress` | server → client | `JobProgress` | while copying originals to the export folder |
| `album_export:complete` | server → client | `AlbumExportComplete` | after export finishes or is cancelled |
| `semantic:progress` | server → client | `JobProgress` | while downloading semantic model assets or indexing vectors |
| `semantic:complete` | server → client | `JobProgress` | after semantic model install/index finishes or is cancelled |
| `scan:progress` | server → client | `ScanProgress` | every 200ms during active scan |
| `scan:complete` | server → client | `ScanResult` | on scan finish (ok or error) |
| `scan:reconciled` | server → client | `ReconcileDto` | once per scan, after indexed rows were reconciled with the disk (moves, trashed missing files, edits, held-back mass removals) |
| `faces:progress` | server → client | `FacesProgress` | every chunk (25 photos) |
| `faces:complete` | server → client | `FacesResult` | on completion |
| `duplicates:progress` | server → client | `JobProgress` | during run |
| `duplicates:complete` | server → client | `DuplicatesResult` | on completion |
| `bursts:progress` | server → client | `JobProgress` | during run |
| `bursts:complete` | server → client | `BurstsResult` | on completion |
| `thumbnails:progress` | server → client | `JobProgress` | during prewarm/regen |

`JobProgress` is the generic shape:

```rust
struct JobProgress {
    job_id: String,
    stage: String,              // "indexing", "embedding", "clustering", ...
    processed: u64,
    total: Option<u64>,         // None when unknown (e.g. directory walk)
    elapsed_ms: u64,
    eta_ms: Option<u64>,
    message: Option<String>,    // optional human-readable status
}
```

Each long-running command returns a `job_id` immediately. The client subscribes to `<topic>:progress` filtered by `job_id` (Tauri's `listen` handler ignores non-matching events).

---

## DTOs (full reference)

Defined in `src-tauri/src/dto.rs`. All `#[derive(Serialize, Deserialize)]` (Deserialize where the frontend sends it back).

```rust
struct PhotoDto {
    id: i64,
    file_path: String,            // relative to drive_root
    file_name: String,
    file_size: u64,
    file_hash: String,            // hex
    date_taken: Option<String>,   // ISO-8601 UTC
    width: Option<u32>,
    height: Option<u32>,
    orientation: Option<u32>,     // 1..=8
    gps: Option<GpsDto>,
    location: Option<LocationDto>,
    camera: Option<CameraDto>,
    thumbnail_path: Option<String>,
    faces_processed: bool,
    is_trashed: bool,
    stack: Option<PhotoStackBadgeDto>,
    indexed_at: String,
}

struct GpsDto { lat: f64, lng: f64, altitude: Option<f64> }
struct LocationDto { city: Option<String>, country: Option<String> }
struct CameraDto {
    make: Option<String>, model: Option<String>, lens: Option<String>,
    iso: Option<u32>, aperture: Option<f32>, shutter_speed: Option<String>,
    focal_length: Option<f32>, flash: Option<bool>,
}
struct PhotoSummaryDto {              // light variant for grids
    id: i64,
    thumbnail_path: Option<String>,
    date_taken: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    orientation: Option<u32>,
    is_trashed: bool,
    stack: Option<PhotoStackBadgeDto>,
}

struct PhotoStackBadgeDto {
    id: i64,
    kind: String,                     // burst | exact_duplicate | perceptual_duplicate
    member_count: i64,
    cover_photo_id: i64,
}

struct PhotoStackDto {
    id: i64,
    kind: String,
    source_group_id: i64,
    cover_photo_id: i64,
    member_count: i64,
    confidence: f32,
    members: Vec<PhotoStackMemberDto>,
}

struct PhotoStackMemberDto {
    photo_id: i64,
    thumbnail_path: Option<String>,
    date_taken: Option<String>,
    quality_score: f32,
    score_reasons: Option<String>,
    is_cover: bool,
}

struct PersonDto {                    // a face cluster
    id: i64,
    name: Option<String>,
    photo_count: u32,
    face_count: u32,
    representative_thumbnail_path: Option<String>,  // path to a face crop
    cover_face_id: i64,
}

struct ReviewItemDto {
    queue_id: i64,
    face_id: i64,
    face_thumbnail_path: String,      // crop of the candidate face
    candidate_cluster: PersonDto,
    candidate_sample_thumbnails: Vec<String>,  // up to 4 sample face crops
    score: f32,                       // 0..1, similarity confidence
}

struct AlbumDto {
    id: i64,
    name: String,
    photo_count: u32,
    cover_thumbnail_path: Option<String>,
    date_range: Option<(String, String)>,  // earliest, latest
    created_at: String,
    updated_at: String,
    created_by: String,                    // "user" | "agent"
}

struct AlbumSuggestionDto {
    id: i64,
    kind: SuggestionKind,             // Trip | Event
    title: String,
    photo_ids: Vec<i64>,
    cover_thumbnail_path: Option<String>,
    status: SuggestionStatus,         // Pending | Accepted | Dismissed
}
#[serde(rename_all = "snake_case")] enum SuggestionKind { Trip, Event }
#[serde(rename_all = "snake_case")] enum SuggestionStatus { Pending, Accepted, Dismissed }

struct DuplicateGroupDto {
    id: i64,
    duplicate_type: DuplicateType,    // Exact | Perceptual
    members: Vec<DuplicateMemberDto>,
    wasted_bytes: u64,
}
#[serde(rename_all = "snake_case")] enum DuplicateType { Exact, Perceptual }
struct DuplicateMemberDto {
    photo_id: i64,
    file_path: String,
    file_size: u64,
    date_taken: Option<String>,
    thumbnail_path: Option<String>,
    is_suggested_keep: bool,
}

struct BurstGroupDto {
    id: i64,
    start: String, end: String,       // ISO-8601
    members: Vec<BurstMemberDto>,
}
struct BurstMemberDto {
    photo_id: i64,
    thumbnail_path: Option<String>,
    sharpness_score: f32,
    blur_score: f32,
    is_suggested_best: bool,
}

struct MemoryCardDto {
    id: String,                       // synthetic — not DB-backed
    kind: MemoryKind,                 // OnThisDay | YearRecap | SeasonalRecap | FallbackWindow
    title: String,
    subtitle: Option<String>,
    hero_thumbnail_path: Option<String>,
    photo_ids: Vec<i64>,
    people_in_card: Vec<PersonDto>,   // for "block this person" affordance
}
#[serde(rename_all = "snake_case")] enum MemoryKind { OnThisDay, YearRecap, SeasonalRecap, FallbackWindow }

struct InsightsDto { /* mirrors src/services/insights.rs InsightsData; large */ }
struct LibraryHealthDto { /* mirrors src/services/library_health.rs */ }
struct TrashedPhotoDto { /* photo_id, original_path, thumbnail_path, trashed_at, file_size */ }
struct TrashStatsDto { count: u64, total_bytes: u64, oldest_trashed_at: Option<String> }
struct DriveDto { path: String, label: Option<String>, available_bytes: Option<u64>, is_removable: bool }
struct AssetHealthDto { missing_face_models: bool, missing_onnx_runtime: bool, missing_geonames_db: bool, summary: String }
struct AssetInventoryDto { install_root: String, roots: Vec<String>, total_size_bytes: u64, assets: Vec<AssetItemDto> }
struct AssetItemDto { id: String, label: String, kind: String, status: String, required: bool, active: bool, installable: bool, removable: bool, size_bytes: Option<u64>, path: Option<String>, note: Option<String> }
struct SemanticStatusDto { model_key: String, display_name: String, model_dir: String, assets_installed: bool, onnx_runtime_installed: bool, indexed_photos: u64, pending_photos: u64, failed_photos: u64, vector_bytes: u64 }
struct UpdateStatusDto { current: String, latest: Option<String>, newer_available: bool, release_url: Option<String>, body: Option<String> }
struct MapPinDto { photo_id: i64, lat: f64, lng: f64, thumbnail_path: Option<String> }
struct SearchResultsDto {
    interpreted: Vec<InterpretedFilterDto>,
    people: Vec<PersonHitDto>,
    albums: Vec<AlbumHitDto>,
    places: Vec<PlaceHitDto>,
    photo_ids: Vec<i64>,
    photos: Vec<SearchPhotoDto>,
}
struct InterpretedFilterDto { kind: String, label: String }
struct PlaceHitDto { city: String, country: Option<String>, photo_count: i64 }
struct SearchPhotoDto { photo_id: i64, date_taken: Option<String>, location_city: Option<String>, location_country: Option<String>, thumbnail_path: Option<String> }
struct SettingsDto { /* one field per UI-exposed setting; see settings domain below */ }
```

---

## Commands by domain

> Notation: `domain.command(args) → return | events emitted`

### 1. `library` — drive selection, scan lifecycle, asset bootstrap

The library is *closed* until `library.open` succeeds. Most other commands fail with `CommandError::LibraryClosed` until then.

| Command | Args | Returns | Notes |
|---|---|---|---|
| `library.list_drives` | `{}` | `Vec<DriveDto>` | sync; cheap; call again to refresh detected drives |
| `library.open` | `{ drive_path: String }` | `LibraryOpenResult` | initializes DB and opens services; if the schema is newer than this build supports, returns a read-only unsupported-library handle instead of opening normal services |
| `library.compat_photos_list` | `{ offset: u32, limit: Option<u32> }` | `Page<PhotoSummaryDto>` | read-only preview for schema-too-new libraries; reads only stable `photos` columns, never generates thumbnails or mutates the DB |
| `library.close` | `{}` | `()` | for "switch library" flow; flushes pending writes |
| `library.current` | `{}` | `Option<LibraryHandleDto>` | what's currently open |
| `library.network_drive_get` | `{}` | `Option<NetworkDriveDto>` | `{ detected: bool, forced: bool }` for the open library; `None` when closed |
| `library.network_drive_set` | `{ forced: bool }` | `NetworkDriveDto` | writes or removes `.photovault/network-drive`; takes effect when the library reopens |
| `library.ui_state` | `{ key: String, value?: Option<String> }` | `Option<String>` | a small remembered UI choice for the open library (e.g. a dismissed banner); `value` sets it, `null` forgets it |
| `library.start_scan` | `{ scan_hidden_folders?: bool }` | `{ job_id: String }` | defaults to saved settings; reconciles moved/deleted/edited files first, then adds new ones; emits `scan:progress`, `scan:reconciled`, `scan:complete` |
| `library.start_metadata_extraction` | `{}` | `{ job_id: String }` | resumes pending metadata extraction; emits `metadata:progress`, `metadata:complete` |
| `library.start_thumbnail_pass` | `{}` | `{ job_id: String }` | resumes pending thumbnail generation; emits `thumbnails:progress`, `thumbnails:complete` |
| `library.pending_metadata_count` | `{}` | `PendingCountDto` | count used for resume prompt |
| `library.pending_thumbnail_count` | `{}` | `PendingCountDto` | count used for resume prompt |
| `jobs.cancel` | `{ job_id: String }` | `()` | cancels any registered background job whose backend honors the cancel flag |
| `library.apply_changes` | `{ added: bool, removed: bool, moved: bool, modified: bool }` | `ApplyResultDto` | flags choose which categories to apply |
| `library.exclusions.list` | `{}` | `Vec<ExcludedFolderDto>` | per-library folders skipped by scan/reindex |
| `library.exclusions.preview` | `{ path: String }` | `ExcludedFolderPreviewDto` | validates selected folder and counts indexed items under it |
| `library.exclusions.add` | `{ path: String }` | `ExcludedFolderDto` | recursively excludes the folder and removes matching indexed rows; files stay on disk |
| `library.exclusions.remove` | `{ relative_path: String }` | `()` | future scans can index the folder again |
| `library.regenerate_thumbnails` | `{}` | `{ job_id: String }` | regenerates all thumbnails; emits `thumbnails:progress` |
| `library.refresh_photo_dates` | `{}` | `{ job_id: String }` | clears stored capture dates for non-trashed photos/videos and emits metadata progress while re-reading embedded metadata, strict filename dates, and mtime fallback |
| `library.resolve_path` | `{ photo_id: i64, for_display?: bool }` | `{ absolute_path: String, library_session_id: u64, file_hash: String }` | validates containment; display mode converts unsupported browser formats to a cached JPEG |

**`LibraryOpenResult`** = `{ drive_root, photo_count, first_run: bool, read_only: bool, schema_too_new: Option<SchemaTooNewDto> }`
**`SchemaTooNewDto`** = `{ db_version: i32, max_supported: i32 }`
**`IndexChangesDto`** = `{ added: u64, removed: u64, moved: u64, modified: u64, sample: ChangeSampleDto }`
**`ApplyResultDto`** = `{ added: u64, removed: u64, moved: u64, modified: u64, marked_for_face_reprocess: u64 }`

### 1a. `takeout` — Google Photos migration

| Command | Args | Returns | Notes |
|---|---|---|---|
| `takeout.start_import` | `{ archive_paths: Vec<String> }` | `{ job_id: String }` | requires an open destination library; treats every selected ZIP as one export; emits `takeout:progress` and `takeout:complete`; cancel through `jobs.cancel` |

The import job validates all archives, streams unique originals into
`Imported from Google Photos/`, runs normal indexing, then restores
Takeout-only dates, GPS, favorites and albums from the local import
ledger. Re-running the same archive set resumes idempotently.

### 2. `photos` — listing, fetching, lookups

| Command | Args | Returns | Notes |
|---|---|---|---|
| `photos.list` | `{ cursor: Option<String>, limit: Option<u32>, include_trashed: bool }` | `Page<PhotoSummaryDto>` | timeline scroll; `total` populated only on first page; hides non-cover stack members when timeline stacks are enabled |
| `photos.list_at` | `{ offset: u32, limit: Option<u32>, include_trashed: bool }` | `Page<PhotoSummaryDto>` | timeline random-access window for deep scroll jumps; returns `total` and a normal `next_cursor` for paging forward |
| `photos.get` | `{ id: i64 }` | `PhotoDto` | full detail (lightbox open) |
| `photos.get_many` | `{ ids: Vec<i64> }` | `Vec<PhotoDto>` | up to 500; preserves input order; missing ids dropped silently |
| `photos.timeline_neighbors` | `{ id: i64 }` | `{ prev_id: Option<i64>, next_id: Option<i64> }` | authoritative timeline prev/next for detail navigation at paged-list edges |
| `photos.set_favorite` | `{ photo_id: i64, favorite: bool }` | `PhotoDto` | toggles favorite state |
| `photos.request_thumbnail` | `{ id: i64 }` | `{ thumbnail_path: Option<String> }` | demand-generation for one visible photo cell |
| `photos.request_thumbnails` | `{ ids: Vec<i64> }` | `{ items: Vec<{ id: i64, thumbnail_path: Option<String> }> }` | up to 200; demand-generation for visible/near-visible photo cells; failures omitted so callers can retry |
| `photos.exif_extras` | `{ photo_id: i64 }` | `ExifExtrasDto` | lazy tier-2 EXIF details for photo detail |
| `photos.save_video_probe` | `{ id: i64, library_session_id: u64, file_hash: String, duration_ms: i64?, width: i32?, height: i32?, poster_jpeg_base64: String? }` | `{ thumbnail_path: String? }` | rejects a changed library session or source before persisting the probe |
| `photos.list_by_album` | `{ album_id: i64, cursor, limit }` | `Page<PhotoSummaryDto>` | |
| `photos.list_by_person` | `{ person_id: i64, cursor, limit }` | `Page<PhotoSummaryDto>` | |
| `photos.list_by_date` | `{ start: String, end: String, cursor, limit }` | `Page<PhotoSummaryDto>` | inclusive range |
| `photos.people_in_photo` | `{ photo_id: i64 }` | `Vec<PersonDto>` | |
| `photos.albums_for_photo` | `{ photo_id: i64 }` | `Vec<AlbumDto>` | for album-picker pre-checked state |

### 3. `people` — face clusters & review

| Command | Args | Returns | Notes |
|---|---|---|---|
| `people.list` | `{ named_only: bool, min_photos: Option<u32> }` | `Vec<PersonDto>` | sorted by photo_count DESC; small enough to be unpaged for now |
| `people.get` | `{ id: i64 }` | `PersonDto` | |
| `people.photo_ids` | `{ id: i64 }` | `Vec<i64>` | bounded navigation set for person detail |
| `people.rename` | `{ id: i64, name: Option<String> }` | `PersonDto` | None = clear name |
| `people.merge` | `{ source_id: i64, target_id: i64 }` | `{ person: PersonDto, undo: MergeUndoDto }` | returns merged cluster and what `unmerge` needs; `Conflict` if same id or marked different |
| `people.unmerge` | `MergeUndoDto` | `()` | restores the source person and its faces; the pair is never merged again |
| `people.memories_hidden` | `{ id: i64, hidden: Option<bool> }` | `bool` | whether the person is kept out of Memories and collage suggestions; `hidden` changes it first |
| `people.delete` | `{ id: i64 }` | `()` | removes a person; their faces are set aside and never regrouped |
| `people.start_processing` | `{ library_session_id?: u64 }` | `{ job_id: String }` | Requires face assets; optional session guard for deferred setup continuation; emits `faces:progress`, `faces:complete` |
| `people.reset_all` | `{}` | `ResetFacesDto` | destructive reset of faces/clusters before a fresh processing run |
| `people.reset_clusters` | `{}` | `ResetClustersDto` | drops clusters but keeps detected faces/embeddings |
| `people.pending_face_count` | `{}` | `PendingFaceCountDto` | count used by Settings/People prompts |
| `people.face_list` | `{ cursor: Option<String>, limit: Option<u32> }` | `Page<FaceDetailDto>` | paged face list for review/admin surfaces |
| `people.unclustered_faces` | `{ cursor: Option<String>, limit: Option<u32> }` | `Page<FaceDetailDto>` | unclustered faces for People review prompt |
| `people.next_unconfirmed_faces` | `{ limit: Option<u32> }` | `Page<FaceDetailDto>` | one batch from the cluster with the most unconfirmed faces; default/max 200 |
| `people.review_face_count` | `{}` | `ReviewFaceCountDto` | count for manual face review |
| `people.face_confirm` | `{ face_id: i64 }` | `String` | confirms current cluster assignment; returns an undo token |
| `people.face_confirm_to_cluster` | `{ face_id: i64, cluster_id: i64 }` | `String` | confirms a face into a specific cluster (refreshing the one it left); undo token |
| `people.face_reject` | `{ face_id: i64, cluster_id: i64 }` | `String` | records that this face does not belong in a cluster; undo token |
| `people.face_ignore` | `{ face_id: i64 }` | `String` | "not a face": the detection leaves its person and is never grouped again; undo token |
| `people.face_skip` | `{ face_id: i64 }` | `String` | "not sure" in review: the face stops coming up for review; undo token |
| `people.face_reassign` | `{ face_id: i64, cluster_id: i64 }` | `String` | moves a face to another cluster; undo token |
| `people.photo_faces` | `{ photo_id: i64 }` | `Vec<PhotoFaceDto>` | faces in the photo, left to right: `face_id`, normalised `bbox` `[x, y, w, h]`, `person_id`, `name`, `confirmed`, `crop_path`; "not a face" ones left out |
| `people.face_add` | `{ photo_id: i64, bbox: [f32; 4], person_id: Option<i64> }` | `PhotoFaceDto` | a face the detector missed: the detector runs again on that area at a low threshold, and the face found is aligned and embedded like any other. `Conflict` if no face is found there or it overlaps a marked face; `MlUnavailable` without the face models; videos refused |
| `people.face_remove_added` | `{ face_id: i64 }` | `()` | undo `face_add` (faces added this run only) |
| `people.sharpen_faces` | `{ face_ids: Vec<i64> }` | `usize` | re-saves soft (pre-0.6, 80 px) crops among these faces at 112 px from the original photos, lined up like new crops, in the background; returns how many were queued. Embeddings and decisions are untouched; faces the detector can't find again keep their crop |
| `people.same_person_suggestions` | `{ limit: Option<u32> }` | `Vec<SamePersonDto>` | pairs of people who are probably one (gallery score from 0.40, below the 0.55 automatic merge), never in the same photo, not marked different or snoozed; named people first. Each has `a`, `b`, `score`, a few face crops per side and `keep_id` (named, else more photos) |
| `people.same_person_decide` | `{ a: i64, b: i64, decision: "not_now" \| "never" }` | `()` | `not_now` snoozes the pair for 30 days; `never` marks them different for good (clustering and merging respect it). "Same person" is `people.merge` |
| `people.face_undo` | `{ token: String }` | `()` | restores the face exactly as it was before that decision (person, decision, "not this person" marks, galleries, review rows, skip); `Conflict` if the face changed since or the token is unknown. Tokens live for the app run (last 50) |
| `people.face_suggest_clusters` | `{ face_id: i64, limit: Option<u32> }` | `Vec<ClusterSuggestionDto>` | suggestions for reassign dialog |
| `people.k_similar_to_cluster` | `{ cluster_id: i64, k: u32 }` | `Vec<FaceDetailDto>` | nearest face candidates for review |

### 4. `albums` — manual albums + AI suggestions

| Command | Args | Returns |
|---|---|---|
| `albums.list` | `{}` | `Vec<AlbumDto>` |
| `albums.get` | `{ id: i64 }` | `AlbumDto` |
| `albums.photo_ids` | `{ id: i64 }` | `Vec<i64>` |
| `albums.create` | `{ name: String, photo_ids: Vec<i64> }` | `AlbumDto` |
| `albums.rename` | `{ id: i64, name: String }` | `AlbumDto` |
| `albums.delete` | `{ id: i64 }` | `()` |
| `albums.add_photos` | `{ id: i64, photo_ids: Vec<i64> }` | `{ added: u32 }` |
| `albums.remove_photos` | `{ id: i64, photo_ids: Vec<i64> }` | `{ removed: u32 }` |
| `albums.export` | `{ album_id: i64, destination_dir: Option<String>, folder_name: Option<String> }` | `{ job_id: String }` |
| `albums.suggestions.list` | `{ status: Option<SuggestionStatus> }` | `Vec<AlbumSuggestionDto>` |
| `albums.suggestions.run_detection` | `{ home_city_override: Option<String> }` | `{ job_id: String }` | background job; emits `album_suggestions:progress` and `album_suggestions:complete` |
| `albums.suggestions.preview` | `{ id: i64, limit: Option<u32> }` | `Vec<PhotoSummaryDto>` |
| `albums.suggestions.accept` | `{ id: i64, name: Option<String> }` | `AlbumDto` | creates real album; `name` overrides title |
| `albums.suggestions.dismiss` | `{ id: i64 }` | `()` |
| `albums.suggestions.reset_all` | `{}` | `{ dropped: u64 }` |

`albums.export` copies original photo/video files into a new folder without
modifying the library. If `destination_dir` is omitted, the backend uses the
user-facing `Pictures/Smriti Exports` folder where available. Completion emits:

```rust
struct AlbumExportComplete {
    job_id: String,
    stage: String,
    processed: u64,
    total: Option<u64>,
    album_id: i64,
    folder_path: String,
    exported: u64,
    skipped_missing: u64,
    failed: u64,
    elapsed_ms: u64,
    message: String,
}
```

### 4a. `assistant` — photo Assistant

The Assistant is a first-class app surface for finding photos from natural
language and, when explicitly requested, creating albums from the result set.
Showing matching photos is the default behavior. Album creation requires an
explicit album intent, a candidate preview, and user approval.

It cannot access original photo bytes, raw thumbnails, filesystem paths,
embeddings, or raw SQL handles. Agent-created albums are normal albums with
`created_by = "agent"`.

| Command | Args | Returns |
|---|---|---|
| `assistant.start` | `{ message: String }` | `AssistantRunDto` |
| `assistant.continue` | `{ run_id: String, message: String }` | `AssistantRunDto` |
| `assistant.state` | `{ run_id: String }` | `AssistantRunDto` |
| `assistant.stop` | `{ run_id: String }` | `AssistantRunDto` |
| `assistant.approve` | `{ run_id: String, approval_id: String }` | `AssistantRunDto` |
| `assistant.reject` | `{ run_id: String, approval_id: String }` | `AssistantRunDto` |
| `assistant.clear` | `{}` | `()` |

```rust
struct AssistantRunDto {
    run_id: String,
    library_root: String,
    status: AssistantRunStatus,
    message: String,
    response: Option<String>,
    clarification_options: Vec<String>,
    activity: Vec<AssistantActivityDto>,
    preview: Option<AssistantAlbumPreviewDto>,
    album_id: Option<i64>,
}

#[serde(rename_all = "snake_case")]
enum AssistantRunStatus {
    Running,
    WaitingForApproval,
    WaitingForClarification,
    ResultsReady,
    Completed,
    Stopped,
    Failed,
}

struct AssistantAlbumPreviewDto {
    approval_id: String,
    album_name: String,
    photo_count: usize,
    sample: Vec<AssistantPhotoSampleDto>,
    people: Vec<AssistantPersonRefDto>,
    places: Vec<AssistantPlaceRefDto>,
    date: Option<AssistantDateRefDto>,
    media_type: Option<String>,
    people_only: bool,
    semantic_text: Option<String>,
    intent: AssistantIntent,           // "create_album" | "search"
}
```

Assistant runs are scoped to the open library. Opening or closing a library
clears in-memory Assistant sessions.

The provider-backed Assistant is a bounded tool loop. Each turn includes only a
minimal state summary: active photo count, current result-set count, pending
album-preview summary, current album summary, and semantic-search availability.
Recent conversation messages are capped; older chat text is not summarized or
persisted. The model can call `resolve_people`, `resolve_places`,
`resolve_date_range`, `search_photos`, `search_albums`,
`add_photos_to_album`, `preview_album`, and `ask_user` when it
needs facts or follow-up state. `ask_user` may return `clarification_options`
for option-button UI. The app validates and executes those tools. Continuations
are sent with recent session context; the backend does not concatenate turns or
derive album names from leftover prompt text.
Current result ids and the current album id are recorded into recent Assistant
conversation history after result-producing steps; follow-up references use
that history rather than a separate lookup tool.
`search_photos.semantic_text` is rejected when it contains command/reference
language or short unresolved aliases, so unknown place/person shorthand must be
resolved or clarified. `preview_album` can only prepare an approval draft; album
creation still happens only through `assistant.approve`. Adding photos to an
existing album is a separate explicit tool action and requires an existing
album id plus explicit photo ids or the current result set.

Provider-backed Assistant requires an OpenAI-compatible provider and stored API
key. The old local parser fallback is disabled for Assistant execution.

| Event | Direction | Payload | Notes |
|---|---|---|---|
| `assistant:activity` | server -> client | `{ run_id, library_root, label }` | operational activity only; no chain-of-thought |

### 5. `search` — unified query

| Command | Args | Returns |
|---|---|---|
| `search.query` | `{ q: String, offset?: u32, limit?: u32 }` | `SearchResultsDto` |
| `search.remember` | `{ q: String }` | `()` |
| `search.recent` | `{}` | `{ pinned: Vec<String>, recent: Vec<String> }` |
| `search.pin` | `{ q: String, pinned: bool }` | `()` |
| `photos.viewed` | `{ photo_id: i64 }` | `()` |

`photos.viewed` is sent by the viewer once a photo has been on screen for
2.5 s. Views, shares (`system.share_photo`), favourites and trashed photos
feed `services::taste`, which learns a taste direction in visual-search
space (schema v34: `photo_engagement`, `photo_taste`) when Memories opens
and the signals changed; memory curation, covers, ranking and collage
picks read `photo_taste`.

| `library.cache_location` | `{}` | `{ on_this_computer: bool, folder: Option<String>, default_folder: Option<String>, library_on_removable_drive: bool }` |
| `library.cache_location_set` | `{ on_this_computer: bool, folder: Option<String> }` | `{ job_id: String }` |

`library.cache_location_set` moves the library's thumbnails and face crops
(`.photovault/thumbnails`, `.photovault/faces`) to this computer, or back.
It copies in the background (`cache_move:progress`, `cache_move:complete`)
and switches only once everything is across; a cancelled or failed copy
moves nothing. The choice is kept in this computer's settings under the
library's id (`library_meta` `library.id`), so another computer uses the
library's own copy. Stored paths never change: the backend resolves them
(`services::cache_location`) and `library.current` / `library.open` return
`cache_root` for the frontend. A chosen folder gets a `Smriti cache <id>`
folder of its own inside it. The database always stays with the photos.
| `search.recent_clear` | `{}` | `()` |

`search.remember` records a search the user settled on (pressed Enter or
opened a result); typing alone never adds one. `search.recent` returns the
pinned searches in the order they were pinned, then the latest six others,
newest first; the library keeps 50 recent and 12 pinned. Clearing recent
searches keeps the pinned ones.

`search.query` is the unified entry point. `offset` defaults to `0` and `limit`
defaults to `200` (maximum `1000`). `SearchResultsDto.photos` and
`photo_ids` contain one stable page, and `has_more` tells the client to request
the next page with `offset + returned_photo_count`. Clients should restart
the sequence after a library data revision rather than silently reusing an
old offset. It returns small entity lists
(people/albums/places), interpreted filter chips, matching photo ids for
viewer navigation, and the first bounded photo result set.

Smart search filters are deterministic: dates, people, places, albums,
favourites, and media type are ANDed together. Multiple people mean
"contains all". `only <people>` is strict: the photo must be face-processed,
must contain every requested person, and must not contain another assigned
or unassigned detected face.

`@Name` is an explicit person: the longest name that fits matches whole
and case-insensitively (`@Uncle Raju`; `@"..."` also works), and a name
nobody has returns no photos with a `missing` chip. `#words` (up to the
next `#`) is something that must be seen in the photo: those photos have to
be visual matches, where plain leftover words may also match a file name,
camera or place.

If the optional semantic model is installed and the library has indexed
vectors, `search.query` also asks the local text encoder for semantic
photo candidates, for the `#words`, or else for the words left once
people, places, dates and the like are taken out. Names are never
embedded, and nothing is embedded when nothing is left. With such filters,
similarity is scored among the photos that pass them (keeping up to 1,000),
not the library's global top matches, so combined queries keep their
recall.

### 5a. `semantic` — optional visual search

Semantic search uses a local ONNX copy of SigLIP2 ViT-B-32-256, from this
project's `models-v1` release. The model files live outside the app binary under the asset
root; per-library vectors live under `.photovault/semantic/...`.

| Command | Args | Returns |
|---|---|---|
| `semantic.status` | `{}` | `SemanticStatusDto` |
| `semantic.start_indexing` | `{}` | `{ job_id: String }` | resumable; emits `semantic:progress`, `semantic:complete` |

`semantic.start_indexing` requires both the visual search model and ONNX
Runtime asset pack. It indexes non-trashed photos and videos. Videos
use their poster thumbnail, so thumbnail generation must have run first.

### 6. `memories` — N-years-ago rediscovery

| Command | Args | Returns |
|---|---|---|
| `memories.today` | `{}` | `Vec<MemoryCardDto>` |
| `memories.surprise` | `{ album_id: Option<i64>, exclude_ids: Vec<i64> }` | `Vec<PhotoSummaryDto>` |
| `memories.detail` | `{ memory_id: String }` | `{ card: MemoryCardDto, photos: Vec<PhotoSummaryDto> }` |
| `memories.save_as_album` | `{ memory_id: String, name: Option<String> }` | `AlbumDto` |
| `memories.hide` | `{ memory_id: String }` | `String` | hides the moment (a day, month, year, person or place story) for good; returns the key `unhide` takes |
| `memories.unhide` | `{ hide_key: String }` | `()` | undoes `hide` |

#### `journeys` — trips found from where and when photos were taken

| Command | Args | Returns |
|---|---|---|
| `journeys.list` | `{}` | `Vec<JourneySummary>` | every journey, newest first: title, dates, days, km, highest point, cover, a sketch of the route and its bounds |
| `journeys.get` | `{ id: String }` | `Route` | one journey's route: stops, flights (`{ from, to, way }`: the photos each was between, and its line as `[lon, lat]` points), every photo placed (estimated where it has no location, or was taken on a flight), day chapters, stats and the named people in it (`people`: `{ id, name, photo_count }`) |
| `journeys.for_photos` | `{ photo_ids: Vec<i64> }` | `Option<String>` | the journey at least 60% of these photos (and 5 or more) belong to, for a Relive button on an album or memory |
| `journeys.road` | `{ id: String, ask: bool }` | `Option<Vec<Road>>` | the road across each gap between photos ≥3 km apart, `{ from, to, way }` as `[lon, lat]`: the kept trace, or with `ask` (the user turned **Roads** on) traced by the OpenStreetMap route service from each gap's ends rounded to ~1 km, flights left out; None when not traced |

Journeys are found once per library state on a connection of their own and
kept until photos are added, removed or located, or the home set in
Settings changes. Journey ids stay the same while a journey's first photo
does.

#### `places` — more place names for journeys

| Command | Args | Returns |
|---|---|---|
| `places.ensure` | `{}` | `()` | starts downloading, one at a time in the background, the GeoNames file of each country the open library has at least 5 photos in that isn't installed yet; returns at once. Emits `places:installed` (no payload) as each arrives. Offline it stops and tries again on a later call; a failed country waits an hour |

Each request is `download.geonames.org/export/dump/{CC}.zip`, naming only
the country. Villages, passes, lakes, peaks, glaciers, temples and the like
are kept in `places.db` in the asset folder's `data/`, beside the bundled
`geonames.db`, which is never changed. Journey stops are named from it when
it's there.

`memories.surprise` selects at most 36 photos from up to 12 days, with
older days favored and up to three distinct photos per day. An album ID
limits the scope (-1 selects Favorites); null uses the library. Up to
256 recent/queued IDs are excluded, relaxing recent-history exclusions
when the pool is exhausted. Trash, non-photo categories, videos and
blocked-person photos remain excluded on every pass. No event channel
or model inference is required.

### 7. `duplicates`

| Command | Args | Returns |
|---|---|---|
| `duplicates.run` | `{ include_perceptual: bool }` | `{ job_id: String }` | emits `duplicates:progress`, `duplicates:complete` |
| `duplicates.list` | `{}` | `Vec<DuplicateGroupDto>` | summary only — no member detail |
| `duplicates.get_group` | `{ id: i64 }` | `DuplicateGroupDto` | full member list |
| `duplicates.set_keep` | `{ group_id: i64, photo_id: i64 }` | `DuplicateGroupDto` |
| `duplicates.trash_others` | `{ group_id: i64 }` | `{ trashed: u32 }` | trashes non-keep members |
| `duplicates.dismiss` | `{ group_id: i64 }` | `()` | mark resolved without trashing |
| `duplicates.wasted_space` | `{}` | `{ bytes: u64 }` |

### 8. `bursts`

| Command | Args | Returns |
|---|---|---|
| `bursts.run` | `{}` | `{ job_id: String }` | emits `bursts:progress`, `bursts:complete` |
| `bursts.list` | `{}` | `Vec<BurstGroupDto>` |
| `bursts.get_group` | `{ id: i64 }` | `BurstGroupDto` |
| `bursts.set_best` | `{ group_id: i64, photo_id: i64 }` | `BurstGroupDto` |
| `bursts.trash_non_best` | `{ group_id: i64 }` | `{ trashed: u32 }` |
| `bursts.dismiss` | `{ group_id: i64 }` | `()` |

### 9. `stacks`

Photo stacks are a presentation layer over conservative burst and
duplicate groups. The cover photo is the suggested best photo, but the
user can override it. Normal viewer next/previous navigation remains
anchored to the visible timeline photo; stack members are browsed via
the stack tray.

| Command | Args | Returns |
|---|---|---|
| `stacks.get` | `{ id: i64 }` | `PhotoStackDto` |
| `stacks.get_for_photo` | `{ photo_id: i64 }` | `Option<PhotoStackDto>` |
| `stacks.set_cover` | `{ stack_id: i64, photo_id: i64 }` | `PhotoStackDto` |
| `stacks.remove_member` | `{ stack_id: i64, photo_id: i64 }` | `Option<PhotoStackDto>` |
| `stacks.unstack` | `{ id: i64 }` | `()` |
| `stacks.trash_others` | `{ id: i64 }` | `{ count: u64 }` |
| `stacks.refresh` | `{}` | `{ stacks_found: u64 }` |

### 10. `trash`

| Command | Args | Returns |
|---|---|---|
| `trash.list` | `{ cursor, limit }` | `Page<TrashedPhotoDto>` |
| `trash.stats` | `{}` | `TrashStatsDto` |
| `trash.trash_photos` | `{ photo_ids: Vec<i64> }` | `{ trashed: u32 }` | already-trashed are silent no-op |
| `trash.restore` | `{ photo_ids: Vec<i64> }` | `{ restored: u32 }` |
| `trash.permanent_delete` | `{ photo_ids: Vec<i64> }` | `{ deleted: u32, freed_bytes: u64 }` | hard delete; UI must confirm |
| `trash.empty` | `{}` | `{ deleted: u32, freed_bytes: u64 }` |

### 12. `map`

| Command | Args | Returns |
|---|---|---|
| `map.pins` | `{ bounds: { north, south, east, west }, zoom: u8, max_pins: Option<u32> }` | `Vec<MapPinDto>` | server-side aggregation if too many; cluster `photo_ids` capped at 500 |
| `map.pins_all` | `{ max_pins: Option<u32> }` | `Vec<MapPinDto>` | fallback/full-library map mode |
| `map.cluster_filmstrip` | `{ photo_ids: Vec<i64> }` | `Vec<PhotoSummaryDto>` | for clicked-pin overlay |

MapLibre fetches OSM tiles through the shared WebView Cache API. Settings controls its byte limit and clearing through `tile-cache-storage.ts`; the unused Rust tile cache and its misleading IPC commands were removed. Detail minimaps use the same cache. Stale cached tiles remain available offline.

### 13. `insights`

| Command | Args | Returns |
|---|---|---|
| `insights.compute` | `{ year: Option<i32> }` | `InsightsDto` | None = all-time |

### 14. `health`

| Command | Args | Returns |
|---|---|---|
| `health.compute` | `{}` | `LibraryHealthDto` |

### 15. `geocoding`

| Command | Args | Returns |
|---|---|---|
| `geocoding.backfill` | `{ force_refresh: bool, library_session_id?: u64 }` | `{ job_id: String }` | resolves GPS-bearing photos; optional session guard for deferred setup continuation; emits a generic `JobProgress` on `geocoding:progress` |

### 16. `settings`

```rust
struct SettingsDto {
    theme: Theme,                     // Light | Dark | System
    thumbnail_grid_size: ThumbnailSize,
    scan_hidden_folders: bool,
    scan_on_open: bool,
    face_confidence_threshold: f32,   // 0..1
    clustering_threshold: f32,        // 0..1
    burst_window_seconds: u32,
    trash_auto_delete_days: Option<u32>,
    date_format: DateFormat,
    home_city: Option<String>,
    memories_enabled: bool,
    show_timeline_stacks: bool,
    auto_update_check_enabled: bool,
    map_cache_limit_mb: u32,
    assistant_enabled: bool,
    ai_features_enabled: bool,
    assistant_provider: String,        // default "openai_compatible"
    assistant_base_url: String,        // default "https://openrouter.ai/api/v1"
    assistant_model: String,           // default "deepseek/deepseek-v4-flash"
    assistant_api_key_set: bool,       // key is write-only through settings.update
}
```

| Command | Args | Returns |
|---|---|---|
| `settings.get` | `{}` | `SettingsDto` |
| `settings.update` | `Partial<SettingsDto>` | `SettingsDto` | partial; only fields present are written |

### 17. `system` — drives, assets, updates, OS integration

| Command | Args | Returns |
|---|---|---|
| `system.assets_inventory` | `{}` | `AssetInventoryDto` |
| `system.asset_setup_status` | `{}` | `{ faces: bool, visual: bool, places: bool }` | Local checks only; no model loading or network |
| `system.asset_download_size` | `{ feature: "all" \| "faces" \| "visual" \| "places" }` | `u64` | Remaining download bytes; resolves the release archive size on explicit setup surfaces |
| `system.install_assets` | `{ feature?: "all" \| "faces" \| "visual" \| "places" }` | `{ job_id: String }` | Defaults to all. Installs/verifies the selected assets; emits byte-count `assets:progress` and `assets:complete`; visual setup warms search and starts pending indexing. Old releases fall back to the combined archive. |
| `system.test_gpu_bridge` | `{ url: String }` | `BridgeTestResult` | tests the optional user-owned GPU bridge |
| `system.updates.check` | `{}` | `UpdateStatusDto` | network call |
| `system.open_in_explorer` | `{ photo_id: i64 }` | `()` | reveals file in OS file manager |
| `system.share_photo` | `{ photo_id: i64 }` | `{ method: "native" | "clipboard" | "email" }` | opens the native share picker on Windows/macOS; copies a file URI on Linux, falling back to an email attachment |
| `system.open_path` | `{ path: String }` | `()` | opens an existing folder in the OS file manager |

---

## Backend wiring

**`src-tauri/src/state.rs`** — single AppState held by Tauri:

```rust
pub struct AppState {
    pub library: tokio::sync::RwLock<Option<OpenLibrary>>,
    pub jobs: JobRegistry,
    pub event_tx: tauri::AppHandle,  // for emitting events
}

pub struct OpenLibrary {
    pub drive_root: PathBuf,
    pub db: Arc<Mutex<Database>>,    // or Arc<Database> if internally Send
    pub thumbnail_service: Arc<ThumbnailService>,
    pub geocoding_service: Arc<GeocodingService>,
    // ...
}

pub struct JobRegistry {
    inner: Mutex<HashMap<String, JobHandle>>,  // for cancellation
}
pub struct JobHandle {
    pub cancel_flag: Arc<AtomicBool>,
    pub kind: JobKind,
}
```

The DB lives behind a tokio mutex so handlers can `.lock().await` and pass `&mut Connection` to existing repos. We do *not* refactor repos to be `Send + Sync` for now; the lock is the boundary.

**Handler thinness rule.** Each handler is ≤15 lines:

```rust
#[tauri::command]
async fn photos_list(
    args: PhotosListArgs,
    state: tauri::State<'_, AppState>,
) -> CommandResult<Page<PhotoSummaryDto>> {
    let lib = state.library.read().await;
    let lib = lib.as_ref().ok_or(CommandError::LibraryClosed)?;
    let db = lib.db.lock().await;
    let cursor = pagination::decode(args.cursor.as_deref())?;
    let (rows, next) = PhotoRepo::new().list_after(&db, cursor, args.limit.unwrap_or(200))?;
    Ok(Page {
        items: rows.into_iter().map(PhotoSummaryDto::from).collect(),
        next_cursor: next.map(pagination::encode),
        has_more: next.is_some(),
        total: None,
    })
}
```

Anything more complex is a service-layer change, not a handler change. This keeps the boundary inspectable.

**Cursor pagination.** Repos that feed the timeline expose a
`list_after(cursor, limit)` variant that tiebreaks `(date_taken DESC,
id DESC)` with explicit `IS NULL` ordering, so a stable cursor can be
carried across page boundaries. The older `get_all_by_date(limit,
offset)` method is retained for callers that still want offset
semantics (insights, exports).

---

## Verification

1. `cargo build -p smriti-tauri` succeeds (Linux + Windows)
2. `cargo test -p smriti-tauri` covers:
   - `pagination::encode` ↔ `pagination::decode` roundtrip
   - `From<AppError> for CommandError` exhaustive (one test per AppError variant)
   - DTO `From<Photo>` etc. for every conversion (one fixture per DTO)
3. **Smoke harness:** a short Rust binary (`src-tauri/examples/smoke.rs`) that spins up the Tauri runtime in headless mode, opens a fixture library, and invokes every command once. Asserts no command panics; asserts every error path is reachable. Run as part of CI alongside `cargo clippy --all-targets`.
4. **Frontend types:** TypeScript definitions auto-generated via `tauri-specta` (or hand-written, decision deferred — but the doc is the contract either way). The Svelte client imports them and won't compile if a command name or shape drifts.

---

## Out of scope for this doc

- Tauri scaffolding (`tauri.conf.json`, capabilities) — see `src-tauri/`
- Svelte routing / components / virtualization — see `src-ui/`
- Cross-platform installer pipeline — see
  `.github/workflows/release.yml` (Tauri-bundler driven)
