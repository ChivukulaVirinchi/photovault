//! A face the user marks by hand, for one the detector missed.
//!
//! Most missed faces are not invisible to the detector: they are small,
//! turned or dim, and either scored under the threshold or were dropped by
//! the quality gates. So instead of trusting the drawn box as is, the
//! detector runs again on just that part of the photo, at a low threshold
//! and without the gates, and the face it finds there supplies the eye,
//! nose and mouth points that alignment needs. The embedding then matches
//! every other face's, so the face counts for its person like a detected
//! one. When the detector sees no face at all in the box, nothing is added:
//! an embedding from a guessed alignment would teach the person's gallery
//! the wrong face.

use std::path::Path;

use image::DynamicImage;
use rusqlite::{params, Connection};

use super::FaceProcessor;
use crate::ml::{EmbedderConfig, FaceDetector, FaceEmbedder, FaceEmbedding, OnnxRuntime};

/// Detection score accepted inside a box the user drew. Far below the
/// library-wide threshold: the user has already said a face is there.
const MANUAL_MIN_SCORE: f32 = 0.15;

/// How far the region searched reaches past the drawn box, as a share of
/// its size on each side. Detectors need some context around a face.
const CONTEXT: f32 = 0.5;

/// Why a drawn face could not be added.
#[derive(Debug)]
pub enum ManualFaceError {
    /// The detector found no face inside the box.
    NoFace,
    /// Face models or the runtime are not installed.
    Unavailable(String),
    /// The photo could not be read.
    Image(String),
}

impl std::fmt::Display for ManualFaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFace => write!(f, "no face found in that area"),
            Self::Unavailable(why) | Self::Image(why) => write!(f, "{why}"),
        }
    }
}

/// A face found where the user pointed, ready to store.
pub struct ManualFace {
    /// Normalised (x, y, width, height) in display orientation.
    pub bbox: (f32, f32, f32, f32),
    pub confidence: f32,
    pub embedding: FaceEmbedding,
    pub aligned: image::RgbImage,
}

impl FaceProcessor {
    /// Find the face inside `drawn` (normalised, display orientation) in the
    /// photo at `photo_path`, and embed it. Touches no database, so callers
    /// can run it without holding the library lock.
    pub fn find_manual_face(
        photo_path: &Path,
        orientation: i32,
        drawn: (f32, f32, f32, f32),
        model_dir: &Path,
    ) -> Result<ManualFace, ManualFaceError> {
        let image =
            crate::services::image_io::open_image(photo_path).map_err(ManualFaceError::Image)?;
        let image = crate::services::image_utils::apply_exif_orientation(image, orientation);
        let (detector, embedder) = load_models(model_dir)?;
        find_in(&image, drawn, detector, embedder)
    }

    /// Store a face found by [`FaceProcessor::find_manual_face`], unassigned,
    /// and save its crop. Returns the new face's id.
    pub fn insert_manual_face(
        conn: &Connection,
        drive_path: &Path,
        photo_id: i64,
        face: &ManualFace,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height, confidence, embedding)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                photo_id,
                face.bbox.0,
                face.bbox.1,
                face.bbox.2,
                face.bbox.3,
                face.confidence,
                face.embedding.to_bytes(),
            ],
        )?;
        let face_id = conn.last_insert_rowid();
        let dir = Self::faces_dir(drive_path);
        let saved = std::fs::create_dir_all(&dir)
            .map_err(|e| e.to_string())
            .and_then(|_| {
                Self::save_face_crop(&face.aligned, &dir.join(format!("{face_id}.jpg")))
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = saved {
            tracing::warn!("Failed to save face crop {face_id}: {e}");
        }
        Ok(face_id)
    }
}

fn unavailable(what: &str) -> ManualFaceError {
    ManualFaceError::Unavailable(format!(
        "{what}. Enable face recognition in People or Settings."
    ))
}

