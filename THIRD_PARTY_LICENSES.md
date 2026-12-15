# Third-Party Licenses and Attributions

Smriti uses the following third-party assets and dependencies.

## Data

### GeoNames
Geographical data used for offline reverse geocoding.
- License: [Creative Commons Attribution 4.0 (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/)
- Attribution: GeoNames, https://www.geonames.org/
- Used in: location lookups, trip detection, map metadata, and journey stop
  names (per-country files downloaded from `download.geonames.org` for the
  countries a library has photos in, kept in `places.db`)

### OpenStreetMap
Map tiles used in the Map view.
- License: [Open Database License (ODbL)](https://www.openstreetmap.org/copyright)
- Attribution: OpenStreetMap contributors
- The map view includes attribution text in-app.

### OpenStreetMap routing (FOSSGIS OSRM)
Road traces for journeys, only when the user turns on **Roads**.
- Service: `routing.openstreetmap.de`, run by FOSSGIS e.V. with OSRM
- Data: © OpenStreetMap contributors, [ODbL](https://www.openstreetmap.org/copyright)
- Usage policy: https://routing.openstreetmap.de/about.html

### Esri World Imagery
Satellite imagery and place-name overlays behind journeys.
- Attribution: Esri, Maxar, Earthstar Geographics, and the GIS User Community
- Terms: https://www.esri.com/en-us/legal/terms/full-master-agreement
- The journey map includes attribution text in-app.

### Terrain Tiles (elevation)
Elevation for journeys shown in 3D, from the public Terrain Tiles dataset
(AWS Open Data), compiled by Mapzen from SRTM, ETOPO1, GMTED and other
public sources.
- Attribution: https://github.com/tilezen/joerd/blob/master/docs/attribution.md
- The journey map includes attribution text in-app.

## ML Models

Except for its own small title writer, Smriti does **not** bundle ML model
weights in the installer. The optional setup downloads them from this
project's GitHub releases, on the user's machine, after install.
Whatever terms the upstream projects publish govern how you're
allowed to use those weights — Smriti is a neutral integrator.

### SCRFD-10G-BNKPS (face detection)
- Upstream: [InsightFace](https://github.com/deepinsight/insightface)
- Paper: *Sample and Computation Redistribution for Efficient Face
  Detection* (Guo et al., CVPR 2021)
- Please refer to the InsightFace model-zoo README for the terms
  that apply to you.

### AdaFace IR-101 (face recognition)
- Upstream: [AdaFace](https://github.com/mk-minchul/AdaFace)
- Trained on the WebFace12M dataset
- Please refer to the AdaFace and WebFace260M pages for the terms
  that apply to you.

### SigLIP 2 ViT-B-32-256 (photo search)
- Upstream: [SigLIP 2](https://huggingface.co/timm/ViT-B-32-SigLIP2-256)
  by Google, exported to ONNX by
  [Immich](https://huggingface.co/immich-app/ViT-B-32-SigLIP2-256__webli);
  Smriti stores the weights as 16-bit numbers
- License: Apache-2.0

### Qwen3.5-0.8B (on-device Assistant)
- Upstream: [Qwen](https://huggingface.co/Qwen), fine-tuned by Smriti
- License: Apache-2.0

### ONNX Runtime
The shared library that loads and executes the above models.
- License: [MIT License](https://github.com/microsoft/onnxruntime/blob/main/LICENSE)
- Attribution: Microsoft Corporation
- Distributed via official GitHub releases; Smriti's setup
  script downloads the matching platform binary on demand.

### libheif (optional, `heic` Cargo feature)
Decoder for HEIC / HEIF photos (every iPhone export since iOS 11).
- License: [LGPL-3.0](https://github.com/strukturag/libheif/blob/master/COPYING)
- Attribution: Dirk Farin / Struktur AG
- Linux and macOS builds use the system library (`apt install libheif-dev`,
  `brew install libheif`). Windows release builds link a decode-only
  libheif (vcpkg `libheif[core]`, no x265 encoder) statically into
  `smriti.exe`.
- Under the LGPL you may relink Smriti against a modified libheif: the
  complete Smriti source is available in this repository, and building with
  `--features heic` against your own libheif produces such a build.
  When the `heic` feature is off Smriti still indexes HEIC files
  but reports a clear "HEIC support not compiled in" error on decode.

### libde265
HEVC decoder used by libheif to read HEIC images; linked statically into
Windows release builds alongside libheif.
- License: [LGPL-3.0](https://github.com/strukturag/libde265/blob/master/COPYING)
- Attribution: Dirk Farin / Struktur AG

## Fonts and icons

Bundled into the app from npm packages.

### Bricolage Grotesque
Display font (`@fontsource-variable/bricolage-grotesque`).
- License: [SIL Open Font License 1.1](https://openfontlicense.org/)
- Attribution: Mathieu Triay

### Cormorant Garamond
Serif font (`@fontsource/cormorant-garamond`).
- License: [SIL Open Font License 1.1](https://openfontlicense.org/)
- Attribution: Christian Thalmann, Catharsis Fonts

### JetBrains Mono
Monospaced font (`@fontsource/jetbrains-mono`).
- License: [SIL Open Font License 1.1](https://openfontlicense.org/)
- Attribution: JetBrains s.r.o., https://www.jetbrains.com/lp/mono/

### Lucide
Icons (`lucide-svelte`).
- License: [ISC License](https://github.com/lucide-icons/lucide/blob/main/LICENSE) (with Feather-derived icons under the MIT License)
- Attribution: Lucide Icons and Contributors, https://lucide.dev/

## Software dependencies

Smriti depends on many Rust crates. Run the following to
generate a full per-crate license list:

```bash
cargo install cargo-license
cargo license --json > THIRD_PARTY_LICENSES.json
```

Headline dependencies and their licenses:

| Crate      | License                     |
|------------|-----------------------------|
| iced       | MIT                         |
| rusqlite   | MIT                         |
| tokio      | MIT                         |
| ort        | MIT OR Apache-2.0           |
| image      | MIT OR Apache-2.0           |
| chrono     | MIT OR Apache-2.0           |
| reqwest    | MIT OR Apache-2.0           |
| rayon      | MIT OR Apache-2.0           |
| sha2       | MIT OR Apache-2.0           |
| ndarray    | MIT OR Apache-2.0           |
| self_update| MIT OR Apache-2.0           |
| semver     | MIT OR Apache-2.0           |

License compliance is enforced in CI by `cargo deny check licenses`
(see `deny.toml` for the allow-list).
