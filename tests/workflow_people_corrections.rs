//! Workflow test: what the user tells Smriti about people sticks.
//!
//! "Not a face", removing a person and undoing a merge must survive the
//! next clustering run instead of being quietly redone by it, and faces
//! skipped in review stop coming back.

mod common;

use rusqlite::params;

use smriti::db::face_repo::FaceRepo;

fn insert_face(db: &smriti::db::Database, photo_id: i64, cluster_id: Option<i64>) -> i64 {
    db.conn
        .execute(
            "INSERT OR IGNORE INTO photos (id, file_path, file_name, file_hash, file_size)
             VALUES (?1, ?2, ?2, ?3, 1)",
            params![photo_id, format!("p{photo_id}.jpg"), format!("h{photo_id}")],
        )
        .unwrap();
    db.conn
        .execute(
            "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                                embedding, cluster_id, confidence)
             VALUES (?1, 0.1, 0.1, 0.3, 0.3, zeroblob(2048), ?2, 0.9)",
            params![photo_id, cluster_id],
        )
        .unwrap();
    db.conn.last_insert_rowid()
}

fn cluster(db: &smriti::db::Database, id: i64, name: Option<&str>) {
    db.conn
        .execute(
            "INSERT INTO face_clusters (id, name, is_user_named) VALUES (?1, ?2, ?3)",
            params![id, name, name.is_some()],
        )
        .unwrap();
}

fn cluster_of(db: &smriti::db::Database, face_id: i64) -> Option<i64> {
    db.conn
        .query_row(
            "SELECT cluster_id FROM faces WHERE id = ?1",
            [face_id],
            |r| r.get(0),
        )
        .unwrap()
}

fn clusterable(db: &smriti::db::Database) -> Vec<i64> {
    FaceRepo::new(&db.conn)
        .get_unclustered_embeddings_after(0)
        .unwrap()
        .into_iter()
        .map(|(id, _, _)| id)
        .collect()
}

#[test]
fn not_a_face_and_removed_people_are_never_regrouped() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    cluster(&db, 2, None);
    let asha = insert_face(&db, 1, Some(1));
    let poster = insert_face(&db, 2, Some(1));
    let stranger = insert_face(&db, 3, Some(2));
    let repo = FaceRepo::new(&db.conn);

    repo.ignore_face(poster).unwrap();
    assert_eq!(cluster_of(&db, poster), None);
    repo.delete_cluster(2).unwrap();
    assert_eq!(cluster_of(&db, stranger), None);

    // Neither comes back as clustering input nor on the photo.
    assert!(clusterable(&db).is_empty());
    assert!(repo.get_face_boxes_for_photos(&[2, 3]).unwrap().is_empty());
    assert_eq!(cluster_of(&db, asha), Some(1));
}

#[test]
fn an_undone_merge_restores_both_people_and_blocks_the_merge() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, None);
    cluster(&db, 2, Some("Ravi"));
    let target_face = insert_face(&db, 1, Some(1));
    let moved = insert_face(&db, 2, Some(2));
    let repo = FaceRepo::new(&db.conn);

    let receipt = repo.merge_clusters(2, 1).unwrap().expect("merged");
    assert_eq!(cluster_of(&db, moved), Some(1));
    assert!(receipt.target_took_name);

    repo.unmerge_clusters(&receipt).unwrap();
    assert_eq!(cluster_of(&db, moved), Some(2));
    assert_eq!(cluster_of(&db, target_face), Some(1));
    let names: Vec<Option<String>> = db
        .conn
        .prepare("SELECT name FROM face_clusters ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(names, vec![None, Some("Ravi".to_string())]);

    // They were said to be different: merging again is refused.
    assert!(repo.merge_clusters(2, 1).unwrap().is_none());
}

#[test]
fn skipped_review_faces_stop_coming_back() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    let a = insert_face(&db, 1, Some(1));
    let b = insert_face(&db, 2, Some(1));
    let repo = FaceRepo::new(&db.conn);
    assert_eq!(repo.count_unconfirmed_global().unwrap(), (2, 1));

    repo.skip_review_face(a).unwrap();
    assert_eq!(repo.count_unconfirmed_global().unwrap(), (1, 1));
    let batch = repo.next_unconfirmed_face_batch_excluding(10, &[]).unwrap();
    assert_eq!(batch.iter().map(|f| f.face_id).collect::<Vec<_>>(), vec![b]);

    repo.skip_review_face(b).unwrap();
    assert_eq!(repo.count_unconfirmed_global().unwrap(), (0, 0));
    assert!(repo
        .next_unconfirmed_face_batch_excluding(10, &[])
        .unwrap()
        .is_empty());
}

