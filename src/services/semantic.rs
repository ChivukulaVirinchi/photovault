//! Semantic image search over local CLIP-style embeddings.
//!
//! The database stores only indexing state and vector offsets. The
//! high-volume embedding payload lives in `.photovault/semantic/...`
//! beside thumbnails and other per-library cache data.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use image::{DynamicImage, ImageBuffer, Rgb};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use tokenizers::Tokenizer;

use crate::db::connection::library_metadata_dir;
use crate::ml::OnnxRuntime;
use crate::services::image_io;
use crate::services::path_util::safe_join_relative;

pub const SEMANTIC_MODEL_KEY: &str = "immich-app/ViT-B-32-SigLIP2-256__webli";
pub const SEMANTIC_MODEL_DISPLAY: &str = "ViT-B-32 SigLIP2 256";
pub const SEMANTIC_MODEL_REVISION: &str = "762c736d366fc253e9453021144f9fe71789b075";
pub const SEMANTIC_DIM: usize = 768;
pub const SEMANTIC_CONTEXT_LEN: usize = 64;
pub const SEMANTIC_TEXT_SEARCH_LIMIT: usize = 250;
pub const SEMANTIC_TEXT_RESULT_CAP: usize = 80;

const SEMANTIC_TEXT_MIN_SCORE: f32 = 0.06;
const SEMANTIC_TEXT_MAX_SCORE_DROP: f32 = 0.02;
const SEMANTIC_TEXT_MIN_SCORE_RATIO: f32 = 0.75;

const MODEL_DIR_NAME: &str = "vit-b-32-siglip2-256-webli";
const VECTOR_FILE: &str = "vectors.f32";
const MANIFEST_FILE: &str = "manifest.json";

/// Files are fetched from the pinned revision (the literal must match
/// `SEMANTIC_MODEL_REVISION`; a test enforces it) and checked against the
/// SHA-256 digests below, so an upstream change can never silently swap
/// the model Smriti loads.
macro_rules! semantic_model_url {
    ($path:literal) => {
        concat!(
            "https://huggingface.co/immich-app/ViT-B-32-SigLIP2-256__webli/resolve/",
            "762c736d366fc253e9453021144f9fe71789b075/",
            $path
        )
    };
}
const VISUAL_MODEL_URL: &str = semantic_model_url!("visual/model.onnx");
const TEXTUAL_MODEL_URL: &str = semantic_model_url!("textual/model.onnx");
const TOKENIZER_URL: &str = semantic_model_url!("textual/tokenizer.json");
const PREPROCESS_URL: &str = semantic_model_url!("visual/preprocess_cfg.json");
const CONFIG_URL: &str = semantic_model_url!("config.json");

const VISUAL_MODEL_SHA256: &str =
    "e96b8a3d32ab1b683aa12c45312342b4a10d4befef5f195f5cf84eadf1938696";
const TEXTUAL_MODEL_SHA256: &str =
    "ba6e09d2dbb3d7ac0f9e2935676db92dceebddfd06c1462b67019caa90eeea20";
const TOKENIZER_SHA256: &str = "220c63d496e0c14e63eb656c91e0215e926202e4c74b1f089e09f1920d779b04";
const PREPROCESS_SHA256: &str = "05d19a2078cf0e1a23807f96d4c2ca4efdda6e95846b87ae2e66dbf554fabf02";
const CONFIG_SHA256: &str = "13fcc60dc967de86aa8dd831f3d9c65b92ccfa87997f448fad08b0d1fad2b11f";

const VISUAL_MODEL_BYTES: u64 = 378_359_772;
const TEXTUAL_MODEL_BYTES: u64 = 1_129_435_819;
const TOKENIZER_BYTES: u64 = 34_362_885;
const PREPROCESS_BYTES: u64 = 154;
const CONFIG_BYTES: u64 = 551;

/// Total network payload for the optional local visual-search model pack.
/// Exposed so setup surfaces can accurately disclose the one-time download.
pub const SEMANTIC_MODEL_DOWNLOAD_BYTES: u64 =
    VISUAL_MODEL_BYTES + TEXTUAL_MODEL_BYTES + TOKENIZER_BYTES + PREPROCESS_BYTES + CONFIG_BYTES;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticStatus {
    pub model_key: String,
    pub display_name: String,
    pub model_dir: String,
    pub assets_installed: bool,
    pub onnx_runtime_installed: bool,
    pub indexed_photos: u64,
    pub pending_photos: u64,
    pub failed_photos: u64,
    pub vector_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct SemanticIndexStats {
    pub indexed: u64,
    pub pending: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SemanticIndexBatchOutcome {
    pub processed: u64,
    pub indexed: u64,
    pub failed: u64,
    pub done: bool,
}

#[derive(Debug, Clone)]
pub struct SemanticCandidate {
    pub photo_id: i64,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VectorManifest {
    model_key: String,
    revision: String,
    dim: usize,
    vector_count: u64,
}

#[derive(Debug, Clone)]
struct SemanticAssetPaths {
    root: PathBuf,
    visual_model: PathBuf,
    textual_model: PathBuf,
    tokenizer: PathBuf,
    preprocess: PathBuf,
    config: PathBuf,
}

impl SemanticAssetPaths {
    fn in_root(root: PathBuf) -> Self {
        let model_root = root.join("models").join("semantic").join(MODEL_DIR_NAME);
        Self {
            visual_model: model_root.join("visual").join("model.onnx"),
            textual_model: model_root.join("textual").join("model.onnx"),
            tokenizer: model_root.join("textual").join("tokenizer.json"),
            preprocess: model_root.join("visual").join("preprocess_cfg.json"),
            config: model_root.join("config.json"),
            root: model_root,
        }
    }

    fn installed(&self) -> bool {
        self.download_bytes_remaining() == 0
    }

    fn download_bytes_remaining(&self) -> u64 {
        [
            (&self.visual_model, VISUAL_MODEL_BYTES),
            (&self.textual_model, TEXTUAL_MODEL_BYTES),
            (&self.tokenizer, TOKENIZER_BYTES),
            (&self.preprocess, PREPROCESS_BYTES),
            (&self.config, CONFIG_BYTES),
        ]
        .into_iter()
        .filter_map(|(path, size)| {
            (!std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == size)).then_some(size)
        })
        .sum()
    }
}

pub struct SemanticSearchService {
    drive_root: PathBuf,
}

#[derive(Default)]
pub struct SemanticIndexCache {
    revision: i64,
    index: Option<SemanticVectorIndex>,
}

struct SemanticVectorIndex {
    photo_ids: Vec<i64>,
    vectors: Vec<Vec<f32>>,
}

impl SemanticVectorIndex {
    /// The `limit` closest photos to `query`, only among `within` if given.
    fn search(
        &self,
        query: &[f32],
        limit: usize,
        within: Option<&HashSet<i64>>,
    ) -> Vec<SemanticCandidate> {
        if self.photo_ids.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut candidates: Vec<_> = self
            .vectors
            .iter()
            .zip(&self.photo_ids)
            .filter(|(_, photo_id)| within.is_none_or(|w| w.contains(photo_id)))
            .map(|(vector, photo_id)| SemanticCandidate {
                photo_id: *photo_id,
                score: cosine(query, vector).clamp(-1.0, 1.0),
            })
            .collect();
        let keep = limit.min(candidates.len());
        if keep == 0 {
            return Vec::new();
        }
        candidates.select_nth_unstable_by(keep - 1, |a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.photo_id.cmp(&b.photo_id))
        });
        candidates.truncate(keep);
        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.photo_id.cmp(&b.photo_id))
        });
        candidates
    }
}