fn load_detector(model_dir: &Path) -> Result<(OnnxRuntime, FaceDetector), ManualFaceError> {
    let runtime = OnnxRuntime::init().map_err(|_| unavailable("Face recognition isn't set up"))?;
    let detector_path = model_dir.join("scrfd_10g_bnkps.onnx");
    if !detector_path.exists() {
        return Err(unavailable("The face detection model is missing"));
    }
    let detector = FaceDetector::new_with_threads(&runtime, &detector_path, 2)
        .map_err(|_| unavailable("The face detection model could not load"))?
        .with_confidence_threshold(MANUAL_MIN_SCORE);
    Ok((runtime, detector))
}

fn load_models(model_dir: &Path) -> Result<(FaceDetector, FaceEmbedder), ManualFaceError> {
    let (runtime, detector) = load_detector(model_dir)?;
    let cfg = crate::config::AppConfig::load();
    let embedder = FaceEmbedder::from_config(
        &runtime,
        &EmbedderConfig {
            model_path: model_dir.join(&cfg.face_embedder_model),
            gpu_bridge_url: cfg
                .face_gpu_bridge_enabled
                .then(|| cfg.face_gpu_bridge_url.clone())
                .flatten(),
            expected_model: cfg.face_embedder_model.clone(),
            intra_threads: 2,
        },
    )
    .map_err(|_| unavailable("The face recognition model could not load"))?;
    Ok((detector, embedder))
}

/// A face found again in a photo.
struct Located {
    /// Lined up at 112 px.
    aligned: image::RgbImage,
    /// Normalised (x, y, width, height).
    bbox: (f32, f32, f32, f32),
    confidence: f32,
}

/// The face whose centre lies in `area` (normalised), lined up at 112 px,
/// with its normalised box and detection score.
fn locate(
    image: &DynamicImage,
    area: (f32, f32, f32, f32),
    detector: &mut FaceDetector,
) -> Option<Located> {
    let (w, h) = (image.width() as f32, image.height() as f32);
    let area_px = (area.0 * w, area.1 * h, area.2 * w, area.3 * h);
    let (x0, y0, x1, y1) = search_region(area_px, w, h);
    if x1 <= x0 + 8 || y1 <= y0 + 8 {
        return None;
    }
    let crop = image.crop_imm(x0, y0, x1 - x0, y1 - y0);
    let (ox, oy) = (x0 as f32, y0 as f32);
    let local = (area_px.0 - ox, area_px.1 - oy, area_px.2, area_px.3);

    let found = detector
        .detect(&crop)
        .into_iter()
        .filter(|f| center_inside(f.bbox, local))
        .max_by(|a, b| iou(a.bbox, local).total_cmp(&iou(b.bbox, local)))?;

    let mut landmarks = found.landmarks;
    for point in &mut landmarks {
        point.0 += ox;
        point.1 += oy;
    }
    let aligned = crate::ml::alignment::align_face_112(image, &landmarks)?;
    let (bx, by, bw, bh) = found.bbox;
    let bbox = (
        ((bx + ox) / w).clamp(0.0, 1.0),
        ((by + oy) / h).clamp(0.0, 1.0),
        (bw / w).clamp(0.0, 1.0),
        (bh / h).clamp(0.0, 1.0),
    );
    Some(Located {
        aligned,
        bbox,
        confidence: found.confidence,
    })
}

fn find_in(
    image: &DynamicImage,
    drawn: (f32, f32, f32, f32),
    mut detector: FaceDetector,
    mut embedder: FaceEmbedder,
) -> Result<ManualFace, ManualFaceError> {
    let Located {
        aligned,
        bbox,
        confidence,
    } = locate(image, drawn, &mut detector).ok_or(ManualFaceError::NoFace)?;
    let embedding = embedder.embed(&aligned).ok_or_else(|| {
        ManualFaceError::Unavailable("The face could not be read. Try again.".into())
    })?;
    Ok(ManualFace {
        bbox,
        confidence,
        embedding,
        aligned,
    })
}

/// A face whose saved crop predates full-size crops.
pub struct SoftCrop {
    pub face_id: i64,
    /// Normalised box, display orientation.
    pub bbox: (f32, f32, f32, f32),
}

