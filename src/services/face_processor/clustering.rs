use super::*;

impl FaceProcessor {
    /// Group every face into people again (see `regroup`), keeping what
    /// the user has said about them.
    pub fn run_clustering(
        face_repo: &FaceRepo,
        clustering_threshold: f32,
        _resolver_weights: crate::ml::ResolverWeights,
    ) -> Result<usize, String> {
        let started = std::time::Instant::now();
        // People changed while it worked (the user merged or corrected
        // someone): nothing was written, so work it out again from that.
        let mut tries = 0;
        let groups = loop {
            match super::regroup::regroup(face_repo.conn, clustering_threshold) {
                Err(e) if e == super::regroup::CHANGED_WHILE_GROUPING && tries < 3 => tries += 1,
                other => break other?,
            }
        };
        face_repo
            .refresh_all_galleries()
            .map_err(|e| format!("Failed to refresh galleries: {}", e))?;
        face_repo
            .normalize_cluster_stats()
            .map_err(|e| format!("Failed to refresh people counts: {}", e))?;
        tracing::info!(
            "Face grouping: {} people seen more than once, in {:.1}s",
            groups,
            started.elapsed().as_secs_f64()
        );
        Ok(groups)
    }

    /// Save a face crop image to disk as JPEG, at the aligned face's own
    /// 112×112: shrinking it further left too little detail to tell people
    /// apart when the crop is shown large ("Find more like this").
    pub(crate) fn save_face_crop(
        aligned_face: &image::RgbImage,
        path: &Path,
    ) -> Result<(), image::ImageError> {
        aligned_face.save(path)
    }

    /// Get the face crops directory for a drive.
    pub fn faces_dir(drive_path: &Path) -> PathBuf {
        crate::services::cache_location::faces_dir(drive_path)
    }

    /// Streaming Stage A — run *only* the gallery-match leg of the
    /// clustering pipeline so faces appear in the People view as the
    /// writer thread commits chunks. Stage B (complete-link / new
    /// cluster creation) and the rescue pass stay end-of-pipeline,
    /// because both need the full unresolved set to make sane
    /// decisions.
    ///
    /// HIGH-band hits are auto-assigned. AMBIGUOUS hits go onto the
    /// review queue (so the badge bumps). LOW hits stay unassigned
    /// for end-of-run clustering to handle.
    pub(crate) fn stream_assign_existing_clusters(
        face_repo: &FaceRepo,
        after_id: i64,
        clustering_threshold: f32,
        resolver_weights: crate::ml::ResolverWeights,
    ) -> Result<usize, String> {
        let strict_max_distance = clustering_threshold.clamp(0.15, 0.6);

        let galleries = face_repo
            .get_gallery_embeddings()
            .map_err(|e| format!("stream Stage A: load galleries: {}", e))?;
        if galleries.is_empty() {
            // No existing clusters yet; nothing to match against. Wait
            // for end-of-run Stage B to seed the first set of people.
            return Ok(0);
        }

        let cluster_photo_rows = face_repo
            .get_cluster_photo_ids()
            .map_err(|e| format!("stream Stage A: cluster-photo map: {}", e))?;
        let cannot_merge = face_repo
            .get_cannot_merge_map()
            .map_err(|e| format!("stream Stage A: cannot-merge: {}", e))?;

        let mut cluster_photo_ids: HashMap<i64, std::collections::HashSet<i64>> = HashMap::new();
        for (cid, pid) in cluster_photo_rows {
            cluster_photo_ids.entry(cid).or_default().insert(pid);
        }

        let mut gallery_by_cluster: HashMap<i64, Vec<(i64, crate::ml::FaceEmbedding)>> =
            HashMap::new();
        for g in galleries {
            gallery_by_cluster
                .entry(g.cluster_id)
                .or_default()
                .push((g.face_id, g.embedding));
        }
        let gallery_vec: Vec<(i64, Vec<(i64, crate::ml::FaceEmbedding)>)> =
            gallery_by_cluster.into_iter().collect();

        let banding = crate::ml::BandingConfig::default();
        let unclustered = face_repo
            .get_unclustered_embeddings_after(after_id)
            .map_err(|e| format!("stream Stage A: get unclustered: {}", e))?;

        let mut assigned = 0usize;
        for (face_id, photo_id, embedding) in &unclustered {
            let mut exclude: std::collections::HashSet<i64> = std::collections::HashSet::new();
            let clusters_in_photo: Vec<i64> = cluster_photo_ids
                .iter()
                .filter(|(_, set)| set.contains(photo_id))
                .map(|(cid, _)| *cid)
                .collect();
            for cid in &clusters_in_photo {
                exclude.insert(*cid);
                if let Some(forbidden) = cannot_merge.get(cid) {
                    for f in forbidden {
                        exclude.insert(*f);
                    }
                }
            }

            let hits = crate::ml::retrieve_candidates(
                embedding,
                &gallery_vec,
                5,
                1.0 - strict_max_distance,
                &exclude,
            );
            let resolver_ctx = Self::build_resolver_context(face_repo, *photo_id, *face_id, &hits);
            let reranked = crate::ml::rerank(&hits, &resolver_ctx, resolver_weights);
            let band = crate::ml::retrieval::classify(&reranked, &banding);

            match band {
                crate::ml::ConfidenceBand::High { hit }
                    if face_repo
                        .assign_face_to_cluster(*face_id, hit.cluster_id)
                        .is_ok() =>
                {
                    cluster_photo_ids
                        .entry(hit.cluster_id)
                        .or_default()
                        .insert(*photo_id);
                    assigned += 1;
                }
                _ => {
                    // AMBIGUOUS / LOW: leave for end-of-run pipeline.
                }
            }
        }

        Ok(assigned)
    }
}