impl SemanticSearchService {
    pub fn new(drive_root: impl Into<PathBuf>) -> Self {
        Self {
            drive_root: drive_root.into(),
        }
    }

    pub fn status(&self, conn: &Connection) -> rusqlite::Result<SemanticStatus> {
        let stats = self.index_stats(conn)?;
        let store = VectorStore::new(&self.drive_root)?;
        let assets = Self::find_assets();
        Ok(SemanticStatus {
            model_key: SEMANTIC_MODEL_KEY.to_string(),
            display_name: SEMANTIC_MODEL_DISPLAY.to_string(),
            model_dir: assets
                .as_ref()
                .map(|a| a.root.display().to_string())
                .unwrap_or_else(|| Self::default_asset_paths().root.display().to_string()),
            assets_installed: assets.as_ref().is_some_and(SemanticAssetPaths::installed),
            onnx_runtime_installed: crate::bootstrap::onnx_runtime_exists(),
            indexed_photos: stats.indexed,
            pending_photos: stats.pending,
            failed_photos: stats.failed,
            vector_bytes: std::fs::metadata(store.vector_path())
                .map(|m| m.len())
                .unwrap_or(0),
        })
    }

    /// Whether every file needed for local visual search is present.
    pub fn model_assets_installed() -> bool {
        Self::find_assets().is_some_and(|paths| paths.installed())
    }

    pub fn model_download_bytes_remaining() -> u64 {
        if Self::model_assets_installed() {
            return 0;
        }
        Self::default_asset_paths().download_bytes_remaining()
    }

    pub async fn install_model_assets<F>(
        cancel: Option<&AtomicBool>,
        mut progress: F,
    ) -> Result<(), String>
    where
        F: FnMut(&str, u64, Option<u64>) + Send,
    {
        if Self::model_assets_installed() {
            return Ok(());
        }
        let paths = Self::default_asset_paths();
        let assets = [
            SemanticDownload {
                url: VISUAL_MODEL_URL,
                destination: paths.visual_model,
                stage: "visual-model",
                expected_size: VISUAL_MODEL_BYTES,
                sha256: VISUAL_MODEL_SHA256,
            },
            SemanticDownload {
                url: TEXTUAL_MODEL_URL,
                destination: paths.textual_model,
                stage: "text-model",
                expected_size: TEXTUAL_MODEL_BYTES,
                sha256: TEXTUAL_MODEL_SHA256,
            },
            SemanticDownload {
                url: TOKENIZER_URL,
                destination: paths.tokenizer,
                stage: "tokenizer",
                expected_size: TOKENIZER_BYTES,
                sha256: TOKENIZER_SHA256,
            },
            SemanticDownload {
                url: PREPROCESS_URL,
                destination: paths.preprocess,
                stage: "preprocess",
                expected_size: PREPROCESS_BYTES,
                sha256: PREPROCESS_SHA256,
            },
            SemanticDownload {
                url: CONFIG_URL,
                destination: paths.config,
                stage: "config",
                expected_size: CONFIG_BYTES,
                sha256: CONFIG_SHA256,
            },
        ];
        let total = SEMANTIC_MODEL_DOWNLOAD_BYTES;
        let mut completed = 0;
        for asset in assets {
            completed = download_asset(asset, completed, total, cancel, &mut progress).await?;
        }
        Ok(())
    }

    pub fn index_stats(&self, conn: &Connection) -> rusqlite::Result<SemanticIndexStats> {
        let indexed = count_state(conn, "indexed")?;
        let failed = count_state(conn, "failed")?;
        let total_active: u64 = conn.query_row(
            "SELECT COUNT(*) FROM photos WHERE is_trashed = FALSE",
            [],
            |r| r.get::<_, i64>(0),
        )? as u64;
        let pending = total_active.saturating_sub(indexed + failed);
        Ok(SemanticIndexStats {
            indexed,
            pending,
            failed,
        })
    }

