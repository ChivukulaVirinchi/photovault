//! Face processing pipeline
//!
//! Orchestrates the face detection -> embedding -> clustering workflow.
//! Uses rayon for parallel photo processing with thread-local ONNX sessions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use rayon::prelude::*;

use crate::db::face_repo::FaceRepo;
use crate::db::Database;
use crate::db::InferredIdentityRepo;
use crate::ml::{FaceDetector, FaceEmbedder, FaceEmbedding, OnnxRuntime};
use crate::services::image_utils::apply_exif_orientation;
use crate::services::path_util::safe_join_relative;

/// Failed face-detection runs after which a photo is given up on.
const MAX_FACE_ATTEMPTS: i64 = 3;

/// Coarse progress phase. The UI uses this to keep the bar moving past
/// the per-photo loop into clustering, so we never sit at "x/x" while
/// the post-processing tail runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceProcessingStage {
    /// Per-photo detect + embed loop. `processed` counts photos.
    Detecting,
    /// Stage 3 propagation + Stage 4 clustering — runs once after the
    /// per-photo loop finishes. `processed` is capped at 95% of `total`
    /// so the UI shows a "wrapping up" state instead of staying at 100%.
    Finishing,
    /// Pipeline complete. `processed == total`.
    Done,
}

/// Where face embeddings are being computed for this run.
///
/// Detection is always local — only the embedding (112×112 → 512-d
/// step) can be offloaded. This is surfaced to the frontend so the
/// user can confirm at a glance whether their cloud bridge is
/// actually carrying load, vs silently falling back to local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedderRoute {
    /// Local ONNX session — the default path.
    Local,
    /// Configured remote bridge — embeddings POSTed as 112×112 crops.
    Bridge,
}

impl EmbedderRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            EmbedderRoute::Local => "local",
            EmbedderRoute::Bridge => "bridge",
        }
    }
}

/// Progress information for face processing
#[derive(Debug, Clone)]
pub struct FaceProcessingProgress {
    pub processed: usize,
    pub total: usize,
    pub faces_found: usize,
    /// Wall-clock seconds since processing started.
    pub elapsed_secs: f64,
    pub stage: FaceProcessingStage,
    /// Number of streaming flushes the writer thread has committed so
    /// far. The UI watches this and refreshes the People view when it
    /// increments — that's how new clusters appear during a long run
    /// instead of only at the end.
    pub chunks_flushed: u32,
    /// Where embeddings are running for this job. Set at job start
    /// based on `face_gpu_bridge_enabled` + URL + a one-shot /health
    /// probe; doesn't track runtime fallback (the 3-strikes circuit
    /// breaker inside RemoteEmbedder will silently switch to local
    /// without flipping this flag). Use the Test Connection button
    /// in Settings if you need a live health check.
    pub embedder_route: EmbedderRoute,
}

impl Default for FaceProcessingProgress {
    fn default() -> Self {
        Self {
            processed: 0,
            total: 0,
            faces_found: 0,
            elapsed_secs: 0.0,
            stage: FaceProcessingStage::Detecting,
            chunks_flushed: 0,
            embedder_route: EmbedderRoute::Local,
        }
    }
}

/// Result of a face processing run
#[derive(Debug, Clone)]
pub struct FaceProcessingResult {
    pub photos_processed: usize,
    pub faces_detected: usize,
    pub clusters_created: usize,
    pub rejected_small: usize,
    pub rejected_lowconf: usize,
    pub rejected_blurry: usize,
    pub rejected_yaw: usize,
}

/// Result of processing a single photo (collected from parallel workers)
struct PhotoFaceResult {
    photo_id: i64,
    file_path: String,
    faces: Vec<FaceInsert>,
    taken_ts: Option<i64>,
    brightness: f32,
    had_error: bool,
}

/// Lightweight summary kept around after a result has been handed off
/// to the writer thread. Stage 3 (contextual identity propagation)
/// runs over these — it doesn't need the (large) face crops or
/// embeddings, just enough to look up neighbors.
struct ProcessedPhotoSummary {
    photo_id: i64,
    file_path: String,
    taken_ts: Option<i64>,
    brightness: f32,
    had_error: bool,
    has_faces: bool,
}

/// A face ready for DB insertion
struct FaceInsert {
    bbox_normalized: (f32, f32, f32, f32),
    confidence: f32,
    sharpness: f32,
    /// [`regroup::backfill_quality`]; None when the model doesn't measure it.
    quality: Option<f32>,
    embedding: FaceEmbedding,
    aligned_face: image::RgbImage,
}

struct ContextPropagationInput<'a> {
    drive_path: &'a Path,
    photo_id: i64,
    file_path: &'a str,
    target_ts: i64,
    target_brightness: f32,
    brightness_map: &'a HashMap<i64, f32>,
}

/// Face processing pipeline
///
/// Call `process_photos` to run the full detect -> embed -> cluster pipeline.
pub struct FaceProcessor;

impl FaceProcessor {
    const CONTEXT_WINDOW_SECS: i64 = 60;
    const CONTEXT_MIN_CONFIDENCE: f32 = 0.5;

