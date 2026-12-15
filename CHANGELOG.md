# Changelog

All notable changes to Smriti will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] — 2026-12-15

In short: relive your trips on the map, an Assistant that runs on your own
computer, memories that play as stories, people found far more reliably and
every correction undoable, and half the download for photo search.

### Added
- The Assistant can run on this computer: ask for photos, albums and cleanups
  in your own words, and follow up ("only from 2021"). Nothing you type leaves
  the computer. An optional download of about 540 MB; an online service with
  your own key still works.
- Memories play as stories, with chapters, soft music you can turn off, and
  titles written on your computer from what the photos show. New kinds:
  birthdays, your year, and two people through the years.
- Clean up finds screenshots, documents, forwards and accidental shots.
  Favourites, album photos and photos of people you named are never proposed.
- Smriti reopens your last library when it starts.
- Journeys: relive a trip on the map. **Map → Journeys** lists the trips
  found in your photos, from where and when they were taken (not place
  names, so mountain valleys and empty coasts count too). Open one to see
  the whole route over satellite imagery, in 3D where the land rises;
  Relive flies along it, coming down at the best few dozen photos and
  showing each where it was taken, with the height of the land along the
  journey in a strip you can drag through. Home can move
  (after a move, or living away from family), trips can be one-way, and
  days without location stay in the trip, placed between the photos
  around them. Albums and memories that are mostly one trip have a Relive
  button, and a journey can be saved as an album. Imagery (Esri World
  Imagery) and elevation (public terrain tiles) are fetched once per area
  and kept in the map cache; offline it falls back to the plain map.