    pub fn next_pending_batch(
        &self,
        conn: &Connection,
        limit: usize,
    ) -> rusqlite::Result<Vec<SemanticPhotoInput>> {
        let mut stmt = conn.prepare(
            "SELECT p.id, p.file_path, p.thumbnail_path, p.media_type
             FROM photos p
             LEFT JOIN semantic_index_state s
               ON s.photo_id = p.id AND s.model_key = ?1
             WHERE p.is_trashed = FALSE
               AND COALESCE(s.status, 'pending') = 'pending'
             ORDER BY p.date_taken IS NULL ASC, p.date_taken DESC, p.id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![SEMANTIC_MODEL_KEY, limit as i64], |row| {
            Ok(SemanticPhotoInput {
                photo_id: row.get(0)?,
                file_path: row.get(1)?,
                thumbnail_path: row.get(2)?,
                media_type: row.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn mark_failed(conn: &Connection, photo_id: i64, error: &str) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO semantic_index_state
                (photo_id, model_key, status, attempts, last_error)
             VALUES (?1, ?2, 'failed', 1, ?3)
             ON CONFLICT(photo_id, model_key) DO UPDATE SET
                status = 'failed',
                attempts = attempts + 1,
                last_error = excluded.last_error,
                updated_at = CURRENT_TIMESTAMP",
            params![photo_id, SEMANTIC_MODEL_KEY, truncate_error(error)],
        )?;
        Ok(())
    }

    pub fn index_next_batch(
        &self,
        conn: &mut Connection,
        runner: &mut SemanticImageRunner,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Result<SemanticIndexBatchOutcome, String> {
        let batch = self
            .next_pending_batch(conn, limit)
            .map_err(|e| e.to_string())?;
        if batch.is_empty() {
            return Ok(SemanticIndexBatchOutcome {
                done: true,
                ..Default::default()
            });
        }

        let mut indexed = Vec::new();
        let mut failed = Vec::new();
        for photo in &batch {
            if cancel.load(Ordering::Relaxed) {
                return Err("Semantic indexing cancelled".into());
            }
            match photo
                .source_path(&self.drive_root)
                .and_then(|path| runner.embed_image_path(&path))
            {
                Ok(vector) => indexed.push((photo.photo_id, vector)),
                Err(err) => failed.push((photo.photo_id, err)),
            }
        }

        self.record_index_batch(conn, &indexed, &failed)
            .map_err(|e| e.to_string())?;

        Ok(SemanticIndexBatchOutcome {
            processed: batch.len() as u64,
            indexed: indexed.len() as u64,
            failed: failed.len() as u64,
            done: false,
        })
    }

    fn record_index_batch(
        &self,
        conn: &mut Connection,
        indexed: &[(i64, Vec<f32>)],
        failed: &[(i64, String)],
    ) -> rusqlite::Result<()> {
        let offsets = if indexed.is_empty() {
            Vec::new()
        } else {
            let mut store = VectorStore::new(&self.drive_root)?;
            store.append_many(indexed.iter().map(|(_, vector)| vector.as_slice()))?
        };

        let tx = conn.transaction()?;
        for ((photo_id, vector), offset) in indexed.iter().zip(offsets.iter()) {
            tx.execute(
                "INSERT INTO semantic_index_state
                    (photo_id, model_key, status, vector_offset, vector_dim, attempts, last_error, indexed_at)
                 VALUES (?1, ?2, 'indexed', ?3, ?4, 0, NULL, CURRENT_TIMESTAMP)
                 ON CONFLICT(photo_id, model_key) DO UPDATE SET
                    status = 'indexed',
                    vector_offset = excluded.vector_offset,
                    vector_dim = excluded.vector_dim,
                    attempts = 0,
                    last_error = NULL,
                    indexed_at = CURRENT_TIMESTAMP,
                    updated_at = CURRENT_TIMESTAMP",
                params![
                    photo_id,
                    SEMANTIC_MODEL_KEY,
                    *offset as i64,
                    vector.len() as i64
                ],
            )?;
        }
        for (photo_id, err) in failed {
            tx.execute(
                "INSERT INTO semantic_index_state
                    (photo_id, model_key, status, attempts, last_error)
                 VALUES (?1, ?2, 'failed', 1, ?3)
                 ON CONFLICT(photo_id, model_key) DO UPDATE SET
                    status = 'failed',
                    attempts = attempts + 1,
                    last_error = excluded.last_error,
                    updated_at = CURRENT_TIMESTAMP",
                params![photo_id, SEMANTIC_MODEL_KEY, truncate_error(err)],
            )?;
        }
        tx.commit()
    }

    pub fn search_text_cached(
        &self,
        conn: &Connection,
        cache: &mut SemanticIndexCache,
        runner: &mut SemanticModelRunner,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SemanticCandidate>, String> {
        let vector = runner.embed_text(query)?;
        self.search_vector_cached(conn, cache, &vector, limit)
    }

    pub fn search_vector_cached(
        &self,
        conn: &Connection,
        cache: &mut SemanticIndexCache,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<SemanticCandidate>, String> {
        self.search_vector_cached_within(conn, cache, query, limit, None)
    }

    /// [`Self::search_vector_cached`], scored only among `within` when given:
    /// a search with people or dates looks for the best matches among
    /// those photos, not for those photos among the library's best.
    pub fn search_vector_cached_within(
        &self,
        conn: &Connection,
        cache: &mut SemanticIndexCache,
        query: &[f32],
        limit: usize,
        within: Option<&HashSet<i64>>,
    ) -> Result<Vec<SemanticCandidate>, String> {
        if query.len() != SEMANTIC_DIM {
            return Ok(Vec::new());
        }
        let revision = conn
            .query_row(
                "SELECT revision FROM semantic_revision WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if cache.index.is_none() || cache.revision != revision {
            cache.index = Some(self.build_vector_index(conn)?);
            cache.revision = revision;
        }
        Ok(cache
            .index
            .as_ref()
            .map(|idx| idx.search(query, limit, within))
            .unwrap_or_default())
    }

    /// Every indexed photo's vector, for whole-library passes such as
    /// finding junk.
    pub fn indexed_vectors(&self, conn: &Connection) -> Result<Vec<(i64, Vec<f32>)>, String> {
        Ok(self
            .load_index_rows(conn)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|row| (row.photo_id, row.vector))
            .collect())
    }

    #[cfg(test)]
    fn search_vector(
        &self,
        conn: &Connection,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<SemanticCandidate>, String> {
        Ok(self.build_vector_index(conn)?.search(query, limit, None))
    }

    fn build_vector_index(&self, conn: &Connection) -> Result<SemanticVectorIndex, String> {
        // Keep normalized vectors directly. Building an approximate graph on
        // every library open cost tens of seconds for only a few thousand
        // photos; a flat cosine scan is exact and immediately usable.
        let rows = self.load_index_rows(conn).map_err(|e| e.to_string())?;
        let mut photo_ids = Vec::with_capacity(rows.len());
        let mut vectors = Vec::with_capacity(rows.len());
        for row in rows {
            photo_ids.push(row.photo_id);
            vectors.push(row.vector);
        }
        Ok(SemanticVectorIndex { photo_ids, vectors })
    }

    #[cfg(test)]
    fn vector_for_photo(
        &self,
        conn: &Connection,
        photo_id: i64,
    ) -> Result<Option<Vec<f32>>, String> {
        use rusqlite::OptionalExtension;
        let row: Option<(i64, i64)> = conn
            .query_row(
                "SELECT vector_offset, vector_dim
                 FROM semantic_index_state
                 WHERE photo_id = ?1 AND model_key = ?2 AND status = 'indexed'",
                params![photo_id, SEMANTIC_MODEL_KEY],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((offset, dim)) = row else {
            return Ok(None);
        };
        if dim != SEMANTIC_DIM as i64 || offset < 0 {
            return Ok(None);
        }
        let store = VectorStore::new(&self.drive_root).map_err(|e| e.to_string())?;
        store
            .read(offset as u64, dim as usize)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    fn load_index_rows(&self, conn: &Connection) -> rusqlite::Result<Vec<IndexRow>> {
        let mut stmt = conn.prepare(
            "SELECT s.photo_id, s.vector_offset, s.vector_dim
             FROM semantic_index_state s
             JOIN photos p ON p.id = s.photo_id
             WHERE s.model_key = ?1
               AND s.status = 'indexed'
               AND s.vector_dim = ?2
               AND p.is_trashed = FALSE
             ORDER BY s.vector_offset",
        )?;
        let rows = stmt.query_map(params![SEMANTIC_MODEL_KEY, SEMANTIC_DIM as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let store = VectorStore::new(&self.drive_root)?;
        let mut file = match File::open(store.vector_path()) {
            Ok(file) => std::io::BufReader::new(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(error))),
        };
        let mut out = Vec::new();
        for row in rows {
            let (photo_id, offset, dim) = row?;
            if let Ok(vector) = VectorStore::read_from(&mut file, offset as u64, dim as usize) {
                out.push(IndexRow { photo_id, vector });
            }
        }
        Ok(out)
    }

    /// Every indexed photo's vector, trashed photos included (with whether
    /// they are), one at a time in file order, never all in memory at once.
    /// Returns how many were read.
    pub fn for_each_vector(
        &self,
        conn: &Connection,
        mut each: impl FnMut(i64, bool, &[f32]),
    ) -> rusqlite::Result<usize> {
        let rows: Vec<(i64, i64, bool)> = {
            let mut stmt = conn.prepare(
                "SELECT s.photo_id, s.vector_offset, p.is_trashed
                 FROM semantic_index_state s
                 JOIN photos p ON p.id = s.photo_id
                 WHERE s.model_key = ?1 AND s.status = 'indexed' AND s.vector_dim = ?2
                 ORDER BY s.vector_offset",
            )?;
            let rows = stmt.query_map(params![SEMANTIC_MODEL_KEY, SEMANTIC_DIM as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let store = VectorStore::new(&self.drive_root)?;
        let mut file = match File::open(store.vector_path()) {
            Ok(file) => std::io::BufReader::new(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(error))),
        };
        let mut read = 0;
        for (photo_id, offset, trashed) in rows {
            if offset < 0 {
                continue;
            }
            if let Ok(vector) = VectorStore::read_from(&mut file, offset as u64, SEMANTIC_DIM) {
                each(photo_id, trashed, &vector);
                read += 1;
            }
        }
        Ok(read)
    }

    /// Store vectors as if these photos were indexed (tests elsewhere).
    #[cfg(test)]
    pub(crate) fn index_for_test(
        &self,
        conn: &Connection,
        vectors: &[(i64, Vec<f32>)],
    ) -> rusqlite::Result<()> {
        let mut store = VectorStore::new(&self.drive_root)?;
        let offsets = store.append_many(vectors.iter().map(|(_, v)| v.as_slice()))?;
        for ((id, _), offset) in vectors.iter().zip(offsets) {
            conn.execute(
                "INSERT INTO semantic_index_state (photo_id, model_key, status, vector_offset, vector_dim)
                 VALUES (?1, ?2, 'indexed', ?3, ?4)",
                params![id, SEMANTIC_MODEL_KEY, offset as i64, SEMANTIC_DIM as i64],
            )?;
        }
        Ok(())
    }

    fn find_assets() -> Option<SemanticAssetPaths> {
        crate::bootstrap::asset_roots()
            .into_iter()
            .map(SemanticAssetPaths::in_root)
            .find(SemanticAssetPaths::installed)
    }

    pub fn image_runner() -> Result<SemanticImageRunner, String> {
        let paths = Self::find_assets().ok_or_else(|| {
            format!(
                "Semantic search model is not installed. Install {} from Settings.",
                SEMANTIC_MODEL_DISPLAY
            )
        })?;
        if !crate::bootstrap::onnx_runtime_exists() {
            return Err(
                "ONNX Runtime is missing. Enable visual search in Search or Settings before indexing."
                    .into(),
            );
        }
        let rt = OnnxRuntime::init().map_err(|e| e.to_string())?;
        SemanticImageRunner::new(&rt, paths)
    }

    pub fn model_runner() -> Result<SemanticModelRunner, String> {
        let paths = Self::find_assets().ok_or_else(|| {
            format!(
                "Semantic search model is not installed. Install {} from Settings.",
                SEMANTIC_MODEL_DISPLAY
            )
        })?;
        if !crate::bootstrap::onnx_runtime_exists() {
            return Err(
                "ONNX Runtime is missing. Enable visual search in Search or Settings before indexing."
                    .into(),
            );
        }
        let rt = OnnxRuntime::init().map_err(|e| e.to_string())?;
        SemanticModelRunner::new(&rt, paths)
    }

    fn default_asset_paths() -> SemanticAssetPaths {
        SemanticAssetPaths::in_root(crate::bootstrap::default_asset_install_dir())
    }
}

#[derive(Debug, Clone)]
pub struct SemanticPhotoInput {
    pub photo_id: i64,
    pub file_path: String,
    pub thumbnail_path: Option<String>,
    pub media_type: String,
}

impl SemanticPhotoInput {
    pub fn source_path(&self, drive_root: &Path) -> Result<PathBuf, String> {
        if let Some(thumbnail) = &self.thumbnail_path {
            match safe_join_relative(drive_root, thumbnail) {
                Ok(path) if path.exists() => return Ok(path),
                Ok(_) if self.media_type == "video" => {
                    return Err("video poster thumbnail is not ready".into());
                }
                Err(e) if self.media_type == "video" => {
                    return Err(format!("invalid video thumbnail path: {e}"));
                }
                _ => {}
            }
        }
        if self.media_type == "video" {
            return Err("video poster thumbnail is not ready".into());
        }
        safe_join_relative(drive_root, &self.file_path)
            .map_err(|e| format!("invalid photo path: {e}"))
    }
}

struct IndexRow {
    photo_id: i64,
    vector: Vec<f32>,
}

pub struct SemanticImageRunner {
    visual: ort::session::Session,
}

impl SemanticImageRunner {
    fn new(rt: &OnnxRuntime, paths: SemanticAssetPaths) -> Result<Self, String> {
        let visual = rt
            .load_model_with_threads(&paths.visual_model, 1)
            .map_err(|e| format!("visual model load failed: {e}"))?;
        Ok(Self { visual })
    }

    pub fn embed_image_path(&mut self, path: &Path) -> Result<Vec<f32>, String> {
        let img = image_io::open_image(path)?;
        self.embed_image(&img)
    }

    pub fn embed_image(&mut self, img: &DynamicImage) -> Result<Vec<f32>, String> {
        let tensor = preprocess_image(img);
        let input = ort::value::TensorRef::<f32>::from_array_view((
            vec![1, 3, 256, 256],
            tensor.as_slice(),
        ))
        .map_err(|e| e.to_string())?;
        let outputs = self
            .visual
            .run(ort::inputs![input])
            .map_err(|e| format!("visual inference failed: {e}"))?;
        extract_normalized_output(outputs)
    }
}

pub struct SemanticModelRunner {
    textual: ort::session::Session,
    tokenizer: Tokenizer,
}

impl SemanticModelRunner {
    fn new(_rt: &OnnxRuntime, paths: SemanticAssetPaths) -> Result<Self, String> {
        // Text search is a latency-sensitive, single-input workload.  Trying
        // DirectML first made Windows compile a ~1.1 GB graph every launch;
        // on ordinary machines that kept Search metadata-only for close to a
        // minute and also competed with the UI.  CPU session creation is much
        // cheaper here and one query does not benefit from GPU setup.
        let textual = OnnxRuntime::load_cpu_model_for_interactive(&paths.textual_model)
            .map_err(|e| format!("text model load failed: {e}"))?;
        let tokenizer = Tokenizer::from_file(&paths.tokenizer)
            .map_err(|e| format!("tokenizer load failed: {e}"))?;
        Ok(Self { textual, tokenizer })
    }

    pub fn embed_text(&mut self, text: &str) -> Result<Vec<f32>, String> {
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| format!("tokenization failed: {e}"))?;
        let ids = padded_text_context(encoding.get_ids());
        let input_ids = ort::value::TensorRef::<i32>::from_array_view((
            vec![1, SEMANTIC_CONTEXT_LEN as i64],
            ids.as_slice(),
        ))
        .map_err(|e| e.to_string())?;
        let outputs = self
            .textual
            .run(ort::inputs![input_ids])
            .map_err(|e| format!("text inference failed: {e}"))?;
        extract_normalized_output(outputs)
    }
}

fn padded_text_context(token_ids: &[u32]) -> Vec<i32> {
    let mut ids = vec![0i32; SEMANTIC_CONTEXT_LEN];
    for (idx, id) in token_ids.iter().take(SEMANTIC_CONTEXT_LEN).enumerate() {
        ids[idx] = *id as i32;
    }
    ids
}

fn preprocess_image(img: &DynamicImage) -> Vec<f32> {
    let resized = img.resize_exact(256, 256, image::imageops::FilterType::CatmullRom);
    let rgb: ImageBuffer<Rgb<u8>, Vec<u8>> = resized.to_rgb8();
    let mut out = vec![0.0f32; 3 * 256 * 256];
    let hw = 256 * 256;
    for y in 0..256u32 {
        for x in 0..256u32 {
            let p = rgb.get_pixel(x, y);
            let idx = (y * 256 + x) as usize;
            out[idx] = (p[0] as f32 / 255.0 - 0.5) / 0.5;
            out[hw + idx] = (p[1] as f32 / 255.0 - 0.5) / 0.5;
            out[2 * hw + idx] = (p[2] as f32 / 255.0 - 0.5) / 0.5;
        }
    }
    out
}

fn extract_normalized_output(outputs: ort::session::SessionOutputs) -> Result<Vec<f32>, String> {
    let (_name, output) = outputs
        .iter()
        .next()
        .ok_or_else(|| "model produced no output tensor".to_string())?;
    let (_shape, data) = output
        .try_extract_tensor::<f32>()
        .map_err(|e| e.to_string())?;
    let mut vector = data.to_vec();
    if vector.len() != SEMANTIC_DIM {
        return Err(format!(
            "unexpected semantic embedding dimension: expected {}, got {}",
            SEMANTIC_DIM,
            vector.len()
        ));
    }
    normalize_in_place(&mut vector);
    Ok(vector)
}

fn normalize_in_place(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v {
            *x /= norm;
        }
    }
}

struct VectorStore {
    root: PathBuf,
}

impl VectorStore {
    fn new(drive_root: &Path) -> rusqlite::Result<Self> {
        let root = library_metadata_dir(drive_root)
            .join("semantic")
            .join(MODEL_DIR_NAME);
        std::fs::create_dir_all(&root)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let manifest = root.join(MANIFEST_FILE);
        if !manifest.exists() {
            let data = serde_json::to_vec_pretty(&VectorManifest {
                model_key: SEMANTIC_MODEL_KEY.to_string(),
                revision: SEMANTIC_MODEL_REVISION.to_string(),
                dim: SEMANTIC_DIM,
                vector_count: 0,
            })
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            std::fs::write(&manifest, data)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        }
        Ok(Self { root })
    }

    fn vector_path(&self) -> PathBuf {
        self.root.join(VECTOR_FILE)
    }

    fn append_many<'a, I>(&mut self, vectors: I) -> rusqlite::Result<Vec<u64>>
    where
        I: IntoIterator<Item = &'a [f32]>,
    {
        let vectors = vectors.into_iter().collect::<Vec<_>>();
        if vectors.is_empty() {
            return Ok(Vec::new());
        }
        for vector in &vectors {
            if vector.len() != SEMANTIC_DIM {
                return Err(rusqlite::Error::InvalidParameterName(format!(
                    "semantic vector dimension {} != {}",
                    vector.len(),
                    SEMANTIC_DIM
                )));
            }
        }
        let path = self.vector_path();
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&path)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let mut offset = file
            .seek(SeekFrom::End(0))
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let mut offsets = Vec::with_capacity(vectors.len());
        let mut bytes = Vec::with_capacity(SEMANTIC_DIM * 4);
        for vector in vectors {
            offsets.push(offset);
            bytes.clear();
            for value in vector {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            file.write_all(&bytes)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            offset += (SEMANTIC_DIM * 4) as u64;
        }
        file.sync_data()
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        self.bump_manifest_by(offsets.len() as u64)?;
        Ok(offsets)
    }

    #[cfg(test)]
    fn read(&self, offset: u64, dim: usize) -> std::io::Result<Vec<f32>> {
        let mut file = File::open(self.vector_path())?;
        Self::read_from(&mut file, offset, dim)
    }

    fn read_from(
        file: &mut (impl Read + Seek),
        offset: u64,
        dim: usize,
    ) -> std::io::Result<Vec<f32>> {
        if file.stream_position()? != offset {
            file.seek(SeekFrom::Start(offset))?;
        }
        let mut bytes = vec![0u8; dim * 4];
        file.read_exact(&mut bytes)?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect())
    }

    fn bump_manifest_by(&self, count: u64) -> rusqlite::Result<()> {
        let path = self.root.join(MANIFEST_FILE);
        let mut manifest: VectorManifest = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(VectorManifest {
                model_key: SEMANTIC_MODEL_KEY.to_string(),
                revision: SEMANTIC_MODEL_REVISION.to_string(),
                dim: SEMANTIC_DIM,
                vector_count: 0,
            });
        manifest.vector_count += count;
        let data = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        std::fs::write(path, data)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        Ok(())
    }
}

fn count_state(conn: &Connection, status: &str) -> rusqlite::Result<u64> {
    conn.query_row(
        "SELECT COUNT(*)
         FROM semantic_index_state s
         JOIN photos p ON p.id = s.photo_id
         WHERE s.model_key = ?1
           AND s.status = ?2
           AND p.is_trashed = FALSE",
        params![SEMANTIC_MODEL_KEY, status],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v as u64)
}

fn truncate_error(error: &str) -> String {
    error.chars().take(500).collect()
}

struct SemanticDownload {
    url: &'static str,
    stage: &'static str,
    destination: PathBuf,
    expected_size: u64,
    sha256: &'static str,
}

async fn download_asset<F>(
    asset: SemanticDownload,
    completed_before: u64,
    total_bytes: u64,
    cancel: Option<&AtomicBool>,
    progress: &mut F,
) -> Result<u64, String>
where
    F: FnMut(&str, u64, Option<u64>) + Send,
{
    if asset
        .destination
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == asset.expected_size)
    {
        let completed = completed_before + asset.expected_size;
        progress(asset.stage, completed, Some(total_bytes));
        return Ok(completed);
    }
    if asset.destination.exists() {
        tokio::fs::remove_file(&asset.destination)
            .await
            .map_err(|e| format!("failed replacing {}: {e}", asset.destination.display()))?;
    }
    if let Some(parent) = asset.destination.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
    }
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err("Semantic model install cancelled".into());
    }

    let response = reqwest::get(asset.url)
        .await
        .map_err(|e| format!("download request failed for {}: {e}", asset.url))?;
    if !response.status().is_success() {
        return Err(format!(
            "download failed for {}: HTTP {}",
            asset.url,
            response.status()
        ));
    }
    let expected = response.content_length().unwrap_or(asset.expected_size);
    let tmp = asset.destination.with_extension("tmp");
    let mut file = tokio::fs::File::create(&tmp)
        .await
        .map_err(|e| format!("failed writing {}: {e}", tmp.display()))?;
    let mut downloaded = 0u64;
    let mut last_emit = 0u64;
    let mut stream = response.bytes_stream();
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();

    use futures::StreamExt;
    while let Some(chunk) = stream.next().await {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err("Semantic model install cancelled".into());
        }
        let chunk = chunk.map_err(|e| format!("download body failed for {}: {e}", asset.url))?;
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .map_err(|e| format!("failed writing {}: {e}", tmp.display()))?;
        sha2::Digest::update(&mut hasher, &chunk);
        downloaded += chunk.len() as u64;
        if downloaded.saturating_sub(last_emit) >= 1_048_576 || downloaded >= expected {
            last_emit = downloaded;
            progress(
                asset.stage,
                completed_before + downloaded.min(asset.expected_size),
                Some(total_bytes),
            );
        }
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .map_err(|e| format!("failed flushing {}: {e}", tmp.display()))?;
    drop(file);
    if downloaded != asset.expected_size {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!(
            "download size mismatch for {}: expected {} bytes, got {}",
            asset.url, asset.expected_size, downloaded
        ));
    }
    let actual = format!("{:x}", sha2::Digest::finalize(hasher));
    if !actual.eq_ignore_ascii_case(asset.sha256) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!(
            "checksum mismatch for {}: expected {}, got {actual}",
            asset.url, asset.sha256
        ));
    }
    tokio::fs::rename(&tmp, &asset.destination)
        .await
        .map_err(|e| format!("failed moving {}: {e}", asset.destination.display()))?;
    let completed = completed_before + asset.expected_size;
    progress(asset.stage, completed, Some(total_bytes));
    Ok(completed)
}

pub fn relevant_text_search_candidates(
    candidates: Vec<SemanticCandidate>,
) -> Vec<SemanticCandidate> {
    relevant_candidates_up_to(candidates, SEMANTIC_TEXT_RESULT_CAP)
}

/// [`relevant_text_search_candidates`] with a chosen cap. Searches within
/// a filtered set keep more: every match there is already one of the
/// user's people or dates. The absolute floor still applies, so a set with
/// nothing like the query returns nothing rather than its least-bad photos.
pub fn relevant_candidates_up_to(
    mut candidates: Vec<SemanticCandidate>,
    cap: usize,
) -> Vec<SemanticCandidate> {
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let Some(top) = candidates.first().map(|c| c.score) else {
        return Vec::new();
    };
    if top < SEMANTIC_TEXT_MIN_SCORE {
        return Vec::new();
    }

    let threshold = SEMANTIC_TEXT_MIN_SCORE
        .max(top - SEMANTIC_TEXT_MAX_SCORE_DROP)
        .max(top * SEMANTIC_TEXT_MIN_SCORE_RATIO);
    candidates
        .into_iter()
        .filter(|c| c.score >= threshold)
        .take(cap)
        .collect()
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    let (mut dot, mut aa, mut bb) = (0.0_f32, 0.0_f32, 0.0_f32);
    for (&x, &y) in a.iter().zip(b) {
        dot += x * y;
        aa += x * x;
        bb += y * y;
    }
    let na = aa.sqrt();
    let nb = bb.sqrt();
    if na > 0.0 && nb > 0.0 {
        dot / (na * nb)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn model_downloads_are_pinned_to_the_reviewed_revision() {
        for url in [
            VISUAL_MODEL_URL,
            TEXTUAL_MODEL_URL,
            TOKENIZER_URL,
            PREPROCESS_URL,
            CONFIG_URL,
        ] {
            assert!(
                url.contains(&format!("/resolve/{SEMANTIC_MODEL_REVISION}/")),
                "{url} must use the pinned revision"
            );
        }
        for digest in [
            VISUAL_MODEL_SHA256,
            TEXTUAL_MODEL_SHA256,
            TOKENIZER_SHA256,
            PREPROCESS_SHA256,
            CONFIG_SHA256,
        ] {
            assert_eq!(digest.len(), 64);
            assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn truncated_models_are_not_reported_as_installed() {
        let temp = tempdir().unwrap();
        let paths = SemanticAssetPaths::in_root(temp.path().to_path_buf());
        for path in [
            &paths.visual_model,
            &paths.textual_model,
            &paths.tokenizer,
            &paths.preprocess,
            &paths.config,
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"bad download").unwrap();
        }
        assert!(!paths.installed());
        assert_eq!(
            paths.download_bytes_remaining(),
            SEMANTIC_MODEL_DOWNLOAD_BYTES
        );
        std::fs::write(&paths.preprocess, vec![0_u8; PREPROCESS_BYTES as usize]).unwrap();
        assert_eq!(
            paths.download_bytes_remaining(),
            SEMANTIC_MODEL_DOWNLOAD_BYTES - PREPROCESS_BYTES
        );
    }

    fn setup_semantic_test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE photos (
                id INTEGER PRIMARY KEY,
                file_path TEXT NOT NULL,
                thumbnail_path TEXT,
                media_type TEXT NOT NULL DEFAULT 'photo',
                date_taken TEXT,
                is_trashed BOOLEAN NOT NULL DEFAULT FALSE
            );
            CREATE TABLE semantic_index_state (
                photo_id INTEGER NOT NULL,
                model_key TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                vector_offset INTEGER,
                vector_dim INTEGER,
                attempts INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                indexed_at TEXT,
                updated_at TEXT,
                PRIMARY KEY(photo_id, model_key)
            );",
        )
        .unwrap();
        conn
    }

    #[test]
    fn vector_store_round_trips_fixed_width_vectors() {
        let dir = tempdir().unwrap();
        let mut store = VectorStore::new(dir.path()).unwrap();
        let mut first = vec![0.0f32; SEMANTIC_DIM];
        first[3] = 1.0;
        let mut second = vec![0.0f32; SEMANTIC_DIM];
        second[9] = 1.0;

        let offsets = store
            .append_many([first.as_slice(), second.as_slice()])
            .unwrap();
        let off_a = offsets[0];
        let off_b = offsets[1];

        assert_eq!(off_a, 0);
        assert_eq!(off_b, (SEMANTIC_DIM * 4) as u64);
        assert_eq!(store.read(off_a, SEMANTIC_DIM).unwrap(), first);
        assert_eq!(store.read(off_b, SEMANTIC_DIM).unwrap(), second);
    }

    #[test]
    #[cfg(feature = "hnsw_clustering")]
    fn cached_search_refreshes_replaced_vectors_without_count_change() {
        let dir = tempdir().unwrap();
        let conn = Connection::open_in_memory().unwrap();
        crate::db::create_schema(&conn).unwrap();
        conn.execute("INSERT INTO photos(id,file_path,file_name,file_hash,file_size) VALUES(1,'one.jpg','one.jpg','hash',1)", []).unwrap();
        let mut first = vec![0.0; SEMANTIC_DIM];
        let mut second = first.clone();
        first[0] = 1.0;
        second[1] = 1.0;
        let mut store = VectorStore::new(dir.path()).unwrap();
        let offsets = store
            .append_many([first.as_slice(), second.as_slice()])
            .unwrap();
        conn.execute("INSERT INTO semantic_index_state(photo_id,model_key,status,vector_offset,vector_dim) VALUES(1,?1,'indexed',?2,?3)", params![SEMANTIC_MODEL_KEY, offsets[0] as i64, SEMANTIC_DIM as i64]).unwrap();
        let service = SemanticSearchService::new(dir.path());
        let mut cache = SemanticIndexCache::default();
        assert!(
            service
                .search_vector_cached(&conn, &mut cache, &first, 1)
                .unwrap()[0]
                .score
                > 0.99
        );
        conn.execute(
            "UPDATE semantic_index_state SET vector_offset=?1",
            [offsets[1] as i64],
        )
        .unwrap();
        assert!(
            service
                .search_vector_cached(&conn, &mut cache, &first, 1)
                .unwrap()[0]
                .score
                .abs()
                < 0.01
        );
        conn.execute("UPDATE photos SET is_trashed=TRUE", [])
            .unwrap();
        assert!(service
            .search_vector_cached(&conn, &mut cache, &first, 1)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn vector_for_photo_ignores_corrupt_vector_dimension() {
        let conn = setup_semantic_test_conn();
        conn.execute(
            "INSERT INTO photos (id, file_path, media_type, is_trashed) VALUES
                (1, 'a.jpg', 'photo', FALSE)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO semantic_index_state
                (photo_id, model_key, status, vector_offset, vector_dim)
             VALUES (?1, ?2, 'indexed', 0, 999999999)",
            rusqlite::params![1_i64, SEMANTIC_MODEL_KEY],
        )
        .unwrap();
        let svc = SemanticSearchService::new(tempdir().unwrap().path());

        assert!(svc.vector_for_photo(&conn, 1).unwrap().is_none());
    }

    #[test]
    fn pending_batch_does_not_retry_failed_rows() {
        let conn = setup_semantic_test_conn();
        conn.execute(
            "INSERT INTO photos (id, file_path, media_type, is_trashed) VALUES
                (1, 'a.jpg', 'photo', FALSE),
                (2, 'b.jpg', 'photo', FALSE)",
            [],
        )
        .unwrap();
        SemanticSearchService::mark_failed(&conn, 1, "bad image").unwrap();

        let svc = SemanticSearchService::new(tempdir().unwrap().path());
        let batch = svc.next_pending_batch(&conn, 10).unwrap();

        assert_eq!(
            batch.iter().map(|p| p.photo_id).collect::<Vec<_>>(),
            vec![2]
        );
    }

    #[test]
    fn index_stats_ignore_trashed_index_state_rows() {
        let conn = setup_semantic_test_conn();
        conn.execute(
            "INSERT INTO photos (id, file_path, media_type, is_trashed) VALUES
                (1, 'a.jpg', 'photo', FALSE),
                (2, 'b.jpg', 'photo', TRUE),
                (3, 'c.jpg', 'photo', FALSE)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO semantic_index_state
                (photo_id, model_key, status, vector_offset, vector_dim)
             VALUES
                (1, ?1, 'indexed', 0, ?2),
                (2, ?1, 'indexed', 0, ?2),
                (3, ?1, 'failed', NULL, NULL)",
            params![SEMANTIC_MODEL_KEY, SEMANTIC_DIM as i64],
        )
        .unwrap();

        let svc = SemanticSearchService::new(tempdir().unwrap().path());
        let stats = svc.index_stats(&conn).unwrap();

        assert_eq!(stats.indexed, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.pending, 0);
    }

    #[test]
    fn record_index_batch_persists_vectors_and_failures_once() {
        let mut conn = setup_semantic_test_conn();
        conn.execute(
            "INSERT INTO photos (id, file_path, media_type, is_trashed) VALUES
                (1, 'a.jpg', 'photo', FALSE),
                (2, 'b.jpg', 'photo', FALSE),
                (3, 'c.jpg', 'photo', FALSE)",
            [],
        )
        .unwrap();
        let dir = tempdir().unwrap();
        let svc = SemanticSearchService::new(dir.path());
        let mut first = vec![0.0f32; SEMANTIC_DIM];
        first[0] = 1.0;
        let mut second = vec![0.0f32; SEMANTIC_DIM];
        second[1] = 1.0;

        svc.record_index_batch(
            &mut conn,
            &[(1, first.clone()), (2, second.clone())],
            &[(3, "decode failed".into())],
        )
        .unwrap();

        let rows = conn
            .prepare(
                "SELECT photo_id, status, vector_offset, vector_dim, attempts, COALESCE(last_error, '')
                 FROM semantic_index_state
                 ORDER BY photo_id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();

        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, 1);
        assert_eq!(rows[0].1, "indexed");
        assert_eq!(rows[0].2, Some(0));
        assert_eq!(rows[0].3, Some(SEMANTIC_DIM as i64));
        assert_eq!(rows[1].0, 2);
        assert_eq!(rows[1].1, "indexed");
        assert_eq!(rows[1].2, Some((SEMANTIC_DIM * 4) as i64));
        assert_eq!(rows[2].0, 3);
        assert_eq!(rows[2].1, "failed");
        assert_eq!(rows[2].4, 1);
        assert_eq!(rows[2].5, "decode failed");

        let store = VectorStore::new(dir.path()).unwrap();
        assert_eq!(store.read(0, SEMANTIC_DIM).unwrap(), first);
        assert_eq!(
            store.read((SEMANTIC_DIM * 4) as u64, SEMANTIC_DIM).unwrap(),
            second
        );
        assert_eq!(
            std::fs::metadata(store.vector_path()).unwrap().len(),
            (2 * SEMANTIC_DIM * 4) as u64
        );
    }

    #[test]
    fn photo_source_prefers_existing_thumbnail() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".photovault/thumbs")).unwrap();
        std::fs::write(dir.path().join("photo.jpg"), b"original").unwrap();
        std::fs::write(dir.path().join(".photovault/thumbs/photo.jpg"), b"thumb").unwrap();
        let input = SemanticPhotoInput {
            photo_id: 1,
            file_path: "photo.jpg".into(),
            thumbnail_path: Some(".photovault/thumbs/photo.jpg".into()),
            media_type: "photo".into(),
        };

        assert_eq!(
            input.source_path(dir.path()).unwrap(),
            dir.path().join(".photovault/thumbs/photo.jpg")
        );
    }

    #[test]
    fn search_vector_returns_indexed_candidates() {
        let mut conn = setup_semantic_test_conn();
        conn.execute(
            "INSERT INTO photos (id, file_path, media_type, is_trashed) VALUES
                (1, 'a.jpg', 'photo', FALSE),
                (2, 'b.jpg', 'photo', FALSE),
                (3, 'c.jpg', 'photo', TRUE)",
            [],
        )
        .unwrap();
        let dir = tempdir().unwrap();
        let svc = SemanticSearchService::new(dir.path());
        let mut first = vec![0.0f32; SEMANTIC_DIM];
        first[0] = 1.0;
        let mut second = vec![0.0f32; SEMANTIC_DIM];
        second[1] = 1.0;
        let mut trashed = vec![0.0f32; SEMANTIC_DIM];
        trashed[0] = 1.0;

        svc.record_index_batch(
            &mut conn,
            &[(1, first.clone()), (2, second), (3, trashed)],
            &[],
        )
        .unwrap();

        let matches = svc.search_vector(&conn, &first, 5).unwrap();

        assert_eq!(matches.first().map(|c| c.photo_id), Some(1));
        assert!(!matches.iter().any(|c| c.photo_id == 3));
    }

    #[test]
    fn cosine_handles_normal_vectors() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 0.001);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 0.001);
    }

    #[test]
    fn text_context_is_fixed_width_int32_and_padded() {
        let ids = padded_text_context(&[2, 101, 102, 1]);

        assert_eq!(ids.len(), SEMANTIC_CONTEXT_LEN);
        assert_eq!(&ids[..5], &[2, 101, 102, 1, 0]);

        let long = (0..(SEMANTIC_CONTEXT_LEN as u32 + 10)).collect::<Vec<_>>();
        let truncated = padded_text_context(&long);
        assert_eq!(truncated.len(), SEMANTIC_CONTEXT_LEN);
        assert_eq!(truncated[0], 0);
        assert_eq!(
            truncated[SEMANTIC_CONTEXT_LEN - 1],
            (SEMANTIC_CONTEXT_LEN - 1) as i32
        );
    }

    #[test]
    fn text_search_gate_rejects_weak_absent_queries() {
        let kept = relevant_text_search_candidates(vec![
            SemanticCandidate {
                photo_id: 1,
                score: 0.035,
            },
            SemanticCandidate {
                photo_id: 2,
                score: 0.030,
            },
        ]);

        assert!(kept.is_empty());
    }

    #[test]
    fn text_search_gate_keeps_only_standout_matches() {
        let kept = relevant_text_search_candidates(vec![
            SemanticCandidate {
                photo_id: 1,
                score: 0.095,
            },
            SemanticCandidate {
                photo_id: 2,
                score: 0.070,
            },
            SemanticCandidate {
                photo_id: 3,
                score: 0.040,
            },
        ]);

        assert_eq!(kept.iter().map(|c| c.photo_id).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn text_search_gate_keeps_dense_relevant_clusters() {
        let kept = relevant_text_search_candidates(vec![
            SemanticCandidate {
                photo_id: 1,
                score: 0.078,
            },
            SemanticCandidate {
                photo_id: 2,
                score: 0.074,
            },
            SemanticCandidate {
                photo_id: 3,
                score: 0.048,
            },
        ]);

        assert_eq!(
            kept.iter().map(|c| c.photo_id).collect::<Vec<_>>(),
            vec![1, 2]
        );
    }
}
