//! How sharp each photo is, measured once from its thumbnail and kept in
//! `photo_quality`. Memories, covers and collages use it to leave out the
//! shaky, out-of-focus shots every phone collects.
//!
//! Sharpness is the spread of edge strength (Laplacian variance) in the
//! sharpest parts of the photo, so a sharp subject on a soft background
//! still counts as sharp. Misty landscapes and plain walls also score low,
//! which is why only the very lowest scores keep a photo out on their own;
//! above that it's one signal among several (see `collage_picks`).

use std::path::Path;

use image::GrayImage;
use rusqlite::{params, Connection};

use crate::services::cache_location;

/// Below this a photo is out of focus, shaken, or nearly blank.
pub const BLURRY: f32 = 120.0;
/// Below this a photo is soft: usable, but not a first choice.
pub const SOFT: f32 = 500.0;

/// The longest side photos are measured at, so thumbnails of any size give
/// comparable numbers.
const MEASURE_SIDE: u32 = 512;
const GRID: u32 = 4;

/// Edge strength in the two sharpest cells of a 4×4 grid.
pub fn sharpness(img: &GrayImage) -> f32 {
    let (w, h) = img.dimensions();
    if w < GRID * 3 || h < GRID * 3 {
        return 0.0;
    }
    let px = |x: u32, y: u32| img.get_pixel(x, y).0[0] as f32;
    let mut cells = Vec::with_capacity((GRID * GRID) as usize);
    for gy in 0..GRID {
        for gx in 0..GRID {
            let (x0, x1) = ((gx * w / GRID).max(1), ((gx + 1) * w / GRID).min(w - 1));
            let (y0, y1) = ((gy * h / GRID).max(1), ((gy + 1) * h / GRID).min(h - 1));
            let (mut sum, mut sum_sq, mut n) = (0.0f64, 0.0f64, 0usize);
            for y in y0..y1 {
                for x in x0..x1 {
                    let l =
                        4.0 * px(x, y) - px(x - 1, y) - px(x + 1, y) - px(x, y - 1) - px(x, y + 1);
                    sum += l as f64;
                    sum_sq += (l * l) as f64;
                    n += 1;
                }
            }
            if n > 0 {
                let mean = sum / n as f64;
                cells.push((sum_sq / n as f64 - mean * mean) as f32);
            }
        }
    }
    cells.sort_by(|a, b| b.total_cmp(a));
    let top = &cells[..cells.len().min(2)];
    top.iter().sum::<f32>() / top.len().max(1) as f32
}

/// Measure up to `limit` photos that haven't been measured yet and have a
/// thumbnail. Returns how many were measured; 0 means all caught up.
pub fn measure_pending(
    conn: &Connection,
    drive_root: &Path,
    limit: usize,
) -> Result<usize, String> {
    let pending: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.thumbnail_path FROM photos p
                 WHERE p.is_trashed = FALSE AND p.media_type = 'photo'
                   AND p.thumbnail_path IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM photo_quality q WHERE q.photo_id = p.id)
                 ORDER BY p.id LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit as i64], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    let mut measured = 0;
    for (id, thumb) in pending {
        let path = cache_location::resolve(drive_root, Path::new(&thumb));
        // A thumbnail that can't be read yet counts as unmeasured, not blurry.
        let Ok(img) = image::open(&path) else {
            continue;
        };
        let small = fit(&img.to_luma8());
        conn.execute(
            "INSERT OR REPLACE INTO photo_quality (photo_id, sharpness) VALUES (?1, ?2)",
            params![id, sharpness(&small)],
        )
        .map_err(|e| e.to_string())?;
        measured += 1;
    }
    Ok(measured)
}

/// The image scaled so its longest side is [`MEASURE_SIDE`] (never up).
fn fit(img: &GrayImage) -> GrayImage {
    let (w, h) = img.dimensions();
    let long = w.max(h);
    if long <= MEASURE_SIDE {
        return img.clone();
    }
    let scale = MEASURE_SIDE as f32 / long as f32;
    image::imageops::resize(
        img,
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
        image::imageops::FilterType::Triangle,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_image_has_no_sharpness_and_edges_do() {
        let flat = GrayImage::from_pixel(64, 64, image::Luma([128]));
        assert_eq!(sharpness(&flat), 0.0);
        let checker = GrayImage::from_fn(64, 64, |x, y| {
            image::Luma([if (x + y) % 2 == 0 { 0 } else { 255 }])
        });
        assert!(sharpness(&checker) > SOFT);
    }

    #[test]
    fn one_sharp_corner_is_enough() {
        // A sharp subject on a blank background still reads as sharp.
        let img = GrayImage::from_fn(64, 64, |x, y| {
            let edge = x < 16 && y < 16 && (x + y) % 2 == 0;
            image::Luma([if edge { 255 } else { 128 }])
        });
        assert!(sharpness(&img) > SOFT);
    }
}