impl FaceProcessor {
    /// Crops saved before 0.6 are 80 px, too soft to judge a face when
    /// shown large. Re-save them at the full 112 px, lined up the same way
    /// new crops are, from the original photo. Only the picture changes:
    /// the face's embedding and everything decided about it stay. Faces the
    /// detector can't find again keep their old crop. Returns how many were
    /// re-saved.
    pub fn sharpen_crops(
        drive_path: &Path,
        model_dir: &Path,
        photo_path: &Path,
        orientation: i32,
        faces: &[SoftCrop],
    ) -> Result<usize, ManualFaceError> {
        let image =
            crate::services::image_io::open_image(photo_path).map_err(ManualFaceError::Image)?;
        let image = crate::services::image_utils::apply_exif_orientation(image, orientation);
        let (_runtime, mut detector) = load_detector(model_dir)?;
        let dir = Self::faces_dir(drive_path);
        let mut saved = 0;
        for face in faces {
            let Some(Located { aligned, .. }) = locate(&image, face.bbox, &mut detector) else {
                continue;
            };
            if Self::save_face_crop(&aligned, &dir.join(format!("{}.jpg", face.face_id))).is_ok() {
                saved += 1;
            }
        }
        Ok(saved)
    }

    /// Whether a saved face crop is smaller than today's 112 px.
    pub fn crop_is_soft(drive_path: &Path, face_id: i64) -> bool {
        image::image_dimensions(Self::faces_dir(drive_path).join(format!("{face_id}.jpg")))
            .is_ok_and(|(w, _)| w < 112)
    }
}

/// The drawn box grown by [`CONTEXT`] on every side, clamped to the photo,
/// as pixel edges (x0, y0, x1, y1).
fn search_region(drawn: (f32, f32, f32, f32), w: f32, h: f32) -> (u32, u32, u32, u32) {
    let (x, y, bw, bh) = drawn;
    let (mx, my) = (bw * CONTEXT, bh * CONTEXT);
    let x0 = (x - mx).clamp(0.0, w);
    let y0 = (y - my).clamp(0.0, h);
    let x1 = (x + bw + mx).clamp(0.0, w);
    let y1 = (y + bh + my).clamp(0.0, h);
    (x0 as u32, y0 as u32, x1 as u32, y1 as u32)
}

fn center_inside(face: (f32, f32, f32, f32), area: (f32, f32, f32, f32)) -> bool {
    let (cx, cy) = (face.0 + face.2 / 2.0, face.1 + face.3 / 2.0);
    cx >= area.0 && cx <= area.0 + area.2 && cy >= area.1 && cy <= area.1 + area.3
}

/// Intersection over union of two (x, y, width, height) boxes.
pub fn iou(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    let ix = ((a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0)).max(0.0);
    let iy = ((a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1)).max(0.0);
    let inter = ix * iy;
    let union = a.2 * a.3 + b.2 * b.3 - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iou_of_same_box_is_one_and_disjoint_is_zero() {
        let a = (0.1, 0.1, 0.2, 0.2);
        assert!((iou(a, a) - 1.0).abs() < 1e-6);
        assert_eq!(iou(a, (0.5, 0.5, 0.1, 0.1)), 0.0);
    }

    #[test]
    fn search_region_grows_the_box_but_stays_in_the_photo() {
        assert_eq!(
            search_region((100.0, 100.0, 100.0, 100.0), 1000.0, 1000.0),
            (50, 50, 250, 250)
        );
        assert_eq!(
            search_region((0.0, 950.0, 100.0, 50.0), 1000.0, 1000.0),
            (0, 925, 150, 1000)
        );
    }

    #[test]
    fn a_face_counts_only_when_its_centre_is_in_the_drawn_box() {
        let drawn = (10.0, 10.0, 50.0, 50.0);
        assert!(center_inside((20.0, 20.0, 20.0, 20.0), drawn));
        assert!(!center_inside((70.0, 20.0, 20.0, 20.0), drawn));
    }
}