fn gallery(db: &smriti::db::Database, face_id: i64) -> Vec<(i64, String)> {
    db.conn
        .prepare(
            "SELECT cluster_id, COALESCE(source, '') FROM person_gallery_embeddings
             WHERE face_id = ?1 ORDER BY cluster_id",
        )
        .unwrap()
        .query_map([face_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn negatives(db: &smriti::db::Database, face_id: i64) -> Vec<i64> {
    db.conn
        .prepare("SELECT not_cluster_id FROM face_negatives WHERE face_id = ?1 ORDER BY 1")
        .unwrap()
        .query_map([face_id], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn undoing_a_yes_takes_the_face_back_out_of_the_gallery() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    let face = insert_face(&db, 1, Some(1));
    let repo = FaceRepo::new(&db.conn);
    let before = repo.snapshot_face(face).unwrap();

    repo.confirm_face(face).unwrap();
    assert!(gallery(&db, face).contains(&(1, "user_confirmed".into())));

    repo.restore_face(&before).unwrap();
    assert_eq!(repo.face_state(face).unwrap(), Some((Some(1), 0)));
    assert!(!gallery(&db, face).contains(&(1, "user_confirmed".into())));
}

#[test]
fn undoing_a_no_keeps_older_decisions() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    cluster(&db, 2, Some("Ravi"));
    let face = insert_face(&db, 1, Some(1));
    let repo = FaceRepo::new(&db.conn);
    // An earlier, unrelated "not Ravi".
    db.conn
        .execute(
            "INSERT INTO face_negatives (face_id, not_cluster_id) VALUES (?1, 2)",
            [face],
        )
        .unwrap();
    let before = repo.snapshot_face(face).unwrap();

    repo.reject_face_to_unknown(face, 1).unwrap();
    assert_eq!(negatives(&db, face), vec![1, 2]);
    assert_eq!(cluster_of(&db, face), None);

    repo.restore_face(&before).unwrap();
    assert_eq!(cluster_of(&db, face), Some(1));
    assert_eq!(negatives(&db, face), vec![2]);
}

#[test]
fn moving_a_face_to_someone_else_updates_both_and_undoes_cleanly() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    cluster(&db, 2, Some("Ravi"));
    let moved = insert_face(&db, 1, Some(1));
    insert_face(&db, 2, Some(1));
    let repo = FaceRepo::new(&db.conn);
    repo.confirm_face(moved).unwrap();
    let face_count = |id: i64| -> i64 {
        db.conn
            .query_row(
                "SELECT face_count FROM face_clusters WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    let before = repo.snapshot_face(moved).unwrap();

    repo.confirm_face_to_cluster(moved, 2).unwrap();
    assert_eq!((face_count(1), face_count(2)), (1, 1));
    assert_eq!(gallery(&db, moved), vec![(2, "user_confirmed".into())]);

    repo.restore_face(&before).unwrap();
    assert_eq!(cluster_of(&db, moved), Some(1));
    assert_eq!((face_count(1), face_count(2)), (2, 0));
    assert_eq!(gallery(&db, moved), vec![(1, "user_confirmed".into())]);
}

#[test]
fn not_a_face_and_not_sure_can_be_undone() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    let face = insert_face(&db, 1, Some(1));
    let other = insert_face(&db, 2, Some(1));
    let repo = FaceRepo::new(&db.conn);

    let before = repo.snapshot_face(face).unwrap();
    repo.ignore_face(face).unwrap();
    repo.restore_face(&before).unwrap();
    assert_eq!(repo.face_state(face).unwrap(), Some((Some(1), 0)));

    // Undoing one skip leaves the other skips alone.
    let before = repo.snapshot_face(face).unwrap();
    repo.skip_review_face(other).unwrap();
    repo.skip_review_face(face).unwrap();
    assert_eq!(repo.count_unconfirmed_global().unwrap().0, 0);
    repo.restore_face(&before).unwrap();
    assert_eq!(repo.count_unconfirmed_global().unwrap().0, 1);
}

fn face_with(
    db: &smriti::db::Database,
    photo_id: i64,
    cluster_id: Option<i64>,
    direction: [f32; 2],
) -> i64 {
    let face = insert_face(db, photo_id, cluster_id);
    let mut v = vec![0.0f32; 512];
    v[0] = direction[0];
    v[1] = direction[1];
    let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
    db.conn
        .execute(
            "UPDATE faces SET embedding = ?1 WHERE id = ?2",
            params![bytes, face],
        )
        .unwrap();
    face
}

fn refresh(db: &smriti::db::Database, clusters: &[i64]) {
    let repo = FaceRepo::new(&db.conn);
    for &c in clusters {
        // Confirming one face per person rebuilds its stats and gallery.
        let face: i64 = db
            .conn
            .query_row(
                "SELECT id FROM faces WHERE cluster_id = ?1 LIMIT 1",
                [c],
                |r| r.get(0),
            )
            .unwrap();
        repo.confirm_face(face).unwrap();
    }
}

#[test]
fn putting_a_face_with_someone_clears_an_earlier_not_this_person() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    cluster(&db, 2, Some("Ravi"));
    let face = insert_face(&db, 1, Some(1));
    let repo = FaceRepo::new(&db.conn);

    // "Not Ravi", then later the user moves it to Ravi after all.
    db.conn
        .execute(
            "INSERT INTO face_negatives (face_id, not_cluster_id) VALUES (?1, 2)",
            [face],
        )
        .unwrap();
    repo.reassign_face(face, 2, 1).unwrap();
    assert_eq!(negatives(&db, face), vec![1], "only the person it left");

    // The same holds for confirming it into a person and for "Yes".
    repo.confirm_face_to_cluster(face, 1).unwrap();
    assert_eq!(negatives(&db, face), Vec::<i64>::new());
    db.conn
        .execute(
            "INSERT INTO face_negatives (face_id, not_cluster_id) VALUES (?1, 1)",
            [face],
        )
        .unwrap();
    repo.confirm_face(face).unwrap();
    assert_eq!(negatives(&db, face), Vec::<i64>::new());
}

#[test]
fn a_photo_lists_its_faces_left_to_right_without_set_aside_ones() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    let right = insert_face(&db, 1, Some(1));
    let left = insert_face(&db, 1, None);
    let poster = insert_face(&db, 1, None);
    db.conn
        .execute("UPDATE faces SET bbox_x = 0.6 WHERE id = ?1", [right])
        .unwrap();
    db.conn
        .execute("UPDATE faces SET bbox_x = 0.05 WHERE id = ?1", [left])
        .unwrap();
    let repo = FaceRepo::new(&db.conn);
    repo.ignore_face(poster).unwrap();
    repo.confirm_face(right).unwrap();

    let faces = repo.faces_in_photo(1).unwrap();
    let ids: Vec<i64> = faces.iter().map(|f| f.face_id).collect();
    assert_eq!(ids, vec![left, right]);
    assert_eq!(faces[1].name.as_deref(), Some("Asha"));
    assert!(faces[1].confirmed);
    assert_eq!(faces[0].cluster_id, None);
}

#[test]
fn deleting_a_hand_added_face_updates_its_person() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    insert_face(&db, 1, Some(1));
    let added = insert_face(&db, 2, None);
    let repo = FaceRepo::new(&db.conn);
    repo.confirm_face_to_cluster(added, 1).unwrap();
    let photos = |db: &smriti::db::Database| -> i64 {
        db.conn
            .query_row(
                "SELECT photo_count FROM face_clusters WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(photos(&db), 2);

    repo.delete_face(added).unwrap();
    assert_eq!(photos(&db), 1);
    assert!(repo.faces_in_photo(2).unwrap().is_empty());
}

#[test]
fn same_person_asks_about_close_people_and_remembers_the_answer() {
    use smriti::services::same_person;

    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    cluster(&db, 2, None); // Asha in different light
    cluster(&db, 3, None); // someone else
    cluster(&db, 4, None); // close to both, but in photos with each of them
    face_with(&db, 1, Some(1), [1.0, 0.0]);
    face_with(&db, 2, Some(1), [0.95, 0.31]);
    face_with(&db, 3, Some(2), [0.9, 0.44]);
    face_with(&db, 4, Some(3), [-0.2, 0.98]);
    face_with(&db, 1, Some(4), [0.9, 0.44]);
    face_with(&db, 3, Some(4), [0.9, 0.44]);
    refresh(&db, &[1, 2, 3, 4]);
    let now = 1_700_000_000;

    let asked = same_person::suggestions(&db.conn, 10, now).unwrap();
    let pairs: Vec<(i64, i64)> = asked.iter().map(|p| (p.a, p.b)).collect();
    assert_eq!(pairs, vec![(1, 2)], "{asked:?}");
    assert!(asked[0].score > 0.8);

    // "Not now" hides the pair for a while, then it is asked again.
    same_person::snooze(&db.conn, 2, 1, now).unwrap();
    assert!(same_person::suggestions(&db.conn, 10, now + 86_400)
        .unwrap()
        .is_empty());
    let later = now + (same_person::SNOOZE_DAYS + 1) * 86_400;
    assert_eq!(
        same_person::suggestions(&db.conn, 10, later).unwrap().len(),
        1
    );

    // "Never" is for good, and merging is refused too.
    same_person::never(&db.conn, 1, 2).unwrap();
    assert!(same_person::suggestions(&db.conn, 10, later)
        .unwrap()
        .is_empty());
    assert!(FaceRepo::new(&db.conn)
        .merge_clusters(2, 1)
        .unwrap()
        .is_none());
}

#[test]
fn unmerge_preserves_a_later_name_and_restores_inferred_links() {
    let dir = tempfile::tempdir().unwrap();
    let db = smriti::db::Database::open_for_drive(dir.path()).unwrap();
    smriti::db::create_schema(&db.conn).unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size) VALUES
             (1,'source.jpg','source.jpg','a',1), (2,'inferred.jpg','inferred.jpg','b',1);
         INSERT INTO face_clusters (id, name) VALUES (10,'Alice'), (20,NULL);
         INSERT INTO photo_inferred_identities (photo_id, cluster_id, source_photo_id, confidence)
             VALUES (2,10,1,0.75);",
        )
        .unwrap();
    let repo = FaceRepo::new(&db.conn);
    let receipt = repo.merge_clusters(10, 20).unwrap().unwrap();
    repo.name_cluster(20, "Renamed").unwrap();
    repo.unmerge_clusters(&receipt).unwrap();
    assert_eq!(
        repo.get_cluster(20).unwrap().unwrap().name.as_deref(),
        Some("Renamed")
    );
    let inferred: i64 = db
        .conn
        .query_row(
            "SELECT cluster_id FROM photo_inferred_identities WHERE photo_id = 2",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(inferred, 10);
}

#[test]
fn a_merge_can_be_separated_long_after_the_undo_button_is_gone() {
    let (_dir, db) = common::make_library();
    cluster(&db, 1, Some("Asha"));
    cluster(&db, 2, Some("Ravi"));
    cluster(&db, 3, None);
    let asha = insert_face(&db, 1, Some(1));
    let ravi = insert_face(&db, 2, Some(2));
    let ravi_later_moved = insert_face(&db, 3, Some(2));
    let other = insert_face(&db, 4, Some(3));
    let repo = FaceRepo::new(&db.conn);

    // Ravi joins Asha by mistake; much later Asha is merged into 3 too,
    // and one of Ravi's faces is moved by hand to someone else.
    repo.merge_clusters(2, 1).unwrap().unwrap();
    repo.merge_clusters(1, 3).unwrap().unwrap();
    db.conn
        .execute("INSERT INTO face_clusters (id) VALUES (99)", [])
        .unwrap();
    db.conn
        .execute(
            "UPDATE faces SET cluster_id = 99 WHERE id = ?1",
            [ravi_later_moved],
        )
        .unwrap();

    let merges = repo.merges_into(3).unwrap();
    assert_eq!(merges.len(), 2);
    let ravi_merge = merges
        .iter()
        .find(|m| m.source_name.as_deref() == Some("Ravi"))
        .unwrap();
    assert_eq!(ravi_merge.faces, 1, "only the face still there counts");

    assert_eq!(repo.separate_merge(ravi_merge.id).unwrap(), 2);
    assert_eq!(cluster_of(&db, ravi), Some(2));
    assert_eq!(cluster_of(&db, ravi_later_moved), Some(99));
    assert_eq!(cluster_of(&db, asha), Some(3));
    assert_eq!(cluster_of(&db, other), Some(3));
    let kept: bool = db
        .conn
        .query_row(
            "SELECT user_kept FROM face_clusters WHERE id = 3",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(kept, "the later merge by hand stays");
    assert_eq!(repo.merges_into(3).unwrap().len(), 1);
    assert!(
        repo.merge_clusters(2, 3).unwrap().is_none(),
        "never merged again"
    );
}
