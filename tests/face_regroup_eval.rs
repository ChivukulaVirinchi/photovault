//! Replays a real library's faces through grouping, 200 photos at a time as
//! a scan does, and reports how well people came together. Run against a
//! copy of a library's database (it rewrites the face groups):
//!
//! ```text
//! SMRITI_FACE_EVAL_DB=path/to/copy.db cargo test --test face_regroup_eval -- --ignored --nocapture
//! ```
//!
//! Optional: SMRITI_FACE_EVAL_THRESHOLDS=0.30,0.45 and
//! SMRITI_FACE_EVAL_OUT=dir (writes face_id,group per threshold as CSV), and
//! SMRITI_FACE_EVAL_CROPS=the library's faces folder, to measure sharpness for
//! faces found before it was stored.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};
use smriti::db::FaceRepo;
use smriti::ml::{FaceEmbedding, ResolverWeights};
use smriti::services::face_processor::FaceProcessor;

struct Face {
    id: i64,
    photo_id: i64,
    bbox: [f64; 4],
    embedding: Vec<u8>,
    confidence: Option<f64>,
    sharpness: Option<f64>,
}

fn load(conn: &Connection) -> Vec<Face> {
    let mut stmt = conn
        .prepare(
            "SELECT f.id, f.photo_id, f.bbox_x, f.bbox_y, f.bbox_width, f.bbox_height,
                    f.embedding, f.confidence, f.sharpness
             FROM faces f JOIN photos p ON p.id = f.photo_id
             WHERE f.embedding IS NOT NULL AND f.user_confirmed >= 0
             ORDER BY p.date_taken, f.photo_id, f.id",
        )
        .unwrap();
    stmt.query_map([], |r| {
        Ok(Face {
            id: r.get(0)?,
            photo_id: r.get(1)?,
            bbox: [r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?],
            embedding: r.get(6)?,
            confidence: r.get(7)?,
            sharpness: r.get(8)?,
        })
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn reset(conn: &Connection) {
    conn.execute_batch(
        "DELETE FROM faces;
         DELETE FROM face_clusters;
         DELETE FROM photo_inferred_identities;
         DELETE FROM person_gallery_embeddings;
         DELETE FROM cluster_cannot_merge;
         DELETE FROM face_review_queue;
         DELETE FROM face_negatives;",
    )
    .unwrap();
}

fn centroid(embs: &[&FaceEmbedding]) -> FaceEmbedding {
    let mut v = embs[0].vector.clone();
    for e in &embs[1..] {
        v += &e.vector;
    }
    let norm = v.dot(&v).sqrt().max(1e-6);
    FaceEmbedding { vector: v / norm }
}

#[test]
#[ignore = "needs a copy of a real library: set SMRITI_FACE_EVAL_DB"]
fn regroup_a_real_library() {
    let Ok(path) = std::env::var("SMRITI_FACE_EVAL_DB") else {
        eprintln!("SMRITI_FACE_EVAL_DB not set");
        return;
    };
    let thresholds: Vec<f32> = std::env::var("SMRITI_FACE_EVAL_THRESHOLDS")
        .unwrap_or_else(|_| "0.30,0.45".into())
        .split(',')
        .map(|s| s.trim().parse().unwrap())
        .collect();
    let out_dir = std::env::var("SMRITI_FACE_EVAL_OUT").ok();
    let conn = Connection::open(&path).unwrap();
    let has_sharpness = conn
        .prepare("SELECT 1 FROM pragma_table_info('faces') WHERE name = 'sharpness'")
        .unwrap()
        .exists([])
        .unwrap();
    if !has_sharpness {
        conn.execute_batch("ALTER TABLE faces ADD COLUMN sharpness REAL")
            .unwrap();
    }
    if let Ok(crops) = std::env::var("SMRITI_FACE_EVAL_CROPS") {
        let n = smriti::services::face_processor::regroup::backfill_sharpness(
            &conn,
            std::path::Path::new(&crops),
        )
        .unwrap();
        eprintln!("measured sharpness for {n} faces");
    }
    let faces = load(&conn);
    let embedding_of: HashMap<i64, FaceEmbedding> = faces
        .iter()
        .filter_map(|f| FaceEmbedding::from_bytes(&f.embedding).map(|e| (f.id, e)))
        .collect();
    let photo_of: HashMap<i64, i64> = faces.iter().map(|f| (f.id, f.photo_id)).collect();
    eprintln!(
        "{} faces in {} photos",
        faces.len(),
        photo_of.values().collect::<HashSet<_>>().len()
    );

    for threshold in thresholds {
        reset(&conn);
        let repo = FaceRepo::new(&conn);
        let started = std::time::Instant::now();
        let mut photos_in_batch = HashSet::new();
        let mut i = 0;
        while i < faces.len() {
            let f = &faces[i];
            if !photos_in_batch.contains(&f.photo_id) && photos_in_batch.len() == 200 {
                FaceProcessor::run_clustering(&repo, threshold, ResolverWeights::default())
                    .unwrap();
                photos_in_batch.clear();
            }
            photos_in_batch.insert(f.photo_id);
            conn.execute(
                "INSERT INTO faces (id, photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                    embedding, confidence, sharpness, user_confirmed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)",
                params![
                    f.id,
                    f.photo_id,
                    f.bbox[0],
                    f.bbox[1],
                    f.bbox[2],
                    f.bbox[3],
                    f.embedding,
                    f.confidence,
                    f.sharpness
                ],
            )
            .unwrap();
            i += 1;
        }
        FaceProcessor::run_clustering(&repo, threshold, ResolverWeights::default()).unwrap();
        let took = started.elapsed();

        let mut groups: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut stmt = conn
            .prepare("SELECT id, cluster_id FROM faces WHERE cluster_id IS NOT NULL")
            .unwrap();
        for row in stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
        {
            let (face, group) = row.unwrap();
            groups.entry(group).or_default().push(face);
        }
        let mut sizes: Vec<usize> = groups.values().map(Vec::len).collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        let in_5_plus: usize = sizes.iter().filter(|s| **s >= 5).sum();

        // Each group's centre, and how far its members stray from it.
        let centres: HashMap<i64, FaceEmbedding> = groups
            .iter()
            .map(|(g, ids)| {
                let embs: Vec<&FaceEmbedding> = ids.iter().map(|id| &embedding_of[id]).collect();
                (*g, centroid(&embs))
            })
            .collect();
        let strays = groups
            .iter()
            .filter(|(_, ids)| ids.len() >= 3)
            .flat_map(|(g, ids)| ids.iter().map(move |id| (g, id)))
            .filter(|(g, id)| embedding_of[id].cosine_similarity(&centres[g]) < 0.30)
            .count();

        // Likely the same person split in two: centres this alike and no
        // photo in common.
        let photos: HashMap<i64, HashSet<i64>> = groups
            .iter()
            .map(|(g, ids)| (*g, ids.iter().map(|id| photo_of[id]).collect()))
            .collect();
        let ids: Vec<i64> = groups.keys().copied().collect();
        let mut split_faces = 0;
        for &g in &ids {
            let bigger_twin = ids.iter().any(|&h| {
                h != g
                    && groups[&h].len() > groups[&g].len()
                    && photos[&g].is_disjoint(&photos[&h])
                    && centres[&g].cosine_similarity(&centres[&h]) >= 0.60
            });
            if bigger_twin {
                split_faces += groups[&g].len();
            }
        }

        eprintln!(
            "threshold {threshold:.2}: {} groups in {:.1}s | largest {:?} | singletons {} pairs {} | faces in groups of 5+: {} of {} | faces in a likely split: {} | strays: {}",
            sizes.len(),
            took.as_secs_f32(),
            &sizes[..sizes.len().min(12)],
            sizes.iter().filter(|s| **s == 1).count(),
            sizes.iter().filter(|s| **s == 2).count(),
            in_5_plus,
            faces.len(),
            split_faces,
            strays,
        );
        if let Some(dir) = &out_dir {
            let mut csv = String::from("face_id,group\n");
            for (g, members) in &groups {
                for f in members {
                    csv.push_str(&format!("{f},{g}\n"));
                }
            }
            std::fs::write(format!("{dir}/groups_{threshold:.2}.csv"), csv).unwrap();
        }
    }
}
