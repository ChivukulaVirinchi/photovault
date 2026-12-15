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

/// A face to find again: (photo, its path, orientation, is a video, face,
/// box, its old reading if the photo's file changed).
type Pending = (
    i64,
    String,
    i32,
    bool,
    i64,
    (f32, f32, f32, f32),
    Option<FaceEmbedding>,
);

/// Overlap at which a face found again is the same face as one the
/// re-scan added beside it.
const SAME_FACE_AGAIN: f32 = 0.5;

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

    /// Faces the re-scan didn't find again (`faces.realign`) still carry an
    /// embedding from the old alignment, which doesn't compare with
    /// today's: unlike faces read that way look alike and gather into one
    /// "person". Find each again in its own box, as a hand-drawn face is,
    /// and read it the way every other face is read. Where the re-scan
    /// already added the same face anew, the old one (with whatever the
    /// user decided about it) stays and the new copy goes. A face that
    /// can't be found again is kept but counted as unreadable.
    ///
    /// In a photo whose file changed, what is in the box now may be someone
    /// else, or nothing: a face that isn't there any more goes. Returns how
    /// many were read again.
    pub fn realign_faces(
        conn: &Connection,
        drive_path: &Path,
        faces_dir: &Path,
        model_dir: &Path,
        embedder: &mut crate::ml::LocalEmbedder,
    ) -> rusqlite::Result<usize> {
        let pending: Vec<Pending> = {
            let mut stmt = conn.prepare(
                "SELECT p.id, p.file_path, COALESCE(p.orientation, 1), p.media_type = 'video',
                        f.id, f.bbox_x, f.bbox_y, f.bbox_width, f.bbox_height,
                        CASE f.realign WHEN 2 THEN f.embedding END
                   FROM faces f JOIN photos p ON p.id = f.photo_id
                  WHERE f.realign > 0
                  ORDER BY p.id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                    r.get(4)?,
                    (r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?),
                    r.get::<_, Option<Vec<u8>>>(9)?
                        .and_then(|b| FaceEmbedding::from_bytes(&b)),
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if pending.is_empty() {
            return Ok(0);
        }
        let Ok((_runtime, mut detector)) = load_detector(model_dir) else {
            return Ok(0);
        };
        let dir = faces_dir;
        let mut done = 0;
        let mut i = 0;
        while i < pending.len() {
            let photo = pending[i].0;
            let end = i + pending[i..].iter().take_while(|p| p.0 == photo).count();
            let group = &pending[i..end];
            i = end;
            let (_, relative, orientation, video, ..) = &group[0];
            // Decoded and read before the write lock is taken.
            let image = (!*video)
                .then(|| crate::services::path_util::safe_join_relative(drive_path, relative).ok())
                .flatten()
                .and_then(|path| crate::services::image_io::open_image(&path).ok())
                .map(|img| crate::services::image_utils::apply_exif_orientation(img, *orientation));
            let found: Vec<(i64, &Option<FaceEmbedding>, Option<Located>)> = group
                .iter()
                .map(|(_, _, _, _, id, bbox, before)| {
                    (
                        *id,
                        before,
                        image
                            .as_ref()
                            .and_then(|img| locate(img, *bbox, &mut detector)),
                    )
                })
                .collect();
            let crops: Vec<image::RgbImage> = found
                .iter()
                .filter_map(|(_, _, l)| l.as_ref().map(|l| l.aligned.clone()))
                .collect();
            let mut read = embedder.embed_batch_with_quality(&crops).into_iter();

            let tx = conn.unchecked_transaction()?;
            // Copies of a face, and faces no longer in the photo.
            let mut gone = Vec::new();
            for (id, before, located) in &found {
                let measured = located.as_ref().and_then(|_| read.next().flatten());
                if let Some(before) = before {
                    let missing = match (located, &measured) {
                        (None, _) => image.is_some(),
                        (Some(_), Some((now, _))) => {
                            now.cosine_similarity(before) < super::SAME_FACE_IN_PLACE
                        }
                        (Some(_), None) => false,
                    };
                    if missing {
                        gone.push(*id);
                        continue;
                    }
                    if measured.is_none() {
                        // The photo or the face couldn't be read: no reason
                        // to doubt what was known.
                        tx.execute("UPDATE faces SET realign = 0 WHERE id = ?1", [id])?;
                        continue;
                    }
                }
                let (Some(l), Some((embedding, quality))) = (located, measured) else {
                    // Not found again: keep it, but don't let it vouch for anyone.
                    tx.execute(
                        "UPDATE faces SET realign = 0, quality = 0 WHERE id = ?1",
                        [id],
                    )?;
                    continue;
                };
                let sharpness = FaceProcessor::laplacian_variance(&l.aligned);
                tx.execute(
                    "UPDATE faces SET realign = 0, embedding = ?2, confidence = ?3,
                            sharpness = ?4, quality = ?5,
                            bbox_x = ?6, bbox_y = ?7, bbox_width = ?8, bbox_height = ?9
                      WHERE id = ?1",
                    params![
                        id,
                        embedding.to_bytes(),
                        l.confidence,
                        sharpness,
                        quality,
                        l.bbox.0,
                        l.bbox.1,
                        l.bbox.2,
                        l.bbox.3
                    ],
                )?;
                tx.execute(
                    "UPDATE person_gallery_embeddings SET embedding = ?2 WHERE face_id = ?1",
                    params![id, embedding.to_bytes()],
                )?;
                // The same face, added anew by the re-scan and not decided on.
                let others: Vec<(i64, (f32, f32, f32, f32))> = {
                    let mut stmt = tx.prepare(
                        "SELECT id, bbox_x, bbox_y, bbox_width, bbox_height FROM faces
                          WHERE photo_id = ?1 AND id > ?2 AND realign = 0
                            AND COALESCE(user_confirmed, 0) = 0",
                    )?;
                    let rows = stmt.query_map(params![photo, id], |r| {
                        Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                    })?;
                    rows.collect::<rusqlite::Result<_>>()?
                };
                gone.extend(
                    others
                        .into_iter()
                        .filter(|(_, b)| iou(*b, l.bbox) >= SAME_FACE_AGAIN)
                        .map(|(other, _)| other),
                );
                if Self::save_face_crop(&l.aligned, &dir.join(format!("{id}.jpg"))).is_err() {
                    tracing::debug!("Could not save the crop of face {id}");
                }
                done += 1;
            }
            tx.commit()?;
            let repo = crate::db::face_repo::FaceRepo::new(conn);
            for id in gone {
                repo.delete_face(id)?;
                let _ = std::fs::remove_file(dir.join(format!("{id}.jpg")));
            }
        }
        Ok(done)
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
