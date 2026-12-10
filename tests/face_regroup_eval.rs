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
use smriti::ml::FaceEmbedding;
use smriti::services::face_processor::FaceProcessor;

struct Face {
    id: i64,
    photo_id: i64,
    bbox: [f64; 4],
    embedding: Vec<u8>,
    confidence: Option<f64>,
    sharpness: Option<f64>,
    quality: Option<f64>,
}

fn load(conn: &Connection) -> Vec<Face> {
    let mut stmt = conn
        .prepare(
            "SELECT f.id, f.photo_id, f.bbox_x, f.bbox_y, f.bbox_width, f.bbox_height,
                    f.embedding, f.confidence, f.sharpness, f.quality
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
            quality: r.get(9)?,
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
    let has_quality = conn
        .prepare("SELECT 1 FROM pragma_table_info('faces') WHERE name = 'quality'")
        .unwrap()
        .exists([])
        .unwrap();
    if !has_quality {
        conn.execute_batch("ALTER TABLE faces ADD COLUMN quality REAL")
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
    // The people the user named are the answer key: their faces should end
    // up together, and nobody else's with them.
    let named: HashMap<i64, String> = {
        let mut stmt = conn
            .prepare(
                "SELECT f.id, c.name FROM faces f JOIN face_clusters c ON c.id = f.cluster_id
                 WHERE c.name IS NOT NULL",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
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
                FaceProcessor::run_clustering(&repo, threshold).unwrap();
                photos_in_batch.clear();
            }
            photos_in_batch.insert(f.photo_id);
            conn.execute(
                "INSERT INTO faces (id, photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                    embedding, confidence, sharpness, quality, user_confirmed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
                params![
                    f.id,
                    f.photo_id,
                    f.bbox[0],
                    f.bbox[1],
                    f.bbox[2],
                    f.bbox[3],
                    f.embedding,
                    f.confidence,
                    f.sharpness,
                    f.quality
                ],
            )
            .unwrap();
            i += 1;
        }
        FaceProcessor::run_clustering(&repo, threshold).unwrap();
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
        // Against the answer key: for each named person, the share of their
        // faces in their main group, and faces of other named people in it.
        let group_of: HashMap<i64, i64> = groups
            .iter()
            .flat_map(|(g, ids)| ids.iter().map(move |f| (*f, *g)))
            .collect();
        let mut by_name: HashMap<&str, Vec<i64>> = HashMap::new();
        for (f, n) in &named {
            if embedding_of.contains_key(f) {
                by_name.entry(n.as_str()).or_default().push(*f);
            }
        }
        let mut names: Vec<&str> = by_name.keys().copied().collect();
        names.sort_unstable();
        let (mut together, mut total, mut intruders) = (0usize, 0usize, 0usize);
        let mut per_person = Vec::new();
        for n in names {
            let faces_of = &by_name[n];
            let mut counts: HashMap<i64, usize> = HashMap::new();
            for f in faces_of {
                if let Some(g) = group_of.get(f) {
                    *counts.entry(*g).or_default() += 1;
                }
            }
            let Some((&main, &kept)) = counts.iter().max_by_key(|(g, c)| (**c, -**g)) else {
                continue;
            };
            let others = groups[&main]
                .iter()
                .filter(|f| named.get(f).is_some_and(|m| m != n))
                .count();
            together += kept;
            total += faces_of.len();
            intruders += others;
            per_person.push(format!(
                "{n} {kept}/{}{}",
                faces_of.len(),
                if others > 0 {
                    format!(" +{others} wrong")
                } else {
                    String::new()
                }
            ));
        }
        // Mixed groups: members that sit far from their own group's centre.
        let mixed = groups
            .iter()
            .filter(|(_, ids)| ids.len() >= 3)
            .filter(|(g, ids)| {
                let mean = ids
                    .iter()
                    .map(|f| embedding_of[f].cosine_similarity(&centres[g]))
                    .sum::<f32>()
                    / ids.len() as f32;
                mean < 0.50
            })
            .count();
        eprintln!(
            "    named people: {together} of {total} faces in their main group ({:.1}%), {intruders} faces of another named person inside | mixed groups: {mixed}\n    {}",
            100.0 * together as f32 / total.max(1) as f32,
            per_person.join(" | ")
        );
        // How the user's own corrections carry: name each person's main
        // group, put `m` of their other faces into it by hand (spread over
        // the rest), group again, and see how many of their faces join.
        let simulate: Vec<usize> = std::env::var("SMRITI_FACE_EVAL_SIMULATE")
            .ok()
            .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
            .unwrap_or_default();
        if !simulate.is_empty() {
            let snapshot: Vec<(i64, Option<i64>)> = {
                let mut st = conn.prepare("SELECT id, cluster_id FROM faces").unwrap();
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect()
            };
            for m in simulate {
                // Back to the grouping from scratch, unnamed.
                conn.execute_batch(
                    "UPDATE faces SET user_confirmed = 0; UPDATE face_clusters SET name = NULL;",
                )
                .unwrap();
                for (f, c) in &snapshot {
                    conn.execute(
                        "UPDATE faces SET cluster_id = ?2 WHERE id = ?1",
                        params![f, c],
                    )
                    .unwrap();
                }
                let mut person_cluster: HashMap<&str, i64> = HashMap::new();
                let mut used = HashSet::new();
                let mut names: Vec<&str> = by_name.keys().copied().collect();
                names.sort_unstable_by_key(|n| std::cmp::Reverse(by_name[n].len()));
                for n in &names {
                    let mut counts: HashMap<i64, usize> = HashMap::new();
                    for f in &by_name[n] {
                        if let Some(g) = group_of.get(f) {
                            *counts.entry(*g).or_default() += 1;
                        }
                    }
                    let mut counts: Vec<_> = counts
                        .into_iter()
                        .filter(|(g, _)| !used.contains(g))
                        .collect();
                    counts.sort_by_key(|(g, c)| (std::cmp::Reverse(*c), *g));
                    let Some(&(g, _)) = counts.first() else {
                        continue;
                    };
                    used.insert(g);
                    person_cluster.insert(n, g);
                    conn.execute(
                        "UPDATE face_clusters SET name = ?2 WHERE id = ?1",
                        params![g, n],
                    )
                    .unwrap();
                    let mut outside: Vec<i64> = by_name[n]
                        .iter()
                        .copied()
                        .filter(|f| group_of.get(f) != Some(&g))
                        .collect();
                    outside.sort_unstable();
                    let step = (outside.len() / m.max(1)).max(1);
                    for f in outside.iter().step_by(step).take(m) {
                        conn.execute(
                            "UPDATE faces SET cluster_id = ?2, user_confirmed = 1 WHERE id = ?1",
                            params![f, g],
                        )
                        .unwrap();
                    }
                }
                FaceProcessor::run_clustering(&repo, threshold).unwrap();
                let cluster_of: HashMap<i64, i64> = {
                    let mut st = conn
                        .prepare("SELECT id, cluster_id FROM faces WHERE cluster_id IS NOT NULL")
                        .unwrap();
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                        .unwrap()
                        .map(Result::unwrap)
                        .collect()
                };
                let named_cluster: HashMap<String, i64> = {
                    let mut st = conn
                        .prepare("SELECT name, id FROM face_clusters WHERE name IS NOT NULL")
                        .unwrap();
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                        .unwrap()
                        .map(Result::unwrap)
                        .collect()
                };
                let (mut kept, mut total, mut wrong) = (0, 0, 0);
                let mut line = Vec::new();
                for n in &names {
                    let Some(&c) = named_cluster.get(*n) else {
                        continue;
                    };
                    let k = by_name[n]
                        .iter()
                        .filter(|f| cluster_of.get(f) == Some(&c))
                        .count();
                    let w = cluster_of
                        .iter()
                        .filter(|(f, cc)| **cc == c && named.get(f).is_some_and(|x| x != n))
                        .count();
                    kept += k;
                    total += by_name[n].len();
                    wrong += w;
                    line.push(format!(
                        "{n} {k}/{}{}",
                        by_name[n].len(),
                        if w > 0 {
                            format!(" +{w} wrong")
                        } else {
                            String::new()
                        }
                    ));
                }
                if let Some(dir) = &out_dir {
                    let mut csv = String::from("face_id,group\n");
                    for (f, g) in &cluster_of {
                        csv.push_str(&format!("{f},{g}\n"));
                    }
                    std::fs::write(format!("{dir}/groups_sim_{m}.csv"), csv).unwrap();
                }
                eprintln!(
                    "    named + {m} corrections each: {kept} of {total} ({:.1}%), {wrong} wrong\n      {}",
                    100.0 * kept as f32 / total.max(1) as f32,
                    line.join(" | ")
                );
            }
        }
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

/// Regroup a copy of a real library as it is (names, merges and the
/// user's decisions kept), as the app does after a scan:
/// SMRITI_FACE_EVAL_DB=copy.db cargo test --release --test face_regroup_eval regroup_as_is -- --ignored --nocapture
#[test]
#[ignore = "needs a copy of a real library: set SMRITI_FACE_EVAL_DB"]
fn regroup_as_is() {
    let Ok(path) = std::env::var("SMRITI_FACE_EVAL_DB") else {
        eprintln!("SMRITI_FACE_EVAL_DB not set");
        return;
    };
    let conn = Connection::open(&path).unwrap();
    let repo = FaceRepo::new(&conn);
    let started = std::time::Instant::now();
    FaceProcessor::run_clustering(&repo, 0.50).unwrap();
    eprintln!("regrouped as is in {:.1}s", started.elapsed().as_secs_f32());
}

/// Find faces marked `realign` again on a copy of a library, then regroup.
/// `SMRITI_FACE_EVAL_DRIVE` is the library's drive (photos are read from
/// it); crops go to `SMRITI_FACE_EVAL_CROPS`, never the library's own.
#[test]
#[ignore]
fn realign_as_is() {
    let (Ok(path), Ok(drive), Ok(crops)) = (
        std::env::var("SMRITI_FACE_EVAL_DB"),
        std::env::var("SMRITI_FACE_EVAL_DRIVE"),
        std::env::var("SMRITI_FACE_EVAL_CROPS"),
    ) else {
        eprintln!("SMRITI_FACE_EVAL_DB, _DRIVE and _CROPS must be set");
        return;
    };
    let conn = Connection::open(&path).unwrap();
    smriti::db::migrations::run_migrations(&conn).unwrap();
    let models = smriti::bootstrap::model_dir();
    let cfg = smriti::config::AppConfig::load();
    let rt = smriti::ml::OnnxRuntime::init().unwrap();
    let mut embedder =
        smriti::ml::LocalEmbedder::new_with_threads(&rt, models.join(&cfg.face_embedder_model), 2)
            .unwrap();
    let started = std::time::Instant::now();
    let n = FaceProcessor::realign_faces(
        &conn,
        std::path::Path::new(&drive),
        std::path::Path::new(&crops),
        &models,
        &mut embedder,
    )
    .unwrap();
    eprintln!(
        "read {n} faces again in {:.1}s",
        started.elapsed().as_secs_f32()
    );
    let started = std::time::Instant::now();
    FaceProcessor::run_clustering(&FaceRepo::new(&conn), 0.50).unwrap();
    eprintln!("regrouped in {:.1}s", started.elapsed().as_secs_f32());
}
