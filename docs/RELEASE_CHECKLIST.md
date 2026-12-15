# Smriti Release Checklist

A tick-off list of everything that needs to happen outside the code
before tagging a release. `scripts/release.sh` sets the version, commits,
tags and pushes; the tag starts `.github/workflows/release.yml`, which
builds the installers and drafts the GitHub release.

---

## Where the version lives

Smriti's user-facing version lives in **two** files. A third file
updates itself when cargo runs:

| File | Field | Purpose |
|---|---|---|
| `Cargo.toml` | `[package] version` (line ~16) | Engine crate version. Reported by `cargo --version`. |
| `src-tauri/tauri.conf.json` | `"version"` (line ~4) | **The Tauri app version.** Drives `.msi` / `.deb` / `.dmg` package metadata, the Windows "About" panel, macOS bundle info. Most user-visible. |
| `Cargo.lock` | (auto) | Rewritten by `cargo update -p smriti` when the engine bumps. Commit the diff. |

**Files that look like they have a version but don't matter for releases:**

- `src-tauri/Cargo.toml` — version is the placeholder `"0.0.0"`. The
  Tauri build reads `tauri.conf.json` for the real version.
- `src-ui/package.json` — version is the placeholder `"0.0.0"`. npm
  doesn't publish anything from here.

---

## Tag naming

Use **strict SemVer 2.0** for tags. The leading `v` is a tag
convention; it does NOT appear in the version field inside files.

| Release kind | Tag | Manifest version | Notes |
|---|---|---|---|
| Stable | `v0.2.0` | `0.2.0` | |
| Release candidate | `v0.2.0-rc.3` | `0.2.0-rc.3` | The dot before the number is SemVer-correct; cargo, npm, and `release.yml` all handle it. |
| Beta | `v0.2.0-beta.1` | `0.2.0-beta.1` | Same shape. |

Earlier tags in this repo used `v0.2.0rc-2` (no dot, dash on wrong
side). That format is not strict SemVer and confuses tooling — prefer
`-rc.N` going forward.

---

## Feature packs

The downloads behind the optional features (models, ONNX Runtime, place
names, Assistant) are in a release of their own, `assets-v1`, which app
releases share. A tag doesn't rebuild them, and fails early if they are not
published.

- Models live in the `models-v1` release, as plain files:
  `scrfd_10g_bnkps.onnx`, `adaface_ir101_webface12m.onnx`,
  `smriti-planner-q4_k_m.gguf` (checksums in `.github/workflows/assets.yml`)
  and `siglip2-b32-256-{visual,textual}.onnx`,
  `siglip2-b32-256-tokenizer.json` (in `src/services/semantic.rs`, which
  downloads them directly).
- When a pack's contents change: run the **Feature packs** workflow with
  the next tag (`assets-v2`), publish its draft as a pre-release, so that
  "latest" stays the app, and put the tag in `ASSET_PACKS_URL` in
  `src/bootstrap.rs`.
- Never delete an older `assets-*` release, or `Smriti-*.zip` from v0.5.0 and
  earlier: installed versions of the app download from them.

---

## Per-release checklist