    /// Run the full face processing pipeline on unprocessed photos.
    ///
    /// Uses rayon for parallel detection/embedding with thread-local ONNX sessions,
    /// then batches DB writes for efficiency.
    pub fn process_photos(
        drive_path: &Path,
        model_dir: &Path,
        detector_confidence: f32,
        clustering_threshold: f32,
        resolver_weights: crate::ml::ResolverWeights,
        progress_tx: Option<async_channel::Sender<FaceProcessingProgress>>,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Result<FaceProcessingResult, String> {
        // Open database
        let db = Database::open_for_drive(drive_path)
            .map_err(|e| format!("Failed to open database: {}", e))?;
        let face_repo = FaceRepo::new(&db.conn);

        // Get unprocessed photos. Do not reset every processing flag merely
        // because the library currently contains no faces: a legitimate
        // no-face library would otherwise be processed again on every run.
        let unprocessed = face_repo
            .get_unprocessed_photos_with_context()
            .map_err(|e| format!("Failed to get unprocessed photos: {}", e))?;

        let inferred_repo = InferredIdentityRepo::new(&db.conn);

        // Faces found before sharpness was stored get it from their crops,
        // once, so grouping can tell clear faces from blurry ones.
        match regroup::backfill_sharpness(&db.conn, &Self::faces_dir(drive_path)) {
            Ok(0) => {}
            Ok(n) => tracing::info!("Measured sharpness for {n} earlier faces"),
            Err(e) => tracing::warn!("Could not measure earlier faces: {e}"),
        }
        let cfg = crate::config::AppConfig::load();
        let embedder_path = model_dir.join(&cfg.face_embedder_model);
        let measures_quality = regroup::measures_quality(&cfg.face_embedder_model);

        let total = unprocessed.len();
        if total == 0 {
            Self::realign(
                &db.conn,
                drive_path,
                model_dir,
                &embedder_path,
                measures_quality,
            );
            Self::backfill_quality(&db.conn, drive_path, &embedder_path, measures_quality);
            let clusters_created = Self::run_clustering(&face_repo, clustering_threshold)?;
            return Ok(FaceProcessingResult {
                photos_processed: 0,
                faces_detected: 0,
                clusters_created,
                rejected_small: 0,
                rejected_lowconf: 0,
                rejected_blurry: 0,
                rejected_yaw: 0,
            });
        }

        let pipeline_start = std::time::Instant::now();

        // Initialize ONNX Runtime. The bare error from `OnnxRuntime::init`
        // is already explicit ("library not found, set ORT_DYLIB_PATH or
        // place libonnxruntime.so..."); the previous wrapper duplicated
        // those instructions and produced a wall-of-text toast. Keep the
        // toast short and point users at the setup that installs
        // everything in one shot.
        let runtime = OnnxRuntime::init().map_err(|e| {
            format!(
                "Face detection unavailable — {}. Enable face recognition in People or Settings.",
                e
            )
        })?;

        let detector_path = model_dir.join("scrfd_10g_bnkps.onnx");
        // Captured per-worker so the embedder can be built once per
        // thread. Cloned cheaply via Arc<String>.
        let gpu_bridge_url: Option<String> = if cfg.face_gpu_bridge_enabled {
            cfg.face_gpu_bridge_url.clone()
        } else {
            None
        };
        let embedder_model_name: String = cfg.face_embedder_model.clone();
        // Snapshot intended routing so the UI can show whether
        // embedding is heading to the bridge or running locally for
        // this run. We don't probe /health here — workers do that on
        // their own when they construct the embedder, and per-thread
        // results would be racy to aggregate. The chip on the UI
        // reflects intent; live health is the Test Connection button.
        let embedder_route = if gpu_bridge_url.is_some() {
            EmbedderRoute::Bridge
        } else {
            EmbedderRoute::Local
        };

        if !detector_path.exists() {
            return Err(
                "Face detection model is missing. Enable face recognition in People or Settings."
                    .to_string(),
            );
        }
        if !embedder_path.exists() && gpu_bridge_url.is_none() {
            return Err(
                "Face embedding model is missing. Enable face recognition in People or Settings, or configure a healthy remote GPU bridge."
                    .to_string(),
            );
        }

        // Create faces directory
        let faces_dir = Self::faces_dir(drive_path);
        if let Err(e) = std::fs::create_dir_all(&faces_dir) {
            tracing::warn!("Failed to create faces directory: {}", e);
        }

        tracing::info!("Face processing: {} photos to process", total);

        // Determine parallelism
        let available_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        // Bumped from 6 → 8 because the new two-stage pipeline does
        // most of its work on tiny thumbnails; per-worker memory is a
        // fraction of what it was when each worker held a 24 MP
        // RGB buffer. 8 saturates an 8-core machine without OOM risk.
        let (num_workers, intra_threads, cpu_budget) = background_face_budget(available_cpus);

        tracing::info!(
            "Face pipeline: {} workers, {} intra-threads per session ({} CPUs, budget {})",
            num_workers,
            intra_threads,
            available_cpus,
            cpu_budget
        );

        // Build a custom rayon thread pool so we don't pollute the global pool
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(num_workers)
            // Below the app's own threads, so scrolling and opening photos
            // win the CPU whenever both want it.
            .start_handler(|_| lower_thread_priority())
            .build()
            .map_err(|e| format!("Failed to create thread pool: {}", e))?;

        let processed_count = Arc::new(AtomicUsize::new(0));
        let faces_count = Arc::new(AtomicUsize::new(0));
        let rejected_small = Arc::new(AtomicUsize::new(0));
        let rejected_lowconf = Arc::new(AtomicUsize::new(0));
        let rejected_blurry = Arc::new(AtomicUsize::new(0));
        let rejected_yaw = Arc::new(AtomicUsize::new(0));
        let cancel = cancel_flag
            .clone()
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        // Bumped by the streaming writer after every chunk commit. The
        // UI uses this signal to refresh the People view mid-run so
        // newly-detected faces show up before the whole pipeline ends.
        let chunks_flushed = Arc::new(AtomicUsize::new(0));

        // Shared paths for thread-local session init
        let detector_path = Arc::new(detector_path);
        let embedder_path = Arc::new(embedder_path);
        let drive_path_arc = Arc::new(drive_path.to_path_buf());

        // ---- Streaming writer thread ----
        // Owns its own DB connection (rusqlite Connection isn't Send,
        // so we can't share `db.conn` here). Drains chunks of
        // PhotoFaceResult from the channel below, transactionally
        // writes faces + flips faces_processed, and bumps the
        // chunks_flushed atomic so the UI can refresh mid-run.
        // Smaller chunks → more frequent UI refreshes during a run.
        // The writer thread is fast (one transaction per flush), so the
        // overhead of 5× more flushes is negligible compared to the
        // visual win: faces appear in the People grid every ~5 photos
        // instead of every ~25.
        const FLUSH_CHUNK: usize = 5;
        let (chunk_tx, chunk_rx) = mpsc::sync_channel::<Vec<PhotoFaceResult>>(4);
        let writer_handle: std::thread::JoinHandle<Result<(usize, usize), String>> = {
            let drive_path_buf = drive_path.to_path_buf();
            let faces_dir_buf = faces_dir.clone();
            let chunks_flushed = chunks_flushed.clone();
            let cancel = cancel.clone();
            let writer_resolver_weights = resolver_weights;
            std::thread::spawn(move || -> Result<(usize, usize), String> {
                lower_thread_priority();
                let writer_db = Database::open_for_drive(&drive_path_buf)
                    .map_err(|e| format!("Failed to open writer DB: {}", e))?;
                let mut total_faces = 0usize;
                let mut photos_processed = 0usize;
                let mut faces_at_last_grouping = 0usize;
                let mut photos_at_last_grouping = 0usize;
                while let Ok(chunk) = chunk_rx.recv() {
                    let was_cancelled = cancel.load(Ordering::Relaxed);
                    let (faces_added, photos_added) = flush_result_chunk(
                        &writer_db,
                        &faces_dir_buf,
                        &chunk,
                        was_cancelled,
                        &chunks_flushed,
                        clustering_threshold,
                        writer_resolver_weights,
                    )?;
                    total_faces += faces_added;
                    photos_processed += photos_added;
                    // Group new faces into people every so often, not only
                    // at the very end: a long scan that's stopped or closed
                    // part-way otherwise leaves People empty for hours (or
                    // for good, if it never runs to the end).
                    if !was_cancelled_now(&cancel)
                        && photos_processed - photos_at_last_grouping >= REGROUP_EVERY_PHOTOS
                        && total_faces > faces_at_last_grouping
                    {
                        photos_at_last_grouping = photos_processed;
                        faces_at_last_grouping = total_faces;
                        let repo = FaceRepo::new(&writer_db.conn);
                        match FaceProcessor::run_clustering(&repo, clustering_threshold) {
                            Ok(n) => {
                                tracing::info!("Mid-run grouping: {n} new people");
                                chunks_flushed.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(e) => tracing::debug!("Mid-run grouping skipped: {e}"),
                        }
                    }
                }
                Ok((total_faces, photos_processed))
            })
        };

        // ---- Stage 1: Parallel Detection + Embedding (streaming) ----
        let summaries: Arc<Mutex<Vec<ProcessedPhotoSummary>>> = Arc::new(Mutex::new(Vec::new()));
        let buffer: Arc<Mutex<Vec<PhotoFaceResult>>> =
            Arc::new(Mutex::new(Vec::with_capacity(FLUSH_CHUNK)));
        let chunk_tx = Arc::new(chunk_tx);
        pool.install(|| {
            unprocessed
                .par_iter()
                .for_each(|(photo_id, file_path, orientation, taken_ts, file_hash)| {
                    // Skip entirely on cancellation — don't mark this
                    // photo processed, so a future run will retry it.
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    // A panic in a decoder or ONNX session fails this
                    // photo only; the rest of the batch carries on.
                    let guarded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> PhotoFaceResult {

                    // Thread-local ONNX sessions
                    thread_local! {
                        static DETECTOR: std::cell::RefCell<Option<FaceDetector>> = const { std::cell::RefCell::new(None) };
                        static EMBEDDER: std::cell::RefCell<Option<FaceEmbedder>> = const { std::cell::RefCell::new(None) };
                    }

                    // Ensure sessions are initialized for this thread
                    let det_path = detector_path.clone();
                    let emb_path = embedder_path.clone();
                    DETECTOR.with(|d| {
                        if d.borrow().is_none() {
                            match FaceDetector::new_with_threads(&runtime, det_path.as_ref(), intra_threads) {
                                Ok(det) => {
                                    *d.borrow_mut() = Some(det.with_confidence_threshold(detector_confidence));
                                }
                                Err(e) => {
                                    tracing::error!("Failed to init detector in worker: {}", e);
                                }
                            }
                        }
                    });
                    EMBEDDER.with(|e| {
                        if e.borrow().is_none() {
                            let embedder_cfg = crate::ml::EmbedderConfig {
                                model_path: emb_path.as_ref().clone(),
                                gpu_bridge_url: gpu_bridge_url.clone(),
                                expected_model: embedder_model_name.clone(),
                                intra_threads,
                            };
                            match FaceEmbedder::from_config(&runtime, &embedder_cfg) {
                                Ok(emb) => {
                                    *e.borrow_mut() = Some(emb);
                                }
                                Err(e_err) => {
                                    tracing::error!("Failed to init embedder in worker: {}", e_err);
                                }
                            }
                        }
                    });

                    // Two-stage decode: detect on the cheap cached
                    // thumbnail, embed on the full image. SCRFD
                    // downsamples to 640×640 internally so detection
                    // accuracy doesn't care about the source size; it's
                    // the ArcFace 112×112 alignment crop that needs
                    // resolution. Decoding a 24 MP HEIC takes ~250 ms
                    // vs ~5 ms for the 860 px thumb — for the ~80% of
                    // photos that have zero faces, we skip the full
                    // decode entirely.
                    let full_path = match safe_join_relative(&drive_path_arc, file_path) {
                        Ok(path) => path,
                        Err(e) => {
                            tracing::debug!("Invalid stored photo path {}: {}", file_path, e);
                            processed_count.fetch_add(1, Ordering::Relaxed);
                            return PhotoFaceResult {
                                photo_id: *photo_id,
                                file_path: file_path.clone(),
                                faces: Vec::new(),
                                taken_ts: *taken_ts,
                                brightness: 0.0,
                                had_error: true,
                            };
                        }
                    };
                    let large_thumb = crate::services::cache_location::thumbnails_dir(&drive_path_arc)
                        .join("large")
                        .join("v2")
                        .join(&file_hash[..2.min(file_hash.len())])
                        .join(format!("{}.jpg", file_hash));

                    // ---- Stage 1: detect on the thumbnail when present ----
                    let detect_image: image::DynamicImage = if large_thumb.exists() {
                        match image::ImageReader::open(&large_thumb)
                            .ok()
                            .and_then(|r| r.with_guessed_format().ok())
                            .and_then(|r| r.decode().ok())
                        {
                            Some(img) => img,
                            None => match crate::services::image_io::open_image(&full_path) {
                                Ok(img) => {
                                    let img = apply_exif_orientation(img, *orientation);
                                    let max_dim = img.width().max(img.height());
                                    if max_dim > 2048 {
                                        img.resize(2048, 2048, image::imageops::FilterType::Triangle)
                                    } else {
                                        img
                                    }
                                }
                                Err(e) => {
                                    tracing::debug!("Failed to open image {}: {}", file_path, e);
                                    processed_count.fetch_add(1, Ordering::Relaxed);
                                    return PhotoFaceResult {
                                        photo_id: *photo_id,
                                        file_path: file_path.clone(),
                                        faces: Vec::new(),
                                        taken_ts: *taken_ts,
                                        brightness: 0.0,
                                        had_error: true,
                                    };
                                }
                            },
                        }
                    } else {
                        // No thumbnail yet — decode full and use it for
                        // both stages.
                        match crate::services::image_io::open_image(&full_path) {
                            Ok(img) => {
                                let img = apply_exif_orientation(img, *orientation);
                                let max_dim = img.width().max(img.height());
                                if max_dim > 2048 {
                                    img.resize(2048, 2048, image::imageops::FilterType::Triangle)
                                } else {
                                    img
                                }
                            }
                            Err(e) => {
                                tracing::debug!("Failed to open image {}: {}", file_path, e);
                                processed_count.fetch_add(1, Ordering::Relaxed);
                                return PhotoFaceResult {
                                    photo_id: *photo_id,
                                    file_path: file_path.clone(),
                                    faces: Vec::new(),
                                    taken_ts: *taken_ts,
                                    brightness: 0.0,
                                    had_error: true,
                                };
                            }
                        }
                    };

                    // Brightness needs only thumbnail resolution.
                    let brightness = Self::average_brightness(&detect_image);

                    if cancel.load(Ordering::Relaxed) {
                        return PhotoFaceResult {
                            photo_id: *photo_id,
                            file_path: file_path.clone(),
                            faces: Vec::new(),
                            taken_ts: *taken_ts,
                            brightness,
                            had_error: true,
                        };
                    }

                    // Detect faces on the thumbnail.
                    let mut detected = DETECTOR.with(|d| {
                        let mut borrow = d.borrow_mut();
                        match borrow.as_mut() {
                            Some(det) => det.detect_adaptive(&detect_image),
                            None => Vec::new(),
                        }
                    });

                    // ---- Stage 2: re-align faces against the full
                    // image for crisp embeddings. We only pay the
                    // full-decode cost when faces actually exist.
                    if !detected.is_empty() && large_thumb.exists() {
                        if let Ok(full_img) =
                            crate::services::image_io::open_image(&full_path)
                        {
                            let full_img = apply_exif_orientation(full_img, *orientation);
                            let scale_x =
                                full_img.width() as f32 / detect_image.width() as f32;
                            let scale_y =
                                full_img.height() as f32 / detect_image.height() as f32;
                            for face in detected.iter_mut() {
                                let mut scaled = face.landmarks;
                                for lm in &mut scaled {
                                    lm.0 *= scale_x;
                                    lm.1 *= scale_y;
                                }
                                if let Some(aligned) =
                                    crate::ml::alignment::align_face_112(&full_img, &scaled)
                                {
                                    face.aligned_face = Some(aligned);
                                }
                            }
                        }
                    }

                    if !detected.is_empty() {
                        tracing::info!(
                            "Photo: {} faces detected in {}",
                            detected.len(),
                            file_path
                        );
                    }

                    // Cancel check: post-detect, before per-face embeds.
                    if cancel.load(Ordering::Relaxed) {
                        return PhotoFaceResult {
                            photo_id: *photo_id,
                            file_path: file_path.clone(),
                            faces: Vec::new(),
                            taken_ts: *taken_ts,
                            brightness,
                            had_error: true,
                        };
                    }

                    // Collect faces that pass quality gates, then embed as a single
                    // batch. Group photos can have 8+ faces; batching eliminates
                    // 3-5 separate ONNX sessions into one.
                    let mut qualifying: Vec<(usize, &image::RgbImage, f32)> = Vec::new();
                    for (fi, face) in detected.iter().enumerate() {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let (_bx, _by, bw, bh) = face.bbox;
                        if bw * bh < Self::MIN_FACE_AREA_PX2 {
                            rejected_small.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        if face.confidence < Self::MIN_FACE_CONFIDENCE {
                            rejected_lowconf.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        let aligned = match face.aligned_face.as_ref() {
                            Some(a) => a,
                            None => continue,
                        };
                        let sharpness = Self::laplacian_variance(aligned);
                        if sharpness < Self::MIN_LAPLACIAN_VAR {
                            rejected_blurry.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        let yaw = crate::ml::face_detector::estimate_yaw_from_landmarks(
                            &face.landmarks,
                        );
                        if yaw > Self::MAX_FACE_YAW_DEG {
                            rejected_yaw.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        qualifying.push((fi, aligned, sharpness));
                    }

                    let crops: Vec<image::RgbImage> = qualifying
                        .iter()
                        .map(|(_, a, _)| (*a).clone())
                        .collect();
                    let batch_embs = if crops.is_empty() {
                        Vec::new()
                    } else {
                        EMBEDDER.with(|e| {
                            let mut borrow = e.borrow_mut();
                            borrow
                                .as_mut()
                                .map_or(Vec::new(), |emb| emb.embed_batch_with_quality(&crops))
                        })
                    };

                    let mut face_inserts = Vec::new();
                    for (bi, &(fi, _aligned, sharpness)) in qualifying.iter().enumerate() {
                        if let Some((embedding, quality)) = batch_embs.get(bi).cloned().flatten() {
                            face_inserts.push(FaceInsert {
                                bbox_normalized: detected[fi].bbox_normalized,
                                confidence: detected[fi].confidence,
                                sharpness,
                                quality: quality.filter(|_| measures_quality),
                                embedding,
                                aligned_face: detected[fi].aligned_face.clone().unwrap_or_default(),
                            });
                        }
                    }

                    faces_count.fetch_add(face_inserts.len(), Ordering::Relaxed);
                    processed_count.fetch_add(1, Ordering::Relaxed);

                    PhotoFaceResult {
                        photo_id: *photo_id,
                        file_path: file_path.clone(),
                        faces: face_inserts,
                        taken_ts: *taken_ts,
                        brightness,
                        had_error: false,
                    }
                    }));
                    let result = guarded.unwrap_or_else(|_| {
                        tracing::warn!("face processing crashed on {file_path}; skipping it");
                        processed_count.fetch_add(1, Ordering::Relaxed);
                        PhotoFaceResult {
                            photo_id: *photo_id,
                            file_path: file_path.clone(),
                            faces: Vec::new(),
                            taken_ts: *taken_ts,
                            brightness: 0.0,
                            had_error: true,
                        }
                    });

                    if let Some(ref tx) = progress_tx {
                        let _ = tx.try_send(FaceProcessingProgress {
                            processed: processed_count.load(Ordering::Relaxed),
                            total,
                            faces_found: faces_count.load(Ordering::Relaxed),
                            elapsed_secs: pipeline_start.elapsed().as_secs_f64(),
                            stage: FaceProcessingStage::Detecting,
                            chunks_flushed: chunks_flushed.load(Ordering::Relaxed) as u32,
                            embedder_route,
                        });
                    }

                    // Record summary BEFORE handing the result off — the
                    // writer thread takes ownership of `result`, but
                    // Stage 3 still needs the photo metadata.
                    summaries
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(ProcessedPhotoSummary {
                        photo_id: result.photo_id,
                        file_path: result.file_path.clone(),
                        taken_ts: result.taken_ts,
                        brightness: result.brightness,
                        had_error: result.had_error,
                        has_faces: !result.faces.is_empty(),
                    });

                    // Push into the streaming buffer. When it hits
                    // FLUSH_CHUNK, ship the chunk to the writer thread
                    // so the user sees faces appear mid-run AND the
                    // photos are persisted as faces_processed=TRUE.
                    let mut buf = buffer.lock().unwrap_or_else(|e| e.into_inner());
                    buf.push(result);
                    if buf.len() >= FLUSH_CHUNK {
                        let chunk = std::mem::replace(&mut *buf, Vec::with_capacity(FLUSH_CHUNK));
                        drop(buf);
                        // send blocks if writer is behind — that's fine,
                        // it's natural backpressure that prevents memory
                        // blow-up on a fast detector / slow disk.
                        let _ = chunk_tx.send(chunk);
                    }
                });
        });

        // Final flush of any sub-FLUSH_CHUNK leftover photos.
        {
            let leftover = std::mem::take(&mut *buffer.lock().unwrap_or_else(|e| e.into_inner()));
            if !leftover.is_empty() {
                let _ = chunk_tx.send(leftover);
            }
        }
        // Drop the only remaining sender — once the writer drains the
        // last chunk, recv() returns Err and the thread exits.
        drop(chunk_tx);

        // Wait for the writer to finish committing.
        let (mut total_faces, mut photos_processed) = match writer_handle.join() {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("Face writer thread panicked".to_string()),
        };
        // The writer used `mut` because Stage 3 below still adds via
        // brightness lookups; but for now the only mutation here is to
        // refresh `total_faces`/`photos_processed` for the toast text.
        // Suppress the unused-mut lint if the compiler flags it.
        let _ = (&mut total_faces, &mut photos_processed);

        // Per-photo loop is done. Move into the post-processing tail.

        // Check if cancelled partway through
        let was_cancelled = cancel.load(Ordering::Relaxed);

        let rej_small = rejected_small.load(Ordering::Relaxed);
        let rej_lowconf = rejected_lowconf.load(Ordering::Relaxed);
        let rej_blurry = rejected_blurry.load(Ordering::Relaxed);
        let rej_yaw = rejected_yaw.load(Ordering::Relaxed);
        if rej_small + rej_lowconf + rej_blurry + rej_yaw > 0 {
            tracing::info!(
                "Quality filter: rejected {} small, {} low-confidence, {} blurry, {} high-yaw faces",
                rej_small,
                rej_lowconf,
                rej_blurry,
                rej_yaw
            );
        }

        if was_cancelled {
            if let Some(ref tx) = progress_tx {
                let _ = tx.try_send(FaceProcessingProgress {
                    processed: photos_processed,
                    total,
                    faces_found: total_faces,
                    elapsed_secs: pipeline_start.elapsed().as_secs_f64(),
                    stage: FaceProcessingStage::Done,
                    chunks_flushed: chunks_flushed.load(Ordering::Relaxed) as u32,
                    embedder_route,
                });
            }
            return Ok(FaceProcessingResult {
                photos_processed,
                faces_detected: total_faces,
                clusters_created: 0,
                rejected_small: rej_small,
                rejected_lowconf: rej_lowconf,
                rejected_blurry: rej_blurry,
                rejected_yaw: rej_yaw,
            });
        }

        // ---- Stage 3: Contextual Identity Propagation ----
        // Build a brightness map from successful summaries so propagation
        // can compare lighting between target and neighbor photos
        // without reopening images. Errored photos are excluded — their
        // brightness was never measured.
        let summaries_vec =
            std::mem::take(&mut *summaries.lock().unwrap_or_else(|e| e.into_inner()));
        let brightness_map: HashMap<i64, f32> = summaries_vec
            .iter()
            .filter(|s| !s.had_error)
            .map(|s| (s.photo_id, s.brightness))
            .collect();

        for summary in &summaries_vec {
            if summary.had_error || summary.has_faces {
                continue; // Only propagate for photos with no detected faces
            }
            if let Some(target_ts) = summary.taken_ts {
                let params = ContextPropagationInput {
                    drive_path,
                    photo_id: summary.photo_id,
                    file_path: &summary.file_path,
                    target_ts,
                    target_brightness: summary.brightness,
                    brightness_map: &brightness_map,
                };
                let _ = Self::propagate_identity_from_context(&face_repo, &inferred_repo, &params);
            }
        }
        // Tell the UI when processing enters the clustering tail.
        if let Some(ref tx) = progress_tx {
            let _ = tx.try_send(FaceProcessingProgress {
                processed: photos_processed,
                total,
                faces_found: total_faces,
                elapsed_secs: pipeline_start.elapsed().as_secs_f64(),
                stage: FaceProcessingStage::Finishing,
                chunks_flushed: chunks_flushed.load(Ordering::Relaxed) as u32,
                embedder_route,
            });
        }

        // ---- Stage 4: Clustering ----
        // After the photos, so faces looked at again in this run aren't
        // measured twice: only earlier faces still without quality are.
        Self::realign(
            &db.conn,
            drive_path,
            model_dir,
            &embedder_path,
            measures_quality,
        );
        Self::backfill_quality(&db.conn, drive_path, &embedder_path, measures_quality);
        let clusters_created = Self::run_clustering(&face_repo, clustering_threshold)?;

        // Emit one final Done tick for the UI.
        if let Some(ref tx) = progress_tx {
            let _ = tx.try_send(FaceProcessingProgress {
                processed: photos_processed,
                total,
                faces_found: total_faces,
                elapsed_secs: pipeline_start.elapsed().as_secs_f64(),
                stage: FaceProcessingStage::Done,
                chunks_flushed: chunks_flushed.load(Ordering::Relaxed) as u32,
                embedder_route,
            });
        }

        tracing::info!(
            "Face processing complete: {} photos, {} faces, {} clusters",
            photos_processed,
            total_faces,
            clusters_created
        );

        Ok(FaceProcessingResult {
            photos_processed,
            faces_detected: total_faces,
            clusters_created,
            rejected_small: rej_small,
            rejected_lowconf: rej_lowconf,
            rejected_blurry: rej_blurry,
            rejected_yaw: rej_yaw,
        })
    }

    fn propagate_identity_from_context(
        face_repo: &FaceRepo,
        inferred_repo: &InferredIdentityRepo,
        params: &ContextPropagationInput<'_>,
    ) -> Result<usize, String> {
        let folder_like = std::path::Path::new(params.file_path).parent().map(|p| {
            let s = p.to_string_lossy();
            if s.is_empty() {
                "%".to_string()
            } else {
                format!("{}%", s)
            }
        });

        let candidates = face_repo
            .get_contextual_cluster_candidates(
                params.photo_id,
                folder_like.as_deref(),
                params.target_ts,
                Self::CONTEXT_WINDOW_SECS,
            )
            .map_err(|e| format!("Failed to query contextual candidates: {}", e))?;

        if candidates.is_empty() {
            return Ok(0);
        }

        let mut best_by_cluster: HashMap<i64, (i64, f32)> = HashMap::new();

        for (source_photo_id, cluster_id, source_ts, source_file_path) in candidates {
            let delta = (source_ts - params.target_ts).abs() as f32;
            let temporal_score = 1.0 - (delta / Self::CONTEXT_WINDOW_SECS as f32).clamp(0.0, 1.0);
            let mut confidence = 0.5 + (temporal_score * 0.4);

            // Brightness lookup: in-run map (this run's photos) →
            // photos.brightness column (prior runs) → on-disk recompute
            // (legacy rows from before brightness was persisted, until
            // they get reprocessed and rewritten).
            let source_brightness = params
                .brightness_map
                .get(&source_photo_id)
                .copied()
                .or_else(|| {
                    face_repo
                        .get_photo_brightness(source_photo_id)
                        .ok()
                        .flatten()
                })
                .or_else(|| {
                    Self::load_average_brightness_from_relative(
                        params.drive_path,
                        &source_file_path,
                    )
                });

            if let Some(source_brightness) = source_brightness {
                // Smooth falloff instead of hard cutoff (Phase 2 fix included)
                let diff = (params.target_brightness - source_brightness).abs();
                let brightness_bonus = 0.1 * (1.0 - (diff / 0.3).clamp(0.0, 1.0));
                confidence += brightness_bonus;
            }

            confidence = confidence.clamp(0.0, 1.0);

            if confidence < Self::CONTEXT_MIN_CONFIDENCE {
                continue;
            }

            match best_by_cluster.get(&cluster_id) {
                Some((_, existing)) if *existing >= confidence => {}
                _ => {
                    best_by_cluster.insert(cluster_id, (source_photo_id, confidence));
                }
            }
        }

        let mut inserted = 0usize;
        for (cluster_id, (source_photo_id, confidence)) in best_by_cluster {
            if inferred_repo
                .insert_inferred_identity(params.photo_id, cluster_id, source_photo_id, confidence)
                .is_ok()
            {
                inserted += 1;
            }
        }

        Ok(inserted)
    }

    /// Minimum bbox area (pixels^2) for a face to be worth embedding.
    /// 30x30 px = 900.
    const MIN_FACE_AREA_PX2: f32 = 900.0;

    /// Minimum detection confidence to accept a face for embedding, even if the
    /// detector's own threshold is looser.
    const MIN_FACE_CONFIDENCE: f32 = 0.55;

    /// Minimum Laplacian variance on the 112x112 aligned crop. Below this the
    /// face is too blurry to produce a reliable embedding.
    const MIN_LAPLACIAN_VAR: f32 = 40.0;

    /// Maximum absolute yaw angle (degrees) for face embedding. Side-profile
    /// faces produce unreliable embeddings and create bridge edges in clustering.
    const MAX_FACE_YAW_DEG: f32 = 35.0;

    /// Faces found before quality was stored get it from their saved crops,
    /// once (a few minutes for thousands of faces, on two threads). Nothing
    /// else about them changes.
    /// Faces the re-scan didn't find again, found again in their own box
    /// (see [`FaceProcessor::realign_faces`]).
    fn realign(
        conn: &rusqlite::Connection,
        drive_path: &Path,
        model_dir: &Path,
        model: &Path,
        measures: bool,
    ) {
        let pending = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM faces WHERE realign > 0)",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false);
        if !measures || !pending || !model.exists() {
            return;
        }
        let embedder = OnnxRuntime::init()
            .map_err(|e| e.to_string())
            .and_then(|rt| {
                crate::ml::LocalEmbedder::new_with_threads(&rt, model, 2).map_err(|e| e.to_string())
            });
        match embedder.map(|mut e| {
            Self::realign_faces(
                conn,
                drive_path,
                &Self::faces_dir(drive_path),
                model_dir,
                &mut e,
            )
        }) {
            Ok(Ok(0)) => {}
            Ok(Ok(n)) => tracing::info!("Read {n} earlier faces again"),
            Ok(Err(e)) => tracing::warn!("Could not read earlier faces again: {e}"),
            Err(e) => tracing::warn!("Face model unavailable for reading faces again: {e}"),
        }
    }

    fn backfill_quality(
        conn: &rusqlite::Connection,
        drive_path: &Path,
        model: &Path,
        measures: bool,
    ) {
        let pending = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM faces WHERE quality IS NULL)",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false);
        if !measures || !pending || !model.exists() {
            return;
        }
        let embedder = OnnxRuntime::init()
            .map_err(|e| e.to_string())
            .and_then(|rt| {
                crate::ml::LocalEmbedder::new_with_threads(&rt, model, 2).map_err(|e| e.to_string())
            });
        match embedder
            .map(|mut e| regroup::backfill_quality(conn, &Self::faces_dir(drive_path), &mut e))
        {
            Ok(Ok(0)) => {}
            Ok(Ok(n)) => tracing::info!("Measured quality for {n} earlier faces"),
            Ok(Err(e)) => tracing::warn!("Could not measure earlier faces' quality: {e}"),
            Err(e) => tracing::warn!("Face model unavailable for measuring quality: {e}"),
        }
    }

    /// Laplacian-of-gaussian-style blur measure on a 112x112 aligned crop.
    /// Higher = sharper. Very blurry faces score near 0.
    pub(crate) fn laplacian_variance(img: &image::RgbImage) -> f32 {
        let w = img.width() as i32;
        let h = img.height() as i32;
        if w < 3 || h < 3 {
            return 0.0;
        }

        let mut gray = vec![0.0f32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = img.get_pixel(x as u32, y as u32).0;
                gray[(y * w + x) as usize] =
                    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
            }
        }

        let mut sum = 0.0f32;
        let mut sum_sq = 0.0f32;
        let mut count = 0usize;
        for y in 1..(h - 1) {
            for x in 1..(w - 1) {
                let idx = (y * w + x) as usize;
                let center = gray[idx];
                let l = 4.0 * center
                    - gray[(y * w + (x - 1)) as usize]
                    - gray[(y * w + (x + 1)) as usize]
                    - gray[((y - 1) * w + x) as usize]
                    - gray[((y + 1) * w + x) as usize];
                sum += l;
                sum_sq += l * l;
                count += 1;
            }
        }

        let n = count as f32;
        let mean = sum / n;
        (sum_sq / n) - mean * mean
    }

    /// Build a resolver context for one face: co-occurrence counts between
    /// candidate clusters and the already-assigned clusters in this photo,
    /// plus temporal-neighbor assignments.
    fn build_resolver_context(
        face_repo: &FaceRepo,
        photo_id: i64,
        face_id: i64,
        hits: &[crate::ml::RetrievalHit],
    ) -> crate::ml::ResolverContext {
        const TEMPORAL_WINDOW_SECS: i64 = 60;

        let photo_other_clusters = face_repo
            .get_photo_other_clusters(photo_id, face_id)
            .unwrap_or_default();

        let mut cooccurrence_scores: std::collections::HashMap<i64, i64> =
            std::collections::HashMap::new();
        if !photo_other_clusters.is_empty() {
            for hit in hits {
                let mut total: i64 = 0;
                for other in &photo_other_clusters {
                    total += face_repo
                        .cooccurrence_count(hit.cluster_id, *other)
                        .unwrap_or(0);
                }
                if total > 0 {
                    cooccurrence_scores.insert(hit.cluster_id, total);
                }
            }
        }

        let temporal_neighbor_clusters: std::collections::HashSet<i64> = face_repo
            .temporal_neighbor_clusters(photo_id, TEMPORAL_WINDOW_SECS)
            .unwrap_or_default()
            .into_iter()
            .map(|(cid, _)| cid)
            .collect();

        crate::ml::ResolverContext {
            photo_other_clusters,
            cooccurrence_scores,
            temporal_neighbor_clusters,
        }
    }

    fn average_brightness(image: &image::DynamicImage) -> f32 {
        let small = image
            .resize(64, 64, image::imageops::FilterType::Triangle)
            .to_rgb8();
        let mut total = 0.0f32;
        let mut count = 0.0f32;

        for p in small.pixels() {
            let [r, g, b] = p.0;
            total += (0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)) / 255.0;
            count += 1.0;
        }

        if count == 0.0 {
            0.0
        } else {
            total / count
        }
    }