- Journeys name their stops after the village, mountain pass, lake, peak,
  glacier or temple they were at ("Khardung La" rather than "35 km from
  Leh"). For each country you have photos in, Smriti downloads the GeoNames
  place list once from `download.geonames.org`; the request names only the
  country. Near a city or a town, the town's name is still used, and
  titles keep the well-known town ("to Leh").
- Journeys can follow the roads: the **Roads** button asks the OpenStreetMap
  route service for the road across each gap between photos far apart
  (ends rounded to about a kilometre), once per journey, and keeps it; where
  photos are close together, they stay the way (trails stay trails). Off by
  default.
- Journeys know a flight: a hop too fast for the ground, a first photo far
  from home with none on the way, photos taken from the plane's window, and
  a connection through a place only passed through. Each flight is one
  dashed line through the air, rising from where it took off and coming
  down where it landed, over a faint straight line on the ground; photos
  taken on it are shown under it in passing, and aren't stops or heights.
  A day is named for where it went ("Visakhapatnam → Pune"): the first
  sets out from home and the last comes back to it.
- The line drawn from the photos no longer zigzags: wandering and wrong
  positions (one photo or a few together) are taken out and corners
  rounded. A height a phone recorded as zero counts as not known.
- Smriti learns what you treasure, without asking: from the photos you
  favourite, share and come back to, and the ones you throw away. Memories
  then pick photos, covers and their order closer to your taste, and so do
  suggested collages. It needs visual search, learns nothing until you
  have favourited a handful of photos, and never leaves your computer.
- Hide a memory from its card or page, with Undo. It stays hidden on later
  days and next year too, and kinds of memory you keep hiding show up less.
- Hide a person from Memories from their page.
- "Not a face" on a face (person page and Review faces), and Undo after
  merging two people.
- Undo for every decision about a face: "yes", "no", "not a face", "not
  sure" and moving a face to someone else, from Review faces (also U or
  Ctrl+Z), the person page and "Find more like this". It puts the face back
  exactly as it was, including earlier "not this person" decisions. (#34)
- Search by person and thing: `@Dad @Mom #food` finds photos with both of
  them where food is in the picture. Typing `@` lists your people; an
  unknown name says so instead of finding nothing silently. (#35)
- Recent searches appear when the search box is empty, and any of them
  can be pinned to stay at the top. (#38)
- People in a photo: press P (or the face button) in the viewer to see who
  every face is, fix any of them at any time, or drag across a face Smriti
  missed to add it. Smriti looks again in just that spot, so an added face
  counts in search and on its person's page like any other. (#34, #37)
- Thumbnails on this computer: a library on an external drive can keep its
  thumbnails and face crops on this computer's own disk, for much faster
  scrolling. Settings > Library > Thumbnails, with a folder of your
  choosing if you like. Photos and their details stay on the drive, and
  the library keeps its own copy, so other computers still show it. (#41)
- "Same person?" in People: when two people look alike and are never in
  the same photo, Smriti asks instead of guessing. Same person (with
  Undo), Not now, or Different people, which it then never asks or merges
  again. (#36)
- Smriti installed with Nix says to update through Nix instead of trying
  to replace itself.

### Changed
- Memory cards are smaller, the size of the collages beside them, so their
  covers stay sharp. Opening one plays it as a slideshow; closing returns to
  Memories, and Play on a memory's page plays it again.
- Memory labels read plainly: "Together" and "Over the years" instead of
  "Side by side" and "Together over time".
- "Do you know them?" reads more naturally: "They're in 8 of your photos,
  close up."
- Every photo's faces are looked at once more with the corrected face
  finder. Each face found again keeps its person, its name and every
  decision about it, and only gets the better reading; faces missed
  before are added.
- Memories show the best photos of each moment instead of everything from
  that day: screenshots, tiny images, copies and look-alikes stay out,
  favourites and faces lead, and the cover is the best photo.
- Memories are ordered by what's likely to mean most (favourites, people you
  named) rather than by size, and kinds take turns.
- The home city set in Settings is used by memories and titles too, not only
  by trip suggestions.
- Gatherings, events and titles count only people you named or who turn up
  on several days, so strangers in a crowd no longer make a "gathering".
- Combined searches find what they should: "Dad and Mom food" looks for
  food among photos of both of them, not only among the library's top food
  photos, and names are no longer fed to visual search. Searches of only
  names, places or dates no longer run visual search at all. (#35)
- "Find more like this" shows 48 faces, three times larger, closest first
  with how close each is; click a face to see its photo. New face crops are
  saved at 112 px instead of 80, and older ones are redone at 112 px from
  the original photo the first time they are shown large ("Find more like
  this", Review faces). (#33)
- Photo search downloads half as much, 790 MB instead of 1.5 GB, and finds
  the same photos. If you already have it, there is nothing to download.
- Setting up optional features downloads only what is missing, and only the
  files for your system.
- Error messages say what failed in plain words; the technical detail shows
  in Developer mode. Many settings, buttons and empty pages are worded more
  plainly.

### Fixed
- Duplicates: look-alikes are judged properly, so unrelated photos no longer
  end up in one big group. Old groups you hadn't reviewed are made again.
- Memories open in about a second on a large library, and no longer hold up
  the rest of the app.
- Videos in Trash show their name and a preview instead of a blank square.
- Google Takeout: an edited copy takes its original's date and place.
- Trip suggestions no longer split a trip in two where photos have
  coordinates but no town name nearby (mountain roads, open country), and
  no longer treat years of life in a new city as one long trip.
- A photo changed outside Smriti (edited, cropped, turned, or only given a
  new caption) keeps its people. Its faces used to be thrown away, with
  every name you had confirmed, face you had added and "Not a face". They
  are now matched to the changed photo by place and likeness; only faces no
  longer in it go. (#37)
- Security: serde_json updated to 1.0.157 (RUSTSEC-2026-0649, -0650, -0659).
- Faces the corrected re-scan didn't find again kept a reading from the old
  face alignment, in which different people look alike; they gathered into
  one "person" holding dozens of people. Each is now found again in its own
  box and read like every other face; where the re-scan had added the same
  face a second time, the copy goes and the original (with your decisions)
  stays.
- An unnamed person you kept lets go of faces that look like none of the
  others, and of faces that plainly are someone you named, so a group that
  gathered several people sorts itself out. People you named, faces you
  confirmed, and people you merged from different looks stay as they are.
- "Keep, unnamed" and other answers no longer wait minutes after a scan:
  face quality is measured before the database is locked.
- People: someone front and centre in five or more photos is one of your
  people, even if all from one trip; the rest are split into "Seen a few
  times" and "Seen once". A face that isn't a person (a statue, a print on
  a T-shirt, a poster) can be removed with one click there, and faces that
  look like one you removed stay out of People too. A face that looks like
  someone you named joins them even when an unnamed group you once kept
  together looks like them as well.
- "Me" and "myself" in Search and the Assistant mean the person you marked
  as you: "photos of me with Dad". "Show me ..." is still just asking.
- People you merge can be separated again at any time, not only while
  the Undo button is showing: the person's More menu lists each merge.
- The Assistant no longer mixes up people whose names sit inside each
  other ("Amma" and "Mamma"); the on-device Assistant can be set up from
  a local pack.
- Smriti learns from the people you name and the faces you correct. A
  face joins someone when it looks like any of their faces, not only
  their average one, so each face you confirm or move brings along the
  look-alikes it stands for: glasses, a beard, a younger face. A person
  split in two by a collage or a mirror photo comes back together. On a
  real library, named people went from 89% to 99% of their faces found,
  with none given to the wrong person.
- People are grouped more completely and more cleanly. A group is now
  judged by its average face, so one look-alike pair can no longer chain
  two people together, and a face seen on its own joins the person it
  clearly belongs to. Faces the face model can't read (turned away, cut
  off, statues, posters) no longer pile up into a made-up "person": Smriti
  measures how well each face was read, for earlier faces too, from their
  saved crops, without changing anything else about them.
- Faces are found where they really are: photos are no longer squashed
  square before looking for faces, and face positions were off by half a
  step. Faces now line up better, so they match their person more
  closely.
- An external drive that disconnects (unplugged, asleep, a loose cable) no
  longer closes Smriti. It pauses its work, says the drive disconnected, and
  carries on when the drive is back. Libraries on external drives no longer
  memory-map their database, which is what turned a lost drive into a crash.
- Putting a face with someone after once saying "not them" now sticks:
  the old "not them" no longer keeps clustering and "Find more like this"
  working against the correction.
- Releases attach each installer once, under its readable name.
- Moving a face to someone else no longer leaves it counted, or in the
  gallery, of the person it left.
- Updated the database library (rusqlite 0.43, SQLite 3.54) and other
  dependencies for new security advisories; dropped stale advisory
  exceptions, and a stale one now fails the check. (#40)
- Corrections stick:
  - A removed person's faces are no longer regrouped into a new person.
  - Two people whose merge was undone are never merged again.
  - Faces skipped in review stop coming back.
  - A dismissed trip or event no longer returns after a few months, or when
    a photo is added to or removed from it.
- Less nagging:
  - "Keep for now" on the missing-photos banner is remembered until more
    photos go missing.
  - The People banner about faces to check can be put off.
  - Album ideas left unanswered stop being offered after a while.

## [0.5.0] — 2026-10-19

### Added
- Collages: select 2–9 photos, pick a layout, shape and border, drag to
  reframe or swap. Saves to Pictures › Smriti Collages.
- "Made for you" collages on Memories, plus a Collage button on albums and
  memories: the best few photos, arranged and framed on faces. Never stored.
- Install updates from Settings; automatic update checks now work.
- Optional smart-feature setup after opening the first library, with a remembered
  Later choice and feature-specific setup in People, Search, Map, and Settings.
- Background downloads show their size and progress, support cancellation and
  retry, and automatically start the requested feature when its files are ready.
- The library now stays in sync with the disk. Opening a library quietly checks
  the folder in the background: new photos are added, moved and renamed files
  are followed, photos whose files were deleted go to Trash, and files edited
  outside Smriti are re-processed. If a large share of the library vanishes at
  once, Smriti asks before trashing anything. Can be turned off in Settings.
- A newly opened folder is scanned straight away, with a Timeline empty state
  while it indexes; the smart-features prompt waits until the scan is done.
- Windows builds now open iPhone (HEIC) photos. They link a decode-only
  libheif (no HEVC encoder) statically, so no extra DLLs ship.
- Canon CR3 and Fujifilm RAF photos now show thumbnails and open in the
  viewer, using the full-size JPEG the camera embeds, with capture date, camera
  and orientation read from the file.
- The Timeline's Day and Month views use a justified layout: photos keep
  their real shape (no more square crops of portraits and panoramas) and each
  row fills the width. Year view keeps the dense square grid. Arrow keys move
  to the photo directly above or below.
- The Timeline scrubber shows year markers across the whole library and a
  date bubble on hover, not only while dragging; screen readers hear the
  current year.
- Face detection and then visual-search indexing run automatically on new
  photos once those features are installed. Cancelling either one pauses it
  until you start it again.

- Libraries on a NAS or network share (#31). Smriti recognises SMB/CIFS,
  NFS and similar shares (UNC paths and mapped drives on Windows, network
  and FUSE mounts on Linux, smbfs/nfs/afpfs on macOS) and keeps the
  database in a mode that is safe there: rollback journal, full sync, no
  memory mapping. The catalog stays next to the photos. For shares it
  doesn't recognise, Settings › Library › "Library is on a network drive
  (NAS)" turns the mode on; the choice travels with the library. Libraries
  on local and USB drives are unchanged.
- Trips, events, gatherings and memories get titles written from their
  facts (place, season, people) with a short context line, and collage
  cards say why their photos were picked.
- Ctrl+1–9 jumps between pages and Ctrl+, opens Settings; tooltips show
  their shortcut.

### Changed
- Rescans skip files that are already indexed instead of re-reading every file,
  so checking an unchanged library costs one folder walk.
- Asset-pack downloads are verified against the release's `SHA256SUMS`, and the
  visual-search models are fetched from a pinned revision and checked against
  built-in SHA-256 digests, before anything is installed.
- Thumbnails keep loading while you scroll; loads pause only during very
  fast movement (a fling or a scrubber drag) and resume as soon as it slows.
- Release builds unwind instead of aborting on a panic: a decoder crash on one
  malformed photo now fails that photo, not the whole app or job.
- Before a library's database is upgraded to a new schema, Smriti keeps one
  snapshot of it in `.photovault/backups/` (only the newest is kept).
- Photos that fail face detection are retried on later runs and given up on
  after three attempts, instead of being recorded as "no faces" straight away.
- Background thumbnails are generated on up to three worker threads (half
  the cores) instead of one, while still leaving a decode slot free for the
  photos on screen.
- After a scan, duplicate and burst detection wait for the thumbnail pass and
  fingerprint the thumbnails, instead of decoding every original alongside it.
  Fingerprints are saved in chunks, so cancelling keeps the work already done.
- Face clustering on large libraries no longer re-scans every face for each
  candidate pair when checking rejected-person constraints.
- The visual-search text model (~1.1 GB) is no longer loaded at app launch; it
  warms up in the background, at low priority, after a library opens.
- Icons are imported one by one instead of through the icon library's index,
  cutting the development build's startup payload from about 23 MB to 4 MB.
- Dropped the unused AV1 *encoder* that the `image` crate's `avif` feature
  pulled in, and aligned `ndarray` with the version ONNX Runtime uses: about 30
  fewer crates to compile.
- The website no longer loads Google Analytics, and its network disclosure now
  lists all six kinds of request, matching `PRIVACY.md`.

- Pages open faster: album and person covers no longer wait for sharper
  thumbnails, Memories is built once per day, a person's page looks up only
  their own faces, and pages preload while the app is idle.
- Simpler interface: the theme lives only in Settings, technical settings sit
  behind Developer mode, and interrupted metadata or thumbnail passes resume
  on their own instead of asking.
- The Date format setting now applies everywhere, and counts, sizes and page
  headers are consistent across pages.
- One logo everywhere: the app, website, docs and share cards draw the same
  wordmark, with the dot on the final "i".
- Refreshed website: new introduction, a demo video, new screenshots and
  layouts that fit phones through 4K screens.

### Removed
- AVIF files are no longer indexed: no bundled decoder could read them, so
  they only ever showed as broken tiles. Ones indexed before are left as they
  are (never trashed by the library check).

- The viewer's zoom buttons and "Show in folder" button (zoom still works
  with the wheel and pinch), and the unreachable "Review people" page.

### Fixed
- Updates take the right path for setup.exe and Linux package installs.
- The slideshow's fullscreen button works: the window permission it needed
  was missing, and the error was silently swallowed. Closing the slideshow
  leaves fullscreen if the slideshow entered it.
- Keyboard shortcuts from hidden tabs no longer fire on other screens: arrow,
  Page and Home/End keys work normally outside the Timeline, and Delete on an
  album, person or memory selection no longer also triggers the hidden
  Timeline's trash action.
- Change detection no longer aborts on one unreadable folder or reports its
  photos as deleted, skips the same system folders as the scanner (such as
  Synology `@eaDir`), and ignores the whole-hour timestamp shifts FAT/exFAT
  drives show after a time-zone change.
- Updated compatible frontend lockfile versions to resolve npm audit advisories.
- Missing face assets no longer start a misleading detection job.
- Fresh libraries create performance indexes after schema initialization.
- Linux AppImages bundle the GStreamer media framework for video playback.
- Keyboard shortcuts no longer reach the page behind an open dialog or the
  viewer, dialogs keep focus inside them, and focused controls show a
  visible ring. Photo tiles are named for screen readers.
- Review faces no longer fails when the next person has no name.

### Security
- Updated `zip` to 9.0 (archive extraction could write symlinks outside the
  destination folder), `rustls` to 0.23.46 and `quinn-proto` to 0.11.19 for
  the RUSTSEC advisories published in October 2026.

## [0.4.0] — 2026-09-28

### Added
- The photo and video viewer can now send the original file through the native
  Windows or macOS share picker; Linux copies a pasteable file URI and falls
  back to the default mail client when no clipboard helper is installed.

### Changed
- Share-card celebrations now fill a centred 19:16 field instead of rising
  from a single line at the bottom of the window.

- Startup now opens directly into a responsive native shell; installed visual
  search warms silently after library open without sitting on the open path.
- Large photo grids, search results and route data are virtualized and cached
  with bounded memory use.
- Scan, metadata, thumbnail, duplicate, burst and face-processing work now
  streams useful progress without timer-based polling.

### Fixed
- Removed the startup/loading shell and automatic setup modal that could cover
  the app, and restored direct, reliable navigation between library screens.
- Restored tested route-level code splitting without eagerly parsing MapLibre
  during startup, while keeping the Search and Map route shells immediate.
- Primary library tabs now remain mounted after their first visit, preserving
  map instances, loaded data, filters and scroll positions between tabs.
- Libraries with an existing semantic index now warm ONNX silently in the
  background; the application-wide text runner starts with the native shell,
  uses a low-priority fast-start CPU session instead of compiling a DirectML
  graph, survives library switches, and refreshes active searches when ready.
- Map tiles remain in the bounded persistent cache until eviction, pin payloads
  are route-cached, and the live map instance survives tab navigation.
- Semantic search now caches raw normalized vectors and performs an exact
  cosine scan, removing the long HNSW graph build that delayed the first query.
- The photo viewer now computes fit-to-screen from the incoming image dimensions
  directly, instead of briefly reusing a stale 1:1 scale from the prior frame.
- Timeline scrolling now takes priority over thumbnail generation, browser image
  decoding, reactive thumbnail patches and synchronous position persistence.
- Packaged builds suppress the browser context menu while development builds
  retain it for inspection.
- The live face-detection section now reports the cumulative detected count
  instead of the intentionally capped 24-card preview length.
- Removed the redundant late-loading Memories strip from Timeline and stale
  “previous results while you type” search copy.
- Excluded MapLibre from Vite dependency optimization so its worker module is
  resolved correctly during development.
- Surprise Me now uses a five-second slide interval by default.
- AppImage startup no longer aborts while parsing the Windows UNC asset glob;
  packaged asset scope is platform-neutral and selected libraries are granted
  access dynamically.
- Hardened library lifecycle, SQLite concurrency, cache invalidation, image
  loading, search paging, trash recovery and cross-platform ONNX loading.
- Removed the unfinished Documents/OCR surface and its unused database state.
- Removed benchmark machinery, unused image codecs and execution providers,
  dead map code, stale command fields and the one-call updater dependency.
- Added regression coverage for startup, runtime initialization and the main
  library workflows.

## [0.3.2] — 2026-09-11

0.3.2 is the release that makes the one-click smart-features setup actually
work. Anyone who downloaded 0.3.1 and found that "Set up smart features"
failed should upgrade.

### Fixed
- **Asset pack now contains a built `geonames.db`.** The 0.3.1 pack shipped
  GeoNames *source text* instead, so the setup job finished with "known missing
  files" and aborted before downloading the visual-search models. Setups that
  already staged the 0.3.1 pack are repaired in place at install time.
- **ONNX Runtime is found on macOS.** The 0.3.1 binary looked for
  `libonnxruntime.so` on every non-Windows platform while macOS packaging ships
  `libonnxruntime*.dylib`, so macOS could never load the runtime.
- macOS, Linux and Windows runtime libraries are all present in the pack.
- Release artifacts now publish `SHA256SUMS`, which the in-app updater requires.
- Releases now also publish stable, human-readable installer names
  (`Smriti-Windows-Setup.exe`, `Smriti-macOS-Apple-Silicon.dmg`,
  `Smriti-Ubuntu-Debian-x64.deb`, `Smriti-Linux-x64.AppImage`,
  `Smriti-Linux-x64.rpm`).

### Added
- **Google Photos Takeout import** — albums, favourites, corrected dates and
  GPS preserved. Guide: `docs/user-guide/google-photos-import.md`.
- **Surprise memory slideshow.**
- **Onboarding pass**: the first-run smart-features dialog, clearer empty
  states, and a friendlier first library open.

### Changed
- Personal memories and multi-stop trips reworked.
- Browsing and large-library performance hardened.
- Documentation corrected: the network disclosure now lists every host that
  Smriti contacts (including Hugging Face for the optional visual-search
  models), and the install matrix states the real artifact list, the
  Apple-Silicon-only macOS build and the current lack of distro packages.

## [0.3.1] — 2026-07-10

### Added
- **Visual search** — on-device semantic search over your library using
  SigLIP2 models (text→photo and photo→photo), with a local vector index and
  its own UI, filters and documentation.
- **Assistant album planning** experiment (sign-in-free, provider-backed and
  off by default).

### Fixed
- ONNX asset-pack runtime lookup on installed builds.
- Semantic model download progress reporting.
- Large-library thumbnail and detail navigation stalls.
- `quinn-proto` advisory (cargo audit).

### Removed
- Stable library identity tracking.

## [0.3.0] — 2026-06-09

Smriti 0.3.0 focuses on making larger real-world libraries feel live and
trustworthy: videos now belong in the same library as photos, search is more
intent-aware, cleanup jobs stream progress instead of feeling frozen, and the
release/asset path is less brittle for installed users.

### Added
- **Video support** in the timeline and detail viewer, including playable
  videos, posters/thumbnails, duration metadata, codec metadata, and video
  date extraction.
- **Photo stacks** for burst and duplicate group covers, with stack metadata
  surfaced in timeline/detail views.
- **Favourites smart album** that appears only when favourites exist and stays
  non-deletable/non-duplicable.
- **Smart search intent parsing** for date/year, place, people, media type,
  favourites, album filters, and strict "only person X" queries. Filters are
  order-independent and compose across supported dimensions.
- **Asset management in Settings**, including inventory display and in-app
  asset installation for ONNX Runtime, SCRFD, AdaFace, and GeoNames.
- **Excluded folders** so users can keep specific child folders out of an
  indexed library.
- **Album export** to an accessible export folder, with conflict-safe filenames
  and an "open folder" completion dialog.
- **Marquee selection across photo listing views**, with bulk actions such as
  album add and trash.
- **Live face-detection preview strip** while the face pipeline is still
  processing unclustered faces.

### Changed
- **Duplicate detection now streams and resumes better**: exact duplicate
  groups are persisted as soon as they are found, perceptual groups use a
  banded pHash candidate index instead of full pairwise comparison, and stale
  groups are refreshed without surfacing trashed photos.
- **Burst detection now streams and cancels better**, persists partial results
  during long runs, prefers cached thumbnails, and builds visual signatures
  lazily only after cheap time/folder checks pass.
- **Cleanup jobs no longer expose fake cancel buttons** for tasks that cannot
  honor cancellation.
- **Timeline/detail navigation is more predictable**: timeline clicks refresh
  browse context, and detail-view chevrons remain discoverable when previous or
  next photos exist.
- **Date repair pipeline is more robust** for photos and videos, with a
  settings action to refresh dates across the library.
- **Maps, albums, memories, suggestions, duplicates, bursts, and search now
  consistently hide trashed photos**.
- **Album suggestions require valid visible covers**, avoiding empty-looking
  suggestion cards.
- **Release-local verification script updated** for the current Tauri binary
  name, package build target, and managed GeoNames asset location.

### Fixed
- Fixed face-cluster timeline query aliases that generated invalid SQL such as
  `NULL AS stack.p.id`.
- Fixed deleted photos lingering in timeline/browse context after trashing.
- Fixed map return navigation so opening a photo from the map preserves the map
  viewport when returning.
- Fixed album and memory detail scroll restoration after preview navigation.
- Fixed album preview image sizing so photos are not vertically compressed.
- Fixed smart-search intersections such as year + city.
- Fixed ambiguous QuickTime metadata test bytes so clippy passes with
  `-D warnings`.

## [0.2.0] — 2026-04-21

First pre-v1.0 milestone. Phases 1 and 2 of the v1.0 roadmap landed:
release-blocker correctness fixes, CI hardening, scale work, and the
first end-to-end Timeline scale-validation on 50K photos.

### Fixed
- **Data integrity**: reindexer move-detection was effectively broken —
  `quick_hash` only hashed the first 64 KB and could never match the
  scanner's stored full-file SHA256. Two large files sharing a 64 KB
  prefix (common with camera EXIF headers) would collide. Replaced
  with the scanner's streaming hash, plus pre-hashed candidate
  HashMap to kill the N×M re-hash loop that had been inside the
  per-missing-file path.
- **Thumbnail cache LRU**: the in-memory cache was a `HashMap` +
  `Instant` that was set on insert but never bumped on access, so
  "LRU eviction" was effectively FIFO. Switched to `lru::LruCache`
  (O(1) eviction, correct access-recency tracking).
- **Clustering NaN safety**: hot-loop comparisons now use
  `f32::total_cmp` and drop NaN similarities explicitly instead of
  `partial_cmp + unwrap_or(Equal)`.
- **Stale single-instance lock recovery**: lockfile failures no
  longer refuse startup; the app now reports the holding PID and
  falls through on lockfile-inaccessible errors.

### Added
- **First-run asset installer UI** — optional ML models and GeoNames
  install via an in-app modal instead of silent `tracing::warn!`s.
  "Reinstall Assets" button in Settings.
- **CI hardening** — MSRV check pinned to 1.75, `cargo-audit`
  advisories gate, `cargo-deny` license + bans gate, Dependabot for
  cargo + github-actions. Clippy runs with `-D warnings`.
- **Docs site wired end-to-end** — `mdbook build` and
  `cargo doc --no-deps` now run in the Pages workflow and deploy
  to `/docs/` and `/api/`. Previously the site published only a
  landing page with stub HTMLs; the 21 pages in `docs/SUMMARY.md`
  had never shipped.
- **Bench baselines** — `benches/clustering.rs` and
  `benches/hashing.rs` (criterion) establish Phase 1 performance
  baselines. CI has a bench smoke-test job.
- **Scale test** — new `tests/timeline_scale.rs` asserts 50K-photo
  `compute_groups` runs in <300 ms debug / <100 ms release, with
  invariant checks on group contiguity and member count.
- **README badges**: CI, MSRV, license, download count, latest
  release.

### Performance
- **Timeline load cap** lifted from 50K → 250K photos. At ~500 bytes
  per `Photo` record that's ~125 MB of in-memory metadata, well
  within desktop budgets but 5× the previous ceiling.
- **Timeline grouping off the render path** — `compute_groups` now
  runs once per photos-load (stored on app state as a zero-copy
  `Vec<DateGroupRange>`, indices into `photos`) instead of re-running
  every scroll frame. Previously a 50K library re-grouped on every
  60 Hz repaint; now it doesn't.
- **`compute_groups` 15× speedup** — caught by the scale test: the
  grouping loop was calling `format!("%Y-%m-%d")` on every photo
  twice per iteration. Compare `NaiveDate` directly, format once per
  group. 50K-photo grouping: 324 ms → 21 ms in debug.
- **Composite indexes** (schema migration v15) covering the hot
  query paths:
  `idx_photos_trashed_date`, `idx_photos_faces_processed_trashed`,
  `idx_faces_cluster_confidence`, `idx_faces_photo_cluster`.
  Verified against query planner.
- **Batch inserts** in `burst_repo` and `duplicate_repo` — moved
  from per-row `execute` inside a transaction to multi-row
  `VALUES (...), (...)` inside a transaction, chunked at
  `MAX_ROWS_PER_INSERT = 200`. Previously `burst_repo::create_group`
  relied on autocommit per member insert.
- **Face-clustering Stage-B cap** — at >2,000 unresolved faces,
  Stage B (complete-link O(n²)) short-circuits and routes overflow
  through the rescue / ambiguous-review pipeline instead of
  freezing the UI.

### Changed
- **SECURITY.md** now routes vulnerability reports through GitHub
  Security Advisories (private) instead of public issues. Defined
  response-time targets by severity.
- **CONTRIBUTING.md** documents the required CI gate matrix.
- **ML model attribution**: `THIRD_PARTY_LICENSES.md` now points
  explicitly at the upstream InsightFace project for both
  face-detection and face-recognition models, rather than deferring
  to a vague "check upstream" note. The models are downloaded from
  upstream on first run, not bundled with the installer.

### Docs
- Full `people.md` user-guide rewrite explaining the two-stage
  clustering pipeline.

## [0.1.0] — 2026-04-16

Initial public release candidate.

### Added
- Photo library indexing from any folder or external drive
- EXIF metadata extraction (date, GPS, camera, exposure)
- SQLite database stored on the indexed drive (fully portable)
- Thumbnail generation with quality tiers
- Face detection and recognition with interactive review queue
- Person clustering with merge / split / rename flows
- Duplicate detection (exact + perceptual)
- Burst detection with best-photo suggestions
- Soft delete with retention policy
- OCR document detection (screenshots, receipts, business cards)
- Map view with tile caching and pin clustering
- Memories: anniversary and recap cards with slideshow
- Manual albums + album suggestions
- Insights dashboard with heatmap and top entities
- Unified search across people, albums, places, photos
- Cross-platform support for Linux / Windows / macOS
- Keyboard tab traversal and card highlighting across Timeline,
  Documents, People, Albums, Duplicates, and Bursts views
- Timeline keyboard scrolling with `PageUp`, `PageDown`, `Home`,
  and `End`
- Open-source release docs and repository hygiene baseline
  (licenses, policy docs, templates)