### 1. Pre-flight

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --all-targets -p smriti -p smriti-tauri -- -D warnings`
- [ ] `cargo test -p smriti -p smriti-tauri`
- [ ] `npm run check --prefix src-ui` and `npm run test --prefix src-ui`
- [ ] `npm run build --prefix src-ui` produces a clean `dist/`.
- [ ] Manual smoke test of the dev build: open a library, scan a
      folder, verify thumbnails / faces / map / search all render.
- [ ] **Local Rust matches CI's stable** — `rustup update stable` if
      you've fallen behind. Newer clippy versions catch new lints
      that older local toolchains miss; CI is on whatever stable was
      published last.

- [ ] Run the CI workflow by hand on `master` (Actions > CI > Run workflow)
      and wait for it to pass. Pushes check only Linux and Windows; this run
      adds macOS, the oldest supported Rust and the Nix build.

### 2. Release

- [ ] `scripts/release.sh X.Y.Z` (Git Bash on Windows). It shows the
      version change and asks before it commits, tags and pushes.

The workflow builds each installer once, under a name without a version:
`Smriti-Windows-x64-Setup.exe`, `Smriti-Windows-x64.msi`,
`Smriti-macOS-Apple-Silicon.dmg`, `Smriti-Ubuntu-Debian-x64.deb`,
`Smriti-Linux-x64.rpm`, `Smriti-Linux-x64.AppImage`. The website and the
in-app updater look for these names, and the updater needs the `x64` or
`Apple-Silicon` in them. The MSI is there for people who installed with it.

### 3. Check the draft

While the workflow runs (~15–30 minutes):

- [ ] Watch the workflow at **Actions → Release → run for vX.Y.Z**.
      Every job must be green.
- [ ] Once drafted, open **Releases → vX.Y.Z (Draft)** and confirm:
  - The six installers are attached, once each.
  - `SHA256SUMS` file is attached and lists every installer.
  - Release notes state that Windows/macOS builds are currently unsigned and
    give the exact **More info → Run anyway** / **Open Anyway** install path.

#### For release-candidate (`-rc.N`) tags

- [ ] Confirm the draft is marked as a pre-release. The workflow
      detects the SemVer prerelease separator in the tag. For a
      pre-release, the website's `/releases/latest/download/...`
      links keep pointing at the previous *stable* (which is what
      you want — rc users come find rc explicitly).

#### Smoke test

- [ ] Install at least one artifact on a clean VM. CI smoke tests
      cover binary launch; eye-on verification catches first-run UX
      regressions.
- [ ] On supported OSes, exercise open → scan → detail → slideshow →
      trash → restore → close/reopen, rapid library switching, and
      Timeline paging/selection/scroll anchors.
- [ ] Use real RAW/HEIC/TIFF/video files and actual ONNX inference.
      Verify CSP, removable-drive asset access and offline behavior
      in both Map and photo minimaps; inspect optional network traffic.
- [ ] Verify OS credential set/change/clear, legacy-key migration and
      locked/unavailable-store errors. Unit tests use a mock store.
- [ ] Exercise disk-full and interrupted import/export/delete on target
      filesystems, including Windows junctions. SQL failure tests are
      not power-loss certification.
- [ ] Verify upgrades from retained historical library fixtures and
      restore a backup. Recent migration tests do not cover every
      historical schema.
- [ ] Verify installer/update failure paths and trusted signing.
      Signing keys/certificates require maintainer setup; unsigned
      checksums alone do not establish authenticity.
- [ ] Confirm hosted dependency-audit jobs pass. The local CI script
      does not run Rust advisory/license audits.

Decoder timeout checks are cooperative: they cannot interrupt a native
decoder inside a call. Include corrupt/oversized media in native testing;
do not interpret a timeout setting as process isolation.

### 4. Publish

- [ ] Edit the draft release. Write release notes summarising what
      changed (see `CHANGELOG.md`).
- [ ] Click **Publish release**.

### 5. Announce

- [ ] GitHub Discussions post.
- [ ] (Stable only) `r/selfhosted`, `r/privacy`, Hacker News if
      it's a significant release. Skip for rc.

---

## One-time setup (skip if already done)

### Branch protection on `master`

**Settings → Branches → Add branch protection rule** for `master`.

- [ ] Require PR before merging (1 approval is fine for a solo project).
- [ ] Require status checks matching the current CI workflow:
      `Format`, `Quality ubuntu-latest`, `Quality windows-latest`,
      `Quality macos-latest`, `MSRV (1.89)` and `Supply chain (audit + deny)`.
- [ ] Require branches up-to-date before merging.
- [ ] Include administrators.

### Private vulnerability reporting

- [ ] **Settings → Code security and analysis → Private vulnerability
      reporting → Enable.** `SECURITY.md` already points users at
      `/security/advisories/new`.

### GitHub Discussions

- [ ] **Settings → Features → Discussions → tick the checkbox.**
- [ ] Create + pin a welcome post linking to `CONTRIBUTING.md` and
      `PRIVACY.md`.

### Seed issue labels

- [ ] **Actions tab → Sync issue labels → Run workflow.** One-shot.
      Re-run any time `.github/labels.yml` changes.

### GitHub Pages

- [ ] **Settings → Pages → Source: GitHub Actions** (not "Deploy
      from a branch"). `.github/workflows/docs.yml` uses
      `actions/deploy-pages` and needs this setting.

---

## Explicitly not doing

- **Microsoft Store / MSIX** — significant packaging effort, low
  reach vs. the MSI path.
- **Bundling InsightFace model weights** — they're downloaded by the
  user's own setup script. Each user's terms come from the upstream
  project, not Smriti.