    fn load_average_brightness_from_relative(
        drive_path: &Path,
        relative_path: &str,
    ) -> Option<f32> {
        let path = match safe_join_relative(drive_path, relative_path) {
            Ok(path) => path,
            Err(e) => {
                tracing::trace!(
                    "context-brightness lookup skipped invalid path {}: {}",
                    relative_path,
                    e
                );
                return None;
            }
        };
        match crate::services::image_io::open_image(&path) {
            Ok(image) => Some(Self::average_brightness(&image)),
            Err(e) => {
                tracing::trace!(
                    "context-brightness lookup failed for {}: {}",
                    path.display(),
                    e
                );
                None
            }
        }
    }
}

/// Commit one streamed chunk of per-photo results: insert detected
/// faces, mark photos `faces_processed=TRUE`, save face crops to disk.
/// On cancellation, photos with `had_error && faces.is_empty()` are
/// left as `faces_processed=FALSE` so a later run will retry them.
///
/// After the commit, runs an inline Stage A pass: each freshly-inserted
/// face is matched against existing cluster galleries and assigned a
/// `cluster_id` if a HIGH-confidence match exists. This is what makes
/// faces appear in the People view *during* the run — without it,
/// faces carry `cluster_id = NULL` until end-of-pipeline clustering
/// and the grid stays empty.
///
/// Returns `(faces_added, photos_added)` for stats only — durable state
/// is the SQL writes.
/// How many photos between mid-run groupings of faces into people.
const REGROUP_EVERY_PHOTOS: usize = 200;

