//! Face database repository
//!
//! Handles all database operations for faces and face clusters.

mod gallery;
mod read;
mod undo;
mod write;

use rusqlite::Connection;

pub(crate) use gallery::CLUSTER_STATS;
pub use undo::{FaceSnapshot, FaceState};

use crate::ml::FaceEmbedding;

#[derive(Debug, Clone)]
pub struct GalleryEmbedding {
    pub cluster_id: i64,
    pub face_id: i64,
    pub embedding: FaceEmbedding,
}

/// Face cluster record from database
#[derive(Debug, Clone)]
pub struct FaceClusterRecord {
    pub id: i64,
    pub name: Option<String>,
    pub representative_face_id: Option<i64>,
    pub photo_count: i64,
    /// Path to the representative face thumbnail (computed, not stored in DB)
    pub face_thumbnail_path: Option<String>,
}

/// Face confirmation status filter for queries.
#[derive(Debug, Clone)]
pub enum FaceStatus {
    Confirmed,
    Unconfirmed,
    All,
}

/// A face row with related metadata, used by face-list views.
#[derive(Debug, Clone)]
pub struct FaceDetail {
    pub face_id: i64,
    pub photo_id: i64,
    pub cluster_id: Option<i64>,
    pub confidence: f32,
    pub user_confirmed: i32,
}

/// A face in one photo, as the photo's People panel shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct PhotoFace {
    pub face_id: i64,
    /// Normalised (x, y, width, height) in display orientation.
    pub bbox: (f32, f32, f32, f32),
    pub cluster_id: Option<i64>,
    /// The person's name, if they have one.
    pub name: Option<String>,
    /// The user said this face is this person.
    pub confirmed: bool,
}

/// Face database repository
/// A merge that can still be undone.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PastMerge {
    pub id: i64,
    pub source_name: Option<String>,
    /// Faces that came in with the merge and are still there.
    pub faces: i64,
    pub created_at: i64,
}

/// What a merge changed, so it can be undone.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MergeReceipt {
    pub source_id: i64,
    pub target_id: i64,
    pub source_name: Option<String>,
    pub source_user_named: bool,
    /// Faces that moved from the source to the target.
    pub face_ids: Vec<i64>,
    /// The target was unnamed and took the source's name.
    pub target_took_name: bool,
    pub source_user_kept: bool,
    pub target_user_kept: bool,
    pub source_marks: Option<(bool, bool, Option<String>)>,
    pub target_marks: Option<(bool, bool, Option<String>)>,
    pub merged_marks: Option<(bool, bool, Option<String>)>,
    pub source_inferences: Vec<(i64, i64, f64, bool)>,
    pub added_inference_ids: Vec<i64>,
}

pub struct FaceRepo<'a> {
    pub(crate) conn: &'a Connection,
}

impl<'a> FaceRepo<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }
}