fn was_cancelled_now(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

/// Run the calling thread below normal priority: background face work
/// yields to the interface and to photo loading.
fn lower_thread_priority() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(thread: isize, priority: i32) -> i32;
        }
        const THREAD_PRIORITY_LOWEST: i32 = -2;
        // SAFETY: changes only the calling thread's scheduling priority.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
    }
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn nice(inc: i32) -> i32;
        }
        // On Linux, nice() applies to the calling thread only.
        // SAFETY: adjusts only this thread's niceness.
        unsafe {
            nice(10);
        }
    }
}

fn flush_result_chunk(
    db: &Database,
    faces_dir: &Path,
    chunk: &[PhotoFaceResult],
    was_cancelled: bool,
    chunks_flushed: &AtomicUsize,
    clustering_threshold: f32,
    resolver_weights: crate::ml::ResolverWeights,
) -> Result<(usize, usize), String> {
    let mut faces_added = 0usize;
    let mut photos_added = 0usize;
    let after_id: i64 = db
        .conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM faces", [], |row| {
            row.get(0)
        })
        .map_err(|e| format!("Read face cursor: {e}"))?;
    // Crop encoding/writes happen after commit, outside SQLite's write lock.
    let mut crops = Vec::new();

    let tx = db
        .conn
        .unchecked_transaction()
        .map_err(|e| format!("Failed to begin chunk transaction: {}", e))?;

    for result in chunk {
        let rescan: i64 = tx
            .query_row(
                "SELECT face_rescan * faces_processed FROM photos WHERE id = ?1",
                [result.photo_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if rescan > 0 {
            if result.had_error && result.faces.is_empty() {
                // Couldn't look again: the faces found before stay as they
                // are, and it is tried as often as a new photo.
                if !was_cancelled {
                    let _ = tx.execute(
                        "UPDATE photos
                            SET face_attempts = face_attempts + 1,
                                face_rescan = CASE WHEN face_attempts + 1 >= ?2
                                                   THEN 0 ELSE face_rescan END
                          WHERE id = ?1",
                        rusqlite::params![result.photo_id, MAX_FACE_ATTEMPTS],
                    );
                    photos_added += 1;
                }
                continue;
            }
            match rescan_photo_faces(&tx, result, rescan == FILE_CHANGED) {
                Ok((updated, added)) => {
                    crops.extend(updated);
                    faces_added += added.len();
                    crops.extend(added);
                }
                Err(e) => {
                    tracing::warn!("Failed to update faces of photo {}: {e}", result.photo_id)
                }
            }
            let _ = tx.execute(
                "UPDATE photos SET face_rescan = 0, brightness = ?2 WHERE id = ?1",
                rusqlite::params![result.photo_id, result.brightness],
            );
            photos_added += 1;
            continue;
        }
        if result.had_error && result.faces.is_empty() {
            // Count the failure, and give up (mark processed) only after
            // MAX_FACE_ATTEMPTS runs, so a transient problem — drive
            // unplugged, decoder missing — is retried rather than recorded
            // as "no faces". Cancelled runs leave the photo queued as is.
            if !was_cancelled {
                let _ = tx.execute(
                    "UPDATE photos
                        SET face_attempts = face_attempts + 1,
                            faces_processed = (face_attempts + 1 >= ?2)
                      WHERE id = ?1",
                    rusqlite::params![result.photo_id, MAX_FACE_ATTEMPTS],
                );
                photos_added += 1;
            }
            continue;
        }

        let _ = tx.execute(
            "DELETE FROM photo_inferred_identities WHERE photo_id = ?1",
            rusqlite::params![result.photo_id],
        );

        for face in &result.faces {
            match tx.execute(
                r#"
                INSERT INTO faces (
                    photo_id,
                    bbox_x, bbox_y, bbox_width, bbox_height,
                    confidence, embedding, sharpness, quality
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                "#,
                rusqlite::params![
                    result.photo_id,
                    face.bbox_normalized.0,
                    face.bbox_normalized.1,
                    face.bbox_normalized.2,
                    face.bbox_normalized.3,
                    face.confidence,
                    face.embedding.to_bytes(),
                    face.sharpness,
                    face.quality,
                ],
            ) {
                Ok(_) => {
                    let face_id = tx.last_insert_rowid();
                    crops.push((face_id, &face.aligned_face));
                    faces_added += 1;
                }
                Err(e) => {
                    tracing::warn!("Failed to insert face: {}", e);
                }
            }
        }

        // Persist brightness alongside the processed flag so future
        // runs and propagation lookups can read it from SQL instead of
        // re-decoding the JPEG to compute luma again.
        let _ = tx.execute(
            "UPDATE photos SET faces_processed = TRUE, face_rescan = 0, brightness = ?2 WHERE id = ?1",
            rusqlite::params![result.photo_id, result.brightness],
        );
        photos_added += 1;
    }

    tx.commit()
        .map_err(|e| format!("Failed to commit chunk: {}", e))?;

    for (face_id, crop) in crops {
        let crop_path = faces_dir.join(format!("{face_id}.jpg"));
        if let Err(e) = FaceProcessor::save_face_crop(crop, &crop_path) {
            tracing::warn!("Failed to save face crop {}: {}", face_id, e);
        }
    }
    // Publish the committed batch before potentially expensive identity assignment.
    chunks_flushed.fetch_add(1, Ordering::Relaxed);

    // Per-chunk Stage A: assign HIGH-band gallery matches now so the
    // user sees faces appear in People mid-run for everyone they've
    // already named (or who survived a previous run). New people are
    // still introduced at the end-of-pipeline clustering pass.
    let face_repo = FaceRepo::new(&db.conn);
    if let Err(e) = FaceProcessor::stream_assign_existing_clusters(
        &face_repo,
        after_id,
        clustering_threshold,
        resolver_weights,
    ) {
        tracing::debug!("Per-chunk Stage A skipped: {}", e);
    }

    Ok((faces_added, photos_added))
}

/// A face found again by a newer detector counts as the same face when its
/// box overlaps the old one this much.
const RESCAN_SAME_FACE_IOU: f32 = 0.4;

/// `photos.face_rescan` and `faces.realign`: the photo's file changed.
const FILE_CHANGED: i64 = 2;

/// In a photo whose file changed, a face this like an old one is that face
/// wherever it is now: the photo may have been cropped or turned.
const SAME_FACE_MOVED: f32 = 0.6;

/// And one still in its place is the same face if at least this like it.
const SAME_FACE_IN_PLACE: f32 = 0.3;

/// Look again at a photo whose faces an older detector found, or whose file
/// `changed` since. A face found
/// again keeps its row — its person, name and every decision about it —
/// and only gets the better reading (embedding, quality, sharpness, crop);
/// one the user said is not a face is left alone. Faces found for the first
/// time are added. Faces not found again stay as they were.
/// Returns the crops to write: (updated, added).
#[allow(clippy::type_complexity)]
fn rescan_photo_faces<'a>(
    tx: &rusqlite::Transaction<'_>,
    result: &'a PhotoFaceResult,
    changed: bool,
) -> rusqlite::Result<(
    Vec<(i64, &'a image::RgbImage)>,
    Vec<(i64, &'a image::RgbImage)>,
)> {
    // The old reading, where it compares with the new ones.
    type Old = (i64, (f32, f32, f32, f32), i64, Option<FaceEmbedding>);
    let old: Vec<Old> = {
        let mut stmt = tx.prepare(
            "SELECT id, bbox_x, bbox_y, bbox_width, bbox_height, COALESCE(user_confirmed, 0),
                    embedding, realign
               FROM faces WHERE photo_id = ?1",
        )?;
        let rows = stmt.query_map([result.photo_id], |r| {
            Ok((
                r.get(0)?,
                (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?),
                r.get(5)?,
                (changed && r.get::<_, i64>(7)? != 1)
                    .then(|| r.get::<_, Vec<u8>>(6))
                    .transpose()?
                    .and_then(|b| FaceEmbedding::from_bytes(&b)),
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // Best overlaps first, each old and new face used once.
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for (ni, face) in result.faces.iter().enumerate() {
        for (oi, (_, bbox, _, reading)) in old.iter().enumerate() {
            let o = manual::iou(face.bbox_normalized, *bbox);
            let in_place = o >= RESCAN_SAME_FACE_IOU;
            let (same, score) = match reading {
                Some(reading) => {
                    let like = face.embedding.cosine_similarity(reading);
                    let least = if in_place {
                        SAME_FACE_IN_PLACE
                    } else {
                        SAME_FACE_MOVED
                    };
                    (like >= least, o + like)
                }
                None => (in_place, o),
            };
            if same {
                pairs.push((score, ni, oi));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut new_used = vec![false; result.faces.len()];
    let mut old_used = vec![false; old.len()];
    let mut updated = Vec::new();
    for (_, ni, oi) in pairs {
        if new_used[ni] || old_used[oi] {
            continue;
        }
        new_used[ni] = true;
        old_used[oi] = true;
        let (id, _, decision, _) = old[oi];
        let face = &result.faces[ni];
        if changed {
            let (x, y, w, h) = face.bbox_normalized;
            tx.execute(
                "UPDATE faces SET bbox_x = ?2, bbox_y = ?3, bbox_width = ?4, bbox_height = ?5,
                        realign = 0
                  WHERE id = ?1",
                rusqlite::params![id, x, y, w, h],
            )?;
        }
        if decision < 0 {
            continue;
        }
        let bytes = face.embedding.to_bytes();
        tx.execute(
            "UPDATE faces SET embedding = ?2, confidence = ?3, sharpness = ?4, quality = ?5
              WHERE id = ?1",
            rusqlite::params![id, bytes, face.confidence, face.sharpness, face.quality],
        )?;
        tx.execute(
            "UPDATE person_gallery_embeddings SET embedding = ?2 WHERE face_id = ?1",
            rusqlite::params![id, bytes],
        )?;
        updated.push((id, &face.aligned_face));
    }
    // An old face the detector didn't find again keeps its old embedding,
    // which doesn't compare with the new ones: find it again in its own box
    // later (`realign_faces`), instead of letting it pull unlike faces
    // together. In a changed photo it may also be gone: `realign_faces`
    // finds that out the same way.
    for (oi, (id, _, decision, reading)) in old.iter().enumerate() {
        if !old_used[oi] && (*decision >= 0 || changed) {
            let why = if reading.is_some() { FILE_CHANGED } else { 1 };
            tx.execute(
                "UPDATE faces SET realign = ?2 WHERE id = ?1",
                rusqlite::params![id, why],
            )?;
        }
    }
    let mut added = Vec::new();
    for (ni, face) in result.faces.iter().enumerate() {
        if new_used[ni] {
            continue;
        }
        tx.execute(
            "INSERT INTO faces (
                photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                confidence, embedding, sharpness, quality
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                result.photo_id,
                face.bbox_normalized.0,
                face.bbox_normalized.1,
                face.bbox_normalized.2,
                face.bbox_normalized.3,
                face.confidence,
                face.embedding.to_bytes(),
                face.sharpness,
                face.quality,
            ],
        )?;
        added.push((tx.last_insert_rowid(), &face.aligned_face));
    }
    Ok((updated, added))
}

mod clustering;
mod manual;
pub mod regroup;

pub use manual::{iou, ManualFace, ManualFaceError, SoftCrop};

/// Bound aggregate CPU use, not just the threads inside each inference session.
///
/// Returns `(workers, intra_threads_per_worker, aggregate_thread_budget)`.
///
/// Face processing must never take the whole machine. It runs in the
/// background while the user is browsing, so the invariant that matters is
/// `workers * intra <= budget` with the budget strictly below the CPU count —
/// leaving real capacity for the webview, the async runtime and SQLite.
///
/// History worth not repeating: an earlier revision computed
/// `budget = 0.75 * logical` then `intra = budget / workers`, which floored
/// `intra` to 1 on everything up to ~10 CPUs (8 workers x 1 thread on a
/// 16-core box). A later fix "corrected" that by granting small machines 100%
/// of their cores, which on the 2-core/4-thread laptop this project is tested
/// on handed face processing all four threads and froze the UI. Both extremes
/// are wrong: the budget must scale with the machine AND always leave headroom.
fn background_face_budget(logical_cpus: usize) -> (usize, usize, usize) {
    let logical = logical_cpus.max(1);
    // Reserve at least one thread for the rest of the app, then take 3/4 of
    // what remains. On 4 CPUs -> 2 (leaves 2 for the UI). On 16 -> 11. On 1 ->
    // 1, because with a single CPU there is nothing to reserve.
    let budget = if logical <= 1 {
        1
    } else {
        (((logical - 1) as f64) * 0.75).floor().max(1.0) as usize
    };
    let workers = budget.clamp(1, 8);
    let intra = (budget / workers).max(1);
    (workers, intra, budget)
}

#[cfg(test)]
mod background_budget_tests {
    use super::background_face_budget;
    #[test]
    fn reserves_capacity_on_low_end_and_large_machines() {
        for cores in [1, 2, 4, 7, 8, 12, 16, 64] {
            let (w, t, b) = background_face_budget(cores);
            assert!(w * t <= b, "workers*intra must fit the budget");
            assert!(w >= 1);
            assert!(t >= 1);
        }
    }

    /// Every machine must keep real capacity for the UI.
    ///
    /// Two past regressions are pinned here: `intra_threads` collapsing to 1 on
    /// ordinary machines (so sessions were effectively single-threaded), and a
    /// later "fix" that granted small machines every core (so on the 2-core /
    /// 4-thread laptop this is developed on, face processing took all four
    /// threads and the UI froze).
    #[test]
    fn budget_always_leaves_headroom_and_never_collapses_to_one_thread() {
        for cores in 1..=64usize {
            let (workers, intra, budget) = background_face_budget(cores);
            assert!(workers >= 1 && intra >= 1, "{cores}: {workers}x{intra}");
            assert!(
                workers * intra <= budget,
                "{cores}: {workers}x{intra} exceeds budget {budget}"
            );
            assert!(
                budget <= cores,
                "{cores}: budget {budget} exceeds the CPU count"
            );
            if cores > 1 {
                assert!(
                    budget < cores,
                    "{cores}: budget {budget} consumes every CPU; the UI needs one"
                );
            }
        }

        // The development machine: 2 cores / 4 threads. Half the machine, so
        // the webview and async runtime keep two threads.
        assert_eq!(background_face_budget(4), (2, 1, 2));
        // A single CPU has nothing to reserve.
        assert_eq!(background_face_budget(1), (1, 1, 1));
        // Roomier machines stay well under their ceiling.
        assert_eq!(background_face_budget(8), (5, 1, 5));
        assert_eq!(background_face_budget(16), (8, 1, 11));
        // Large machines must not come back single-threaded per session.
        let (w24, t24, b24) = background_face_budget(24);
        assert_eq!(b24, 17);
        assert_eq!(
            (w24, t24),
            (8, 2),
            "24-core sessions must not be single-threaded"
        );
        assert_eq!(background_face_budget(64), (8, 5, 47));
    }
}

#[cfg(test)]
mod rescan_tests {
    use super::*;

    fn face(bbox: (f32, f32, f32, f32), first: f32) -> FaceInsert {
        let mut v = vec![0.0f32; 512];
        v[0] = first;
        v[1] = 1.0;
        FaceInsert {
            bbox_normalized: bbox,
            confidence: 0.9,
            sharpness: 200.0,
            quality: Some(23.0),
            embedding: FaceEmbedding::new(ndarray::Array1::from_vec(v)),
            aligned_face: image::RgbImage::new(112, 112),
        }
    }

    #[test]
    fn rescan_keeps_people_and_decisions_and_adds_missed_faces() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_for_drive(dir.path()).unwrap();
        crate::db::create_schema(&db.conn).unwrap();
        let old = face((0.0, 0.0, 0.0, 0.0), 0.0).embedding.to_bytes();
        db.conn
            .execute_batch(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, faces_processed, face_rescan)
                 VALUES (1, 'a.jpg', 'a.jpg', 'h', 1, 1, 1);
                 INSERT INTO face_clusters (id, name, face_count, photo_count) VALUES (7, 'Amma', 1, 1);",
            )
            .unwrap();
        for (id, x, cluster, decision) in [
            (10, 0.1f32, Some(7i64), 1i64),
            (11, 0.6, None, -1),
            (12, 0.8, Some(7), 0),
        ] {
            db.conn
                .execute(
                    "INSERT INTO faces (id, photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                        confidence, embedding, cluster_id, user_confirmed)
                     VALUES (?1, 1, ?2, 0.1, 0.2, 0.2, 0.8, ?3, ?4, ?5)",
                    rusqlite::params![id, x, old, cluster, decision],
                )
                .unwrap();
        }
        db.conn
            .execute(
                "INSERT INTO person_gallery_embeddings (cluster_id, face_id, embedding, quality_score, source)
                 VALUES (7, 10, ?1, 1.0, 'user_confirmed')",
                [&old],
            )
            .unwrap();

        let result = PhotoFaceResult {
            photo_id: 1,
            file_path: "a.jpg".into(),
            faces: vec![
                face((0.11, 0.1, 0.2, 0.2), 0.5),   // Amma's face, found again
                face((0.61, 0.1, 0.2, 0.2), 0.5),   // the "not a face"
                face((0.35, 0.6, 0.15, 0.15), 0.5), // missed before
            ],
            taken_ts: None,
            brightness: 0.5,
            had_error: false,
        };
        let tx = db.conn.unchecked_transaction().unwrap();
        let (updated, added) = rescan_photo_faces(&tx, &result, false).unwrap();
        tx.commit().unwrap();
        assert_eq!(updated.iter().map(|u| u.0).collect::<Vec<_>>(), vec![10]);
        assert_eq!(added.len(), 1);
        // Not found again: flagged to be found in its own box later, not
        // left with an embedding that doesn't compare with the new ones.
        let realign = |id: i64| -> i64 {
            db.conn
                .query_row("SELECT realign FROM faces WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        assert_eq!((realign(10), realign(11), realign(12)), (0, 0, 1));

        let new = result.faces[0].embedding.to_bytes();
        let (cluster, decision, emb, quality): (Option<i64>, i64, Vec<u8>, Option<f64>) = db
            .conn
            .query_row(
                "SELECT cluster_id, user_confirmed, embedding, quality FROM faces WHERE id = 10",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!((cluster, decision, quality), (Some(7), 1, Some(23.0)));
        assert_eq!(emb, new);
        let gallery: Vec<u8> = db
            .conn
            .query_row(
                "SELECT embedding FROM person_gallery_embeddings WHERE face_id = 10",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(gallery, new);
        let rejected: (i64, Vec<u8>) = db
            .conn
            .query_row(
                "SELECT user_confirmed, embedding FROM faces WHERE id = 11",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(rejected, (-1, old));
        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM faces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 4, "nothing taken away, one added");
    }

    #[test]
    fn a_changed_photo_keeps_its_faces_wherever_they_moved() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_for_drive(dir.path()).unwrap();
        crate::db::create_schema(&db.conn).unwrap();
        // Someone each: alike only to themselves.
        let who = |n: usize, bbox| {
            let mut v = vec![0.0f32; 512];
            v[n] = 1.0;
            FaceInsert {
                embedding: FaceEmbedding::new(ndarray::Array1::from_vec(v)),
                ..face(bbox, 0.0)
            }
        };
        let at = |x: f32| (x, 0.1, 0.2, 0.2);
        db.conn
            .execute_batch(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size)
                 VALUES (1, 'a.jpg', 'a.jpg', 'h', 1);
                 INSERT INTO face_clusters (id, name) VALUES (7, 'A'), (8, 'B');",
            )
            .unwrap();
        for (id, n, x, cluster, decision) in [
            (10i64, 1, 0.1f32, Some(7i64), 1i64),
            (11, 2, 0.4, None, -1),
            (12, 3, 0.7, Some(8), 1),
        ] {
            db.conn
                .execute(
                    "INSERT INTO faces (id, photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                        confidence, embedding, cluster_id, user_confirmed)
                     VALUES (?1, 1, ?2, 0.1, 0.2, 0.2, 0.8, ?3, ?4, ?5)",
                    rusqlite::params![id, x, who(n, at(x)).embedding.to_bytes(), cluster, decision],
                )
                .unwrap();
        }
        // Cropped: A is now where the "not a face" was, which moved too; a
        // stranger is where A was; B is not seen.
        let result = PhotoFaceResult {
            photo_id: 1,
            file_path: "a.jpg".into(),
            faces: vec![who(1, at(0.4)), who(2, at(0.75)), who(9, at(0.1))],
            taken_ts: None,
            brightness: 0.5,
            had_error: false,
        };
        let tx = db.conn.unchecked_transaction().unwrap();
        let (updated, added) = rescan_photo_faces(&tx, &result, true).unwrap();
        tx.commit().unwrap();
        assert_eq!(updated.iter().map(|u| u.0).collect::<Vec<_>>(), vec![10]);
        assert_eq!(added.len(), 1, "the stranger is new, not A");
        let row = |id: i64| -> (Option<i64>, i64, f32, i64) {
            db.conn
                .query_row(
                    "SELECT cluster_id, user_confirmed, bbox_x, realign FROM faces WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap()
        };
        assert_eq!(row(10), (Some(7), 1, 0.4, 0));
        assert_eq!(row(11), (None, -1, 0.75, 0));
        assert_eq!(row(12), (Some(8), 1, 0.7, FILE_CHANGED), "looked for next");
        assert_eq!(row(added[0].0).0, None);
    }
}
